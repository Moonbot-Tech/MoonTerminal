//! The trades on one ticker over the page's period: what the selected strategies made of it as they
//! stand and as V1, and the real ones, as one list by time. The chart, the strip and the list
//! beside them show this list, so a trade in focus is the same trade in all three.

use std::collections::BTreeSet;
use std::collections::hash_map::{Entry, HashMap};
use std::sync::Arc;

use gpui::SharedString;
use moon_backtest::tuner::Refused;
use moon_backtest::tuner::tapes::{TapeKey, TapePicture};
use moon_chart::frozen_overlay::{OverlayInk, OverlayTrade};
use moon_chart::layers::{SEG_PATTERN_DASH, SEG_PATTERN_DOT, SEG_PATTERN_SOLID};
use moon_core::db::tuner::ticks::{Deal, DealKey};
use moon_core::market::trade_replay::Coverage;
use moon_ui::MoonPalette;

use super::super::inks::Side;
use super::super::state::{Listed, Pair, Play, TapesState};
use super::rows::Row;
use crate::trade_window::ticker::Span;

#[cfg(test)]
mod tests;

/// How pale a real trade is on the chart, and any trade of another row than the one in focus.
const REAL_ALPHA: f32 = 0.7;
const BACK_ALPHA: f32 = 0.7;

impl Side {
    /// The column of an answer.
    fn of(column: usize) -> Self {
        [Self::Now, Self::V1][column]
    }

    /// The column of an answer it is told in; `None` for a real trade.
    pub(super) fn column(self) -> Option<usize> {
        match self {
            Self::Now => Some(0),
            Self::V1 => Some(1),
            Self::Real => None,
        }
    }

    fn pattern(self) -> f32 {
        match self {
            Self::Now => SEG_PATTERN_DOT,
            Self::V1 => SEG_PATTERN_DASH,
            Self::Real => SEG_PATTERN_SOLID,
        }
    }

    /// The size of its arrows. Two trades of one place have the same tip, so the one drawn over the
    /// other is the smaller, and both are seen at any scale of the chart.
    fn arrow(self) -> f32 {
        match self {
            Self::Now => 0.75,
            Self::V1 => 1.15,
            Self::Real => 1.5,
        }
    }
}

/// A trade by what it is, whatever the list holds beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum TradeId {
    /// The `n`-th trade a strategy makes on the tape that starts at a moment.
    Made {
        strategy: (i64, u64),
        side: Side,
        tape_ms: i64,
        n: usize,
    },
    Real {
        strategy: (i64, u64),
        key: DealKey,
    },
}

impl TradeId {
    /// The strategy that made it, by its id and core.
    pub(super) fn strategy(&self) -> (i64, u64) {
        match self {
            Self::Made { strategy, .. } | Self::Real { strategy, .. } => *strategy,
        }
    }

    /// Where the tape it was made on begins; `None` for a real one.
    pub(super) fn tape(&self) -> Option<i64> {
        match self {
            Self::Made { tape_ms, .. } => Some(*tape_ms),
            Self::Real { .. } => None,
        }
    }
}

/// What became of a strategy on a tape in one column.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Ran {
    /// It was run there: where it has no trade it did not enter.
    Whole,
    /// It is not among the selected ones.
    #[default]
    Unselected,
    /// V1 has no changes, so there is nothing to run.
    NoV1,
    /// Not run with the settings on screen.
    Uncounted,
    /// Its lists keep it off the coin.
    Unlisted,
    Refused(Refused),
}

impl Ran {
    /// Of a selected strategy, by its answers on a tape.
    ///
    /// Args:
    ///     sigs: The settings on screen, as it stands and as V1; `None` where V1 is no other.
    fn of(pair: Option<&Pair>, sigs: [Option<u64>; 2]) -> [Self; 2] {
        [0, 1].map(|column| {
            let Some(sig) = sigs[column] else {
                return Self::NoV1;
            };
            let cell = pair.and_then(|pair| pair[column].as_ref());
            match cell
                .filter(|cell| cell.sig == sig)
                .map(|cell| &*cell.answer)
            {
                None => Self::Uncounted,
                Some(Err(cause)) => Self::Refused(cause.clone()),
                Some(Ok(answer)) if answer.unlisted => Self::Unlisted,
                Some(Ok(_)) => Self::Whole,
            }
        })
    }
}

