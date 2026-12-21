//! The background half of the auto figures: one pane's rows whose key moved, turned into detector
//! outcomes. Runs on the GPUI background executor, never on the UI thread — the cache read waits
//! on the kline-cache worker, and a resample of two weeks of 5-minute bars is real work.
//!
//! ## Where a row's bars come from
//!
//! `moon_chart::auto_figures::tf::bar_source` decides, with one input adjusted here: while the
//! chart's series is still the core's range-only ring and deep history has not arrived, a chart
//! whose tail the cache can take counts as covering nothing (see `run_rows`). Every source is one
//! the terminal already holds. The chart's own closed candles (snapshotted by the
//! panel), or the local kline cache — the 5-minute rows the background recorder keeps for every
//! market, the daily rows, and the 1-minute rows a market has where its chart was shown on 1 minute
//! (for a 1-minute row on a coarser chart). NOTHING here asks a core for history: a second candle kind makes the
//! core fetch klines from the exchange, and that is how a user's core got API-banned once.
//!
//! The 5-minute cache is written by a recorder on its own cycle, so its newest rows can lag the
//! chart. When the chart's timeframe divides five minutes its closed bars are folded to 5-minute
//! bars and appended AFTER the cache's last row — the cache wins wherever both have a bar, the
//! chart only fills the tail the recorder has not written yet. Right after a bucket of the row's
//! timeframe closes, the cache may still hold only part of it; that newest bucket is then left out
//! and the outcome marked lagging, so the panel rechecks it on a bounded timer instead of keeping a
//! bar with a wrong high and low until the next one closes ([`LAG_CAP_MS`]).
//!
//! A market with no cache address at all gets a definitive empty answer for its cache rows
//! ([`without_cache`]), which is never retried; only a read that did not happen is.
//!
//! ## Rows read from daily bars
//!
//! A month's, a year's or all history's high and low (`DetectorParams::reads_day_so_far`) always
//! reads the cache, whatever the chart shows, through the screener's own assembly ([`day_bars`]):
//! whole days of the 5-minute rows, the daily candles before them, today so far last. Its key moves
//! with every closed 5-minute bar. Such a row is the one thing here that asks for history: the days
//! its market's cache lacks, from the VENUE's public klines through the charts' shared top-up service
//! (`super::daily`) — never the core — each stretch once per run of the terminal. What lands is read
//! at the row's next key, five minutes later at most.
//!
//! ## The core's ring beside the 5-minute cache
//!
//! The cache keeps the core's own 5-minute ring under a kind of its own
//! (`moon_core::market::kline_cache::RING_5M_KIND`), stored by the recorder on every connect: the
//! only record of the hours the core ran and the terminal did not. A 5-minute cache read takes it
//! beside kind 5 and assembles the two (`moon_chart::auto_figures::with_ring_rows`): a real
//! candle wins its bucket, and a ring row fills a bucket none holds as a bar with an UNKNOWN open
//! and close — marked by the kind it came from, never by its shape. Its high and low still make
//! pivots, levels and profiles; no break, event, body or pole reads a close it does not have. The
//! read fails, and the row is retried, when either kind's read did not happen. The chart's own
//! series never reads the ring kind; its candles that ARE the core's ring — the series a market
//! opens on, until deep history replaces it — arrive marked with an unknown open and close by the
//! history layer (`super::mark_range_only`), the same mark the cache gives the ring kind.
//!
//! ## The recompute key
//!
//! [`RowKey`] is everything a row's answer depends on: its detector parameters, its resolved
//! timeframe, the open time of the last CLOSED bar of that timeframe, whether the chart had
//! candles at all, and whether its series has deep history yet — which normally turns true once,
//! when the exchange's candles replace the core's range-only ring the chart opened on, so a row
//! that read the ring reads the real closes. Its time part changes only when a bar of the row's own
//! timeframe closes, so an H4 row runs six times a day whatever the chart does in between. Price
//! ticks, the mouse, a pan and a zoom of a `Fixed` row are deliberately not in it.

