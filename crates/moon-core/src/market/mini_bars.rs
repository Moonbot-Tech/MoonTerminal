//! One market's bars for a small chart, from what the terminal already holds.
//!
//! A mini chart (the Screener's Levels grid) needs the last few hundred bars of one timeframe and
//! nothing of the main chart's cursors, subscriptions and retained series. This module puts those
//! bars together, says which stretches of them are missing, and hands the missing stretches to the
//! chart's own top-up service ([`super::kline_fill`]). It never asks a core for history.
//!
//! # Where the bars come from
//!
//! - [`MarketRows::read`]: the local kline cache — the real 5-minute candles (kind 5), the core's
//!   5-minute ring ([`RING_5M_KIND`], a high and a low only) and the exchange's own candles of the
//!   timeframes that have a kind of their own;
//! - [`MarketDataSource::live_rows`]: the rings in memory, for the minutes the recorder has not
//!   stored yet and the bar still forming.
//!
//! # How they are put together, and how that differs from the chart
//!
//! [`MarketRows::bars`] assembles the 5-minute base first ([`with_ring_rows`]: a real candle wins
//! its bucket, a ring row fills one no real candle holds, without an open and close), resamples it,
//! and puts the exchange's own candle over every closed bucket it has. The chart orders its sources
//! the same way — ring, finer cached kinds, native kind, live — so wherever both have a bucket from
//! the same source they draw the same bar. Three differences, all of them on purpose:
//!
//! - the chart lets a finer kind take a whole bucket from the ring; here the two are joined by
//!   5-minute rows, so an hour half recorded and half only in the ring keeps the range of both;
//! - the chart paints a body for a ring bar by a guess (`orient_range_rows`); here its open and
//!   close stay unknown (`NaN`) and the bar is drawn without one until the top-up brings them;
//! - the chart corrects a native candle that was stored while it was still forming with the core's
//!   live history. There is none here, so such a candle — one that does not reach the prices the
//!   5-minute rows of its own bucket traded at — gives way to recorded ones, and is widened to what
//!   only the ring saw.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use super::candles::{ChartCandle, bucket_open_ms, deep_kind_min_for_tf, resample};
use super::kline_cache::{KIND_5M_MS, KlineCache, RING_5M_KIND};
use super::kline_fill::{self, FillWindow, holes_in, plan_fill};
use super::source::MarketDataSource;
use crate::session::CoreId;

/// The longest empty stretch, ms, that is still a market nobody traded in rather than bars that are
/// missing. The auto figures draw the line here too (`auto_figures::coverage`, which says why an
/// hour).
pub const QUIET_MS: i64 = 3_600_000;

/// How far back the trade ring is folded at most, ms: the restart gap the recorder's own first pass
/// reaches over.
const LIVE_REACH_MS: i64 = 24 * 3_600_000;

/// The 5-minute base of a market, assembled into `out` from the cache's two kinds: `real`, the
/// real candles (kind 5), and `ring`, the core's ring rows ([`RING_5M_KIND`]) — the first step of
/// every bar assembly over them.
///
/// - A real candle is taken as it is, when every price of it is a positive finite number and
///   `high >= low`; a broken one is dropped and does not hold its bucket.
/// - A ring row fills only a 5-minute bucket no real candle holds, and comes out with an UNKNOWN
///   open and close (`NaN`), its high, low and volumes kept — by its source, whatever its shape. A
///   ring row whose high or low is unreadable is dropped.
///
/// `out` is in ascending open time, each bucket once (both kinds key their rows by open time, so
/// neither repeats one), whatever order the two inputs come in. Cost O((r + g) log(r + g)), and
/// linear when both are already sorted, as the cache returns them.
pub fn with_ring_rows(real: &[ChartCandle], ring: &[ChartCandle], out: &mut Vec<ChartCandle>) {
    out.clear();
    let price = |v: f32| v.is_finite() && v > 0.0;
    let bucket = |b: &ChartCandle| (b.t_open_ms as i64).div_euclid(KIND_5M_MS);
    out.extend(real.iter().copied().filter(|b| {
        b.t_open_ms.is_finite()
            && [b.open, b.high, b.low, b.close].into_iter().all(price)
            && b.high >= b.low
    }));
    let mut held: Vec<i64> = out.iter().map(bucket).collect();
    held.sort_unstable();
    let before = out.len();
    out.extend(
        ring.iter()
            .filter(|b| b.t_open_ms.is_finite() && price(b.high) && price(b.low) && b.high >= b.low)
            .filter(|b| held.binary_search(&bucket(b)).is_err())
            .map(|b| ChartCandle {
                open: f32::NAN,
                close: f32::NAN,
                ..*b
            }),
    );
    if out.len() > before || !out.is_sorted_by(|a, b| a.t_open_ms <= b.t_open_ms) {
        out.sort_by(|a, b| a.t_open_ms.total_cmp(&b.t_open_ms));
    }
}

