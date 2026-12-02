//! Live deltas — the report's deltas re-evaluated along a trade's window the way the core
//! evaluates them, where the report keeps ONE snapshot per trade. One place computes them for
//! every consumer: MoonShot's `MShotAdd*` corridor and every kind's `Add*` sell read the same
//! values through [`Deal::deltas_at`]; the stop reads them through [`Deal::seen_deltas_at`], with
//! d1m and d5m raised by what the core had seen inside their step ([`seen`]).
//!
//! What the core computes (`docs-internal/STRATEGY_FORMULAS/deltas.md`: the FAQ, `data/faqru.tsv`
//! :1052, :1068, :1073, and moonproto's parity port of the core, `state/history_store/derived.rs`
//! and `state/markets/prices.rs`):
//!
//! - every coin delta is a RANGE, `(max / min − 1) · 100` over a window — never negative;
//! - the long ones run over the core's five-minute candles, stamped at their END and kept while
//!   younger than the window, so a window reaches up to one candle past its name: d15m and d1h
//!   over the closed candles and the open one; "d3h" and "d24h" over CLOSED candles younger than
//!   four hours and twenty-five (the FAQ counts the first "3ч55м"; the core developer,
//!   2026-09-23), both never under d1h — the open candle reaches them only through it (see
//!   `coin::REACH` for the phase and what it measured);
//! - the short ones, d1m and d5m, run over five-second buckets of trades;
//! - the core refreshes them on those five-second buckets. A value holds from one bucket boundary
//!   to the next and is computed over what printed BEFORE the boundary: the MoonShot report's
//!   d1m is the range of the prints up to the last completed bucket before the fill (12 exact
//!   matches of 12 found, 2026-09-23), never the range at the fill itself;
//! - d5s, Pump1h and Dump1h ([`coin`]) and the BTC deltas ([`btc`]) have their own rules.
//!
//! Inputs: the tape where it is held, and whatever bars the kline cache holds — the minute bars
//! the tuner's candle stage keeps (six hours before every window it fetched), the recorder's
//! five-minute ones wherever no minute bar lies, for the deal's market and for BTC's on the same
//! exchange. A window is read over what history it has, however much that is — twenty-three
//! hours of a twenty-five-hour window, or its first and last bars across a hole — and the share
//! it covered is kept for the summary ([`StampCheck`], [`quality`]).
//!
//! Anchored to the report: at the moment the report stamped its deltas ([`snapshot_ms`]) the track
//! equals the report exactly, and elsewhere it moves by what the tape and the bars moved. The
//! offset absorbs what those inputs cannot see — the phase of the core's candles, the holes in the
//! history, a core that follows the averaged price instead of raw trades (its `DeltasByTrades`
//! switch off). d5s is the one field compared at the stamp itself rather than at the step before
//! it: the core refreshes it every 250 ms, and a MoonShot report stamps it inside the fill's spike,
//! which the step before has not seen. The stamp's own point is kept apart from the step's, so a
//! read at the fill meets the report while the wait before it keeps the move without the spike
//! (#1150). Measured on the frozen tuner bench (2026-11-13), d5s's median error at the stamp was
//! 0.157 pp reading every raw print at the step before, 0.104 with the core's slot sample
//! (`coin::closest_print`), 0.022 with the sample read at the stamp (1 914 tracks).
//! Without the anchor there is no track ([`track_for`]): evaluated alone over
//! the whole replica (2026-09-23, 1 140 trades) the bars and the tape met the report's snapshot to a
//! median of 0.03 pp on d1h, d3h and d24h but 0.15–0.16 pp on d1m, d5m and d15m, and placed 89
//! MoonHook takes further from the core's than the snapshot did (median 0.19 pp against 0.09).
//!
//! What is not re-evaluated here: the mark-price delta, which the recorded market list gives
//! where it was recorded (`ticks::quotes`, applied by `Deal::deltas_at`), and the price-bug and
//! market-wide deltas, which stay the snapshot ([`NotComputed`]).

use std::fmt;
use std::sync::Arc;

use super::entry::KIND_MOONSHOT;
use super::{Deal, Deltas};
use crate::feed::types::Tick;
use crate::market::kline_cache::KlineCache;
use crate::market::trade_replay::Coverage;

mod btc;
mod coin;
pub mod field;
pub mod quality;
pub mod seen;
mod series;