use std::sync::Arc;

use moon_chart::auto_figures::coverage::bars_to_search;
use moon_chart::auto_figures::events;
use moon_chart::auto_figures::history::needed_since_listing;
use moon_chart::auto_figures::scan::{NativeBars, assemble_bars, closed_5m_rows};
use moon_chart::auto_figures::tf::{self, BarSource};
use moon_chart::auto_figures::{self, DetectCtx, Found};
use moon_core::config::auto_figures::{DetectorParams, TfId};
use moon_core::market::ChartCandle;
use moon_core::market::candles::resample;
use moon_core::market::kline_cache::{KIND_5M_MS, KlineCache, RING_5M_KIND};

pub(crate) mod diag;

/// How long after a bar's close the row waits before treating it as closed, ms.
///
/// The bar's last trades are still in flight when the clock crosses the boundary — the core's
/// candle event and the recorder's write both land a moment later. Two seconds of a five-minute
/// bar is nothing to a reader, and it spares recomputing on a bar that is still being finished.
pub(crate) const SETTLE_MS: i64 = 2_000;

/// Open time of the last bar of `tf` that has closed and settled by `now_ms`.
pub(crate) fn last_closed_open_ms(now_ms: f64, tf: TfId) -> i64 {
    let tf_ms = tf.ms();
    let settled = now_ms as i64 - SETTLE_MS;
    settled.div_euclid(tf_ms) * tf_ms - tf_ms
}

/// The moment [`last_closed_open_ms`] next moves for `tf`, Unix ms: when the bar forming at
/// `now_ms` has closed and settled.
pub(crate) fn next_key_change_ms(now_ms: f64, tf: TfId) -> i64 {
    last_closed_open_ms(now_ms, tf) + 2 * tf.ms() + SETTLE_MS
}

/// Everything one row's detector answer depends on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RowKey {
    pub detector: DetectorParams,
    /// The resolved timeframe, already brought within the detector's bounds (`tf_for`).
    pub tf: TfId,
    /// Open time of the last closed bar of `tf` — of five minutes for a row that reads today so far
    /// (`DetectorParams::reads_day_so_far`), whose answer moves with every closed 5-minute bar.
    pub last_closed_ms: i64,
    /// Whether the chart held candles of its own when the key was taken. A chart opened before
    /// its history arrived recomputes once when it does, instead of keeping an answer computed on
    /// nothing until the next bar closes.
    pub chart_ready: bool,
    /// Whether the chart's series had CoinCard deep history when the key was taken
    /// (`ChartHistoryRead::deep_present`). A market opens on the core's range-only ring, whose
    /// candles the row reads without closes; when deep history replaces them this turns true and
    /// the row recomputes on real closes, instead of keeping the ring's answer until its next bar
    /// closes. A pan or a zoom does not move it.
    pub chart_deep_history: bool,
}

/// The timeframe a row's key moves on: five minutes for a row that reads today so far
/// (`DetectorParams::reads_day_so_far`), its own `tf` for every other.
pub(crate) fn key_tf(detector: &DetectorParams, tf: TfId) -> TfId {
    if detector.reads_day_so_far() {
        TfId::M5
    } else {
        tf
    }
}

impl RowKey {
    /// When the newest bar the key was taken for closed, Unix ms: where the row's bar events are
    /// marked on the time axis.
    pub(crate) fn closed_until_ms(&self) -> i64 {
        self.last_closed_ms + key_tf(&self.detector, self.tf).ms()
    }
}

/// Where the cache rows of one market are read from.
#[derive(Clone)]
pub(crate) struct CacheAddr {
    pub cache: KlineCache,
    pub exchange: String,
    pub market: String,
}

/// A source of cached bars, so the job can be tested without a database.
pub(crate) trait BarCache {
    /// Rows of `kind_min` with an open time in `[from_ms, to_ms]`; `None` when the read did not
    /// happen (worker busy or gone), as opposed to an empty answer.
    fn read(&self, kind_min: u32, from_ms: i64, to_ms: i64) -> Option<Vec<ChartCandle>>;

