//! The core's own record of a trade — the report row and the order archive — turned into the
//! model's inputs, and the rule for which trades a search may be run on.
//!
//! One place for both callers: the axis' load (`moon-ui-gpui`, `ticks/load.rs`) and the
//! `tests::real_data` bench prepare every deal through [`prepare_deal`], so the bench measures
//! what the table shows.
//!
//! **What the fact proves about the stop** ([`StopAnchor`]). The stop watches the book — the
//! BID, averaged, or the price our size would sell at — and the tape carries no book, so the
//! model fires it by a proxy that reproduces about half of the book stops (2026-09-23: 83 of
//! 173). Its sale is a panic limit or a market order walked through that book, 0.4–6 % past
//! the trigger print. Neither is
//! a guess on the trade itself: the core's stop, under its own settings, fired when the core's
//! record says and sold at the report's price, and did NOT fire before — before its activation
//! when the trade was stopped, before the close when it was not. A variant that keeps the
//! entry and every stop setting inherits exactly that; one that changes either is back on the
//! proxy, and the verdict (which replays the proxy, never the anchor) is what says how far the
//! proxy may be trusted.

use super::exit::delta_mods::FactModifier;
use super::exit::sell_order::{archived_pre_spike_ask, archived_take};
use super::exit::stops::stop_pct;
use super::exit::{ExitParams, StopStep};
use super::gap::TapeGap;
use super::hook::KIND_MOONHOOK;
use super::settings::ModelSettings;
use super::verify::{ExitFinding, ExitMiss, MissParts};
use super::verify::{
    POINT_TIME_TOLERANCE_MS, Verdict, archived_stop_jump, fact_sell_start, is_stop_reason,
    stop_jump_level,
};
use super::{Deal, EntryParams, ExitKind, Fill};
use crate::market::trade_replay::Coverage;

/// The fact's stop, as a variant running the same one may lean on it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StopAnchor {
    /// The entry the fact's stop counted from: the buy's price, and the moment the core booked
    /// the take, where it starts every sell timer (`verify::fact_sell_start`).
    pub entry_price: f64,
    pub entry_ms: i64,
    /// The fact's sell modifier shift, for deriving a Spread variant's unshifted take.
    /// Source: https://moonbot.pro/documentation/advanced-strategy-parameters/spread-strategy-and-its-parameters
    pub take_shift_pct: f64,
    /// Effective `SellDelay` in milliseconds, which offsets the sell's placement and with it the
    /// stop's delay, the ladder and the trailing's restart.
    pub sell_delay_ms: i64,
    /// Whether the fact ran with `UseStopLoss` on: `StopLoss` is kept while it is off.
    pub use_stop_loss: bool,
    /// The stop the fact ran: its adjusted distance ([`stop_pct`]), delay and trigger.
    pub stop_pct: f64,
    pub delay_s: f64,
    pub fast: bool,
    pub ema: f64,
    /// `StopAboveLiq` of the fact, compared as stored: another value may hold the stop at
    /// another level (`exit::stops::liq`), and a variant is then not taken for the fact's stop
    /// even where the guard happens to move nothing — the cautious reading.
    pub stop_above_liq_pct: f64,
    /// The ladder the fact ran (`ExitParams::second_stop`, `third_stop`).
    pub second: Option<StopStep>,
    pub third: Option<StopStep>,
    /// When the fact's stop fired and the price it sold at; `None` when the fact did not stop.
    pub fired: Option<(i64, f64)>,
    /// Up to when the fact proves the stop quiet: its activation, or the close.
    pub quiet_until_ms: i64,
    /// The trailing stop the fact ran (`ExitParams::trailing_pct`, `trailing_ema`,
    /// `trailing_take_profit_pct`): a variant leans on the fact's trailing only under these.
    pub trailing_pct: f64,
    pub trailing_ema: f64,
    pub trailing_take_profit_pct: Option<f64>,
}