pub use field::{DeltaField, NotComputed};
pub use quality::{DeltaQuality, FieldQuality, summarize};

/// The core's refresh step of the deltas, milliseconds — see the module doc. The track's points
/// sit on multiples of it, so a caller can tell two moments of one value apart by
/// `t_ms.div_euclid(STEP_MS)` alone.
pub const STEP_MS: i64 = 5_000;

const MINUTE_MS: i64 = 60_000;

/// How far a window over the core's candles reaches past its name: one candle.
const CANDLE_MS: i64 = 5 * MINUTE_MS;

/// How far before a window the widest coin delta reaches: "d24h", twenty-five hours of closed
/// candles counted back from the last close, which lies up to one candle before the moment.
pub const LOOKBACK_MS: i64 = 25 * 60 * MINUTE_MS + CANDLE_MS;

/// How far before a window BTC's history is read: the hour average is re-seeded off the last
/// hour's candles at every close (see `btc`), and the five-minute range looks back five minutes,
/// so an hour and a candle is what any moment needs; four hours leave room for a window that
/// opens on a hole in the history.
const BTC_LOOKBACK_MS: i64 = 4 * 60 * MINUTE_MS;

/// How far before a deal's window its market's bars are kept on the deal (`Deal::bars`) for the
/// sell rules that look back past the tape: SellLevel's `SellLevelTime` is 3 600 s in every live
/// strategy that sets it (1 412 of 1 422, 24.09), 7 200 s at the grid's widest. A look-back past
/// this reads what is there.
pub const PRICE_HISTORY_MS: i64 = 4 * 60 * MINUTE_MS;

/// What [`track_for`] reads for one deal: the deltas along its window, and its market's bars.
#[derive(Clone, Debug, Default)]
pub struct History {
    /// The deltas' track; `None` keeps the report's snapshot (see [`track_for`]).
    pub track: Option<Arc<DeltaTrack>>,
    /// The bars from [`PRICE_HISTORY_MS`] before the window through the tape's end
    /// (`Deal::bars`); `None` when the cache holds none.
    pub bars: Option<Arc<[Bar]>>,
}

/// One bar of history: what printed over `[from_ms, to_ms)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub from_ms: i64,
    pub to_ms: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
}

/// Every field at one point, in [`DeltaField::ALL`]'s order; `NaN` where the history had nothing.
type Values = [f64; DeltaField::COUNT];

/// The track over one covered stretch of the tape.
#[derive(Clone, Debug, PartialEq)]
struct Segment {
    /// The first evaluation moment, a multiple of [`STEP_MS`]; point `i` holds from
    /// `first_ms + i · STEP_MS` for one step.
    first_ms: i64,
    values: Vec<Values>,
}

impl Segment {
    fn point(&self, t_ms: i64) -> Option<&Values> {
        if t_ms < self.first_ms {
            return None;
        }
        self.values
            .get(usize::try_from((t_ms - self.first_ms).div_euclid(STEP_MS)).ok()?)
    }
}

/// What the evaluation found at the report's stamp, per field of [`DeltaField::ALL`], BEFORE the
/// anchor moved it onto the report — the measure of how well the history reproduces the core.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StampCheck {
    /// The share of each field's window the history covered at the stamp, 0 … 1.
    pub coverage: [f64; DeltaField::COUNT],
    /// `evaluation − report` at the stamp, per cent points — positive where the history saw a
    /// wider move than the core; `None` where the history had nothing, or the report never
    /// filled the field.
    pub error: [Option<f64>; DeltaField::COUNT],
}

/// The deltas of one trade along its window — see the module doc. Built once per trade by the
/// caller that holds its tape ([`track_for`]) and read by the models at every moment they place
/// something ([`Deal::deltas_at`]).
#[derive(Clone, PartialEq)]
pub struct DeltaTrack {
    segments: Vec<Segment>,
    /// The stamp's own point when it lies past its step, and that moment: it holds from the stamp
    /// to the step's end, so a read at the fill sees the report while the wait before it keeps
    /// the step's value (d5s moves inside a step — see the module doc).
    stamp_point: Option<(i64, Values)>,
    /// Per field: whether the track answers for it. One that does not keeps the snapshot.
    live: [bool; DeltaField::COUNT],
    stamp: StampCheck,
    /// How far the core had raised d1m and d5m above their step by each moment after the fill,
    /// for the stop it fixes when it places the sell ([`seen::SeenRise`]); `None` where they
    /// never rose there.
    seen: Option<seen::SeenRise>,
}