    /// Ask the venue for the closed days `days` lack from `from_ms` on, and say where the market's
    /// history begins when that is known (`super::daily`). A cache with no venue behind it — the
    /// tests' — asks nothing and knows nothing.
    fn days_from(&self, _days: &[ChartCandle], _from_ms: i64, _now_ms: i64) -> Option<f64> {
        None
    }
}

impl BarCache for CacheAddr {
    fn read(&self, kind_min: u32, from_ms: i64, to_ms: i64) -> Option<Vec<ChartCandle>> {
        self.cache
            .read_range(&self.exchange, &self.market, kind_min, from_ms, to_ms)
    }

    fn days_from(&self, days: &[ChartCandle], from_ms: i64, now_ms: i64) -> Option<f64> {
        super::daily::ask_missing(
            &self.cache,
            &self.exchange,
            &self.market,
            days,
            from_ms,
            now_ms,
        );
        let first = days.first().map(|b| b.t_open_ms);
        super::daily::listed_ms(&self.exchange, &self.market, first, from_ms)
    }
}

/// One pane's rows to recompute, with everything the background thread needs and nothing it may
/// not touch: plain values and a cache handle, no engine, no session.
pub(crate) struct PaneJob {
    /// `(row index, key)` of every row to run.
    pub rows: Vec<(usize, RowKey)>,
    /// The chart series' bar length, ms.
    pub chart_tf_ms: i64,
    /// The chart's closed candles of its own timeframe, oldest first.
    pub chart: Arc<[ChartCandle]>,
    /// The market's cache address, when the terminal has a cache and knows the exchange.
    pub cache: Option<CacheAddr>,
    /// The moment the keys were taken, Unix ms — the detectors' reference time.
    pub now_ms: f64,
    /// The market's exchange tick when the core has sent it — the floor of every row's tolerance
    /// (`moon_chart::auto_figures::DetectCtx::price_tick`). Read when the job is built, so a tick
    /// that arrives later takes effect on the row's next key change (its next bar close).
    pub price_tick: Option<f64>,
    /// Set when the auto-figure diagnostics channel follows this market: the job then writes what
    /// every row read and found ([`diag`]). `None` costs nothing.
    pub diag: Option<diag::JobDiag>,
}

/// How long past a bucket's close a resampled row keeps waiting for the 5-minute cache to fill
/// that bucket, ms.
///
/// The recorder writes on its own cycle, so right after an hour closes the cache can hold fewer
/// than twelve of its 5-minute rows; a bucket built from them has a wrong high and low, and as the
/// row's key does not move again until the NEXT hour, that wrong bar would stand for an hour.
/// Inside this window the incomplete newest bucket is left out and the row is marked
/// [`AutoRowOutcome::lagging`], which the panel rechecks on a bounded timer. Past it, a bucket
/// that is still short is taken as it is — an illiquid market may simply have no row for a quiet
/// five minutes, and waiting for it forever would be a loop with no exit.
pub(crate) const LAG_CAP_MS: i64 = 5 * 60_000;