/// The exchange's own candles of one timeframe, as the cache keeps them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativeRows {
    /// Bar length in minutes, which is also the cache's kind.
    pub kind_min: u32,
    pub rows: Vec<ChartCandle>,
}

/// One market's stored rows over one window, by source.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MarketRows {
    /// Real 5-minute candles.
    pub real: Vec<ChartCandle>,
    /// Rows of the core's 5-minute ring: high and low only.
    pub ring: Vec<ChartCandle>,
    pub native: Vec<NativeRows>,
}

/// What the rings in memory hold of one market's newest minutes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LiveRows {
    /// The core's 5-minute ring, in the cache's own form.
    pub ring: Vec<ChartCandle>,
    /// 5-minute candles folded from the retained trades, the forming one last.
    pub trades: Vec<ChartCandle>,
}

impl MarketRows {
    /// Read `market`'s rows with an open time in `[from_ms, to_ms]`, and its own candles of each
    /// kind in `native_kinds`. Blocks on the cache's worker: never on the UI thread.
    ///
    /// Returns:
    ///     `None` when a read did not happen, as opposed to an empty answer — half a base would
    ///     state less history than the market has.
    pub fn read(
        cache: &KlineCache,
        exchange: &str,
        market: &str,
        native_kinds: &[u32],
        from_ms: i64,
        to_ms: i64,
    ) -> Option<Self> {
        let kind = |kind_min| cache.read_range(exchange, market, kind_min, from_ms, to_ms);
        Some(Self {
            real: kind(5)?,
            ring: kind(RING_5M_KIND)?,
            native: native_kinds
                .iter()
                .map(|&kind_min| {
                    Some(NativeRows {
                        kind_min,
                        rows: kind(kind_min)?,
                    })
                })
                .collect::<Option<_>>()?,
        })
    }

    /// Put the rings' rows behind the stored ones: a stored row keeps its bucket.
    pub fn add_live(&mut self, live: LiveRows) {
        let join = |stored: &mut Vec<ChartCandle>, live: Vec<ChartCandle>| {
            let held: std::collections::HashSet<i64> =
                stored.iter().map(|b| b.t_open_ms as i64).collect();
            stored.extend(
                live.into_iter()
                    .filter(|b| !held.contains(&(b.t_open_ms as i64))),
            );
            stored.sort_by(|a, b| a.t_open_ms.total_cmp(&b.t_open_ms));
        };
        join(&mut self.real, live.trades);
        join(&mut self.ring, live.ring);
    }

    /// The market's 5-minute base ([`with_ring_rows`]).
    pub fn base(&self) -> Vec<ChartCandle> {
        let mut out = Vec::new();
        with_ring_rows(&self.real, &self.ring, &mut out);
        out
    }

    /// The exchange's own candles of `tf_ms`; none for a timeframe that was not read.
    fn native_of(&self, tf_ms: i64) -> &[ChartCandle] {
        self.native
            .iter()
            .find(|n| i64::from(n.kind_min) * 60_000 == tf_ms)
            .map_or(&[], |n| &n.rows)
    }