/// One trade on the ticker.
#[derive(Clone, Debug)]
pub(super) struct Trade {
    pub(super) id: TradeId,
    pub(super) side: Side,
    /// The strategy that is tried, by its place among the selected; `None` for a real trade.
    pub(super) play: Option<usize>,
    /// The kind's ordinal; zero for a strategy no longer on record.
    pub(super) kind: u8,
    pub(super) is_short: bool,
    pub(super) entry: (i64, f64),
    /// The exit; of one the tape ended before, the last price it was worth.
    pub(super) exit: (i64, f64),
    pub(super) is_open: bool,
    /// The result, in the page's unit.
    pub(super) value: f64,
    pub(super) strategy: SharedString,
    /// What became of its strategy on its tape in each column of the answers.
    pub(super) ran: [Ran; 2],
}

impl Trade {
    /// From the entry to the exit.
    pub(super) fn span(&self) -> Span {
        (self.entry.0, self.exit.0.max(self.entry.0))
    }

    /// Whether the box of the types leaves it: it takes away real trades of others alone. What the
    /// selected strategies made stays, in a count or in life, whatever type the coins are filtered by.
    pub(super) fn is_kept(&self, kinds: &BTreeSet<u8>, plays: &[Play]) -> bool {
        let is_own = |play: &Play| (play.strategy_id, play.core_uid) == self.id.strategy();
        self.side != Side::Real || kinds.contains(&self.kind) || plays.iter().any(is_own)
    }

    /// The prices it went between.
    pub(super) fn prices(&self) -> (f32, f32) {
        let (entry, exit) = (self.entry.1 as f32, self.exit.1 as f32);
        (entry.min(exit), entry.max(exit))
    }
}

/// What is known of a ticker.
#[derive(Clone, Debug, Default)]
pub(super) struct Found {
    /// By entry; of one moment, as it stands before V1 before the real one.
    pub(super) trades: Vec<Trade>,
    /// How many tapes it has, on how many of them some strategy was run with the settings on screen;
    /// of the rest, on how many the strategies' coin lists keep them off it, and on how many the run
    /// was refused.
    pub(super) tapes: usize,
    /// Whether the strategies as they stand, and V1, were run on any of them.
    pub(super) is_told: [bool; 2],
    pub(super) counted: usize,
    pub(super) unlisted: usize,
    pub(super) refused: usize,
}

impl Found {
    /// What there is to say while no strategy has a trade here: a locale key.
    pub(super) fn says(&self) -> Option<&'static str> {
        if self.trades.iter().any(|trade| trade.play.is_some()) {
            None
        } else if self.counted > 0 {
            Some("backtest_chart.no_trades")
        } else if self.unlisted > 0 {
            Some("analytics.backtest.row.unlisted_tip")
        } else if self.refused > 0 {
            Some("backtest_chart.refused")
        } else {
            Some("backtest_chart.not_counted")
        }
    }
}

/// The tapes of a ticker, by their places in the page's list.
pub(super) fn tapes_of<'a>(
    listed: &'a Listed,
    (exchange, market): &'a (Arc<str>, Arc<str>),
) -> impl DoubleEndedIterator<Item = usize> + 'a {
    let of = move |key: &TapeKey| key.market == *market && key.exchange_key == *exchange;
    (listed.keys.iter().enumerate()).filter_map(move |(at, key)| of(key).then_some(at))
}

/// What the store holds of a ticker, and from when to when its rows reach. A stretch of a collection
/// whose prints are gone is a row and no more: nothing can be read or drawn of it.
///
/// Returns:
///     `None` for a ticker that is not on the list.
pub(super) fn held_of(listed: &Listed, ticker: &(Arc<str>, Arc<str>)) -> Option<(Coverage, Span)> {
    let span = |at: usize| {
        let tape = &listed.list.tapes[at];
        (tape.from_ms, tape.to_ms)
    };
    let rows = Coverage::from_spans(tapes_of(listed, ticker).map(span)).hull()?;
    let held = tapes_of(listed, ticker).filter(|&at| !listed.is_gone(at));
    Some((Coverage::from_spans(held.map(span)), rows))
}