impl fmt::Debug for DeltaTrack {
    /// A summary: the points themselves are thousands of numbers nobody reads in a log.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let points: usize = self.segments.iter().map(|s| s.values.len()).sum();
        f.debug_struct("DeltaTrack")
            .field("segments", &self.segments.len())
            .field("points", &points)
            .field("live", &self.live)
            .finish()
    }
}

/// What a track is built from.
#[derive(Clone, Copy, Debug)]
pub struct TrackInputs<'a> {
    /// The deal's market's bars, ascending. One overlapping the tape's coverage is left out — the
    /// prints there are the truth, and a bar would carry prints from after the moment it is read
    /// at.
    pub coin_bars: &'a [Bar],
    /// The tape, ascending.
    pub ticks: &'a [Tick],
    /// The spans the tape covers, ascending; the track is evaluated inside them.
    pub covered: &'a [(i64, i64)],
    /// The bars of BTC's market on the same exchange, ascending; empty leaves the BTC fields on
    /// the snapshot.
    pub btc_bars: &'a [Bar],
    /// The stretch the models read deltas over ([`eval_span`]); the covered spans are clipped to
    /// it, which is what bounds the track's size on a wide margin.
    pub eval: (i64, i64),
    /// The report's snapshot and the moment it was stamped ([`snapshot_ms`]); the track is
    /// shifted to equal it there. `None` leaves the evaluation as it is — for the tests of the
    /// windows themselves.
    pub anchor: Option<(i64, &'a Deltas)>,
}

impl DeltaTrack {
    /// Evaluate every field over every covered stretch of the tape, and anchor it.
    ///
    /// Returns:
    ///     The track, or `None` when an anchor was asked for and the track does not reach its
    ///     moment — the evaluation alone is not the core's number — or when no field answers.
    pub fn build(inputs: TrackInputs<'_>) -> Option<Self> {
        let coin_series = series::Series::new(inputs.coin_bars, inputs.ticks, inputs.covered);
        let btc_series = series::Series::new(inputs.btc_bars, &[], &[]);
        let mut coin_eval = coin::CoinEval::new(&coin_series);
        let mut btc_eval = btc::BtcEval::new(&btc_series);
        let stamp_at = inputs
            .anchor
            .map(|(at, _)| at.div_euclid(STEP_MS) * STEP_MS);
        let mut at_stamp: Option<(Values, [f64; DeltaField::COUNT])> = None;
        let mut stamp_point: Option<(i64, Values)> = None;
        let mut segments = Vec::new();
        for &(span_from, span_to) in inputs.covered {
            let (from, to) = (span_from.max(inputs.eval.0), span_to.min(inputs.eval.1));
            let first_ms = ceil_step(from);
            if first_ms > to {
                continue;
            }
            let mut values = Vec::new();
            let mut at = first_ms;
            while at <= to {
                let mut point = [f64::NAN; DeltaField::COUNT];
                let mut coverage = [0.0; DeltaField::COUNT];
                let coin = coin_eval.at(at);
                let btc = btc_eval.at(at);
                let fields = coin::FIELDS
                    .iter()
                    .zip(coin)
                    .chain(btc::FIELDS.iter().zip(btc));
                for (field, (value, covered)) in fields {
                    point[field.index()] = value.unwrap_or(f64::NAN);
                    coverage[field.index()] = covered;
                }
                if stamp_at == Some(at) {
                    let mut at_fill = point;
                    let mut fill_coverage = coverage;
                    // d5s is refreshed every 250 ms, not on the step grid, and a MoonShot report
                    // stamps it at the fill — inside the spike that filled the order. Read at the
                    // step before the fill, the spike would become the anchor's offset and lift
                    // the whole wait (#1150), so its estimate is taken at the stamp itself.
                    // Moments stay ascending: the stamp lies before the next step. A tape that
                    // ends before the stamp has nothing to read there, and d5s keeps the step's.
                    let past_step = inputs
                        .anchor
                        .map(|(stamp_ms, _)| stamp_ms)
                        .filter(|&stamp_ms| stamp_ms > at && stamp_ms <= span_to);
                    if let Some(stamp_ms) = past_step {
                        let d5s = DeltaField::D5s.index();
                        let (value, covered) = coin_eval.at(stamp_ms)[coin::D5S_SLOT];
                        at_fill[d5s] = value.unwrap_or(f64::NAN);
                        fill_coverage[d5s] = covered;
                        stamp_point = Some((stamp_ms, at_fill));
                    }
                    at_stamp = Some((at_fill, fill_coverage));
                }
                values.push(point);
                at += STEP_MS;
            }
            segments.push(Segment { first_ms, values });
        }
        let mut track = Self {
            segments,
            stamp_point,
            live: [false; DeltaField::COUNT],
            stamp: StampCheck::default(),
            seen: None,
        };
        match inputs.anchor {
            None => {
                for field in DeltaField::ALL {
                    track.live[field.index()] = track
                        .segments
                        .iter()
                        .any(|s| s.values.iter().any(|v| v[field.index()].is_finite()));
                }
            }
            Some((_, snapshot)) => {
                let (estimate, coverage) = at_stamp?;
                track.anchor(snapshot, &estimate, &coverage);
            }
        }
        track.live.iter().any(|&l| l).then_some(track)
    }