    /// The bars of `tf_ms`, a multiple of five minutes, from the bucket `from_ms` is in up to the
    /// one still forming at `now_ms` (module doc), over the 5-minute `base` of these rows.
    pub fn bars(&self, base: &[ChartCandle], tf_ms: i64, from_ms: i64, now_ms: i64) -> MiniBars {
        MiniBars::new(self.assemble(base, tf_ms, from_ms, now_ms))
    }

    fn assemble(
        &self,
        base: &[ChartCandle],
        tf_ms: i64,
        from_ms: i64,
        now_ms: i64,
    ) -> Vec<ChartCandle> {
        let mut bars = Vec::new();
        resample(base, tf_ms, &mut bars);
        let made = bars.len();
        for own in self.native_of(tf_ms) {
            if own.t_open_ms + tf_ms as f64 > now_ms as f64 {
                continue;
            }
            match bars[..made].binary_search_by(|b| b.t_open_ms.total_cmp(&own.t_open_ms)) {
                Ok(at) => bars[at] = settled(own, &bars[at]),
                Err(_) => bars.push(*own),
            }
        }
        bars.sort_by(|a, b| a.t_open_ms.total_cmp(&b.t_open_ms));
        let from = bucket_open_ms(from_ms as f64, tf_ms);
        bars.retain(|b| b.t_open_ms >= from && b.t_open_ms <= now_ms as f64);
        bars
    }

    /// What a top-up has to bring for the bars of `tf_ms` in `[from_ms, now_ms)` to be real
    /// candles: at most one window per kind, in the terms of the chart's service. `base` is the
    /// 5-minute base of these rows.
    ///
    /// Missing are buckets with no bar, and buckets whose open or close only the ring stands for.
    /// Two kinds of empty stretch are not: one of up to an hour, which is a market nobody traded in
    /// while the bars around it are there, and the stretch after the newest bar of any source,
    /// which the terminal is receiving right now. A market nothing is known of is missing whole.
    pub fn missing(
        &self,
        base: &[ChartCandle],
        tf_ms: i64,
        from_ms: i64,
        now_ms: i64,
    ) -> Vec<FillWindow> {
        let kind_min = deep_kind_min_for_tf(u32::try_from(tf_ms / 60_000).unwrap_or(5));
        let kind_ms = i64::from(kind_min) * 60_000;
        let bars = self.assemble(base, kind_ms, from_ms, now_ms);
        let own = self.native_of(kind_ms);
        let whole = |b: &ChartCandle| {
            has_open_and_close(b)
                && (own.iter().any(|n| n.t_open_ms == b.t_open_ms)
                    || !holds_a_hole(base, b.t_open_ms, kind_ms, now_ms))
        };
        let settled: Vec<(ChartCandle, f32)> = bars
            .iter()
            .filter(|b| whole(b))
            .map(|b| (*b, kind_ms as f32))
            .collect();
        let end = bars
            .last()
            .map_or(now_ms, |b| (b.t_open_ms as i64 + kind_ms).min(now_ms));
        let mut holes = holes_in(&settled, kind_ms, from_ms, end);
        holes.retain(|&(from, to)| {
            to - from > QUIET_MS
                || bars
                    .iter()
                    .any(|b| (b.t_open_ms as i64) < to && b.t_open_ms as i64 + kind_ms > from)
        });
        plan_fill(&holes, kind_min, kind_ms, now_ms)
    }
}

/// The bar of a closed bucket that has both the exchange's candle and the terminal's own rows.
///
/// The exchange's, unless the bucket traded outside it: such a candle was stored before the bucket
/// ended. The recorded bar then takes its place where it knows its own open and close; where it is
/// only a range, the candle is widened to it — its body is of the bucket's first part, its extremes
/// are the bucket's.
fn settled(own: &ChartCandle, recorded: &ChartCandle) -> ChartCandle {
    if recorded.high <= own.high && recorded.low >= own.low {
        *own
    } else if has_open_and_close(recorded) {
        *recorded
    } else {
        ChartCandle {
            high: own.high.max(recorded.high),
            low: own.low.min(recorded.low),
            ..*own
        }
    }
}

