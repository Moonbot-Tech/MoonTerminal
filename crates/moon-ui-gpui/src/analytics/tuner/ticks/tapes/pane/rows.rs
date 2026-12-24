//! The list's rows: one trade as every variant made it, side by side. A trade "as it stands" and
//! one of V1 are the same trade when one strategy made both on one tape and they were in the market
//! together, or entered within [`NEAR_MS`] of each other; so is a real one of that strategy.
//! Anything else is a row of its own.

use std::collections::{BTreeSet, HashMap};

use super::super::inks::Side;
use super::trades::Trade;

#[cfg(test)]
mod tests;

/// How far apart two entries may be when the trades never were in the market together. Over 691
/// trades of a month's tapes, spread and moonshot under three V1s, the entries of one trade were
/// milliseconds apart, a few seconds at most, and the nearest that were not one trade 17 seconds.
const NEAR_MS: i64 = 5_000;

/// One row: the trade of each side, by its place among the trades.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Row {
    by: [Option<usize>; 3],
    /// The first entry of them.
    pub(super) at_ms: i64,
}

impl Row {
    fn new(trades: &[Trade], by: [Option<usize>; 3]) -> Self {
        let entries = by.into_iter().flatten().map(|at| trades[at].entry.0);
        Self {
            by,
            at_ms: entries.min().unwrap_or_default(),
        }
    }

    /// The trade of a side.
    pub(super) fn of(&self, side: Side) -> Option<usize> {
        self.by[side as usize]
    }

    /// Its trades: as it stands, V1, the real one.
    pub(super) fn trades(&self) -> impl Iterator<Item = usize> {
        self.by.into_iter().flatten()
    }

    /// The trade the row brings into focus: of the side in focus now where the row has it, else
    /// V1's before the one "as it stands" before the real one.
    ///
    /// Args:
    ///     hidden: The sides that are off the chart, which are passed over.
    pub(super) fn pick(&self, side: Option<Side>, hidden: &BTreeSet<Side>) -> Option<usize> {
        (side.into_iter())
            .chain([Side::V1, Side::Now, Side::Real])
            .filter(|side| !hidden.contains(side))
            .find_map(|side| self.of(side))
    }
}

/// How far apart two trades entered, when they can be one trade.
fn apart(a: &Trade, b: &Trade) -> Option<i64> {
    let ((a_from, a_to), (b_from, b_to)) = (a.span(), b.span());
    let entries = (a_from - b_from).abs();
    let together = a_from < b_to && b_from < a_to;
    (together || entries <= NEAR_MS).then_some(entries)
}

/// Pair one to one, the closest first.
///
/// Args:
///     candidates: How far apart, the place of the one and of the other.
fn closest(mut candidates: Vec<(i64, usize, usize)>) -> Vec<(usize, usize)> {
    candidates.sort_unstable();
    let (mut ones, mut others) = (BTreeSet::new(), BTreeSet::new());
    candidates.retain(|&(_, one, other)| {
        let is_free = !ones.contains(&one) && !others.contains(&other);
        if is_free {
            ones.insert(one);
            others.insert(other);
        }
        is_free
    });
    (candidates.into_iter())
        .map(|(_, one, other)| (one, other))
        .collect()
}

/// The rows of some trades, by their first entry.
pub(super) fn rows_of(trades: &[Trade]) -> Vec<Row> {
    // One strategy's trades, by side.
    let mut strategies: HashMap<(i64, u64), [Vec<usize>; 3]> = HashMap::new();
    for (at, trade) in trades.iter().enumerate() {
        strategies.entry(trade.id.strategy()).or_default()[trade.side as usize].push(at);
    }
    let mut rows = Vec::with_capacity(trades.len());
    for [now, v1, real] in strategies.into_values() {
        let mut made: Vec<[Option<usize>; 3]> =
            (now.iter()).map(|&at| [Some(at), None, None]).collect();
        let mut pairs = Vec::new();
        for (row, &a) in now.iter().enumerate() {
            for (place, &b) in v1.iter().enumerate() {
                if trades[a].id.tape() == trades[b].id.tape() {
                    pairs.extend(apart(&trades[a], &trades[b]).map(|off| (off, row, place)));
                }
            }
        }
        let mut alone: BTreeSet<usize> = v1.iter().copied().collect();
        for (row, place) in closest(pairs) {
            made[row][Side::V1 as usize] = Some(v1[place]);
            alone.remove(&v1[place]);
        }
        made.extend(alone.into_iter().map(|at| [None, Some(at), None]));
        // A real trade is on whichever tape was running then, so its time alone tells the tape.
        let mut pairs = Vec::new();
        for (row, by) in made.iter().enumerate() {
            for (place, &of) in real.iter().enumerate() {
                let off = by.iter().flatten();
                let off = off.filter_map(|&at| apart(&trades[at], &trades[of])).min();
                pairs.extend(off.map(|off| (off, row, place)));
            }
        }
        let mut alone: BTreeSet<usize> = real.iter().copied().collect();
        for (row, place) in closest(pairs) {
            made[row][Side::Real as usize] = Some(real[place]);
            alone.remove(&real[place]);
        }
        made.extend(alone.into_iter().map(|at| [None, None, Some(at)]));
        rows.extend(made.into_iter().map(|by| Row::new(trades, by)));
    }
    rows.sort_by_key(|row| (row.at_ms, row.trades().next()));
    rows
}

/// The trade the arrows go to: of the next row to that side that has one on the chart. With no row
/// in focus they start from a moment.
///
/// Args:
///     focus: The row in focus, by its place, and the side there.
///     step: `-1` or `1`.
pub(super) fn neighbour(
    rows: &[Row],
    focus: Option<(usize, Side)>,
    hidden: &BTreeSet<Side>,
    from_ms: i64,
    step: isize,
) -> Option<usize> {
    let mut at = match focus {
        Some((row, _)) => row.checked_add_signed(step)?,
        None => {
            let after = rows.partition_point(|row| row.at_ms < from_ms);
            if step < 0 {
                after.checked_sub(1)?
            } else {
                after
            }
        }
    };
    let side = focus.map(|(_, side)| side);
    loop {
        if let Some(trade) = rows.get(at)?.pick(side, hidden) {
            return Some(trade);
        }
        at = at.checked_add_signed(step)?;
    }
}