    /// Put every field the evaluation has at the stamp onto the report: shift it by what separates
    /// the two there. A field the report holds at exactly zero where zero means "never filled"
    /// ([`DeltaField::zero_is_unfilled`]) is not made live — the model keeps the report's zero, as
    /// it did before the track. Unanswered points remain NaN so later reads keep the snapshot.
    fn anchor(
        &mut self,
        snapshot: &Deltas,
        estimate: &Values,
        coverage: &[f64; DeltaField::COUNT],
    ) {
        let mut offset = [0.0; DeltaField::COUNT];
        for field in DeltaField::ALL {
            let i = field.index();
            let report = field.of(snapshot);
            let unfilled = report == 0.0 && field.zero_is_unfilled();
            self.stamp.coverage[i] = coverage[i];
            if !estimate[i].is_finite() || unfilled {
                continue;
            }
            self.stamp.error[i] = Some(estimate[i] - report);
            self.live[i] = true;
            offset[i] = report - estimate[i];
        }
        let points = self
            .segments
            .iter_mut()
            .flat_map(|s| s.values.iter_mut())
            .chain(self.stamp_point.as_mut().map(|(_, p)| p));
        for point in points {
            for field in DeltaField::ALL {
                let i = field.index();
                let shifted = point[i] + offset[i];
                // BTC's hour deviation carries a sign; every other field is a size.
                point[i] = if shifted.is_nan() {
                    f64::NAN
                } else if field == DeltaField::Btc1h {
                    shifted
                } else {
                    shifted.max(0.0)
                };
            }
        }
    }

    /// The point a moment reads: the stamp's own from the stamp to its step's end, else the step's.
    fn point(&self, t_ms: i64) -> Option<&Values> {
        match &self.stamp_point {
            Some((stamp_ms, point))
                if t_ms >= *stamp_ms
                    && t_ms.div_euclid(STEP_MS) == stamp_ms.div_euclid(STEP_MS) =>
            {
                Some(point)
            }
            _ => self.segments.iter().find_map(|s| s.point(t_ms)),
        }
    }

    /// The deltas at a moment: the snapshot with every field this track answers for there
    /// replaced. Outside the covered stretches, the snapshot as it is.
    pub fn apply(&self, t_ms: i64, snapshot: &Deltas) -> Deltas {
        let mut out = *snapshot;
        if let Some(point) = self.point(t_ms) {
            for field in DeltaField::ALL {
                let value = point[field.index()];
                if self.live[field.index()] && value.is_finite() {
                    field.set(&mut out, value);
                }
            }
        }
        out
    }

    /// One field's value at a moment, or `None` where the track does not answer for it.
    pub fn value(&self, t_ms: i64, field: DeltaField) -> Option<f64> {
        let point = self.point(t_ms)?;
        let value = point[field.index()];
        (self.live[field.index()] && value.is_finite()).then_some(value)
    }

