//! One market's bars for a small chart, from what the terminal already holds.
//!
//! A mini chart (the Screener's Levels grid) needs the last thousand bars of one timeframe and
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
//!   stored yet and the bar still forming;
//! - [`MarketDataSource::live_minutes`]: the same for one-minute bars, which nothing can be made of
//!   but trades: memory holds hours of them, and the cache only the minutes a chart or a top-up
//!   stored ([`MarketRows::add_minutes`]).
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

use moon_market_record::candles::first_full_bucket_ms;
use moonproto::state::{SeqRingReader, SeqRingTimedRow, TradeHistoryRow};

use super::candles::{ChartCandle, bucket_open_ms, deep_kind_min_for_tf, resample};
use super::kline_cache::{KIND_5M_MS, KlineCache, RING_5M_KIND};
use super::kline_fill::{self, FillWindow, holes_in, plan_fill, windows_of};
use super::source::{MarketDataSource, aggregate_recorder_trade};
use super::trade_replay::venue_caps::{KlineRoute, kline_route};
use crate::automation::candles::venue_of_key;
use crate::session::CoreId;

mod minutes;

use minutes::MINUTE_MS;

pub use minutes::LiveMinutes;

/// The longest empty stretch, ms, that is still a market nobody traded in rather than bars that are
/// missing. The auto figures draw the line here too (`auto_figures::coverage`, which says why an
/// hour).
pub const QUIET_MS: i64 = 3_600_000;

/// How far back the trade ring is folded at most, ms: the restart gap the recorder's own first pass
/// reaches over.
const LIVE_REACH_MS: i64 = 24 * 3_600_000;

/// The IP weight a minute that background top-ups spend on one host at most ([`pause_after`]): less
/// than half of the smallest budget the request gate plans with (75 % of Hyperliquid's 1 200), so a
/// chart opened meanwhile finds some left and does not wait for a minute to pass. Beside a core the
/// gate itself lets less through.
const BACKGROUND_WEIGHT_PER_MIN: u32 = 400;