/// What one row's run produced. Kept whole for the later stages: the popup reads
/// [`Self::short_history`], captions and hover read the touches, the timeframe and the break.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AutoRowOutcome {
    pub key: RowKey,
    /// Where the bars came from.
    pub source: BarSource,
    /// Closed bars the detector read — at most `needed`, whatever was fetched for the events.
    pub bars: usize,
    /// Bars it needs for a full answer (`DetectorParams::bars_needed`).
    pub needed: u32,
    /// Where price was at the newest bar read (`moon_chart::auto_figures::last_price`: its close,
    /// or the middle of its range for a ring bar without one) — the reference price when the chart
    /// has no last price yet.
    pub last_close: Option<f64>,
    /// The cache read this row depended on did not happen (worker busy or gone): transient, so the
    /// row is retried rather than trusted. A market with NO cache address is not this — that is a
    /// definitive "no cache" answer ([`without_cache`]).
    pub read_failed: bool,
    /// The newest closed bucket was left out because the 5-minute cache has not filled it yet
    /// (see [`LAG_CAP_MS`]). The answer is usable but not final for its key.
    pub lagging: bool,
    /// Every figure the detector found, before `take::select`.
    pub found: Vec<Found>,
    /// The newest closed bars of the row's timeframe, oldest first — as many as the row's events
    /// can look at ([`events_tail`]), taken from everything fetched rather than from the detector's
    /// own `needed` bars, which can be fewer (round prices need one). Best-effort: the source is
    /// chosen for the detector ([`plan_row`]), so a chart source shorter than the tail gives what
    /// it has, and the events read fewer bars back. The events pass runs on
    /// every price change and must not re-read the cache or re-resample for that; these few bars
    /// are all it needs.
    pub recent: Vec<ChartCandle>,
}

impl AutoRowOutcome {
    /// Whether the row ran on less history than it asks for — "not enough history" in the popup:
    /// short of `moon_chart::auto_figures::history::history_full` (90 % of `needed` bars for a
    /// row that samples its bars, all of them for a calendar row, a single turn's worth for levels
    /// that live until the first wick — the rule the screener's scan
    /// reads too), measured against the DETECTOR's need only (the events tail fetched beside it is
    /// not history the answer lacks).
    pub fn short_history(&self) -> bool {
        !moon_chart::auto_figures::history::history_full(self.bars, self.needed, &self.key.detector)
    }
}

/// The chart series as `bar_source` reads it: its bar length (`0` without candles) and the time it
/// covers, ms.
pub(crate) fn chart_extent(chart: &[ChartCandle], chart_tf_ms: i64) -> (i64, f64) {
    let tf = if chart.is_empty() { 0 } else { chart_tf_ms };
    let history = match (chart.first(), chart.last()) {
        (Some(first), Some(last)) if tf > 0 => last.t_open_ms + tf as f64 - first.t_open_ms,
        _ => 0.0,
    };
    (tf, history)
}

/// Where a row's bars come from, and how many its DETECTOR needs.
///
/// The source is chosen for the detector's `needed` alone, never for [`fetch_len`]: the events
/// tail is best-effort from whatever the chosen source gives — a cache read reaches back
/// `fetch_len` bars, a chart source hands over every bar of its series. Sizing the choice by the
/// tail sent every row that needs few bars (round prices, period levels, H1/H4 extremes, the
/// profile) past a chart that holds all they need, to the cache — and on a market with no cache
/// they drew nothing at all.
///
/// Args:
///     key: The row's recompute key.
///     chart_tf_ms: The chart series' bar length, ms (`chart_extent`).
///     chart_history_ms: Time the chart series covers, ms (`chart_extent`).
///     has_cache: Whether the market has a local kline cache — without one, a row the chart can
///         serve on its own timeframe keeps the chart rather than an empty cache answer.
pub(crate) fn plan_row(
    key: &RowKey,
    chart_tf_ms: i64,
    chart_history_ms: f64,
    has_cache: bool,
) -> (BarSource, u32) {
    let needed = key.detector.bars_needed(key.tf);
    // Today so far is folded from 5-minute rows, and the days before it come from the cache: the
    // chart's own daily series, if it is one, has neither.
    let source = match (key.detector.reads_day_so_far(), has_cache) {
        (true, true) => BarSource::CacheDaily,
        (true, false) => BarSource::Unavailable,
        (false, _) => tf::bar_source(key.tf, chart_tf_ms, chart_history_ms, needed, has_cache),
    };
    (source, needed)
}

/// Whether a source reads the local kline cache.
pub(crate) fn reads_cache(source: BarSource) -> bool {
    matches!(
        source,
        BarSource::Cache5m | BarSource::CacheDaily | BarSource::Cache1m
    )
}