    /// The track with the rise of its short deltas after a fill read off the tape
    /// ([`seen::SeenRise`]).
    ///
    /// Args:
    ///     ticks: The tape, ascending.
    ///     fill_ms: The fill the sell is placed after.
    pub fn with_seen_rise(mut self, ticks: &[Tick], fill_ms: i64) -> Self {
        self.seen = seen::SeenRise::build(ticks, fill_ms);
        self
    }

    /// The deltas at a moment as the core held them right then — [`Self::apply`] with d1m and d5m
    /// raised by what printed since their step's boundary ([`seen::SeenRise`]). Only a field the
    /// track answers for AT that moment is raised: the rise is measured against the step's own
    /// value, and a moment outside the covered stretches reads the snapshot instead.
    pub fn apply_seen(&self, t_ms: i64, snapshot: &Deltas) -> Deltas {
        let mut out = self.apply(t_ms, snapshot);
        if let Some(seen) = &self.seen {
            let (d1m, d5m) = seen.at(t_ms);
            for (field, rise) in [(DeltaField::D1m, d1m), (DeltaField::D5m, d5m)] {
                if rise > 0.0 && self.value(t_ms, field).is_some() {
                    let value = field.of(&out) + rise;
                    field.set(&mut out, value);
                }
            }
        }
        out
    }

    /// Whether the track answers for a field at all.
    pub fn is_live(&self, field: DeltaField) -> bool {
        self.live[field.index()]
    }

    /// What the evaluation found at the report's stamp, before the anchor.
    pub fn stamp(&self) -> &StampCheck {
        &self.stamp
    }
}

/// The first multiple of [`STEP_MS`] at or after a moment.
fn ceil_step(t_ms: i64) -> i64 {
    t_ms.div_euclid(STEP_MS) * STEP_MS
        + if t_ms.rem_euclid(STEP_MS) == 0 {
            0
        } else {
            STEP_MS
        }
}

/// Where the models read a deal's deltas: from the run-up before its entry order's life began —
/// the creation, or the buy where the report stamps no creation the tape reaches — through the
/// close. An entry model placing its order off an earlier print, or a variant filling after the
/// close, reads the snapshot there.
pub fn eval_span(deal: &Deal) -> (i64, i64) {
    let open = deal.order_open_ms().unwrap_or(deal.buy_ms);
    (open - super::RUN_UP_MS, deal.close_ms)
}

/// When the report stamped a trade's deltas (FAQ :423): at the buy for MoonShot, at the detect
/// and the placement of the buy order for every other kind — its creation stamp, where the
/// report has one. `None` for a creation the report does not stamp.
pub fn snapshot_ms(deal: &Deal) -> Option<i64> {
    if deal.kind == KIND_MOONSHOT {
        Some(deal.buy_ms)
    } else {
        deal.buy_set_ms
    }
}

/// A market's history bars over `[from_ms, to_ms]` off the kline cache: the one-minute bars, and
/// the five-minute ones wherever no minute bar lies. A read the cache did not answer in time is
/// an empty history, and the fields it would have fed stay on the snapshot.
///
/// Args:
///     cache: The terminal's kline cache.
///     exchange_key: The cache's exchange key of the deal's core (`"{code}:{dex:08x}"`).
///     market: The market as the core spells it.
///     from_ms: The earliest moment wanted.
///     to_ms: The latest.
pub fn read_bars(
    cache: &KlineCache,
    exchange_key: &str,
    market: &str,
    from_ms: i64,
    to_ms: i64,
) -> Vec<Bar> {
    let (minutes, fives) = read_both(cache, exchange_key, market, from_ms, to_ms);
    minute_first(minutes, fives)
}

/// One kind of a market's bars over `[from_ms, to_ms]` off the kline cache, ascending as the
/// cache gives them.
fn read_kind(
    cache: &KlineCache,
    exchange_key: &str,
    market: &str,
    kind_min: u32,
    from_ms: i64,
    to_ms: i64,
) -> Vec<Bar> {
    let span_ms = i64::from(kind_min) * MINUTE_MS;
    cache
        .read_range(exchange_key, market, kind_min, from_ms, to_ms)
        .unwrap_or_default()
        .into_iter()
        .filter(|c| c.t_open_ms.is_finite())
        .map(|c| {
            let from_ms = c.t_open_ms as i64;
            Bar {
                from_ms,
                to_ms: from_ms + span_ms,
                open: f64::from(c.open),
                high: f64::from(c.high),
                low: f64::from(c.low),
                close: f64::from(c.close),
            }
        })
        .collect()
}