/// Every trade on a ticker, over all its tapes.
///
/// Args:
///     changes: V1's changes; an answer for other settings than those on screen is not one of them.
///     name: The name of a strategy by its id and core.
pub(super) fn found(
    tapes: &TapesState,
    ticker: &(Arc<str>, Arc<str>),
    changes: &[(String, String)],
    name: impl Fn(i64, u64) -> SharedString,
) -> Found {
    let Some(listed) = tapes.data() else {
        return Found::default();
    };
    let mut found = Found::default();
    let sides = 1 + usize::from(!changes.is_empty());
    let names: Vec<SharedString> = (tapes.plays.iter())
        .map(|play| name(play.strategy_id, play.core_uid))
        .collect();
    // A trade whose two ends lie on two tapes is marked on both, and is of the one it entered on.
    let mut seen: HashMap<DealKey, usize> = HashMap::new();
    for at in tapes_of(listed, ticker) {
        let key = &listed.keys[at];
        let (mut answered, mut unlisted, mut refused) = (false, false, false);
        let pairs = tapes.pairs(key).unwrap_or_default();
        let ran: Vec<[Ran; 2]> = (tapes.plays.iter().enumerate())
            .map(|(play, of)| {
                let v1 = (sides == 2).then(|| of.sig_of(changes));
                Ran::of(pairs.get(play), [Some(of.sig_of(&[])), v1])
            })
            .collect();
        for deal in listed.list.deals_on(&listed.list.tapes[at]) {
            let of = (deal.strategy_id, deal.core_uid);
            let is_own = |play: &Play| (play.strategy_id, play.core_uid) == of;
            let play = tapes.plays.iter().position(is_own);
            let ran = play.map_or_else(Default::default, |play| ran[play].clone());
            match seen.entry(deal.key()) {
                Entry::Vacant(new) => {
                    new.insert(found.trades.len());
                    let head = listed.list.strategies.get(&of);
                    let kind = head.map_or(0, |head| head.kind_ordinal);
                    found.trades.push(real(deal, kind, name(of.0, of.1), ran));
                }
                Entry::Occupied(known) if (key.from_ms..=key.to_ms).contains(&deal.buy_ms) => {
                    found.trades[*known.get()].ran = ran;
                }
                Entry::Occupied(_) => {}
            }
        }
        for (play, pair) in pairs.iter().enumerate() {
            let Some(of) = tapes.plays.get(play) else {
                continue;
            };
            for (column, cell) in pair.iter().enumerate().take(sides) {
                let sig = of.sig_of(if column == 0 { &[] } else { changes });
                let Some(cell) = cell.as_ref().filter(|cell| cell.sig == sig) else {
                    continue;
                };
                let Ok(answer) = cell.answer.as_ref() else {
                    refused = true;
                    continue;
                };
                found.is_told[column] = true;
                answered |= !answer.unlisted;
                unlisted |= answer.unlisted;
                for (n, trade) in answer.trades.iter().enumerate() {
                    let id = TradeId::Made {
                        strategy: (of.strategy_id, of.core_uid),
                        side: Side::of(column),
                        tape_ms: key.from_ms,
                        n,
                    };
                    let value = if tapes.percent {
                        trade.percent
                    } else {
                        trade.money
                    };
                    found.trades.push(Trade {
                        id,
                        side: Side::of(column),
                        play: Some(play),
                        kind: of.kind,
                        is_short: trade.is_short,
                        entry: (trade.entry.t_ms, trade.entry.price),
                        exit: (trade.exit.t_ms, trade.exit.price),
                        is_open: trade.is_open(),
                        value,
                        strategy: names[play].clone(),
                        ran: ran[play].clone(),
                    });
                }
            }
        }
        found.tapes += 1;
        found.counted += usize::from(answered);
        found.unlisted += usize::from(unlisted && !answered);
        found.refused += usize::from(refused && !answered && !unlisted);
    }
    found
        .trades
        .sort_by_key(|trade| (trade.entry.0, trade.side));
    found
}

