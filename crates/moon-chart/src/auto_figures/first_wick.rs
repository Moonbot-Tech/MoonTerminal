//! Levels that live until price goes past them: the `Swing` rule [`LevelRule::FirstWick`].
//!
//! A level is a turn of price the market has not gone past SINCE, not even with a wick: once a wick is
//! beyond it the stops behind it are taken, and it stands for nothing whether the bar closes back
//! inside or not. The rule is a reference level screener's, to the last touch, on the same
//! bars (compared on 249 markets, 21.12.2026):
//!
//! 1. A turn is a pivot ([`super::pivots`]) of `pivot_left` bars before it and ONE after it: a flat top
//!    is its first bar. How many more stand on its right is not asked: one that any of them went past
//!    is dead by the next rule, one that none did is unbeaten there however many there are.
//! 2. It dies with the first later bar whose high is above it (low below), by any amount.
//! 3. The living turns of one side within the tolerance of the OLDEST of them are one level at that
//!    oldest turn's price, not at a mean: a later one that went further would have ended it. Each is a
//!    touch.
//! 4. From there the search goes back while no bar was past the level: the earlier swings that came
//!    within the tolerance of it are touches too, and the level starts at the first of them
//!    ([`earlier_touches`]). They are what the window of the oldest turn hides — the first of two equal
//!    tops.
//! 5. A level touched once has to be a sharp spike ([`SPIKE_SHARE`]): each pullback of a slow climb is
//!    a low nothing has gone under yet, and would draw a line under every step of it.
//!
//! Highs and lows never share a level. The tolerance is the row's as it is stated: the floor of two
//! exchange ticks a clustered level gets (`super::TICK_FLOOR_STEPS`) is not part of this rule.
//!
//! # A level that was gone past
//!
//! Under `BrokenPolicy::Remove` it is not found. Under `Keep { bars }` it stays for `bars` bars after
//! the one that went past it, as it stood before that bar — its price, its touches, whether it was
//! one at all — and flagged as broken there: what an event of a broken line is read from.
//!
//! Detectors read closed bars only, and on four hours a level gone past would stand for hours. What
//! price has done since the last closed bar is asked of the lines found instead, by [`swept`]: the
//! chart, the scan and the grid's cell all drop a line by it.
//!
//! Cost on `n` bars with `P` turns and `L` levels: O(n·left + P·n + L·n), once more per bar under `Keep`
//! that ended a level.

use moon_core::config::auto_figures::{BrokenPolicy, DetectorParams, LevelRule, SwingParams};
use moon_core::market::candles::ChartCandle;

use super::pivots::{Pivot, find_pivots};
use super::swing::{Level, held_side};
use super::{Broken, Found, FoundShape, Side, Touch, bar_ok, survives, touch_strength, within};

/// Bars on each side of a turn its sharpness is measured over.
pub const SPIKE_REACH: usize = 5;
/// Share of the second sharpest living turn that makes a turn a sharp spike.
///
/// Relative, so one rule serves a calm coin and one in a pump; the second, so one outlier does not
/// erase the rest. With two turns or fewer there is nothing to compare with, and all of them stay.
pub const SPIKE_SHARE: f64 = 0.5;
/// Bars on each side an earlier touch has to stand out from, to be a swing and not a step of a run.
const TOUCH_REACH: usize = 3;

/// One turn of price, and the first later bar that went past it.
#[derive(Debug, Clone, Copy)]
struct Turn {
    idx: usize,
    price: f64,
    origin: Side,
    past_at: Option<usize>,
}

/// The price of `bar` a turn of `origin` is made of: its high when price came from below.
fn reach(bar: &ChartCandle, origin: Side) -> f64 {
    f64::from(match origin {
        Side::Below => bar.high,
        Side::Above => bar.low,
    })
}

/// How far `price` lies past `line` for a level held on `origin`'s side; positive only past it.
fn past(price: f64, line: f64, origin: Side) -> f64 {
    match origin {
        Side::Below => price - line,
        Side::Above => line - price,
    }
}