/// Whether a bar carries more than a range.
fn has_open_and_close(b: &ChartCandle) -> bool {
    b.open.is_finite() && b.close.is_finite()
}

/// Whether the 5-minute `base` leaves a stretch longer than [`QUIET_MS`] empty inside the bucket of
/// `len_ms` opening at `open_ms`, as far as that bucket has come by `now_ms`.
fn holds_a_hole(base: &[ChartCandle], open_ms: f64, len_ms: i64, now_ms: i64) -> bool {
    let end = (open_ms + len_ms as f64).min(now_ms as f64);
    let start = base.partition_point(|b| b.t_open_ms < open_ms);
    let mut covered = open_ms;
    for b in base[start..].iter().take_while(|b| b.t_open_ms < end) {
        if b.t_open_ms - covered > QUIET_MS as f64 {
            return true;
        }
        covered = b.t_open_ms + KIND_5M_MS as f64;
    }
    end - covered > QUIET_MS as f64
}

/// The price a bar left the market at: its close when known, or the middle of its range — a ring
/// bar's placeholder close is its low and its open its high, and either would misstate a change
/// measured from it. `None` for a bar without a usable price.
pub fn price_of(bar: &ChartCandle) -> Option<f64> {
    let usable = |price: f64| (price.is_finite() && price > 0.0).then_some(price);
    usable(f64::from(bar.close))
        .or_else(|| usable((f64::from(bar.high) + f64::from(bar.low)) / 2.0))
}

/// The price a market stood at `at_ms`, from its 5-minute `base`: that of the last bar that had
/// closed by then ([`price_of`]).
///
/// `None` when that bar is more than an hour older than the moment asked about.
pub fn price_at(base: &[ChartCandle], at_ms: i64) -> Option<f64> {
    let closed = base.partition_point(|b| b.t_open_ms as i64 + KIND_5M_MS <= at_ms);
    let bar = base[..closed].last()?;
    if at_ms - (bar.t_open_ms as i64 + KIND_5M_MS) > QUIET_MS {
        return None;
    }
    price_of(bar)
}

/// Bars of one timeframe, ascending, the last one still forming, with a number that changes when
/// any of them does.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MiniBars {
    pub bars: Arc<[ChartCandle]>,
    /// Equal numbers mean equal bars, so a holder that has drawn this one has nothing to redraw.
    pub revision: u64,
}

impl MiniBars {
    fn new(bars: Vec<ChartCandle>) -> Self {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for b in &bars {
            b.t_open_ms.to_bits().hash(&mut hasher);
            for v in [b.open, b.high, b.low, b.close, b.quote_volume] {
                v.to_bits().hash(&mut hasher);
            }
        }
        Self {
            revision: hasher.finish(),
            bars: bars.into(),
        }
    }

    /// These bars with the market trading at `price` at `now_ms`: the forming bar reaches it, or a
    /// new one opens there when its bucket has ended.
    ///
    /// Only the last bar moves, and only by what it is told — a trade between two calls that ran
    /// further than either is seen when the bars are next read. A price that is not one, and a
    /// moment before the last bar, change nothing.
    pub fn with_price(&self, price: f32, tf_ms: i64, now_ms: i64) -> Self {
        let Some(last) = self.bars.last().copied() else {
            return self.clone();
        };
        let open_ms = bucket_open_ms(now_ms as f64, tf_ms);
        if !(price.is_finite() && price > 0.0) || open_ms < last.t_open_ms {
            return self.clone();
        }
        let mut bars = self.bars.to_vec();
        if open_ms > last.t_open_ms {
            bars.push(ChartCandle {
                t_open_ms: open_ms,
                open: price,
                high: price,
                low: price,
                close: price,
                volume: 0.0,
                quote_volume: 0.0,
            });
        } else if let Some(bar) = bars.last_mut() {
            bar.high = bar.high.max(price);
            bar.low = bar.low.min(price);
            // A bar nobody saw the open of keeps no body: its close alone says nothing.
            if bar.open.is_finite() {
                bar.close = price;
            }
        }
        Self::new(bars)
    }
}

