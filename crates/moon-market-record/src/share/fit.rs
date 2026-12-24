//! Whether a file's prints lie where it is said they do, on the market it is said they are.
//!
//! A wrong clock is the worst a file can bring: its prints would land hours away and look like any
//! tape there. So before a print is written its price is held against what the terminal already
//! knows of that market and time: its own prints, and the one- and five-minute candles, which it
//! keeps of every market a core lists.
//!
//! Two things are read off a clock. *Inside*: a print lies between the low and the high of its
//! minute. *Gap*: over a bucket the file holds whole, its own low and high ARE the bucket's. The
//! second tells far more in a flat market, where any clock is inside.
//!
//! Measured on a terminal's stores (2026-12-23, a week of tapes of four exchanges): on the right
//! clock the gap is 0 at the median and 0.02 % at the ninetieth hundredth, an hour off it is one to
//! six per cent.
//!
//! The core's own ring of five minutes is no such candle. Its rows are of five minutes that begin
//! anywhere in the stated ones (same measure: nearest to the tape one to three minutes later), and
//! lack the ends of a spike. So where there is nothing else, only the middle of a file's five minutes
//! is held against both the rows that touch them, and loosely. That can refuse a clock or a market
//! that is far off; it is not enough to say that they are right.

use std::collections::HashMap;

use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::Tick;
use moon_tape_model::ticks::deltas::{CANDLE_MS, MINUTE_MS};

use super::{Stores, patient};
use crate::kline::cache::RING_5M_KIND;
use crate::store::tiles::TileSource;

/// How far outside its candle a print may lie: a stored candle may be the terminal's own, folded
/// from a stream that lost a print.
const TOLERANCE: f64 = 0.001;
/// How far outside both rows of the core's ring the middle of five minutes may lie.
const RING_TOLERANCE: f64 = 0.01;
/// A gap this small is none: what is left of prices in `f32` and of candles put together from less
/// than all prints.
const NO_GAP: f64 = 0.0002;
/// How much smaller another's gap has to be for it to be the better one.
const CLEARLY: f64 = 4.0;

/// Half an hour, in which the clocks of the world differ.
const STEP_MINUTES: i32 = 30;
/// The farthest a zone is from UTC.
const FARTHEST_MINUTES: i32 = 14 * 60;

/// The most stored prints that are read to hold a file against.
const MOST_PRINTS: usize = 2_000_000;

/// What would fit where the file does not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Better {
    /// Its clock, minutes east of UTC.
    Clock(i32),
    /// Its exchange, by the key.
    Exchange(String),
}

/// Whether a file's prints are where they are said to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check {
    /// Held against the terminal's own prints or candles, and they agree.
    Agrees,
    /// The terminal knows nothing of that market at that time, or too little to tell.
    NotChecked,
    /// They are not that market's prints of that time.
    Differs(Option<Better>),
}

/// The lowest and the highest price of a bucket.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Range {
    low: f64,
    high: f64,
    /// Whether nothing of the bucket is missing.
    whole: bool,
}

/// Buckets by their opening moment, by minute and by five minutes ([`BUCKETS`]).
type Ranges = [HashMap<i64, Range>; 2];

/// A file's prices, on its own clock.
#[derive(Clone, Debug, Default)]
pub(super) struct Prices {
    ranges: Ranges,
    /// The mean price of each five minutes.
    middles: HashMap<i64, f64>,
}

/// What the terminal knows of a market's prices.
#[derive(Clone, Debug, Default)]
pub(super) struct Known {
    ranges: Ranges,
    /// Both the rows of the core's ring that touch five minutes.
    ring: HashMap<i64, Range>,
}

/// The buckets of [`Ranges`].
const BUCKETS: [i64; 2] = [MINUTE_MS, CANDLE_MS];

