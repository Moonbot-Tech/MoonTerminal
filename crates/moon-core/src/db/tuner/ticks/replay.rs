//! One report trade put before the model: what its tape must hold, what the terminal's stores tell
//! beside the prints, and the verdict.
//!
//! The Entry/Exit page and an AI client's search both judge trades here, so they take the same
//! ones. Where the prints come from, and what a trade left out is called, is the caller's.

use std::collections::HashMap;
use std::sync::Arc;

use super::{
    Deal, DealId, DealKey, EntryParams, ModelSettings, OwnLines, Verdict, calibrate, deltas, entry,
    infer_tick, params, prepare_deal, quotes, required_spans, verify,
};
use crate::db::order_traces::{TraceEntry, read_many};
use crate::feed::report_traces::ArchivedLineKind;
use crate::feed::types::Tick;
use crate::market::CORE_ARCHIVE_RETENTION_MS;
use crate::market::kline_cache::KlineCache;
use crate::market::trade_replay::venue_caps::{Fetchable, fetchable};
use crate::market::trade_replay::{Coverage, ReplayWindow};
use crate::venue::Venue;

/// What the order archive holds of one deal's own lines: the entry line's points, the exit
/// line's points, and whether the core answered for the deal with lines at all — without them
/// a missing entry line proves nothing (`record::entry_placement`).
#[derive(Clone, Debug, Default)]
pub struct ArchivedLines {
    pub entry_points: Option<Arc<[(i64, f64)]>>,
    pub exit_points: Option<Vec<(i64, f64)>>,
    pub answered: bool,
}

impl ArchivedLines {
    /// Read from one archived entry.
    pub fn of(entry: &TraceEntry) -> Self {
        let TraceEntry::Lines(lines) = entry else {
            return Self::default();
        };
        let points = |kind: ArchivedLineKind| {
            let line = lines.iter().find(|line| line.own && line.kind == kind)?;
            Some(line.points.iter().map(|&(at, price)| (at as i64, price)))
        };
        Self {
            entry_points: points(ArchivedLineKind::Entry).map(Iterator::collect),
            exit_points: points(ArchivedLineKind::Exit).map(Iterator::collect),
            answered: true,
        }
    }
}

/// Read archived lines once per core and keep that core in each key when the results merge.
pub fn archived_lines<'a>(
    deals: impl IntoIterator<Item = &'a Deal>,
) -> HashMap<DealKey, ArchivedLines> {
    let mut by_core: HashMap<u64, Vec<i64>> = HashMap::new();
    if crate::db::current_is_cancelled() {
        return HashMap::new();
    }
    for deal in deals.into_iter().filter(|deal| deal.report_uid != 0) {
        by_core
            .entry(deal.core_uid)
            .or_default()
            .push(deal.report_uid);
    }
    let mut out = HashMap::new();
    for (core, uids) in by_core {
        if crate::db::current_is_cancelled() {
            break;
        }
        let Ok(entries) = read_many(core, &uids) else {
            continue;
        };
        for (uid, entry) in entries {
            out.insert((core, DealId::ReportUid(uid)), ArchivedLines::of(&entry));
        }
    }
    out
}

/// A core's own clock, as its archived lines tell it; `None` where too few of them do.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Clocks {
    /// How much later than `PriceDownDelay` its steps come, milliseconds.
    pub step_lag_ms: Option<f64>,
    /// How long a re-placed MoonShot order takes to reach the exchange, milliseconds.
    pub round_trip_ms: Option<f64>,
}