impl MarketDataSource {
    /// The newest 5-minute rows of `market` that are in memory: the core's ring whole, and the
    /// retained trades folded from the bucket `from_ms` is in, at most a day back. Empty where the
    /// market has no live tape. Reads retained rings only; walks every trade since `from_ms`, so it
    /// belongs off the UI thread.
    pub fn live_rows(&self, core: CoreId, market: &str, from_ms: i64, now_ms: i64) -> LiveRows {
        let readers = self
            .provider_of_market(core, market)
            .and_then(|provider| self.core_client(provider))
            .and_then(|client| client.snapshot_versioned())
            .and_then(|snapshot| snapshot.market_history_readers(market));
        let Some(readers) = readers else {
            return LiveRows::default();
        };
        let forming = now_ms.div_euclid(KIND_5M_MS) * KIND_5M_MS;
        let ring = readers
            .candles_5m
            .as_ref()
            .map_or_else(Vec::new, |ring| super::source::ring_rows(ring, forming));
        let mut trades = Vec::new();
        if let Some(reader) = readers.futures_trades.or(readers.spot_trades) {
            let from = (from_ms.div_euclid(KIND_5M_MS) * KIND_5M_MS).max(forming - LIVE_REACH_MS);
            let mut oldest = Vec::new();
            reader.copy_from_cursor(reader.cursor_from_oldest(), 1, &mut oldest);
            // A bucket the ring starts inside of is a bar of its own second half; the forming one is
            // still worth its newest part.
            let from = oldest.first().map_or(from, |row| {
                from.max(
                    moon_market_record::candles::first_full_bucket_ms(
                        row.unix_millis() as f64,
                        KIND_5M_MS,
                    )
                    .min(forming),
                )
            });
            let cursor =
                reader.cursor_at_or_after_time(moonproto::MoonTime::from_unix_millis(from));
            reader.scan_from_cursor(cursor, reader.capacity(), (), |(), row| {
                if row.unix_millis() >= from {
                    super::source::aggregate_recorder_trade(row, KIND_5M_MS, &mut trades);
                }
            });
        }
        LiveRows { ring, trades }
    }
}

/// What came of handing missing stretches to the top-up service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TopUp {
    /// Requests queued by this call.
    pub queued: usize,
    /// Every stretch has its answer, bars or none. Until then the caller hands them over again now
    /// and then: the service takes what it had no room for or gave up on, and nothing twice.
    pub settled: bool,
}

/// Hand `windows` of one market to the top-up service the charts use.
///
/// The service asks each stretch of a market once per run of the terminal, whoever wants it, and
/// stores the answer in `cache`; [`kline_fill::shared`]'s landing counter of the market says when
/// to read again. The bench has no network, so nothing is asked there.
///
/// Args:
///     exchange: The cache's exchange key, whose platform code names the venue to ask.
pub fn request_missing(
    cache: &KlineCache,
    exchange: &str,
    market: &str,
    windows: &[FillWindow],
) -> TopUp {
    let venue = exchange
        .split(':')
        .next()
        .and_then(|code| code.parse().ok())
        .and_then(crate::venue::venue);
    let mut out = TopUp {
        queued: 0,
        settled: true,
    };
    let Some(venue) = venue.filter(|_| crate::fixture::active().is_none()) else {
        return out;
    };
    let service = kline_fill::shared();
    for &window in windows {
        out.queued += service.request(cache, exchange, venue, market, window);
        out.settled &= service.settled(exchange, venue, market, window);
    }
    out
}

#[cfg(test)]
mod tests;