/// Take prices into a bucket.
fn widen(ranges: &mut HashMap<i64, Range>, at: i64, (low, high): (f64, f64), whole: bool) {
    ranges
        .entry(at)
        .and_modify(|range| {
            range.low = range.low.min(low);
            range.high = range.high.max(high);
            range.whole |= whole;
        })
        .or_insert(Range { low, high, whole });
}

/// Fold ascending prints that are all there were over `covered`.
fn fold(ticks: &[Tick], covered: &Coverage) -> Ranges {
    BUCKETS.map(|span| {
        let mut ranges = HashMap::new();
        let place = |tick: &Tick| (tick.time_ms as i64).div_euclid(span) * span;
        for ticks in ticks.chunk_by(|a, b| place(a) == place(b)) {
            let at = place(&ticks[0]);
            let prices = ticks.iter().map(|tick| f64::from(tick.price));
            let range = prices.fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), price| {
                (low.min(price), high.max(price))
            });
            widen(
                &mut ranges,
                at,
                range,
                covered.contains((at, at + span - 1)),
            );
        }
        ranges
    })
}

impl Prices {
    /// The prices of a file's prints, which are all there were over `covered`.
    pub(super) fn of(ticks: &[Tick], covered: &Coverage) -> Self {
        let place = |tick: &Tick| (tick.time_ms as i64).div_euclid(CANDLE_MS) * CANDLE_MS;
        let fives = ticks.chunk_by(|a, b| place(a) == place(b));
        let middle = |ticks: &[Tick]| {
            let sum: f64 = ticks.iter().map(|tick| f64::from(tick.price)).sum();
            (place(&ticks[0]), sum / ticks.len() as f64)
        };
        Self {
            ranges: fold(ticks, covered),
            middles: fives.map(middle).collect(),
        }
    }
}

impl Known {
    /// What the terminal knows of a market around a stretch, as far as a clock can be off.
    ///
    /// Candles that came with an archive are among it: they were held against the terminal's own
    /// when they came, as far as there were any.
    ///
    /// Args:
    ///     The stretch on the file's own clock, and how far east of UTC that is said to be.
    ///
    /// Returns:
    ///     `None` when a store did not answer.
    pub(super) fn read(
        stores: &Stores,
        exchange: &str,
        market: &str,
        (from_ms, to_ms): (i64, i64),
        minutes: i32,
    ) -> Option<Self> {
        let farthest = i64::from(FARTHEST_MINUTES) * MINUTE_MS + CANDLE_MS;
        let (from_ms, to_ms) = (from_ms - farthest, to_ms + farthest);
        let mut known = Self::default();
        if let Some(klines) = &stores.klines {
            for kind in [1, 5, RING_5M_KIND] {
                let read = || klines.read_range(exchange, market, kind, from_ms, to_ms);
                for row in patient(read)? {
                    let range = (f64::from(row.low), f64::from(row.high));
                    if !(range.0 > 0.0 && range.1 >= range.0 && range.1.is_finite()) {
                        continue;
                    }
                    let at = row.t_open_ms as i64;
                    match kind {
                        1 => widen(&mut known.ranges[0], at, range, true),
                        5 => widen(&mut known.ranges[1], at, range, true),
                        _ => [at, at + CANDLE_MS]
                            .into_iter()
                            .for_each(|at| widen(&mut known.ring, at, range, false)),
                    }
                }
            }
        }
        // Row by row, the nearest to where the file is said to be first: of a market recorded for
        // days no more is read than is needed, and what is left out is the farthest.
        let mut rows = stores.trades.held_rows(exchange, market, from_ms, to_ms)?;
        let middle = from_ms.midpoint(to_ms) - i64::from(minutes) * MINUTE_MS;
        rows.sort_by_key(|&(from, to)| (from.midpoint(to) - middle).abs());
        let mut covered = Coverage::none();
        let mut ticks = Vec::new();
        let mut read = 0;
        for (from_ms, to_ms) in rows {
            let spans = (stores.trades).read_waiting(exchange, market, from_ms, to_ms)?;
            for span in spans {
                read += span.ticks.len();
                // What came out of a file is no witness for another one.
                if span.source != TileSource::File {
                    covered.add((span.from_ms, span.to_ms));
                    ticks.extend(span.ticks);
                }
            }
            if read >= MOST_PRINTS {
                break;
            }
        }
        ticks.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
        // Of a minute that is held in part the low and the high are not known.
        for (known, own) in known.ranges.iter_mut().zip(fold(&ticks, &covered)) {
            for (at, range) in own.into_iter().filter(|(_, range)| range.whole) {
                widen(known, at, (range.low, range.high), true);
            }
        }
        Some(known)
    }