/// The definitive answer for a row whose bars would come from the cache when the market has none
/// (no cache open, or no exchange key for it): no bars, nothing found, nothing to retry. The row
/// runs again only when its key moves.
pub(crate) fn without_cache(key: RowKey, source: BarSource, needed: u32) -> AutoRowOutcome {
    AutoRowOutcome {
        key,
        source,
        bars: 0,
        needed,
        last_close: None,
        read_failed: false,
        lagging: false,
        found: Vec::new(),
        recent: Vec::new(),
    }
}

/// Spare bars kept beyond what the events pass reads, so a few unusable bars (skipped by it, and
/// not counted) at the tail do not shorten what it can look back over.
const RECENT_SLACK: usize = 4;

/// How many of a row's newest closed bars its events need: everything `events::line_events`
/// reads under the row's policy — [`events::bars_read`]: the role-flip lookback, the false-break
/// window and the bars around them — plus [`RECENT_SLACK`].
///
/// Independent of the detector's `bars_needed` on purpose: a row of round prices needs one bar
/// for its lines and still has breakouts, bounces and role flips to show on them.
pub(crate) fn events_tail(detector: &DetectorParams) -> usize {
    events::bars_read(detector.broken_policy()).saturating_add(RECENT_SLACK)
}

/// How many closed bars a row fetches: the larger of the detector's `needed` and its
/// [`events_tail`].
pub(crate) fn fetch_len(detector: &DetectorParams, needed: u32) -> u32 {
    needed.max(u32::try_from(events_tail(detector)).unwrap_or(u32::MAX))
}

/// Run every row of `job`. Each cache kind is read at most once, wide enough for every row that
/// needs it.
///
/// Counters: `autofigures_detect` counts detector RUNS only — a row with no bars (unavailable,
/// failed read, no history) runs nothing and counts nothing; `autofigures_detect_us` is the whole
/// job's time, the shared cache reads included, recorded once per job.
pub(crate) fn run(job: &PaneJob, cache: Option<&dyn BarCache>) -> Vec<(usize, AutoRowOutcome)> {
    let timer = crate::diag::timer();
    let out = run_rows(job, cache);
    crate::diag::record_us(&crate::diag::AUTOFIGURES_DETECT_US, timer);
    out
}