/// Calibrate every core of `rows` off the archived lines, each deal on the strategy parameters as
/// of its buy.
///
/// Args:
///     rows: The deals with their lines.
///     values: The fields of [`params::param_keys`] of a deal's strategy as of its buy.
///     defaults: The strategy-field defaults of the live schema.
///     model: The model settings the deals are replayed under.
pub fn calibrate_clocks<'a>(
    rows: impl IntoIterator<Item = (&'a Deal, &'a ArchivedLines)>,
    values: impl Fn(&Deal) -> Option<HashMap<String, String>>,
    defaults: &HashMap<String, f64>,
    model: ModelSettings,
) -> HashMap<u64, Clocks> {
    let mut steps: HashMap<u64, Vec<i64>> = HashMap::new();
    let mut round_trips: HashMap<u64, Vec<i64>> = HashMap::new();
    for (deal, lines) in rows {
        // Only MoonShot: another kind's entry line moves on its own
        // rules and would skew the median a MoonShot of the same core runs on.
        let entry_points = lines.entry_points.as_deref();
        if let Some(points) = entry_points.filter(|_| deal.kind == entry::KIND_MOONSHOT) {
            round_trips
                .entry(deal.core_uid)
                .or_default()
                .extend(calibrate::replace_round_trip_samples(points));
        }
        // Two steps at least, after the take: nothing shorter holds a pair of steps.
        let Some(points) = (lines.exit_points.as_deref()).filter(|points| points.len() >= 3) else {
            continue;
        };
        let Some(values) = values(deal) else {
            continue;
        };
        let values = params::StrategyValues {
            values: &values,
            defaults,
        };
        let exit = params::exit_params(&values, model);
        steps
            .entry(deal.core_uid)
            .or_default()
            .extend(calibrate::step_lag_samples(deal, &exit, points));
    }
    let mut out: HashMap<u64, Clocks> = HashMap::new();
    for (core, mut samples) in steps {
        out.entry(core).or_default().step_lag_ms = calibrate::median_step_lag(&mut samples);
    }
    for (core, mut samples) in round_trips {
        out.entry(core).or_default().round_trip_ms = calibrate::median_step_lag(&mut samples);
    }
    out
}

/// Whether some source can still give prints past the ones a deal's tape ends with.
///
/// Args:
///     venue: The deal's exchange, when the directory names it.
///     market: The market as the core spells it.
///     close_ms: The close of the deal.
///     trail_ms: How far past it the tape is held.
///     now_ms: The moment it is asked at.
pub fn tail_fillable(
    venue: Option<Venue>,
    market: &str,
    close_ms: i64,
    trail_ms: i64,
    now_ms: i64,
) -> bool {
    let from = close_ms.saturating_add(trail_ms.max(0));
    matches!(
        fetchable(venue, market, from, now_ms),
        Fetchable::Rest | Fetchable::Archive
    ) || from >= now_ms.saturating_sub(CORE_ARCHIVE_RETENTION_MS)
}

/// Keep all pre-close requirements while allowing an irrecoverable post-close shortfall.
pub fn through_close(window: &ReplayWindow) -> Coverage {
    required_spans(window).clip(&Coverage::one((window.from_ms, window.close_ms)))
}

/// What a deal's held coverage reaches, as `(exit, entry)`: the exit model starts at the fill,
/// so it owes the window opened there; the entry model walks the order from its creation, where
/// the window itself opens. The station and the close-time capture both record from the fill, so
/// an order that waited longer than the margin less the run-up holds the first and not the
/// second.
///
/// Args:
///     covered: The worker's coverage of the window.
///     window: The deal's window (`model_window`), opened at the order's creation when known.
///     buy_ms: The fill.
///     short_allowed: An unfillable short tail is admitted: only the stretch through the close
///         is owed ([`through_close`]).
pub fn held_sides(
    covered: &Coverage,
    window: &ReplayWindow,
    buy_ms: i64,
    short_allowed: bool,
) -> (bool, bool) {
    let required = |window: &ReplayWindow| {
        if short_allowed {
            through_close(window)
        } else {
            required_spans(window)
        }
    };
    let from_fill = ReplayWindow {
        open_ms: window.open_ms.max(buy_ms),
        ..*window
    };
    (
        covered.covers(&required(&from_fill)),
        covered.covers(&required(window)),
    )
}

/// How far a deal's held coverage reaches before its buy and past its close, milliseconds.
pub fn held_around(covered: &Coverage, deal: &Deal) -> Option<(i64, i64)> {
    covered.hull().map(|(from, to)| {
        (
            deal.buy_ms.saturating_sub(from).max(0),
            to.saturating_sub(deal.close_ms).max(0),
        )
    })
}