impl StopAnchor {
    /// The anchor of a trade whose fact ran `exit`.
    ///
    /// The moment a stopped trade's stop fired: the order archive's first move at or past the
    /// level `verify::stop_jump_level` gives (the panic sell's jump) — the stop's, or a trailing
    /// stop's own line under its printed peak — else the close: the sale completes within a
    /// second or two of the activation, and on a trade with no record of the moment (no archive,
    /// no such level, a trailing stop rewritten to a market sale) that is the nearest the fact
    /// gets.
    ///
    /// Args:
    ///     deal: The trade.
    ///     exit: The sell parameters of the fact.
    ///     exit_points: The archived Exit line, when the archive holds it.
    pub fn of(deal: &Deal, exit: &ExitParams, exit_points: Option<&[(i64, f64)]>) -> Self {
        // Every sell timer runs from the booked take, not the buy — as the verdict times them.
        let sell_start_ms = fact_sell_start(deal, exit, exit_points).t_ms;
        let pct = stop_pct(exit, deal, sell_start_ms);
        // The verdict's own test of a stopped fact (`verify::is_stop_reason`), not a copy.
        let stopped = is_stop_reason(&deal.sell_reason);
        let fired = stopped.then(|| {
            // Only a record-derived level can anchor the fact; a ladder whose level was lost
            // falls back to the close, never to the model's estimate of its firing level.
            let at = stop_jump_level(deal, exit, exit_points)
                .and_then(|level| archived_stop_jump(deal, exit, level, exit_points))
                .unwrap_or(deal.close_ms);
            (at, deal.sell_price)
        });
        Self {
            entry_price: deal.buy_price,
            entry_ms: sell_start_ms,
            take_shift_pct: super::exit::ExitModel::new(exit).modifier_pct(deal, sell_start_ms),
            sell_delay_ms: exit.sell_delay_ms.max(0.0) as i64,
            use_stop_loss: exit.use_stop_loss,
            stop_pct: pct,
            delay_s: exit.stop_loss_delay_s,
            fast: exit.fast_stop_loss,
            ema: exit.stop_loss_ema,
            stop_above_liq_pct: exit.stop_above_liq_pct,
            second: exit.second_stop,
            third: exit.third_stop,
            fired,
            quiet_until_ms: fired.map_or(deal.close_ms, |(t, _)| t),
            trailing_pct: exit.trailing_pct,
            trailing_ema: exit.trailing_ema,
            trailing_take_profit_pct: exit.trailing_take_profit_pct,
        }
    }

    /// Whether a walk from `fill` under `params` starts where the fact's sell did — to the
    /// price, and within the point tolerance in time.
    fn same_entry(&self, fill: Fill, params: &ExitParams) -> bool {
        // The stop the fact ran is the one its own fill placed: read at the fact's moment, a
        // walk filling a few milliseconds off it is still the same stop.
        fill.price == self.entry_price
            && (fill.t_ms - self.entry_ms).abs() <= params.model.point_time_ms
    }

    /// Whether a walk from `fill` under `params` runs the fact's own stop — the same entry (to
    /// the price, and within the point tolerance in time) and stop settings, `SellDelay`
    /// among them: the stop's delay and the ladder both count from the sell's placement.
    ///
    /// Args:
    ///     deal: The trade, for the adjusted stop distance.
    ///     fill: The walk's entry.
    ///     params: The walk's sell parameters.
    pub fn holds(&self, deal: &Deal, fill: Fill, params: &ExitParams) -> bool {
        self.same_entry(fill, params)
            && params.sell_delay_ms.max(0.0) as i64 == self.sell_delay_ms
            && params.use_stop_loss == self.use_stop_loss
            && stop_pct(params, deal, self.entry_ms) == self.stop_pct
            && params.stop_loss_delay_s == self.delay_s
            && params.fast_stop_loss == self.fast
            && params.stop_loss_ema == self.ema
            && params.stop_above_liq_pct == self.stop_above_liq_pct
            && params.second_stop == self.second
            && params.third_stop == self.third
    }

    /// Whether a walk from `fill` under `params` runs the fact's own trailing stop — the same
    /// entry as [`Self::holds`], the same trailing settings (the EMA as the core rounds it) and
    /// the same `StopLossDelay` and `SellDelay`: the trailing's peak restarts that delay after
    /// the sell's placement, so another of either is another trailing line and inherits neither
    /// the fact's firing nor its quiet window.
    ///
    /// Args:
    ///     fill: The walk's entry.
    ///     params: The walk's sell parameters.
    pub fn holds_trailing(&self, fill: Fill, params: &ExitParams) -> bool {
        self.same_entry(fill, params)
            && params.sell_delay_ms.max(0.0) as i64 == self.sell_delay_ms
            && params.stop_loss_delay_s == self.delay_s
            && params.trailing_pct == self.trailing_pct
            && params.trailing_ema.max(0.0).round() == self.trailing_ema.max(0.0).round()
            && params.trailing_take_profit_pct == self.trailing_take_profit_pct
    }
}