/// Every turn of `win`, living or gone past, oldest first (module doc, 1 and 2).
fn turns(win: &[ChartCandle], left: u8) -> Vec<Turn> {
    let mut pivots = Vec::new();
    find_pivots(win, left, 1, &mut pivots);
    pivots
        .into_iter()
        .map(
            |Pivot {
                 idx, price, kind, ..
             }| {
                let origin = held_side(kind);
                let gone =
                    |b: &ChartCandle| bar_ok(b) && past(reach(b, origin), price, origin) > 0.0;
                Turn {
                    idx,
                    price,
                    origin,
                    past_at: win[idx + 1..].iter().position(gone).map(|k| idx + 1 + k),
                }
            },
        )
        .collect()
}

/// How sharply price turned at `turn`: the smaller of the largest moves away from it within
/// [`SPIKE_REACH`] bars on either side, as a fraction of its price.
fn sharpness(win: &[ChartCandle], turn: &Turn) -> f64 {
    let away = |side: &[ChartCandle]| {
        side.iter()
            .filter(|b| bar_ok(b))
            .map(|b| past(turn.price, reach(b, turn.origin.opposite()), turn.origin))
            .fold(0.0, f64::max)
    };
    let left = away(&win[turn.idx.saturating_sub(SPIKE_REACH)..turn.idx]);
    let right = away(&win[turn.idx + 1..(turn.idx + 1 + SPIKE_REACH).min(win.len())]);
    left.min(right) / turn.price
}

/// The swings before bar `from` that came within `tolerance` of `price` while no bar was past it, the
/// latest first: indices into `win`.
///
/// A swing stands out from the [`TOUCH_REACH`] bars on each side — a flat run at the level is one touch,
/// not one per bar — and price has to have left the level by twice the tolerance before the next touch,
/// or the two are one visit.
fn earlier_touches(
    win: &[ChartCandle],
    from: usize,
    price: f64,
    origin: Side,
    tolerance: f64,
) -> Vec<usize> {
    let inside = |share: f64| match origin {
        Side::Below => price * (1.0 - share * tolerance),
        Side::Above => price * (1.0 + share * tolerance),
    };
    let (near, left) = (inside(1.0), inside(2.0));
    let mut found = Vec::new();
    let mut next = from;
    for k in (0..from).rev() {
        if !bar_ok(&win[k]) {
            continue;
        }
        let at = reach(&win[k], origin);
        if past(at, price, origin) > 0.0 {
            break;
        }
        if past(at, near, origin) < 0.0 || next - k <= TOUCH_REACH || k < TOUCH_REACH {
            continue;
        }
        let around = k - TOUCH_REACH..(k + TOUCH_REACH + 1).min(win.len());
        let swing = around.filter(|&j| j != k && bar_ok(&win[j])).all(|j| {
            match past(reach(&win[j], origin), at, origin) {
                further if j < k => further < 0.0,
                further => further <= 0.0,
            }
        });
        let away = |b: &ChartCandle| past(reach(b, origin.opposite()), left, origin) < 0.0;
        if swing && win[k + 1..next].iter().any(|b| bar_ok(b) && away(b)) {
            next = k;
            found.push(k);
        }
    }
    found
}

/// The levels of `win` as its last bar leaves them, highs before lows, each side by its oldest turn
/// (module doc, 3 to 5). `turns` may be of a longer series `win` begins.
fn standing(win: &[ChartCandle], turns: &[Turn], tolerance: f64) -> Vec<Level> {
    let mut found: Vec<(Level, f64)> = Vec::new();
    for side in [Side::Below, Side::Above] {
        let mut merged: Vec<(Vec<Turn>, f64)> = Vec::new();
        let living = turns.iter().filter(|t| {
            t.origin == side && t.idx + 1 < win.len() && t.past_at.is_none_or(|k| k >= win.len())
        });
        for turn in living {
            let sharp = sharpness(win, turn);
            let near =
                |(turns, _): &&mut (Vec<Turn>, f64)| within(turn.price, turns[0].price, tolerance);
            match merged.iter_mut().find(near) {
                Some((turns, sharpest)) => {
                    turns.push(*turn);
                    *sharpest = sharpest.max(sharp);
                }
                None => merged.push((vec![*turn], sharp)),
            }
        }
        found.extend(merged.into_iter().map(|(turns, sharpest)| {
            let Turn {
                idx, price, origin, ..
            } = turns[0];
            let mut bars = earlier_touches(win, idx, price, origin, tolerance);
            bars.reverse();
            bars.extend(turns.iter().map(|t| t.idx));
            let touch = |&i: &usize| Touch {
                t_ms: win[i].t_open_ms,
                price: reach(&win[i], origin),
            };
            let (first_idx, last_idx) = (bars[0], bars[bars.len() - 1]);
            let level = Level {
                price,
                touches: bars.iter().map(touch).collect(),
                first_idx,
                last_idx,
                origin,
                strength: touch_strength(bars.len(), first_idx, last_idx, win.len()),
                broken: None,
                tolerance_frac: tolerance,
            };
            (level, sharpest)
        }));
    }
    let mut sharp: Vec<f64> = found.iter().map(|(_, sharp)| *sharp).collect();
    sharp.sort_by(|a, b| b.total_cmp(a));
    let floor = match sharp[..] {
        [_, second, _, ..] => second * SPIKE_SHARE,
        _ => 0.0,
    };
    found
        .into_iter()
        .filter(|(level, sharp)| level.touches.len() >= 2 || *sharp >= floor)
        .map(|(level, _)| level)
        .collect()
}

