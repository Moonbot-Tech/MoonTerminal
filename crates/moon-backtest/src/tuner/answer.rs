//! Reading a deal's answer out of its run: the rules of the module doc, in one place.

use std::collections::HashMap;

use moon_tape_model::ticks::{Deal, DealKey, ExitKind, profit_pct};

use crate::reply::{EventKind, ExitReason, Report, RunDeal};
use crate::request::UnixUs;

/// How far a run's entry may be from the real one and still be it, milliseconds.
pub(super) const ENTRY_WITHIN_MS: i64 = 1_500;

/// How far a run's exit may be from the real one and still be it, milliseconds.
const EXIT_WITHIN_MS: i64 = 2_000;

/// And how far its result, in percentage points of the entry.
const EXIT_WITHIN_PP: f64 = 0.3;

/// How much earlier than the real entry a run's may be and still be taken for it, milliseconds.
const EARLIER_MS: i64 = 60_000;

/// A deal's place among the real trades of its strategy on its coin and side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Place {
    /// The entries of a run that are this deal's: from this moment to that, both in.
    entries: (i64, i64),
    /// When the core filled the first order of the signal.
    signal_ms: i64,
    /// How many real trades were entered at this moment, this one among them.
    orders: usize,
    /// Which of them this one is, the first the price met being zero.
    order: usize,
}

impl Place {
    /// The place of a deal with none beside it.
    pub(super) fn alone(deal: &Deal) -> Self {
        Self {
            entries: Self::around(deal.buy_ms, deal.close_ms),
            signal_ms: deal.buy_ms,
            orders: 1,
            order: 0,
        }
    }

    /// The entries that may be a signal's: a real trade shorter than what a run may be late by
    /// still has one of a late run.
    fn around(signal_ms: i64, close_ms: i64) -> (i64, i64) {
        let to = close_ms.max(signal_ms + ENTRY_WITHIN_MS);
        (signal_ms - EARLIER_MS, to)
    }
}

/// Which of two orders of one side the price meets first: ascending.
fn met(short: bool, price: f64) -> f64 {
    if short { price } else { -price }
}

/// Every deal's place among the others.
pub(super) fn places<'a>(deals: impl IntoIterator<Item = &'a Deal>) -> HashMap<DealKey, Place> {
    let mut groups: HashMap<_, Vec<&Deal>> = HashMap::new();
    for deal in deals {
        let of = (deal.core_uid, deal.strategy_id, &deal.coin, deal.is_short);
        groups.entry(of).or_default().push(deal);
    }
    let mut out = HashMap::new();
    for mut group in groups.into_values() {
        group.sort_by_key(|deal| deal.buy_ms);
        // The orders of one signal fill within moments of each other.
        let signals: Vec<&mut [&Deal]> = group
            .chunk_by_mut(|a, b| b.buy_ms - a.buy_ms <= ENTRY_WITHIN_MS)
            .collect();
        let spans: Vec<(i64, i64)> = (signals.iter())
            .map(|signal| (signal[0].buy_ms, signal[signal.len() - 1].buy_ms))
            .collect();
        // An entry halfway to another real trade is that one's.
        let halfway = |before: usize| {
            let (a, b) = (spans[before].1, spans[before + 1].0);
            a + (b - a) / 2
        };
        for (at, signal) in signals.into_iter().enumerate() {
            signal.sort_by(|a, b| {
                met(a.is_short, a.buy_price).total_cmp(&met(b.is_short, b.buy_price))
            });
            let after = at
                .checked_sub(1)
                .map_or(i64::MIN, |before| halfway(before) + 1);
            let until = if at + 1 < spans.len() {
                halfway(at)
            } else {
                i64::MAX
            };
            // The orders of one signal look among the same entries, or two could take one.
            let signal_ms = spans[at].0;
            let close_ms = signal.iter().map(|deal| deal.close_ms).max();
            let (from, to) = Place::around(signal_ms, close_ms.unwrap_or(signal_ms));
            let entries = (from.max(after), to.min(until));
            for (order, deal) in signal.iter().enumerate() {
                let place = Place {
                    entries,
                    signal_ms,
                    orders: signal.len(),
                    order,
                };
                out.insert(deal.key(), place);
            }
        }
    }
    out
}

/// A moment of the run in whole milliseconds, as the terminal stamps its trades.
pub(super) fn ms(at: UnixUs) -> i64 {
    at.us().div_euclid(1000)
}

/// How far a run's entry is from the real one by price.
fn apart(deal: &Deal, run: &RunDeal) -> f64 {
    (run.entry_price / deal.buy_price - 1.0).abs()
}

