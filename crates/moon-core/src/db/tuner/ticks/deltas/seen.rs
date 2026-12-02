//! What the core's short coin deltas (d1m, d5m) had risen to inside a five-second step, by the
//! moment it placed a trade's sell.
//!
//! The track ([`super::DeltaTrack`]) holds each short delta for a whole step, computed over what
//! printed before the step's boundary — the core's full rescan, and the report's stamp. But the
//! core does not wait for the next rescan to RAISE the value: every price that widens the minute's
//! range lifts `LastMinuteDelta` (and the five minutes' `Last5mDelta`) at once — the trade path
//! (`TMarket.JoinHOrders`: "if LastMinuteDeltaTmp > LastMinuteDelta then LastMinuteDelta :=
//! LastMinuteDeltaTmp") and the ticker path (`TMarket.RecalcAvgDeltas`: the range's ends are
//! extended by every new price) alike; only the fall waits for the rescan. A MoonShot fills inside
//! the spike that widens exactly that range, so by the time the core places the sell — and fixes
//! the stop it shifts by `StopLossModifier · Σ` (`BOrderWorker.GetStopLoss`, called once from
//! `OnNewOrder` of the sell) — the minute's delta can stand several per cent above the step's.
//! PORTAL 2026-11-28: the report's d1m 3.9 %, the minute's range 9.8 % one second after the fill;
//! the stop the core fired at sat where 9.8 puts it, and the model's, at 3.9, fired seven seconds
//! early.
//!
//! The core sees a print only once it has processed it: the rise counts the prints older than
//! [`CORE_SEEN_LAG_MS`]. Measured on the live replica (2026-12-02, 7 018 MoonShot trades with a
//! tape): stops sold at market under a `StopLossModifier`, from 1 391 reproduced to 1 425 with no
//! lag, 1 438 at 250 ms, 1 435 at 500 ms and 1 418 at 1 000 ms; the stops whose level the core
//! printed (`StopLoss fixed: X`), placed at the fill itself, 254 without the rise, 217 with no
//! lag, 250–253 from 250 ms up — with no lag the rise reads prints the core had not taken in yet.
//!
//! Kept for the first [`HORIZON_MS`] after the fill only, sampled every [`SAMPLE_MS`]: the sell is
//! placed `SellDelay` after the fill, and nothing past that window reads it.

use crate::feed::types::Tick;

use super::STEP_MS;

/// How old a print must be for the core to have counted it into its deltas — see the module doc.
pub const CORE_SEEN_LAG_MS: i64 = 500;

/// How far past the fill the rise is kept: the latest sell placement any live `SellDelay` reaches,
/// with room to spare.
pub const HORIZON_MS: i64 = 60_000;

/// The rise's sampling step.
pub const SAMPLE_MS: i64 = 50;

/// The window of d1m.
const MINUTE_MS: i64 = 60_000;

/// The window of d5m.
const FIVE_MINUTES_MS: i64 = 5 * MINUTE_MS;

/// The rise of d1m and d5m over their step's value, per cent points, sampled from the fill on.
#[derive(Clone, Debug, PartialEq)]
pub struct SeenRise {
    /// The first sample's moment: the fill.
    from_ms: i64,
    /// `(d1m, d5m)` rise at `from_ms + i · SAMPLE_MS`.
    samples: Vec<(f32, f32)>,
}