    /// How a file's prices lie among these when its clock is `minutes` ahead of UTC.
    fn hold(&self, file: &Prices, minutes: i32) -> Score {
        let shift = i64::from(minutes) * MINUTE_MS;
        let mut score = Score::default();
        let mut gaps = (0.0, 0);
        let mut swing = 0.0;
        for (known, own) in self.ranges.iter().zip(&file.ranges) {
            for (at, own) in own {
                let Some(there) = known.get(&(at - shift)) else {
                    continue;
                };
                score.held += 1;
                score.inside += usize::from(
                    own.low >= there.low * (1.0 - TOLERANCE)
                        && own.high <= there.high * (1.0 + TOLERANCE),
                );
                if own.whole {
                    let off = (own.low - there.low).abs() + (own.high - there.high).abs();
                    gaps = (gaps.0 + off / there.high, gaps.1 + 1);
                    swing += (there.high - there.low) / there.high;
                }
            }
        }
        score.gap = (gaps.1 > 0).then(|| gaps.0 / f64::from(gaps.1));
        score.swing = swing / f64::from(gaps.1.max(1));
        if score.held > 0 {
            return score;
        }
        score.by_ring = true;
        for (at, middle) in &file.middles {
            if let Some(there) = self.ring.get(&(at - shift)) {
                let (low, high) = (1.0 - RING_TOLERANCE, 1.0 + RING_TOLERANCE);
                score.held += 1;
                score.inside += usize::from((there.low * low..=there.high * high).contains(middle));
            }
        }
        score
    }
}

/// How a file lies among the known prices on one clock.
#[derive(Clone, Copy, Debug, Default)]
struct Score {
    /// Buckets there was something to hold against.
    held: usize,
    /// Those of them the file's prices are inside of.
    inside: usize,
    /// The mean distance of the lows and the highs, a fraction of the price; `None` without a
    /// bucket the file holds whole.
    gap: Option<f64>,
    /// How far apart the low and the high of those buckets are, likewise.
    swing: f64,
    /// Whether there was the core's ring alone to hold them against.
    by_ring: bool,
}

impl Score {
    /// Four fifths and more: a market has its odd prints.
    fn fits(&self) -> bool {
        self.held > 0 && self.inside * 5 >= self.held * 4
    }

    /// Whether these are the very prices: more than one bucket, and lows and highs met that are
    /// far enough apart not to be met by chance, as those of a price that stands still are.
    fn is_exact(&self) -> bool {
        self.held > 1
            && self.fits()
            && self.gap.is_some_and(|gap| gap <= NO_GAP)
            && self.swing >= NO_GAP * 10.0
    }

    /// Whether the prices are plainly others. One bucket is not enough: the candle a terminal was
    /// started in holds half of its prints.
    fn is_far(&self) -> bool {
        !self.fits() && self.held - self.inside > 1
    }

    /// Whether this one is so much nearer than `other` that the other cannot be the right one.
    fn beats(&self, other: &Self) -> bool {
        match (self.gap, other.gap) {
            (Some(own), Some(other)) => self.fits() && own * CLEARLY + NO_GAP < other,
            _ => false,
        }
    }
}