/// Of a host that counts requests and not weight, background top-ups take one page in so many.
const BACKGROUND_PAGE_SHARE: i64 = 2;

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
    /// Read `market`'s 5-minute rows with an open time in `[from_ms, to_ms]`, and its own candles of
    /// each kind in `native`, each from a time of its own: a thousand 4-hour bars are half a year,
    /// and the minutes of half a year are nobody's. Blocks on the cache's worker: never on the UI
    /// thread.
    ///
    /// Returns:
    ///     `None` when a read did not happen, as opposed to an empty answer — half a base would
    ///     state less history than the market has.
    pub fn read(
        cache: &KlineCache,
        exchange: &str,
        market: &str,
        native: &[(u32, i64)],
        from_ms: i64,
        to_ms: i64,
    ) -> Option<Self> {
        let kind = |kind_min, from| cache.read_range(exchange, market, kind_min, from, to_ms);
        Some(Self {
            real: kind(5, from_ms)?,
            ring: kind(RING_5M_KIND, from_ms)?,
            native: native
                .iter()
                .map(|&(kind_min, from)| {
                    Some(NativeRows {
                        kind_min,
                        rows: kind(kind_min, from)?,
                    })
                })
                .collect::<Option<_>>()?,
        })
    }

    /// Put the minutes in memory beside the stored ones ([`LiveMinutes::over`]). From here on the
    /// one-minute rows hold the forming minute too.
    pub fn add_minutes(&mut self, live: LiveMinutes, now_ms: i64) {
        if let Some(rows) = self.minutes_mut() {
            *rows = live.over(rows, now_ms);
        }
    }

    /// Give the minutes whose open and close memory has let go of since back to them, from the same
    /// market's minutes as they were `held` before.
    ///
    /// A trade that falls out of its ring leaves only its part of a range behind, so a minute drawn
    /// as a candle would lose its body for no reason the trader can see.
    pub fn keep_minutes(&mut self, held: &[ChartCandle]) {
        let Some(rows) = self.minutes_mut() else {
            return;
        };
        join(rows, held.iter(), |held, now| {
            match has_open_and_close(now) || !has_open_and_close(held) {
                true => *now,
                false => *held,
            }
        });
    }

    /// The one-minute rows, where they were read.
    fn minutes_mut(&mut self) -> Option<&mut Vec<ChartCandle>> {
        let minutes = self.native.iter_mut().find(|n| n.kind_min == 1)?;
        Some(&mut minutes.rows)
    }

    /// Put the rings' rows behind the stored ones: a stored row keeps its bucket.
    pub fn add_live(&mut self, live: LiveRows) {
        join(&mut self.real, live.trades.iter(), |_, stored| *stored);
        join(&mut self.ring, live.ring.iter(), |_, stored| *stored);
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

    /// The bars of `tf_ms`, a minute or a multiple of five, from the bucket `from_ms` is in up to the
    /// one still forming at `now_ms` (module doc), over the 5-minute `base` of these rows. Minutes
    /// are the ones [`Self::add_minutes`] put together: nothing is made of the base.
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
        let own = self.native_of(tf_ms);
        if tf_ms < KIND_5M_MS {
            bars.extend_from_slice(own);
        } else {
            resample(base, tf_ms, &mut bars);
            let closed = |b: &&ChartCandle| b.t_open_ms + tf_ms as f64 <= now_ms as f64;
            join(&mut bars, own.iter().filter(closed), settled);
        }
        let from = bucket_open_ms(from_ms as f64, tf_ms);
        bars.retain(|b| b.t_open_ms >= from && b.t_open_ms <= now_ms as f64);
        bars
    }

    /// What a top-up has to bring for the bars of `tf_ms` in `[from_ms, now_ms)` to be all there, as
    /// `need` has it: at most one window per kind, in the terms of the chart's service. `base` is
    /// the 5-minute base of these rows.
    ///
    /// Missing are buckets with no bar and, where candles are needed, buckets whose open or close
    /// nothing knows. Two kinds of empty stretch are not: one of up to an hour, which is a market
    /// nobody traded in while the bars around it are there — unless a 5-minute row inside it says
    /// that somebody did, which only minutes can miss — and the stretch after the newest bar of any
    /// source, which the terminal is receiving right now. A market nothing is known of is missing
    /// whole.
    pub fn missing(
        &self,
        base: &[ChartCandle],
        tf_ms: i64,
        from_ms: i64,
        now_ms: i64,
        need: Need,
    ) -> Vec<FillWindow> {
        let kind_min = deep_kind_min_for_tf(u32::try_from(tf_ms / 60_000).unwrap_or(5));
        let kind_ms = i64::from(kind_min) * 60_000;
        let bars = self.assemble(base, kind_ms, from_ms, now_ms);
        let own = self.native_of(kind_ms);
        let is_own = |b: &ChartCandle| {
            own.binary_search_by(|n| n.t_open_ms.total_cmp(&b.t_open_ms))
                .is_ok()
        };
        let whole = |b: &ChartCandle| {
            (need == Need::Ranges || has_open_and_close(b))
                && (is_own(b) || !holds_a_hole(base, b.t_open_ms, kind_ms, now_ms))
        };
        let settled: Vec<(ChartCandle, f32)> = bars
            .iter()
            .filter(|b| whole(b))
            .map(|b| (*b, kind_ms as f32))
            .collect();
        let ends = |rows: &[ChartCandle], len| rows.last().map(|b| b.t_open_ms as i64 + len);
        let end = ends(&bars, kind_ms)
            .max(ends(base, KIND_5M_MS))
            .map_or(now_ms, |end| end.min(now_ms));
        let mut holes = holes_in(&settled, kind_ms, from_ms, end);
        holes.retain(|&(from, to)| {
            to - from > QUIET_MS
                || traded_in(base, from, to)
                || bars
                    .iter()
                    .any(|b| (b.t_open_ms as i64) < to && b.t_open_ms as i64 + kind_ms > from)
        });
        if kind_ms >= KIND_5M_MS {
            return plan_fill(&holes, kind_min, kind_ms, now_ms);
        }
        // With the minute on each side of a hole: the one the terminal stopped receiving in and the
        // one it began in are bars of their own halves.
        let parts: Vec<_> = holes
            .iter()
            .map(|(from, to)| (kind_min, from - kind_ms, to + kind_ms))
            .collect();
        windows_of(&parts, kind_ms, now_ms)
    }
}

/// What a bar has to say for its bucket not to be missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// A whole candle: what is drawn.
    Candles,
    /// Its high and low: what levels are looked for in.
    Ranges,
}

/// Put `rows` among the ascending `bars`; `both` says what stands in a bucket they share, from the
/// row and the bar already there.
fn join<'a>(
    bars: &mut Vec<ChartCandle>,
    rows: impl Iterator<Item = &'a ChartCandle>,
    both: impl Fn(&ChartCandle, &ChartCandle) -> ChartCandle,
) {
    let there = bars.len();
    for row in rows {
        match bars[..there].binary_search_by(|b| b.t_open_ms.total_cmp(&row.t_open_ms)) {
            Ok(at) => bars[at] = both(row, &bars[at]),
            Err(_) => bars.push(*row),
        }
    }
    bars.sort_by(|a, b| a.t_open_ms.total_cmp(&b.t_open_ms));
}