/// [`run`] without the job-level stopwatch.
fn run_rows(job: &PaneJob, cache: Option<&dyn BarCache>) -> Vec<(usize, AutoRowOutcome)> {
    let (chart_tf_ms, chart_history_ms) = chart_extent(&job.chart, job.chart_tf_ms);
    // A chart series that is still the core's range-only ring — candles the history marked by
    // source, which reach this job with an unknown close (`super::mark_range_only`) — is worse
    // than the cache, which may have recorded those very hours with real candles and gives the
    // ring's rows the same unknown close anyway (AKEUSDT 21.11.2026: for a quarter of a second the
    // chart's ring drew a level the recorded candles did not have). So for a row whose key has no
    // deep history yet, such a series counts as covering nothing, and the row reads the cache with
    // the chart's newest bars appended (`with_chart_tail`) — but only on a chart whose bars the
    // tail can take (1 and 5 minutes); on a coarser chart the series' newest bars would be lost,
    // and it is read as it is. Once deep history arrives the key moves and the row reads the
    // chart's series again, whatever old ring buckets are still marked in it. Without a cache the
    // series is all there is. The cost: while the rule holds, a cache read that did not happen
    // retries the row instead of answering it from the ring.
    let ring_chart = cache.is_some()
        && job.chart_tf_ms > 0
        && KIND_5M_MS % job.chart_tf_ms == 0
        && job.chart.iter().any(|c| c.close.is_nan());
    let plans: Vec<_> = job
        .rows
        .iter()
        .map(|&(ix, key)| {
            let history_ms = if ring_chart && !key.chart_deep_history {
                0.0
            } else {
                chart_history_ms
            };
            let (source, needed) = plan_row(&key, chart_tf_ms, history_ms, cache.is_some());
            (ix, key, needed, source)
        })
        .collect();
    // One read per kind, spanning every row that wants it. A row that reads today so far wants the
    // 5-minute rows too: today is folded from them, and the recent days the daily kind lacks.
    let span = |want: BarSource| {
        plans
            .iter()
            .filter(|p| {
                p.3 == want
                    || (want == BarSource::Cache5m
                        && p.3 == BarSource::CacheDaily
                        && p.1.detector.reads_day_so_far())
            })
            .map(|&(_, key, needed, _)| read_window(key, fetch_len(&key.detector, needed)))
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    };
    let read = |kind_min: u32, window: Option<(i64, i64)>| -> Option<Option<Vec<ChartCandle>>> {
        let (from, to) = window?;
        Some(cache.and_then(|c| c.read(kind_min, from, to)))
    };
    // The 5-minute base: kind 5 with the core's ring in the buckets it leaves empty (module doc).
    let m5 = span(BarSource::Cache5m).map(|window| {
        let real = read(5, Some(window)).flatten()?;
        let ring = read(RING_5M_KIND, Some(window)).flatten()?;
        let mut base = Vec::with_capacity(real.len() + ring.len());
        auto_figures::with_ring_rows(&real, &ring, &mut base);
        Some(base)
    });
    let d1 = read(1440, span(BarSource::CacheDaily));
    let m1 = read(1, span(BarSource::Cache1m));

    let mut diag_lines: Vec<String> = Vec::new();
    let outcomes = plans
        .into_iter()
        .map(|(ix, key, needed, source)| {
            if reads_cache(source) && cache.is_none() {
                return (ix, without_cache(key, source, needed));
            }
            let row_ms = key.tf.ms();
            let mut listed_ms = None;
            let (bars, read_failed, lagging) = match source {
                BarSource::ChartSeries | BarSource::ChartResampled => (
                    closed_bars(&job.chart, chart_tf_ms, row_ms, key.last_closed_ms),
                    false,
                    false,
                ),
                BarSource::Cache5m => match m5.as_ref().and_then(Option::as_ref) {
                    Some(rows) => {
                        let tail_closed = last_closed_open_ms(job.now_ms, TfId::M5);
                        let rows = with_chart_tail(rows, &job.chart, chart_tf_ms, tail_closed);
                        let (bars, lagging) =
                            cache_bars(&rows, row_ms, key.last_closed_ms, job.now_ms);
                        (bars, false, lagging)
                    }
                    None => (Vec::new(), true, false),
                },
                BarSource::CacheDaily if key.detector.reads_day_so_far() => {
                    match (
                        d1.as_ref().and_then(Option::as_ref),
                        m5.as_ref().and_then(Option::as_ref),
                    ) {
                        (Some(days), Some(rows)) => {
                            let tail_closed = last_closed_open_ms(job.now_ms, TfId::M5);
                            let rows = with_chart_tail(rows, &job.chart, chart_tf_ms, tail_closed);
                            let bars = day_bars(&key, needed, days, &rows, job.now_ms);
                            let from = super::daily::history_from_ms(needed, job.now_ms as i64);
                            listed_ms =
                                cache.and_then(|c| c.days_from(&bars, from, job.now_ms as i64));
                            (bars, false, false)
                        }
                        _ => (Vec::new(), true, false),
                    }
                }
                BarSource::CacheDaily => match d1.as_ref().and_then(Option::as_ref) {
                    Some(rows) => (
                        closed_bars(rows, TfId::D1.ms(), row_ms, key.last_closed_ms),
                        false,
                        false,
                    ),
                    None => (Vec::new(), true, false),
                },
                BarSource::Cache1m => match m1.as_ref().and_then(Option::as_ref) {
                    Some(rows) => (
                        closed_bars(rows, TfId::M1.ms(), row_ms, key.last_closed_ms),
                        false,
                        false,
                    ),
                    None => (Vec::new(), true, false),
                },
                BarSource::Unavailable => (Vec::new(), false, false),
            };
            // The events tail comes from everything fetched, the detector's input from its own
            // need: either may be the longer one (`fetch_len`).
            let recent = tail(
                &bars,
                u32::try_from(events_tail(&key.detector)).unwrap_or(u32::MAX),
            )
            .to_vec();
            // Levels that end at the first wick are looked for after the last hole only, as the
            // screener's scan looks for them.
            let bars = bars_to_search(&key.detector, tail(&bars, needed), row_ms);
            let needed = needed_since_listing(needed, &key.detector, listed_ms, job.now_ms);
            let found = if bars.is_empty() {
                Vec::new()
            } else {
                crate::diag::bump(&crate::diag::AUTOFIGURES_DETECT);
                auto_figures::detect(
                    &key.detector,
                    bars,
                    &DetectCtx {
                        tf_ms: row_ms,
                        now_ms: job.now_ms,
                        price_tick: job.price_tick,
                        listed_ms,
                    },
                )
            };
            if let Some(d) = &job.diag {
                let seen = diag::RowSeen {
                    ix,
                    key: &key,
                    source,
                    needed,
                    bars,
                    found: &found,
                    read_failed,
                    lagging,
                };
                diag::row_lines(d, &seen, job.now_ms, &mut diag_lines);
            }
            (
                ix,
                AutoRowOutcome {
                    key,
                    source,
                    bars: bars.len(),
                    needed,
                    last_close: auto_figures::last_price(bars),
                    read_failed,
                    lagging,
                    found,
                    recent,
                },
            )
        })
        .collect();
    if let Some(d) = &job.diag {
        // The 5-minute base as the cache gave it, when a row read it: rows, and ring rows.
        let base = m5.as_ref().map(|read| {
            read.as_ref()
                .map(|rows| (rows.len(), rows.iter().filter(|r| r.close.is_nan()).count()))
        });
        diag::write(&diag::job_line(d, job, base), &diag_lines);
    }
    outcomes
}