/// The trade's own lines as the order archive answered for it.
#[derive(Clone, Copy, Debug, Default)]
pub struct OwnLines<'a> {
    /// The archived Entry line, when the archive holds one.
    pub entry: Option<&'a [(i64, f64)]>,
    /// The archived Exit line, when the archive holds one.
    pub exit: Option<&'a [(i64, f64)]>,
    /// Whether the core answered for the trade WITH lines. Without them — an answer of "no
    /// archive", or no answer yet — a missing Entry line proves nothing.
    pub answered: bool,
}

/// Fill the model inputs the core's own record gives: the ask a MoonShot's take was lifted to,
/// read back off the take as placed, the take itself, the depth a MoonHook's take was placed
/// off ([`placed_hook_depth`]), the core's delta-modifier sum ([`FactModifier`]), the level the
/// entry order was placed at
/// ([`entry_placement`]), the stop anchor, the entry settings the trade ran with
/// ([`Deal::own_entry`]) and the hole of a long position's tape ([`Deal::gap`]).
///
/// Args:
///     deal: The trade, filled in place.
///     entry: The entry parameters as of the buy.
///     exit: The sell parameters as of the buy.
///     lines: The trade's own archived lines.
///     covered: What the tape store holds of the trade's window.
pub fn prepare_deal(
    deal: &mut Deal,
    entry: &EntryParams,
    exit: &ExitParams,
    lines: OwnLines<'_>,
    covered: &Coverage,
) {
    deal.archived_take = archived_take(lines.exit);
    // Before the core's sum, which is read against the take this depth places.
    if let Some(depth) = placed_hook_depth(deal, exit) {
        deal.hook_depth_pct = Some(depth);
    }
    // Before the stop anchor: the fact's stop distance is spent from this sum.
    deal.fact_modifier = FactModifier::of(deal, exit, lines.exit);
    // After the core's sum: the ask is read back with the same shift divided out that the take
    // rule then puts back on, and both read it through `fact_modifier`. Before the stop anchor,
    // which walks the take.
    let ask = archived_pre_spike_ask(lines.exit, exit, deal);
    deal.pre_spike_ask = ask;
    deal.entry_placed = entry_placement(deal, lines);
    deal.stop_anchor = Some(StopAnchor::of(deal, exit, lines.exit));
    deal.own_entry = Some(entry.clone());
    // After the anchor: the hole's proof of the fact's stop reads how long it stayed quiet.
    deal.gap = TapeGap::of(deal, covered, exit, lines.exit);
}

/// The level the entry order stood at when the core created it ([`Deal::entry_placed`]).
///
/// The core files an order's line only when the order moved: every archived Entry line holds a
/// move, starts at the creation stamp and ends at the fill (165 of 165 MoonShot lines of
/// 2026-09-23). So the level is the line's first point where the line starts at the creation,
/// and the buy price where the archive answered with lines and none of them is the entry's —
/// the order stood where it filled from its creation on.
///
/// Args:
///     deal: The trade, for its creation stamp and buy price.
///     lines: The trade's own archived lines.
///
/// Returns:
///     The level, or `None` — no creation stamp, no answer with lines (a missing line is then
///     no proof of anything), or a line that starts elsewhere than the stamp says.
pub fn entry_placement(deal: &Deal, lines: OwnLines<'_>) -> Option<f64> {
    let created_ms = deal.order_open_ms()?;
    let level = match lines.entry.filter(|l| !l.is_empty()) {
        Some(points) => {
            let &(first_ms, price) = points.iter().min_by_key(|(t, _)| *t)?;
            // Two of the core's own records against each other — its creation stamp and its
            // archive's first point — not the model against the fact, so the constant and not
            // the verdict's setting (`ModelSettings::point_time_ms`): what the record says does
            // not move with how strictly the model is judged.
            ((first_ms - created_ms).abs() <= POINT_TIME_TOLERANCE_MS).then_some(price)?
        }
        None if lines.answered => deal.buy_price,
        None => return None,
    };
    (level.is_finite() && level > 0.0).then_some(level)
}

