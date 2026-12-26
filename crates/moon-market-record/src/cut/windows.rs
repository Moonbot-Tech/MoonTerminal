//! What the conditions look back on: the highest price and the traded money of the last while.

use std::collections::VecDeque;

use super::conditions::{Bounds, Conditions, Range, Shot};
use crate::candles::ChartCandle;
use crate::kline::cache::KIND_5M_MS;

const MINUTE_S: i64 = 60;
/// The minute of a burst and the hour it is held against.
pub(super) const BURST_S: i64 = 61 * MINUTE_S;
const FIVE_S: i64 = KIND_5M_MS / 1_000;

/// Whether a distance in per cent is at least so much. Prices are stored as `f32`: 1 to 0.985 comes
/// out a hair under 1.5 %, by no more than the two roundings of a ratio.
fn is_at_least(per_cent: f64, bound: f64) -> bool {
    per_cent >= bound - (100.0 + bound.abs()) * f64::from(f32::EPSILON)
}

/// [`is_at_least`] the other way round.
fn is_at_most(per_cent: f64, bound: f64) -> bool {
    per_cent <= bound + (100.0 + bound.abs()) * f64::from(f32::EPSILON)
}

/// The highest value of a window that ends at the last one.
struct Highest {
    window_ms: i64,
    /// Every value no later one has reached, falling.
    peaks: VecDeque<(i64, f64)>,
}

impl Highest {
    fn over(window_ms: i64) -> Self {
        Self {
            window_ms,
            peaks: VecDeque::new(),
        }
    }

    /// Take a value and tell the highest since `ms - window_ms`, both ends and the value included.
    fn push(&mut self, ms: i64, value: f64) -> f64 {
        while self.peaks.back().is_some_and(|peak| peak.1 <= value) {
            self.peaks.pop_back();
        }
        self.peaks.push_back((ms, value));
        while self.peaks[0].0 < ms - self.window_ms {
            self.peaks.pop_front();
        }
        self.peaks[0].1
    }
}

/// The highest and the lowest price of a window.
struct Extremes {
    high: Highest,
    /// Of the prices below zero: its highest is the lowest price.
    low: Highest,
}

impl Extremes {
    fn over(window_ms: i64) -> Self {
        Self {
            high: Highest::over(window_ms),
            low: Highest::over(window_ms),
        }
    }

    fn push(&mut self, ms: i64, price: f64) -> (f64, f64) {
        (self.high.push(ms, price), -self.low.push(ms, -price))
    }

    fn clear(&mut self) {
        self.high.peaks.clear();
        self.low.peaks.clear();
    }
}

/// One direction of a shot.
struct Depth {
    bounds: Bounds,
    /// The deepest of the window, looked at by the upper bound alone.
    reached: Highest,
}

impl Depth {
    /// Whether a trade so deep is a moment.
    ///
    /// Args:
    ///     known_from_ms: Since when the prints are known.
    fn holds(&mut self, ms: i64, depth: f64, known_from_ms: i64) -> bool {
        let Bounds { from, to } = self.bounds;
        let shallow = to.is_none_or(|to| {
            // The deepest trade of the window had a window of its own behind it.
            let is_known = known_from_ms <= ms - 2 * self.reached.window_ms;
            is_at_most(self.reached.push(ms, depth), to) && is_known
        });
        self.bounds.asks() && shallow && from.is_none_or(|from| is_at_least(depth, from))
    }
}

/// The movements of the price.
pub(super) struct Movement {
    shot: Option<(Extremes, Depth, Depth)>,
    range: Option<(Extremes, Bounds)>,
}

impl Movement {
    /// The movements asked for; `None` when none is.
    pub(super) fn of(conditions: &Conditions) -> Option<Self> {
        let Shot { down, up, within_s } = conditions.shot;
        let window_ms = i64::from(within_s) * 1_000;
        let depth = |bounds| Depth {
            bounds,
            reached: Highest::over(window_ms),
        };
        let Range { moved, over } = conditions.range;
        conditions.asks_movement().then(|| Self {
            shot: (down.asks() || up.asks())
                .then(|| (Extremes::over(window_ms), depth(down), depth(up))),
            range: (moved.asks()).then(|| (Extremes::over(over.seconds() * 1_000), moved)),
        })
    }

    /// Take a trade and tell whether any of the movements holds at it.
    pub(super) fn push(&mut self, ms: i64, price: f64, known_from_ms: i64) -> bool {
        let mut holds = false;
        if let Some((extremes, down, up)) = &mut self.shot {
            let (high, low) = extremes.push(ms, price);
            holds |= down.holds(ms, (1.0 - price / high) * 100.0, known_from_ms);
            holds |= up.holds(ms, (price / low - 1.0) * 100.0, known_from_ms);
        }
        if let Some((extremes, Bounds { from, to })) = &mut self.range {
            let is_full = known_from_ms <= ms - extremes.high.window_ms;
            let (high, low) = extremes.push(ms, price);
            let moved = (high / low - 1.0) * 100.0;
            holds |= from.is_none_or(|from| is_at_least(moved, from))
                && to.is_none_or(|to| is_full && is_at_most(moved, to));
        }
        holds
    }