fn real(deal: &Deal, kind: u8, strategy: SharedString, ran: [Ran; 2]) -> Trade {
    Trade {
        id: TradeId::Real {
            strategy: (deal.strategy_id, deal.core_uid),
            key: deal.key(),
        },
        side: Side::Real,
        play: None,
        kind,
        is_short: deal.is_short,
        entry: (deal.buy_ms, deal.buy_price),
        exit: (deal.close_ms, deal.sell_price),
        is_open: false,
        value: deal.fact_pnl,
        strategy,
        ran,
    }
}

/// The kinds of strategy chosen above: those of the filter over the coins, else those of the
/// selected strategies. Empty where neither names one.
pub(super) fn kinds_above(tapes: &TapesState) -> BTreeSet<u8> {
    let picked = &tapes.filter().kinds;
    if picked.is_empty() {
        tapes.plays.iter().map(|play| play.kind).collect()
    } else {
        picked.clone()
    }
}

/// The paths of one trade's orders, the entry's and the exit's.
pub(super) type Paths = [Vec<(f64, f32)>; 2];

/// The paths of the `n`-th trade of a run, if it is the trade that was counted.
pub(super) fn paths_of(picture: &TapePicture, n: usize, entry_ms: i64) -> Option<Paths> {
    let same = picture.answer.trades.get(n)?.entry.t_ms == entry_ms;
    let orders = picture.orders.get(n).filter(|_| same)?;
    Some([0, 1].map(|order| {
        (orders[order].iter())
            .map(|&(at, price)| (at as f64, price as f32))
            .collect()
    }))
}

/// The trade in focus, as the chart is told of it.
pub(super) struct Focus<'a> {
    /// Its place.
    pub(super) at: usize,
    /// The row it is in: the other trades of it stand beside it, not back.
    pub(super) row: Option<&'a Row>,
    /// The paths of its orders, once they are known.
    pub(super) paths: Option<&'a Paths>,
}

/// The trades as the chart draws them, those behind first.
///
/// Args:
///     hidden: The sides that are off the chart.
pub(super) fn overlays(
    trades: &[Trade],
    hidden: &BTreeSet<Side>,
    focus: Option<Focus<'_>>,
    p: MoonPalette,
) -> Vec<OverlayTrade> {
    let in_focus = |at: usize| focus.as_ref().filter(|focus| focus.at == at);
    let is_beside = |at: usize| {
        let row = focus.as_ref().and_then(|focus| focus.row);
        in_focus(at).is_some() || row.is_some_and(|row| row.trades().any(|of| of == at))
    };
    let one = |at: usize| {
        let trade = &trades[at];
        let is_back = focus.is_some() && !is_beside(at);
        let alpha = match trade.side {
            _ if in_focus(at).is_some() => 1.0,
            _ if is_back => BACK_ALPHA,
            Side::Real => REAL_ALPHA,
            _ => 1.0,
        };
        let [path, exit_path] = in_focus(at)
            .and_then(|focus| focus.paths.cloned())
            .unwrap_or_default();
        let [_, r, g, b] = trade.side.ink(p).to_be_bytes();
        OverlayTrade {
            path,
            fill_ms: trade.entry.0 as f64,
            fill_price: trade.entry.1 as f32,
            exit: (!trade.is_open).then_some((trade.exit.0 as f64, trade.exit.1 as f32)),
            exit_path,
            is_short: trade.is_short,
            pattern: trade.side.pattern(),
            ink: Some(OverlayInk {
                color: [r, g, b],
                alpha,
                arrow: trade.side.arrow(),
            }),
        }
    };
    let mut order: Vec<usize> = (0..trades.len())
        .filter(|&at| !hidden.contains(&trades[at].side))
        .collect();
    // The larger arrows under the smaller, and the row in focus over the others.
    order.sort_by_key(|&at| (is_beside(at), std::cmp::Reverse(trades[at].side)));
    order.into_iter().map(one).collect()
}