/// The only one that fits, or the one that leaves every other that does far behind.
fn stands_out<T>(scored: impl Iterator<Item = (T, Score)>) -> Option<(T, Score)> {
    let mut fitting: Vec<(T, Score)> = scored.filter(|(_, score)| score.fits()).collect();
    let gap = |score: &Score| score.gap.unwrap_or(f64::INFINITY);
    fitting.sort_by(|(_, a), (_, b)| gap(a).total_cmp(&gap(b)));
    let mut fitting = fitting.into_iter();
    let best = fitting.next()?;
    (fitting.next())
        .is_none_or(|(_, next)| best.1.beats(&next))
        .then_some(best)
}

/// How a file lies on every clock there may be.
fn clocks(known: &Known, file: &Prices) -> Vec<(i32, Score)> {
    let steps = FARTHEST_MINUTES / STEP_MINUTES;
    let on = |minutes| (minutes, known.hold(file, minutes));
    (-steps..=steps)
        .map(|step| on(step * STEP_MINUTES))
        .collect()
}

/// Which exchange a file is from and what its clock is, by its prices alone.
///
/// Args:
///     file: The file's prices on its own clock.
///     known: What the terminal knows of the market on each exchange that has it.
pub(super) fn guess<'a>(
    file: &Prices,
    known: impl IntoIterator<Item = (&'a str, &'a Known)>,
) -> Option<(&'a str, i32)> {
    let scored = known.into_iter().filter_map(|(exchange, known)| {
        stands_out(clocks(known, file).into_iter())
            .map(|(minutes, score)| ((exchange, minutes), score))
    });
    stands_out(scored).map(|(found, _)| found)
}

/// Hold a file against the market and the clock it is said to be of.
///
/// Args:
///     file: The file's prices on its own clock.
///     known: What the terminal knows of that market.
///     minutes: The clock, minutes east of UTC.
///     others: The same coin on the other exchanges; asked for when the prices leave a doubt.
pub(super) fn check(
    file: &Prices,
    known: &Known,
    minutes: i32,
    others: impl IntoIterator<Item = (String, Known)>,
) -> Check {
    let said = known.hold(file, minutes);
    if said.held == 0 {
        // Nothing to compare with there; but the very same prices may be known at another time.
        let clocks = clocks(known, file).into_iter();
        let exact = stands_out(clocks.filter(|(_, score)| score.is_exact()));
        return match exact {
            Some((clock, _)) => Check::Differs(Some(Better::Clock(clock))),
            None => Check::NotChecked,
        };
    }
    let is_better = |score: &Score| match said.fits() {
        true => score.beats(&said),
        false => score.fits(),
    };
    let clocks = clocks(known, file);
    let is_beaten = said.fits() && clocks.iter().any(|(_, score)| score.beats(&said));
    let clock = stands_out(clocks.into_iter());
    if let Some((clock, _)) = clock.filter(|(at, score)| *at != minutes && is_better(score)) {
        return Check::Differs(Some(Better::Clock(clock)));
    }
    // Nothing is nearer than none.
    let is_nearest = said.fits() && !is_beaten && said.gap.is_none_or(|gap| gap <= NO_GAP);
    if !is_nearest {
        let others = others.into_iter().map(|(exchange, other)| {
            let score = other.hold(file, minutes);
            (exchange, score)
        });
        if let Some((exchange, _)) = stands_out(others).filter(|(_, score)| is_better(score)) {
            return Check::Differs(Some(Better::Exchange(exchange)));
        }
    }
    // Another clock may be plainly the better one, and which of several stay open.
    // One bucket the prices are inside of proves little; met at both its ends it proves enough.
    let is_told = said.held > 1 || said.gap.is_some_and(|gap| gap <= NO_GAP);
    match (
        is_beaten || said.is_far(),
        said.fits() && !said.by_ring && is_told,
    ) {
        (true, _) => Check::Differs(None),
        (false, true) => Check::Agrees,
        (false, false) => Check::NotChecked,
    }
}

#[cfg(test)]
mod tests;