impl SeenRise {
    /// The rise along the first [`HORIZON_MS`] after a fill, off the tape; `None` when it never
    /// rises there — the step's value is then the core's all along.
    ///
    /// Args:
    ///     ticks: The tape, ascending.
    ///     fill_ms: The fill.
    pub fn build(ticks: &[Tick], fill_ms: i64) -> Option<Self> {
        let n = (HORIZON_MS / SAMPLE_MS + 1) as usize;
        let mut seen = [
            SlidingRange::new(ticks, MINUTE_MS),
            SlidingRange::new(ticks, FIVE_MINUTES_MS),
        ];
        let mut stepped = [
            SlidingRange::new(ticks, MINUTE_MS),
            SlidingRange::new(ticks, FIVE_MINUTES_MS),
        ];
        let mut samples = Vec::with_capacity(n);
        let mut any = false;
        for i in 0..n {
            let at = fill_ms + i as i64 * SAMPLE_MS;
            let seen_ms = at - CORE_SEEN_LAG_MS;
            let step_ms = at.div_euclid(STEP_MS) * STEP_MS;
            let mut rise = [0.0f32; 2];
            // Only the prints after the step's boundary are what the step's value has not seen.
            if seen_ms > step_ms {
                for w in 0..2 {
                    let then = stepped[w].at(step_ms);
                    let now = seen[w].at(seen_ms);
                    if let (Some(then), Some(now)) = (then, now) {
                        rise[w] = (now - then).max(0.0) as f32;
                    }
                }
            }
            any |= rise.iter().any(|&r| r > 0.0);
            samples.push((rise[0], rise[1]));
        }
        any.then_some(Self {
            from_ms: fill_ms,
            samples,
        })
    }

    /// The `(d1m, d5m)` rise at a moment, per cent points; zero outside the kept window, and
    /// zero where the sample at or before the moment lies in the previous step — its rise is
    /// measured against that step, and the moment's own step has already seen those prints
    /// (inside the core's lag after a boundary the true rise is zero anyway).
    pub fn at(&self, t_ms: i64) -> (f64, f64) {
        if t_ms < self.from_ms {
            return (0.0, 0.0);
        }
        let Ok(i) = usize::try_from((t_ms - self.from_ms) / SAMPLE_MS) else {
            return (0.0, 0.0);
        };
        let sampled_ms = self.from_ms + i as i64 * SAMPLE_MS;
        if sampled_ms.div_euclid(STEP_MS) != t_ms.div_euclid(STEP_MS) {
            return (0.0, 0.0);
        }
        self.samples
            .get(i)
            .map_or((0.0, 0.0), |&(d1m, d5m)| (f64::from(d1m), f64::from(d5m)))
    }
}

/// The range of the prints over `[t − window, t]`, per cent of its low, for moments asked in
/// ascending order: monotonic queues of the window's lows and highs, so a whole sweep costs one
/// pass over the tape.
struct SlidingRange<'a> {
    ticks: &'a [Tick],
    window_ms: i64,
    /// The next print to take in.
    next: usize,
    /// Indices of candidate lows, prices ascending.
    lows: std::collections::VecDeque<usize>,
    /// Indices of candidate highs, prices descending.
    highs: std::collections::VecDeque<usize>,
}

impl<'a> SlidingRange<'a> {
    /// An empty sweep over `ticks`.
    fn new(ticks: &'a [Tick], window_ms: i64) -> Self {
        Self {
            ticks,
            window_ms,
            next: 0,
            lows: Default::default(),
            highs: Default::default(),
        }
    }

    /// The range at `t_ms`, never earlier than the moment asked before; `None` for an empty
    /// window.
    fn at(&mut self, t_ms: i64) -> Option<f64> {
        let price = |i: usize| f64::from(self.ticks[i].price);
        while let Some(tick) = self.ticks.get(self.next) {
            if tick.time_ms as i64 > t_ms {
                break;
            }
            let i = self.next;
            self.next += 1;
            let p = f64::from(tick.price);
            if !p.is_finite() || p <= 0.0 {
                continue;
            }
            while self.lows.back().is_some_and(|&j| price(j) >= p) {
                self.lows.pop_back();
            }
            self.lows.push_back(i);
            while self.highs.back().is_some_and(|&j| price(j) <= p) {
                self.highs.pop_back();
            }
            self.highs.push_back(i);
        }
        let from = t_ms - self.window_ms;
        let stale = |j: usize| (self.ticks[j].time_ms as i64) < from;
        while self.lows.front().is_some_and(|&j| stale(j)) {
            self.lows.pop_front();
        }
        while self.highs.front().is_some_and(|&j| stale(j)) {
            self.highs.pop_front();
        }
        let lo = price(*self.lows.front()?);
        let hi = price(*self.highs.front()?);
        Some((hi / lo - 1.0) * 100.0)
    }
}

#[cfg(test)]
mod tests;