    pub(super) fn clear(&mut self) {
        if let Some((extremes, down, up)) = &mut self.shot {
            extremes.clear();
            down.reached.peaks.clear();
            up.reached.peaks.clear();
        }
        if let Some((extremes, _)) = &mut self.range {
            extremes.clear();
        }
    }
}

/// The money of a window of whole seconds that ends with the last one: a day of a busy market is
/// millions of prints and never more seconds than it has.
struct Sum {
    seconds: i64,
    /// By the second, ascending; a second without a trade is not there.
    parts: VecDeque<(i64, f64)>,
    total: f64,
}

impl Sum {
    fn over(seconds: i64) -> Self {
        Self {
            seconds,
            parts: VecDeque::new(),
            total: 0.0,
        }
    }

    fn add(&mut self, second: i64, money: f64) {
        match self.parts.back_mut() {
            Some(last) if last.0 == second => last.1 += money,
            _ => self.parts.push_back((second, money)),
        }
        self.total += money;
    }

    /// Let go of what the window that ends with a second has left behind.
    fn turn(&mut self, second: i64, mut gone: impl FnMut(i64, f64)) {
        while let Some(&(at, money)) = self.parts.front() {
            if at > second - self.seconds {
                return;
            }
            self.parts.pop_front();
            self.total -= money;
            gone(at, money);
        }
        // Nothing is nothing, and not what the roundings of all that was let go add up to.
        self.total = 0.0;
    }

    fn clear(&mut self) {
        self.parts.clear();
        self.total = 0.0;
    }
}

/// The last minute, and the hour before it.
struct Burst {
    times: f64,
    minute: Sum,
    /// It takes what the minute lets go.
    hour: Sum,
}

/// The volume conditions.
pub(super) struct Volume {
    turnover: Option<(Sum, Bounds)>,
    burst: Option<Burst>,
    looks_back_s: i64,
    /// The first second all the money of which is known.
    known_from_s: i64,
}

impl Volume {
    /// The volume conditions asked for; `None` when none is.
    pub(super) fn of(conditions: &Conditions) -> Option<Self> {
        let turnover = conditions.turnover;
        let volume = Self {
            turnover: (turnover.traded.asks())
                .then(|| (Sum::over(turnover.over.seconds()), turnover.traded)),
            burst: conditions.burst.map(|times| Burst {
                times,
                minute: Sum::over(MINUTE_S),
                hour: Sum::over(BURST_S),
            }),
            looks_back_s: conditions.looks_back_ms() / 1_000,
            known_from_s: 0,
        };
        (volume.turnover.is_some() || volume.burst.is_some()).then_some(volume)
    }

    /// Begin a run, with what the candles before it tell. The money of one is spread evenly over
    /// its five minutes; the one the run begins in gives what lies before the run.
    ///
    /// Args:
    ///     before: Five-minute candles, ascending. A hole in them ends what is known: a missing
    ///         candle is not one without trades.
    pub(super) fn begin(&mut self, from_ms: i64, before: &[ChartCandle]) {
        let from_s = from_ms.div_euclid(1_000);
        let mut edge_s = from_s;
        let mut known = Vec::new();
        for row in before.iter().rev() {
            let open_s = (row.t_open_ms as i64).div_euclid(1_000);
            if open_s >= edge_s {
                continue;
            }
            let money = f64::from(row.quote_volume);
            // A row of coins without their money comes from a source that does not know it.
            let is_told = money.is_finite() && (money > 0.0 || row.volume == 0.0);
            if open_s + FIVE_S < edge_s || !is_told || from_s - edge_s >= self.looks_back_s {
                break;
            }
            known.push((open_s..edge_s, money / FIVE_S as f64));
            edge_s = open_s;
        }
        self.known_from_s = match known.is_empty() {
            true => (from_ms + 999).div_euclid(1_000),
            false => edge_s,
        };
        for (seconds, money) in known.into_iter().rev().filter(|part| part.1 > 0.0) {
            seconds.for_each(|second| self.add(second, money));
        }
    }

    fn add(&mut self, second: i64, money: f64) {
        if let Some((sum, _)) = &mut self.turnover {
            sum.turn(second, |_, _| {});
            sum.add(second, money);
        }
        if let Some(Burst { minute, hour, .. }) = &mut self.burst {
            minute.turn(second, |at, money| hour.add(at, money));
            hour.turn(second, |_, _| {});
            minute.add(second, money);
        }
    }

    /// Take a trade and tell whether all of the volume conditions hold at it.
    pub(super) fn push(&mut self, ms: i64, money: f64) -> bool {
        let second = ms.div_euclid(1_000);
        self.add(second, money);
        let is_full = |seconds: i64| self.known_from_s <= second - seconds + 1;
        let turnover = self.turnover.as_ref().is_none_or(|(sum, bounds)| {
            bounds.from.is_none_or(|from| sum.total >= from)
                && (bounds.to).is_none_or(|to| is_full(sum.seconds) && sum.total <= to)
        });
        let burst = self.burst.as_ref().is_none_or(|burst| {
            let average = burst.hour.total / 60.0;
            is_full(BURST_S) && burst.minute.total >= burst.times * average
        });
        turnover && burst
    }

    pub(super) fn clear(&mut self) {
        if let Some((sum, _)) = &mut self.turnover {
            sum.clear();
        }
        if let Some(Burst { minute, hour, .. }) = &mut self.burst {
            minute.clear();
            hour.clear();
        }
    }
}
