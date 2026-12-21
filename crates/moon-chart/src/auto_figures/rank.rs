//! Which markets a grid of charts shows, and in which cell: markets ordered by how near a line is,
//! and a selection that keeps the charts already on screen where they are.
//!
//! Decisions only, over plain values the caller supplies: no clock, no market lookup, no view. The
//! distance is the scan's ([`super::scan::ScanResult::nearest_atr`]) — in ATRs, not percent, so a
//! coin that moves 5 % an hour and one that moves 0.2 % are "near a level" by the same measure.
//!
//! Prices move between two scans, so a grid refilled with the best N each time would reshuffle
//! under the reader's hand for differences that mean nothing. [`fill_cells`] therefore moves as
//! little as it can: a market on screen stays in its cell while it still ranks close to the
//! selection, and only the cells that came free take newcomers.

use std::collections::HashSet;
use std::hash::Hash;

use moon_core::config::auto_figures::TfId;

use super::{Found, FoundShape};

/// The distance `line`, `distance_atr` away, stands at when lines are ranked by how near they are: a
/// horizontal level price turned at once is taken for `2·d + 1` ATRs away, so that it comes before a
/// level of more touches only when it is much nearer. The sign stays.
///
/// For ranking alone: a distance that is printed is the plain one.
pub fn ranked_at(line: &Found, distance_atr: f64) -> f64 {
    // Untagged and touched: a level of a `Swing` row. A period's extreme says what it is
    // (`super::LineTag`), and a round price has no touch.
    let level = matches!(line.shape, FoundShape::Horizontal { .. }) && line.tag.is_none();
    if level && line.touches.len() == 1 {
        distance_atr * 2.0 + 1f64.copysign(distance_atr)
    } else {
        distance_atr
    }
}

/// One market offered to the grid.
///
/// `M` names the market (an exchange and its symbol), `C` the coin across exchanges: `1000PEPE` on
/// one and `1kPEPE` on another are one `C`. Both come from the caller, which knows the venues.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate<M, C> {
    pub market: M,
    pub coin: C,
    /// Distance from the last price to the market's nearest line, in ATRs of the line's timeframe
    /// ([`ranked_at`]), either sign. `None` when there is no line or no ATR — and what a caller gives for a market
    /// whose cache lags (`ScanResult::cache_lag_ms`), whose distance is of the moment it stops.
    pub distance_atr: Option<f64>,
}

impl<M, C> Candidate<M, C> {
    /// How far the line is, whichever side it is on; infinitely far for an unknown distance, and
    /// for a value that is not a finite number.
    fn away(&self) -> f64 {
        self.distance_atr
            .map(f64::abs)
            .filter(|d| d.is_finite())
            .unwrap_or(f64::INFINITY)
    }
}

/// Order `candidates` by the distance to their nearest line, nearest first and unknown distances
/// last.
///
/// Equal distances order by coin, then by market, so one set of markets always comes out in one
/// order whatever order it was read in.
pub fn sort_by_distance<M: Ord, C: Ord>(candidates: &mut [Candidate<M, C>]) {
    candidates.sort_by(|a, b| {
        a.away()
            .total_cmp(&b.away())
            .then_with(|| a.coin.cmp(&b.coin))
            .then_with(|| a.market.cmp(&b.market))
    });
}

/// How many places down the ranking a market on screen may fall and keep its cell: half as many
/// again as the grid has cells.
fn keep_within(cells: usize) -> usize {
    cells.saturating_add(cells.div_ceil(2))
}

/// The market each cell shows: an index into `ranked` per cell, `None` for a cell with nothing to
/// show.
///
/// A market of `shown` stays in its cell while it is within the best 1.5 × `cells` of `ranked`;
/// every other cell takes the best market whose coin is not on the grid yet, in cell order. A coin
/// is shown once, whatever number of exchanges list it: the places are counted in coins, so a coin
/// listed on five exchanges pushes nobody out of the grid, and a cell keeps the exchange it shows
/// even when another listing of the coin comes to rank above it.
///
/// Args:
///     ranked: The markets offered, best first ([`sort_by_distance`]). Those with no known distance
///         are at the end and are shown only when nothing better is left: a caller that would
///         rather leave a cell empty does not offer them.
///     shown: What each cell shows now, in cell order; `None` for an empty cell. May be shorter or
///         longer than `cells` when the grid was resized: cells past the new size are gone.
///     cells: How many cells the grid has.
///
/// Returns:
///     Exactly `cells` entries; no market and no coin repeats.
pub fn fill_cells<M: PartialEq, C: Eq + Hash>(
    ranked: &[Candidate<M, C>],
    shown: &[Option<M>],
    cells: usize,
) -> Vec<Option<usize>> {
    let mut out: Vec<Option<usize>> = vec![None; cells];
    let window = keep_within(cells);
    let mut ahead: HashSet<&C> = HashSet::new();
    for (ix, c) in ranked.iter().enumerate() {
        if ahead.len() > window {
            break;
        }
        // The coins ranked before this market; a better listing of its own coin is not one.
        let place = ahead.len() - usize::from(ahead.contains(&c.coin));
        ahead.insert(&c.coin);
        if place >= window {
            continue;
        }
        if let Some(cell) = shown
            .iter()
            .take(cells)
            .position(|m| m.as_ref() == Some(&c.market))
        {
            out[cell] = Some(ix);
        }
    }
    let mut on_grid: HashSet<&C> = HashSet::new();
    for cell in &mut out {
        // Two listings of one coin on screen: the first cell keeps it, the other is freed.
        *cell = cell.filter(|&ix| on_grid.insert(&ranked[ix].coin));
    }
    let mut newcomers = 0..ranked.len();
    for cell in out.iter_mut().filter(|c| c.is_none()) {
        *cell = newcomers.find(|&ix| on_grid.insert(&ranked[ix].coin));
    }
    out
}

/// How many times farther (in its own ATRs) the line of the timeframe a cell shows may be than the
/// nearest one, and the cell still keeps that timeframe.
pub const TF_KEEP: f64 = 1.25;

/// The timeframe a cell shows when the grid picks one per market: the one whose nearest line is
/// nearest in that timeframe's own ATRs.
///
/// The timeframe the cell already shows stays while its line is no more than [`TF_KEEP`] times
/// farther than the nearest, so a cell does not flip between two timeframes that rank alike; it
/// stays too when no timeframe has a line at all.
///
/// Args:
///     by_tf: Each timeframe offered with its nearest line's distance in ATRs, either sign; `None`
///         or a value that is not a finite number for a timeframe with no line. The earlier entry
///         wins a tie.
///     held: The timeframe the cell shows now, `None` for a market not on the grid.
///
/// Returns:
///     The timeframe to show; `None` when none has a line and none was shown.
pub fn nearest_tf(by_tf: &[(TfId, Option<f64>)], held: Option<TfId>) -> Option<TfId> {
    let near =
        |&(tf, d): &(TfId, Option<f64>)| d.map(f64::abs).filter(|d| d.is_finite()).map(|d| (tf, d));
    let best = by_tf
        .iter()
        .filter_map(near)
        .min_by(|a, b| a.1.total_cmp(&b.1));
    let Some((tf, distance)) = best else {
        return held;
    };
    let keeps = by_tf
        .iter()
        .filter_map(near)
        .any(|(t, d)| Some(t) == held && d <= distance * TF_KEEP);
    if keeps { held } else { Some(tf) }
}

#[cfg(test)]
mod tests;