/// What the terminal's stores tell of a deal's market beside its prints.
#[derive(Clone, Debug, Default)]
pub struct Beside {
    history: deltas::History,
    quotes: Option<Arc<quotes::QuoteTrack>>,
}

impl Beside {
    /// Read the live deltas with the bars they are read off, and the recorded market list: the mark
    /// delta along the window and the book the stops read.
    ///
    /// Args:
    ///     klines: The terminal's kline cache.
    ///     exchange_key: The stores' key of the deal's exchange.
    ///     market: The market as the core spells it.
    ///     btc_market: BTC's market on the same exchange, when the catalog names one.
    pub fn read(
        klines: &KlineCache,
        (exchange_key, market): (&str, &str),
        btc_market: Option<&str>,
        deal: &Deal,
        ticks: &[Tick],
        covered: &Coverage,
    ) -> Self {
        Self {
            history: deltas::track_for(
                klines,
                exchange_key,
                market,
                btc_market,
                deal,
                ticks,
                covered,
            ),
            quotes: quotes::read_for(exchange_key, market, deal),
        }
    }
}

/// Run the model on one deal's tape under the settings it traded with, and leave in the deal what
/// its variants are replayed on. The tape must hold the exit's side ([`held_sides`]).
///
/// Args:
///     values: The fields of [`params::param_keys`] of its strategy as of its buy.
///     entry_held: Whether the tape holds the entry order's whole life.
///     entry_owed: Whether a tape that does not is refused rather than judged with the fact's
///         entry.
///     beside: Reads what stands beside the prints, once the tape is known to do.
///
/// Returns:
///     The verdict; `None`, with the deal as it was, for a tape refused for its entry side.
#[allow(clippy::too_many_arguments)]
pub fn judge(
    deal: &mut Deal,
    (ticks, covered): (&[Tick], &Coverage),
    values: &HashMap<String, String>,
    defaults: &HashMap<String, f64>,
    model: ModelSettings,
    lines: &ArchivedLines,
    clocks: Clocks,
    entry_held: bool,
    entry_owed: bool,
    beside: impl FnOnce(&Deal) -> Beside,
) -> Option<Verdict> {
    let values = params::StrategyValues { values, defaults };
    let entry = params::entry_params_for(&deal.kind, &values, model);
    let exit = params::exit_params(&values, model);
    // An entry model walks the order from its creation; a tape that starts later cannot judge it.
    let entry_unjudgeable = !entry_held && !matches!(entry, EntryParams::Fact);
    if entry_unjudgeable && entry_owed {
        return None;
    }
    // The price grid off the prints themselves, as the `real_data` bench reads it: the live
    // catalog has no tick to give — its `price_step` is the chart's `ask / 5000`, off the grid, and
    // rounding every level to it moved the lines off the core's on every row (2026-09-26: the
    // axis ✓ 65 % where the bench on the same trades read 92 %).
    deal.tick = infer_tick(ticks);
    // The deltas along the window, before the record's inputs: the stop anchor reads the stop
    // through them. The bars they were read off go with the deal for SellLevel's look-back.
    let Beside { history, quotes } = beside(deal);
    deal.delta_track = history.track;
    deal.bars = history.bars;
    deal.quotes = quotes;
    // What the core's own record fixes: the ask its take was lifted to, the take as placed,
    // where the entry order was placed, what the fact proves about the stop, the entry the
    // trade ran with.
    prepare_deal(
        deal,
        &entry,
        &exit,
        OwnLines {
            entry: lines.entry_points.as_deref(),
            exit: lines.exit_points.as_deref(),
            answered: lines.answered,
        },
        covered,
    );
    deal.step_lag_ms = clocks.step_lag_ms.unwrap_or(0.0);
    deal.round_trip_ms = clocks.round_trip_ms;
    let verdict = verify(
        deal,
        ticks,
        if entry_unjudgeable {
            &EntryParams::Fact
        } else {
            &entry
        },
        &exit,
        lines.entry_points.as_deref(),
        lines.exit_points.as_deref(),
    );
    // The ticker phase that reproduced the stop is the deal's: its variants replay under it.
    deal.ticker_phase = verdict.ticker_phase;
    Some(verdict)
}