/// The bars of a row read from daily bars (`DetectorParams::reads_day_so_far`): the screener's own
/// assembly (`moon_chart::auto_figures::scan::assemble_bars`) over the 5-minute rows (cache plus
/// chart tail) and the cache's daily candles — whole days of the 5-minute rows, the daily candles
/// before them and in their holes, and today so far as the newest bar.
fn day_bars(
    key: &RowKey,
    needed: u32,
    days: &[ChartCandle],
    rows: &[ChartCandle],
    now_ms: f64,
) -> Vec<ChartCandle> {
    let mut m5 = Vec::new();
    closed_5m_rows(rows, now_ms, &mut m5);
    let native = NativeBars {
        tf: TfId::D1,
        bars: days,
        listed_ms: None,
    };
    let mut out = Vec::new();
    let look_back = fetch_len(&key.detector, needed);
    assemble_bars(
        &key.detector,
        key.tf,
        &m5,
        Some(&native),
        now_ms,
        look_back,
        &mut out,
    );
    out
}

/// The 5-minute rows (cache plus chart tail) as closed bars of `row_ms`, and whether the newest
/// closed bucket had to be left out because the cache has not filled it yet.
///
/// The newest bucket counts its 5-minute rows against the number it holds (`row_ms / 5 min`); one
/// short, inside [`LAG_CAP_MS`] past the bucket's close, is dropped from the input and reported as
/// lagging. Past the cap it is used as it is. Only the NEWEST bucket waits: an older gap is a
/// market that did not trade or a terminal that was not running, which no wait will fill — and
/// telling those two apart is the calendar detectors' own check (`auto_figures::coverage`).
pub(crate) fn cache_bars(
    rows: &[ChartCandle],
    row_ms: i64,
    last_closed_ms: i64,
    now_ms: f64,
) -> (Vec<ChartCandle>, bool) {
    let expected = (row_ms / KIND_5M_MS).max(1) as usize;
    let (open, close) = (last_closed_ms as f64, (last_closed_ms + row_ms) as f64);
    let have = rows
        .iter()
        .filter(|r| r.t_open_ms >= open && r.t_open_ms < close)
        .count();
    let lagging = have < expected && now_ms < (last_closed_ms + row_ms + LAG_CAP_MS) as f64;
    let through = if lagging {
        last_closed_ms - row_ms
    } else {
        last_closed_ms
    };
    (closed_bars(rows, KIND_5M_MS, row_ms, through), lagging)
}