/// The run's trade that is this deal.
fn trade_of<'r>(deal: &Deal, report: &'r Report, place: Place) -> Option<&'r RunDeal> {
    let ours = || (report.deals.iter()).filter(|run| run.short == deal.is_short);
    let entry = |run: &RunDeal| ms(run.entry_at);
    let off = |run: &RunDeal| (entry(run) - place.signal_ms).abs();
    let mut near: Vec<&RunDeal> = ours()
        .filter(|run| (place.entries.0..=place.entries.1).contains(&entry(run)))
        .collect();
    near.sort_by_key(|run| (off(run), run.entry_order));
    let nearest = *near.first()?;
    if place.orders == 1 {
        // Several orders of one signal against the one the core had filled: the one at its price.
        let one_signal = |run: &&RunDeal| {
            if off(nearest) <= ENTRY_WITHIN_MS {
                off(run) <= ENTRY_WITHIN_MS
            } else {
                (entry(run) - entry(nearest)).abs() <= ENTRY_WITHIN_MS
            }
        };
        return (near.into_iter().filter(one_signal))
            .min_by(|a, b| apart(deal, a).total_cmp(&apart(deal, b)));
    }
    // As many of the nearest as the core had filled: signal by signal, and the orders of one in the
    // order the price met them.
    near.truncate(place.orders);
    near.sort_by_key(|run| entry(run));
    for signal in near.chunk_by_mut(|a, b| entry(b) - entry(a) <= ENTRY_WITHIN_MS) {
        signal.sort_by(|a, b| met(a.short, a.entry_price).total_cmp(&met(b.short, b.entry_price)));
    }
    near.get(place.order).copied()
}

/// The model's name for what closed a deal. Without events there is no reason and every exit reads
/// as a take.
pub(super) fn kind(reason: Option<ExitReason>) -> ExitKind {
    use ExitReason as Why;
    match reason {
        None => ExitKind::Take,
        Some(
            Why::StopLoss
            | Why::SecondStop
            | Why::ThirdStop
            | Why::Trailing
            | Why::BvSv
            | Why::VStop
            | Why::ExchangeStop,
        ) => ExitKind::Stop,
        Some(Why::Formula) => ExitKind::CustomEma,
        Some(_) => ExitKind::Line,
    }
}

/// How many real trades their runs repeat, under the settings of their day: how far the engine is to
/// be trusted with the strategy. A figure to stand beside a result, and no filter of anything.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trust {
    /// The trades that were run.
    pub judged: usize,
    /// Of them, those entered as they really were.
    pub entries: usize,
    /// Of those entered so, those closed as they really were.
    pub exits: usize,
    /// The trades that could not be run.
    pub refused: usize,
}

impl Trust {
    pub(super) fn of(answers: &[Result<Repeats, super::Refused>]) -> Self {
        let mut out = Self::default();
        for answer in answers {
            match answer {
                Ok(repeats) => {
                    out.judged += 1;
                    out.entries += usize::from(repeats.entry);
                    out.exits += usize::from(repeats.exit);
                }
                Err(_) => out.refused += 1,
            }
        }
        out
    }
}

/// Whether a run repeats the real trade.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Repeats {
    /// It enters within [`ENTRY_WITHIN_MS`] of the real entry, at whatever price.
    pub(super) entry: bool,
    /// And closes within [`EXIT_WITHIN_MS`] and [`EXIT_WITHIN_PP`] of the real exit.
    pub(super) exit: bool,
}

/// Hold a run under the settings of the day against the real trade.
pub(super) fn repeats(deal: &Deal, report: &Report, place: Place) -> Repeats {
    let near = |run: &&RunDeal| (ms(run.entry_at) - deal.buy_ms).abs() <= ENTRY_WITHIN_MS;
    let Some(run) = trade_of(deal, report, place).filter(near) else {
        return Repeats::default();
    };
    let real = profit_pct(deal, deal.buy_price, deal.sell_price);
    let exit = run.exit.filter(|_| run.closed).is_some_and(|exit| {
        let made = profit_pct(deal, run.entry_price, exit.price);
        let result = made.zip(real);
        (ms(exit.at) - deal.close_ms).abs() <= EXIT_WITHIN_MS
            && result.is_some_and(|(made, real)| (made - real).abs() <= EXIT_WITHIN_PP)
    });
    Repeats { entry: true, exit }
}

/// Every level an order of a trade stood at until its part was over, the placement first: the entry
/// order until it was filled, the exit order until the trade closed or the run ended.
pub(super) fn order_path(report: &Report, run: &RunDeal, entry: bool) -> Vec<(i64, f64)> {
    let until = match (entry, run.exit) {
        (true, _) => run.entry_at,
        (false, Some(exit)) if run.closed => exit.at,
        _ => report.summary.to,
    };
    (report.events.iter())
        .filter(|event| {
            matches!(event.kind, Some(EventKind::Placed | EventKind::Moved))
                && event.at <= until
                && if entry {
                    event.order_id == run.entry_order
                } else {
                    event.deal_id == run.id && event.order_id != run.entry_order
                }
        })
        .map(|event| (ms(event.at), event.price))
        .collect()
}

#[cfg(test)]
pub(super) mod tests;