/// Every level of `win` under `p`, grouped by `tolerance` (a fraction of price): the ones that stand,
/// then the ones a bar went past that `p.broken` still keeps, by that bar.
pub(crate) fn levels(win: &[ChartCandle], p: &SwingParams, tolerance: f64) -> Vec<Level> {
    let turns = turns(win, p.pivot_left);
    let mut out = standing(win, &turns, tolerance);
    let mut ended: Vec<usize> = turns.iter().filter_map(|t| t.past_at).collect();
    ended.sort_unstable();
    ended.dedup();
    for at in ended {
        let since = u32::try_from(win.len() - 1 - at).unwrap_or(u32::MAX);
        let broken = Some(Broken {
            at_ms: win[at].t_open_ms,
            bars_since: since,
            longest_bars: since,
        });
        if !survives(broken, p.broken) {
            continue;
        }
        let gone =
            |level: &Level| past(reach(&win[at], level.origin), level.price, level.origin) > 0.0;
        out.extend(
            standing(&win[..at], &turns, tolerance)
                .into_iter()
                .filter(gone)
                .map(|level| Level { broken, ..level }),
        );
    }
    out
}

/// The lowest and the highest price a market has traded at over a stretch of time; the default is of a
/// stretch nothing traded in. In `f32` like the candles: a live price that EQUALS a level must not come
/// out past it by the digits a wider number carries.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PriceSpan {
    low: f32,
    high: f32,
}

impl Default for PriceSpan {
    fn default() -> Self {
        Self {
            low: f32::INFINITY,
            high: f32::NEG_INFINITY,
        }
    }
}

impl PriceSpan {
    /// The stretch with `low ..= high` in it as well; a price that is not a positive finite number adds
    /// nothing.
    pub fn with(self, low: f32, high: f32) -> Self {
        let usable = |price: &f32| price.is_finite() && *price > 0.0;
        Self {
            low: Some(low)
                .filter(usable)
                .map_or(self.low, |v| self.low.min(v)),
            high: Some(high)
                .filter(usable)
                .map_or(self.high, |v| self.high.max(v)),
        }
    }
}

/// Whether [`swept`] can end a line of `params` at all: only such a row's lines are worth asking what
/// price has done since.
pub fn ends_at_once(params: &DetectorParams) -> bool {
    matches!(
        params,
        DetectorParams::Swing(p)
            if p.rule == LevelRule::FirstWick && p.broken == BrokenPolicy::Remove
    )
}

/// When the last of `closed`, a row's closed bars of `tf_ms`, ended, Unix ms: what [`swept`] is asked
/// from. `None` without a bar.
pub fn closed_until(closed: &[ChartCandle], tf_ms: i64) -> Option<f64> {
    closed.last().map(|b| b.t_open_ms + tf_ms as f64)
}

/// Whether `line`, found by a row of `params` in its closed bars, has been ended by what price did after
/// them, `since` ([`closed_until`]): the module's rule, asked of the bar still forming.
///
/// A row that keeps a level past its end keeps this one too, until the bar closes and the detector
/// flags it.
pub fn swept(params: &DetectorParams, line: &Found, since: PriceSpan) -> bool {
    let (FoundShape::Horizontal { price }, Some(origin)) = (line.shape, line.origin) else {
        return false;
    };
    let run = match origin {
        Side::Below => since.high,
        Side::Above => since.low,
    };
    ends_at_once(params) && past(f64::from(run), price, origin) > 0.0
}

#[cfg(test)]
mod tests;