/// The open-time window a row reads from the cache: its `needed` bars (what it fetches,
/// [`fetch_len`]) ending with the last closed one, plus one bar of slack on the left for a first
/// bucket the resample has to drop as partial.
fn read_window(key: RowKey, needed: u32) -> (i64, i64) {
    let row_ms = key.tf.ms();
    let to = key.last_closed_ms + row_ms - 1;
    let from = key.last_closed_ms - i64::from(needed) * row_ms;
    (from, to)
}

/// The newest `n` bars of `bars`.
fn tail(bars: &[ChartCandle], n: u32) -> &[ChartCandle] {
    let n = usize::try_from(n).unwrap_or(usize::MAX).min(bars.len());
    &bars[bars.len() - n..]
}

/// `rows` (bars of `src_ms`, oldest first) as CLOSED bars of `row_ms`, up to and including the one
/// opening at `last_closed_ms`.
///
/// Equal timeframes pass through. A wider one is resampled, and a bucket the source does not
/// cover from its start is dropped — the first one, when the source begins mid-bucket — because a
/// partial high or low would place a level where the market never turned. From 5-minute rows the
/// resample is [`auto_figures::resample_5m`], the one the screener's scan uses, so the two see the
/// same bars: a bucket with short empty slots is kept — the cache holds a row only where something
/// traded, so a quiet market's bucket is the bar of what it did trade — and one holding more than
/// an hour of nothing is dropped as a hole. A bucket is closed when it opens at or before `last_closed_ms`; the one
/// still forming is dropped.
pub(crate) fn closed_bars(
    rows: &[ChartCandle],
    src_ms: i64,
    row_ms: i64,
    last_closed_ms: i64,
) -> Vec<ChartCandle> {
    if rows.is_empty() || src_ms <= 0 || row_ms <= 0 {
        return Vec::new();
    }
    let last = last_closed_ms as f64;
    if row_ms == src_ms {
        return rows
            .iter()
            .filter(|b| b.t_open_ms <= last)
            .copied()
            .collect();
    }
    let mut out = Vec::new();
    if src_ms == KIND_5M_MS {
        auto_figures::resample_5m(rows, row_ms, &mut out);
    } else {
        resample(rows, row_ms, &mut out);
    }
    if let (Some(first_bucket), Some(first_row)) = (out.first(), rows.first())
        && first_row.t_open_ms > first_bucket.t_open_ms
    {
        out.remove(0);
    }
    out.retain(|b| b.t_open_ms <= last);
    out
}

/// The cache's 5-minute rows with the chart's newer closed bars appended, folded to five minutes.
///
/// Only when the chart's timeframe divides five minutes; otherwise the cache alone. A chart bar
/// never replaces a cache row: the recorder's row covers the whole bucket, while the chart's
/// series may start in the middle of one.
pub(crate) fn with_chart_tail(
    cache_rows: &[ChartCandle],
    chart: &[ChartCandle],
    chart_tf_ms: i64,
    last_closed_5m: i64,
) -> Vec<ChartCandle> {
    let mut rows = cache_rows.to_vec();
    if chart_tf_ms <= 0 || KIND_5M_MS % chart_tf_ms != 0 || chart.is_empty() {
        return rows;
    }
    let after = rows.last().map_or(f64::NEG_INFINITY, |r| r.t_open_ms);
    let folded = closed_bars(chart, chart_tf_ms, KIND_5M_MS, last_closed_5m);
    rows.extend(folded.into_iter().filter(|b| b.t_open_ms > after));
    rows
}