/// The one-minute and the five-minute bars of a market over `[from_ms, to_ms]`.
fn read_both(
    cache: &KlineCache,
    exchange_key: &str,
    market: &str,
    from_ms: i64,
    to_ms: i64,
) -> (Vec<Bar>, Vec<Bar>) {
    (
        read_kind(cache, exchange_key, market, 1, from_ms, to_ms),
        read_kind(cache, exchange_key, market, 5, from_ms, to_ms),
    )
}

/// The minute bars, and the five-minute ones wherever no minute bar lies — bars that do not
/// overlap, as the deltas' series needs them.
fn minute_first(minutes: Vec<Bar>, fives: Vec<Bar>) -> Vec<Bar> {
    let mut bars = minutes.clone();
    bars.extend(fives.into_iter().filter(|five| {
        !minutes
            .iter()
            .any(|m| m.from_ms >= five.from_ms && m.from_ms < five.to_ms)
    }));
    bars.sort_by_key(|b| b.from_ms);
    bars
}

/// Every bar of both kinds, overlapping — for a rule that takes an extreme over a window
/// (`Deal::bars`), where a five-minute bar holding the minutes the minute bars miss is data, and
/// an overlap changes no extreme. Filtering the five-minute bars by the minute ones, as the series
/// does, lost a whole five-minute bar to a single minute bar inside it, with the rest of its
/// minutes missing.
pub fn all_bars(minutes: &[Bar], fives: &[Bar]) -> Vec<Bar> {
    let mut bars: Vec<Bar> = minutes.iter().chain(fives).copied().collect();
    bars.sort_by_key(|b| (b.from_ms, b.to_ms));
    bars
}

/// The track of one deal, from its tape and the kline cache, and the bars it was read off — the
/// one call the tuner's table and the `real_data` bench both make, so what the bench measures is
/// what the table replays.
///
/// Args:
///     cache: The terminal's kline cache.
///     exchange_key: The cache's exchange key of the deal's core.
///     market: The deal's market as the core spells it.
///     btc_market: BTC's market on the same exchange, when the catalog names one; `None` leaves
///         the BTC fields on the snapshot.
///     deal: The trade, for its snapshot and the moment it was stamped.
///     ticks: The tape, ascending.
///     covered: The tape's coverage.
pub fn track_for(
    cache: &KlineCache,
    exchange_key: &str,
    market: &str,
    btc_market: Option<&str>,
    deal: &Deal,
    ticks: &[Tick],
    covered: &Coverage,
) -> History {
    let Some((from, to)) = covered.hull() else {
        return History::default();
    };
    let eval = eval_span(deal);
    let (minutes, fives) = read_both(
        cache,
        exchange_key,
        market,
        from - LOOKBACK_MS - CANDLE_MS,
        to,
    );
    let kept: Vec<Bar> = all_bars(&minutes, &fives)
        .into_iter()
        .filter(|b| b.to_ms > eval.0 - PRICE_HISTORY_MS)
        .collect();
    let coin_bars = minute_first(minutes, fives);
    let bars = (!kept.is_empty()).then(|| Arc::from(kept));
    // Only a track anchored on the report is the core's number (see the module doc): a trade
    // without a stamp the tape reaches keeps the snapshot.
    let Some(at) = snapshot_ms(deal) else {
        return History { track: None, bars };
    };
    // A deal on BTC's own market reads BTC off its own bars.
    let btc_bars = match btc_market {
        Some(btc) if btc == market => coin_bars
            .iter()
            .filter(|b| b.to_ms > eval.0 - BTC_LOOKBACK_MS)
            .copied()
            .collect(),
        Some(btc) => read_bars(cache, exchange_key, btc, eval.0 - BTC_LOOKBACK_MS, eval.1),
        None => Vec::new(),
    };
    let track = DeltaTrack::build(TrackInputs {
        coin_bars: &coin_bars,
        ticks,
        covered: covered.spans(),
        btc_bars: &btc_bars,
        eval,
        anchor: Some((at, &deal.deltas)),
    })
    .map(|track| track.with_seen_rise(ticks, deal.buy_ms))
    .map(Arc::new);
    History { track, bars }
}

#[cfg(test)]
mod tests;