/// Whether the 5-minute `base` has a row whose whole five minutes lie in `[from_ms, to_ms)`.
fn traded_in(base: &[ChartCandle], from_ms: i64, to_ms: i64) -> bool {
    let next = base.partition_point(|b| (b.t_open_ms as i64) < from_ms);
    base.get(next)
        .is_some_and(|b| b.t_open_ms as i64 + KIND_5M_MS <= to_ms)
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
        let Some(readers) = self.live_readers(core, market) else {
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
            // A bucket the ring starts inside of is a bar of its own second half; the forming one is
            // still worth its newest part.
            let from = oldest_ms(&reader).map_or(from, |oldest| {
                from.max(first_full_bucket_ms(oldest as f64, KIND_5M_MS).min(forming))
            });
            each_trade(&reader, from, |row| {
                aggregate_recorder_trade(row, KIND_5M_MS, &mut trades);
            });
        }
        LiveRows { ring, trades }
    }

    /// The retained rings of `market`, through the provider of its data.
    pub(super) fn live_readers(
        &self,
        core: CoreId,
        market: &str,
    ) -> Option<moonproto::state::MarketHistoryReaders> {
        let provider = self.provider_of_market(core, market)?;
        let snapshot = self.core_client(provider)?.snapshot_versioned()?;
        snapshot.market_history_readers(market)
    }
}

/// The time of the oldest row a ring still holds.
fn oldest_ms<R: SeqRingTimedRow>(reader: &SeqRingReader<R>) -> Option<i64> {
    let mut oldest = Vec::new();
    reader.copy_from_cursor(reader.cursor_from_oldest(), 1, &mut oldest);
    oldest.first().map(SeqRingTimedRow::seq_ring_time_ms)
}

/// Hand every retained trade from `from_ms` on to `take`, in the order the ring has them. Runs under
/// the ring's read lock.
fn each_trade(
    reader: &SeqRingReader<TradeHistoryRow>,
    from_ms: i64,
    mut take: impl FnMut(&TradeHistoryRow),
) {
    let from = reader.cursor_at_or_after_time(moonproto::MoonTime::from_unix_millis(from_ms));
    reader.scan_from_cursor(from, reader.capacity(), (), |(), row| {
        if row.unix_millis() >= from_ms {
            take(row);
        }
    });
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
///     priority: Whether the user waits for these bars.
pub fn request_missing(
    cache: &KlineCache,
    exchange: &str,
    market: &str,
    windows: &[FillWindow],
    priority: kline_fill::Priority,
) -> TopUp {
    let mut out = TopUp {
        queued: 0,
        settled: true,
    };
    let Some(venue) = venue_of_key(exchange).filter(|_| crate::fixture::active().is_none()) else {
        return out;
    };
    let service = kline_fill::shared();
    for &window in windows {
        out.queued += service.request(cache, exchange, venue, market, window, priority);
        out.settled &= service.settled(exchange, venue, market, window);
    }
    out
}

/// Whether the service has nothing more to bring for `window` of a market: it is answered, or the
/// exchange serves none of it. What is still missing in it then does not exist.
pub fn is_answered(exchange: &str, market: &str, window: FillWindow) -> bool {
    venue_of_key(exchange)
        .filter(|_| crate::fixture::active().is_none())
        .is_none_or(|venue| kline_fill::shared().settled(exchange, venue, market, window))
}

/// The candle route determines both the host queue and the delay between top-ups.
pub fn background_route(exchange: &str) -> Option<KlineRoute> {
    venue_of_key(exchange).and_then(kline_route)
}

/// How long background work waits after asking for `window` before it asks for the next one, ms: as
/// long as the window's pages take of the share of the host's budget that is not the charts'.
pub fn pause_after(exchange: &str, window: FillWindow) -> i64 {
    let Some(route) = background_route(exchange) else {
        return 0;
    };
    let bars = (window.to_ms - window.from_ms) / (i64::from(window.kind_min.max(1)) * MINUTE_MS);
    let (bars, page) = (bars.max(0) as usize, route.page_bars(window.kind_min));
    let paced_ms = route.page_interval().as_millis() as i64 * BACKGROUND_PAGE_SHARE;
    let pause_of = |rows: usize| {
        let weighed_ms = route.weight_of(rows) * 60_000 / BACKGROUND_WEIGHT_PER_MIN;
        i64::from(weighed_ms).max(paced_ms)
    };
    let rest = match bars % page {
        0 => 0,
        rows => pause_of(rows),
    };
    (bars / page) as i64 * pause_of(page) + rest
}

#[cfg(test)]
mod tests;