/// The depth a MoonHook trade's take was placed off ([`Deal::hook_depth_pct`]): the take the
/// core states in the comment (`SellPrice: Y%`, before the delta modifiers) over the trade's own
/// `HookSellLevel`, so the rule places the core's take at the fact's parameters and a variant's
/// level scales from it. The comment's `Depth` is written at the close, while the take was placed
/// at the fill: on the take-closed hooks of 2026-09-25 whose strategy runs no `SellModifier`, the
/// sale sat on the stated take to its hundredth (GEOD 7.467 % against 7.47 %, W3GG 28.567 against
/// 28.56), a tenth to a half above `Depth · HookSellLevel` (5.55, 19.64).
///
/// Both `HookSellFixed` branches read their depth here, and a variant at another level scales
/// the stated take by the level ratio. For Fixed=NO it is the only depth there is: that branch
/// counts the depth from the buy, which the comment's `Depth` is not (`ExitModel::take_known`).
/// Source: https://moonbot.pro/documentation/advanced-strategy-parameters/moonhook-strategy-and-its-parameters
///
/// `None` — the comment's depth stays — for every other kind, without a stated take, and with a
/// level of zero. A level of zero leaves such a trade's own take unknown (`verify` asks
/// `ExitModel::take_known` with the trade's own parameters), so it never reaches a variant.
pub fn placed_hook_depth(deal: &Deal, exit: &ExitParams) -> Option<f64> {
    if deal.kind != KIND_MOONHOOK || exit.hook_sell_level_pct <= 0.0 {
        return None;
    }
    let stated = deal
        .hook_stated_take_pct
        .filter(|pct| pct.is_finite() && *pct > 0.0)?;
    Some(stated * 100.0 / exit.hook_sell_level_pct)
}

/// The deal as the verdict replays it: without what the fact proves ([`Deal::stop_anchor`],
/// [`Deal::own_entry`]) — the verdict exists to test the model, and a model handed the fact
/// passes by construction.
///
/// What stays are the inputs the model cannot rebuild and reads off the record as the core's
/// own numbers, exactly as every variant reads them: the archived take and pre-spike ask, the
/// placed hook depth, the core's delta-modifier sum ([`Deal::fact_modifier`]). Each fixes a LEVEL
/// the core placed; the verdict then judges what the rules did from it — which rule reached the
/// tape first, and when. Where the sum was read off the very level being judged — a take-closed
/// sale, or a stop printing its own level with no take on record — that level agrees by
/// construction, and the verdict judges the order and the moment alone.
pub fn unanchored(deal: &Deal) -> Deal {
    Deal {
        stop_anchor: None,
        own_entry: None,
        // The verdict tries the phases itself, from the walk's own.
        ticker_phase: None,
        ..deal.clone()
    }
}

/// Whether a trade may be searched over: the model reproduced it — the exit judged and right,
/// the entry right or taken from the fact.
///
/// A trade the model does not reproduce under the strategy's own parameters is one whose
/// behaviour it cannot model — a book it has no copy of, a rule it does not have, an input the
/// record did not keep — and what it answers for a variant of that trade is not an answer. The
/// developer's call (2026-09-23): such trades stay in the table with their verdict, and out of
/// the variants and the search. An exit left unjudged (`None`) is out too: it is a rule the
/// model does not have, not a pass. The one way back in is the fact's own stop: a stop missed
/// only by its moment, under `ModelSettings::stop_moment_admit_ms` ([`fit_on_fact_stop`]).
///
/// Args:
///     verdict: The trade's verdict on its own parameters.
/// A judged fact does not prove a longer variant look-back; variant replay checks that separately.
pub fn fit_for_search(verdict: &Verdict) -> bool {
    verdict.entry != Some(false) && verdict.exit == Some(true)
}

/// Whether a trade [`fit_for_search`] leaves out goes to the variants and the search on the
/// fact's own stop: its entry is not missed, the core and the model both closed it by a stop at
/// the same level and on the same line, and only the moment differs — by no more than
/// `ModelSettings::stop_moment_admit_ms` (0, the default, admits none).
///
/// Such a stop is the trade's biggest loss as often as not, and leaving it out makes the search
/// learn on the winners. A variant that keeps the entry and every stop setting replays the fact's
/// own stop (`StopAnchor::holds`) and is right about it whatever the model's moment; one that
/// changes either fires the model's stop, which this trade proves mistimed. So the caller admits
/// such a trade only into a run whose changed fields leave the fact's stop standing
/// (`params::moves_fact_stop`).
///
/// Args:
///     verdict: The trade's verdict on its own parameters.
///     model: The settings in force, for the admitted moment's bound.
pub fn fit_on_fact_stop(verdict: &Verdict, model: &ModelSettings) -> bool {
    let within_ms = model.stop_moment_admit_ms;
    within_ms > 0
        && verdict.entry != Some(false)
        && verdict.exit_kind == Some(ExitKind::Stop)
        && matches!(
            verdict.exit_finding,
            ExitFinding::Miss(ExitMiss::Off(MissParts {
                level: false,
                late_ms: Some(late),
                first_unmatched: None,
            })) if late.abs() <= within_ms
        )
}

#[cfg(test)]
mod tests;
