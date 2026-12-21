//! The all-markets scan: one market's 5-minute candles + the enabled rows of Main's auto-figure set
//! → that market's best event, its nearest line and what the screener's filter reads.
//!
//! The screener's "Calculate" button (`AUTO_FIGURES.md` §13.4) runs this once per market on a
//! background thread; nothing here runs on a timer or per frame. It calls exactly the functions the
//! chart calls — [`super::detect`], [`super::take::select`], [`super::events::line_events`] and
//! [`super::confluence::confluence`] — on the rows of Main's set (LinKvo, 19.11.2026: the same rows
//! and parameters, configured in one place), so a coin the screener flags shows the same lines and
//! marks when it is opened on a chart. The chart's cross-row rule is applied here too, in the
//! chart's order: each row's `take` first, then a formation two rows both KEEP is one line, under
//! its more precise name, and the row that lost it takes its next line ([`super::twins`]).
//!
//! Pure like every detector: no clock (`now_ms` is an argument), no I/O, no market lookup. The
//! caller reads the market's rows from the local kline cache, which the background recorder keeps
//! for every market (15 days), in its two 5-minute kinds: the real candles of kind 5, folded from
//! the trade stream while the terminal runs, and the core's own 5-minute ring
//! (`moon_core::market::kline_cache::RING_5M_KIND`), stored on every connect — about the 41 hours
//! before it for every market the core carries. A real candle wins its bucket; a ring row fills a
//! bucket none holds, as a bar with an unknown open and close (`super::with_ring_rows`), which
//! gives its high and low to pivots and levels, and takes a side of a line for a break or an event
//! only when its whole range lies on that side (`super::close_side`). It never asks a core for
//! anything.
//!
//! # From 5-minute rows to a row's bars
//!
//! Only CLOSED bars are read, as on the chart: a 5-minute row counts once `t_open + 5 min <= now`,
//! a bucket of the row's timeframe once `t_open + tf <= now`. A bucket the input does not cover from
//! its start (the first one, when the input begins mid-bucket) is dropped, because a partial high
//! or low places a level where the market never turned. The newest closed bucket is also dropped
//! while it is short of 5-minute rows and its close is less than [`LAG_CAP_MS`] old: the recorder
//! may not have written the bucket's last rows yet — the same rule, with the same cap, as the
//! chart's own job (`chartdx/auto_figures_sync/job.rs::cache_bars`), so the two see the same bars.
//! Every timeframe — `D1` included — is resampled from the 5-minute rows, exactly as the chart's
//! job resamples it ([`resample_5m`]): a bucket with short empty 5-minute slots is still the bar of
//! what traded in it — a quiet market leaves such slots everywhere — while one holding more than an
//! hour of nothing is a hole, judged by the same length the calendar detectors judge their periods
//! by (`super::coverage`).
//!
//! # Where the 5-minute rows end: native bars
//!
//! The 5-minute rows reach back 15 days at most, 41 hours on a new install; the cache keeps the
//! exchange's own hour, 4-hour and daily candles for years, where a chart or a venue top-up stored
//! them (`moon_core::market::kline_cache`, `kline_fill`). A caller that has read them hands them in
//! as [`NativeBars`], and a row on that timeframe takes them for the buckets the 5-minute rows make
//! no bar for: everything before their first whole bucket, and their holes. A bucket the 5-minute
//! rows DO make is theirs, and so is the newest stretch: only native candles older than the newest
//! bar they make are read — or, where they make none (41 hours hold no whole UTC day at some hours
//! of the day), older than the bucket their newest row is in. A candle older than the bars the row
//! looks back over is not read either: history kept for years would otherwise stand in for a hole
//! with candles of months ago.
//!
//! That is the opposite priority to the chart's own series, which puts a cached native candle over
//! the finer rows — and can, because the core's live history goes on top of both. The scan has no
//! live history, and the cache holds candles that were still FORMING when they were stored: a chart
//! files its newest candle as the bucket opens and corrects it only with the next one, so the last
//! native candle of a closed chart covers minutes of its hour. Under this order such a candle can
//! only fill a bucket nothing else covers — nothing in the cache tells it from a settled one, and
//! without it the row would have no bar there. What the order costs: an hour the terminal stopped in
//! the middle of stays the bar of its recorded half. The order also keeps a row's answer, over the
//! stretch the 5-minute rows cover, the one a chart on a finer timeframe gives — that chart builds
//! the row from the same 5-minute rows — and the one the scan without native bars gives. The
//! screener's column hands none in, so it reads and answers as it always has.
//!
//! # The lines themselves
//!
//! The answer names the best and the nearest line only. A caller that draws them asks
//! [`ScanResult::market_lines`] after the scan of that market, and one that orders markets by how
//! near a line is in the market's own volatility asks [`ScanResult::nearest_atr`]
//! ([`super::rank`]). Both are read out of the scratch on request: a caller that does not ask
//! computes and keeps nothing more.
//!
//! # Cost
//!
//! One market is O(rows × (resample of the input + the row's detector)), plus O(K²) for the twin
//! pass over the K formations the rows keep (and one more `take` for a row that lost one), plus
//! O(L log L) for the confluence pass over the L kept lines. Fifteen days of 5-minute rows is
//! 4 320 rows, so a few hundred markets per button press is background work, not a stall.
//! [`ScanResult`] keeps its scratch buffers between calls; what still allocates per row is each
//! detector's own result, the copy of its events tail, held until the twin pass has seen every
//! row, and the twin pass's selections.

use moon_core::config::auto_figures::{
    ATR_PERIOD, AutoEvent, AutoFigureRow, DetectorParams, EventMarks, Take, TfId, TfSource,
};
use moon_core::market::candles::{BasePart, ChartCandle, bucket_open_ms, merge_bases};
use moon_core::market::kline_cache::KIND_5M_MS;

use super::confluence::{PlacedLine, confluence};
use super::events::{EventSet, bars_read, line_events};
use super::history::history_full;
use super::twins::{RowPick, TwinRow, select_rows};
use super::{DetectCtx, Found, atr, bar_ok, detect, price_of, resample_5m, take, with_ring_rows};

/// The timeframe a `TfSource::Auto` row is scanned on.
///
/// On the chart `Auto` follows the visible time span; a screener has no span. M15 because the
/// scan's history is the core's 5-minute ring — about 41 hours for every market — plus what the
/// cache has kept: a 150-bar row is 37.5 hours of M15, inside the ring, where on H1 it needed
/// 150 hours and every market came back "not enough history" (LinKvo's screener, 20.11.2026). It
/// is never M1, which 5-minute rows cannot make, and no coarser than any detector's
/// [`DetectorParams::coarsest_tf`], so the cap applied to every row never moves it.
pub const AUTO_TF: TfId = TfId::M15;

/// How long past a bucket's close the newest bucket waits for its missing 5-minute rows, ms.
///
/// Mirrors `LAG_CAP_MS` of the chart's job: inside the cap an incomplete newest bucket is left out
/// (its high and low would be wrong); past it the bucket is taken as it is — an illiquid market may
/// simply have no row for a quiet five minutes.
pub const LAG_CAP_MS: i64 = 5 * 60_000;

/// Longest a market's newest closed 5-minute row may have closed before `now_ms` for its answer to
/// be CURRENT, ms; past it the answer is marked [`ScanResult::cache_lag_ms`].
///
/// Judged by the newest bar of the BASE — the cache's real candles and the core's ring rows
/// together. The recorder folds the trade stream into real candles once a minute while the
/// terminal runs, and stores the core's ring on every connect, which covers the hours before it;
/// so a current base ends a bar or two before now. What still lags is a market neither reaches: the
/// first minute after start, before a recorder pass; a provider that is down; a market that has not
/// traded for a while. The scan still finds the lines in those old bars, but an event on them is an
/// event of the moment the base stops, not of now, and the column must not present it as today's.
/// Fifteen minutes is three bars: a live recorder's newest row closed at most five minutes ago plus
/// its write delay, and an illiquid market can miss a row or two, but not an hour of them.
pub const STALE_CACHE_MS: i64 = 15 * 60_000;

/// Events from most to least useful to a trader looking down the screener's column — the order
/// the market's best event is picked by (see [`event_rank`]).
///
/// A pressed squeeze is a setup about to resolve; a false break and a breakout are something that
/// just happened at a level; a role flip and a stop hunt are a level that held in a telling way;
/// an approach is "price is near a line"; a bounce is the most common thing a line shows; a
/// confluence is a property of the place, not of what price did there.
pub const BEST_ORDER: [AutoEvent; 8] = [
    AutoEvent::Squeeze,
    AutoEvent::FalseBreak,
    AutoEvent::Breakout,
    AutoEvent::RoleFlip,
    AutoEvent::StopHunt,
    AutoEvent::Approach,
    AutoEvent::Bounce,
    AutoEvent::Confluence,
];

/// Position of `event` in [`BEST_ORDER`]: 0 is the best. What the screener's column can sort by.
pub fn event_rank(event: AutoEvent) -> usize {
    BEST_ORDER
        .iter()
        .position(|e| *e == event)
        .unwrap_or(BEST_ORDER.len())
}

/// What the scan needs from one row of the auto-figure set, with its timeframe already resolved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScanRow {
    /// The row's index in the set — what [`ScanLine::row_ix`] reports, and what tells two rows
    /// apart in the confluence pass.
    pub row_ix: usize,
    pub params: DetectorParams,
    /// The timeframe the row is scanned on: `Fixed` as is, `Auto` as [`AUTO_TF`], either capped by
    /// [`DetectorParams::coarsest_tf`].
    pub tf: TfId,
    pub take: Take,
    pub marks: EventMarks,
}

impl ScanRow {
    /// The scan row of `row`, the `row_ix`-th of the set; `None` for a row the scan skips.
    ///
    /// Skipped: a row that is not drawn (hidden, or a detector this build does not know —
    /// [`AutoFigureRow::is_drawn`]), and a row whose timeframe 5-minute rows cannot make (`M1`).
    /// The cap by [`DetectorParams::coarsest_tf`] is the one the chart applies, so a `Day` extreme
    /// pinned to D1 by a hand-edited file is scanned on H4 here too.
    pub fn from_row(row_ix: usize, row: &AutoFigureRow) -> Option<Self> {
        Self::from_row_on(row_ix, row, AUTO_TF)
    }

    /// [`Self::from_row`] with an `Auto` row scanned on `auto` instead of [`AUTO_TF`] — the
    /// timeframe of the chart its lines are drawn on. A pinned row stays on its own.
    pub fn from_row_on(row_ix: usize, row: &AutoFigureRow, auto: TfId) -> Option<Self> {
        if !row.is_drawn() {
            return None;
        }
        let params = *row.detector.known()?;
        let tf = match row.tf {
            TfSource::Fixed(tf) => tf,
            TfSource::Auto => auto,
        }
        .min(params.coarsest_tf());
        if tf.ms() % KIND_5M_MS != 0 {
            return None;
        }
        Some(Self {
            row_ix,
            params,
            tf,
            take: row.take,
            marks: row.events,
        })
    }

    /// The scan rows of a whole set, in set order — what the UI builds once per button press from
    /// Main's rows, so the skip rules live here and not in the caller.
    pub fn from_rows(rows: &[AutoFigureRow]) -> Vec<Self> {
        Self::from_rows_on(rows, AUTO_TF)
    }

    /// [`Self::from_rows`] with every `Auto` row on `auto` ([`Self::from_row_on`]).
    pub fn from_rows_on(rows: &[AutoFigureRow], auto: TfId) -> Vec<Self> {
        rows.iter()
            .enumerate()
            .filter_map(|(ix, row)| Self::from_row_on(ix, row, auto))
            .collect()
    }
}

/// A market's candles of one timeframe as the exchange itself cut them — the kline cache's rows of
/// that kind — for the rows scanned on it (module doc, "Where the 5-minute rows end").
#[derive(Debug, Clone, Copy)]
pub struct NativeBars<'a> {
    pub tf: TfId,
    /// In any order; an unreadable one is left out.
    pub bars: &'a [ChartCandle],
}

/// One kept line, placed against the market's last price.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScanLine {
    /// The row that found it ([`ScanRow::row_ix`]).
    pub row_ix: usize,
    /// The timeframe that row was scanned on.
    pub tf: TfId,
    /// The line's price at `now_ms` (a sloped line projected there; for a two-line formation its
    /// side nearer the last price, `FoundShape::price_near`).
    pub price: f64,
    /// `(price - last price) / last price × 100`: positive when the line is ABOVE the last price,
    /// negative below.
    pub distance_pct: f64,
}

/// One kept line whole: what a chart of the market draws it from ([`ScanResult::market_lines`]).
#[derive(Debug, Clone, PartialEq)]
pub struct MarketLine {
    /// Its row, timeframe, price now and distance in percent.
    pub line: ScanLine,
    /// The same distance in ATRs of the row's timeframe, signed like [`ScanLine::distance_pct`].
    /// `None` when the row's bars give no ATR: fewer than `ATR_PERIOD + 1` of them, or a flat
    /// series.
    pub distance_atr: Option<f64>,
    /// The ATR that distance is counted in, in price: what the distance is measured again with when
    /// the price moves before the next scan.
    pub atr: Option<f64>,
    /// The events the line shows, its row's marks applied.
    pub events: EventSet,
    /// The figure as the detector found it — shape, touches, first and last anchor, break,
    /// tolerance: `super::draw::append_shapes` turns it into the chart's own lines.
    pub found: Found,
}

/// The market's best event and the line it is on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScanHit {
    pub event: AutoEvent,
    pub line: ScanLine,
}

/// One market's answer, and the scratch the next call reuses.
///
/// Build it once with `Default` and hand the same value to [`scan_market`] for every market: each
/// call overwrites every public field, and the scratch keeps its capacity. Keep a market's answer
/// with [`Self::answer`], which copies the public fields out.
#[derive(Debug, Clone, Default)]
pub struct ScanResult {
    /// The best event over every kept line of every scanned row: the lowest [`event_rank`], then
    /// the line nearest to the last price, then the lowest row index. `None` when no line shows
    /// any event the rows mark.
    pub best: Option<ScanHit>,
    /// The kept line nearest to the last price, events or not (ties: the lowest row index).
    pub nearest: Option<ScanLine>,
    /// Kept lines over all scanned rows — what the rows would draw on this market's chart.
    pub lines: u32,
    /// Rows that had enough history and ran their detector.
    pub rows_scanned: u32,
    /// Rows short of their history ([`history_full`]: 90 % of their bars for a row that samples
    /// them, all of them for a calendar row), which did not run.
    pub rows_short: u32,
    /// No row ran, and at least one was short of history: the market has too little cache to say
    /// anything — "not enough history" in the column, rather than "nothing found".
    pub short_history: bool,
    /// The price sides and distances are measured from: the market's LIVE price when the caller
    /// has one ([`scan_market`]'s `live_price`), else the freshest price the cache holds — the
    /// close of the newest valid 5-minute row opening at or before `now_ms`, or the middle of its
    /// range when it is a ring row without a close (`super::last_price`).
    pub last_price: Option<f64>,
    /// How long before `now_ms` the newest closed 5-minute row closed, ms — set only when that is
    /// more than [`STALE_CACHE_MS`]: the cache is behind, and the events found are of the moment
    /// it stops, not current. `None` for a cache that is current, and for one with no closed row
    /// at all (that market is [`Self::short_history`]). Such an answer passes no event filter
    /// ([`ScanAnswer::matches`]).
    pub cache_lag_ms: Option<i64>,
    scratch: Scratch,
}

/// Buffers reused from one [`scan_market`] call to the next.
#[derive(Debug, Clone, Default)]
struct Scratch {
    /// The market's 5-minute base: the real candles with the ring's rows in the buckets they leave
    /// empty ([`with_ring_rows`]).
    base: Vec<ChartCandle>,
    /// The base's valid closed 5-minute rows.
    m5: Vec<ChartCandle>,
    /// One row's closed bars of its timeframe.
    bars: Vec<ChartCandle>,
    /// `line_events` output for one line.
    events: Vec<EventSet>,
    /// Every scanned row's detector run, before any selection.
    runs: Vec<RowRun>,
    /// Every kept line of every scanned row.
    kept: Vec<Kept>,
    /// The kept lines as the confluence pass reads them, and its answer.
    placed: Vec<PlacedLine>,
    near: Vec<bool>,
}

/// A kept line with its events and the marks the confluence pass reads — its row's, joined with
/// those of the rows whose twin of it was dropped (`twins::union_marks`).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Kept {
    line: ScanLine,
    events: EventSet,
    marks: EventMarks,
    /// Where its figure is: index into [`Scratch::runs`], and into that run's `found`.
    run: usize,
    found_ix: usize,
}

/// One scanned row's detector run, kept until the twin pass has seen every row.
#[derive(Debug, Clone)]
struct RowRun {
    /// Index into the scan's `rows`.
    row: usize,
    found: Vec<Found>,
    /// The newest closed bars the row's events read (`events::bars_read` of its policy).
    recent: Vec<ChartCandle>,
}

/// The public half of a [`ScanResult`] — every answer field, none of the scratch.
///
/// What a caller keeps per market once the scan of the next one overwrites the result: the
/// screener holds one per market for the column and the filter, and a whole `ScanResult` per market
/// would carry its 5-minute buffers along (thousands of bars each).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ScanAnswer {
    /// [`ScanResult::best`].
    pub best: Option<ScanHit>,
    /// [`ScanResult::nearest`].
    pub nearest: Option<ScanLine>,
    /// [`ScanResult::lines`].
    pub lines: u32,
    /// [`ScanResult::rows_scanned`].
    pub rows_scanned: u32,
    /// [`ScanResult::rows_short`].
    pub rows_short: u32,
    /// [`ScanResult::short_history`].
    pub short_history: bool,
    /// [`ScanResult::last_price`].
    pub last_price: Option<f64>,
    /// [`ScanResult::cache_lag_ms`].
    pub cache_lag_ms: Option<i64>,
}

impl ScanAnswer {
    /// Whether this answer passes `filter` — the rule [`matches`] documents.
    pub fn matches(&self, filter: &ScanFilter) -> bool {
        let best_is = |e: AutoEvent| self.best.is_some_and(|b| b.event == e);
        match *filter {
            ScanFilter::Any => true,
            // A lagging cache's events and distances are of the moment it stops: not current.
            _ if self.cache_lag_ms.is_some() => false,
            ScanFilter::Squeeze => best_is(AutoEvent::Squeeze),
            ScanFilter::Breakout => best_is(AutoEvent::Breakout),
            ScanFilter::FalseBreak => best_is(AutoEvent::FalseBreak),
            ScanFilter::Approach { max_pct } => self
                .nearest
                .is_some_and(|l| l.distance_pct.abs() <= f64::from(max_pct)),
        }
    }
}

impl ScanResult {
    /// The answer fields, copied out, for a caller that keeps them past the next scan.
    pub fn answer(&self) -> ScanAnswer {
        ScanAnswer {
            best: self.best,
            nearest: self.nearest,
            lines: self.lines,
            rows_scanned: self.rows_scanned,
            rows_short: self.rows_short,
            short_history: self.short_history,
            last_price: self.last_price,
            cache_lag_ms: self.cache_lag_ms,
        }
    }

    /// Every line the latest [`scan_market`] kept, whole, in row order and each row's own order —
    /// the lines [`Self::lines`] counts, which are the ones a chart of the market draws.
    ///
    /// Copied out of the scratch on request, a [`Found`] with its touches each: for the markets a
    /// caller draws, not for every market of a run (ranking needs [`Self::nearest_atr`] only). Empty
    /// before the first scan.
    pub fn market_lines(&self) -> Vec<MarketLine> {
        let Scratch { kept, runs, .. } = &self.scratch;
        let mut out = Vec::with_capacity(kept.len());
        out.extend(kept.iter().filter_map(|k| {
            Some(MarketLine {
                line: k.line,
                distance_atr: self.distance_atr(k),
                atr: self.atr_of(k),
                events: k.events,
                found: runs.get(k.run)?.found.get(k.found_ix)?.clone(),
            })
        }));
        out
    }

    /// The distance to the kept line nearest in ATRs, each line measured by the ATR of its own row's
    /// timeframe, signed like its percentage; `None` when no line was kept or none has an ATR
    /// ([`MarketLine::distance_atr`]). What a grid of markets is ordered by ([`super::rank`]).
    ///
    /// Not always the line [`Self::nearest`] names, which is the nearest in percent: a 4-hour line
    /// 1 % away can be half a bar's move, and a 15-minute one 0.9 % away five of them.
    pub fn nearest_atr(&self) -> Option<f64> {
        self.nearest_atr_of(|_| true)
    }

    /// [`Self::nearest_atr`] over the kept lines `counts` admits only — those of the rows that
    /// follow a cell's timeframe, when the question is which timeframe to show.
    pub fn nearest_atr_of(&self, counts: impl Fn(&ScanLine) -> bool) -> Option<f64> {
        self.scratch
            .kept
            .iter()
            .filter(|k| counts(&k.line))
            .filter_map(|k| self.distance_atr(k))
            .min_by(|a, b| a.abs().total_cmp(&b.abs()))
    }

    /// The distance from the last price to `kept`, in ATRs of its row's timeframe; `None` without
    /// an ATR.
    fn distance_atr(&self, kept: &Kept) -> Option<f64> {
        Some((kept.line.price - self.last_price?) / self.atr_of(kept)?)
    }

    /// The ATR over [`ATR_PERIOD`] bars of the timeframe of `kept`'s row.
    ///
    /// Read from the bars kept for the row's events: they are the newest of the row's bars, and
    /// `events::bars_read` is always more than the `ATR_PERIOD + 1` the ATR reads.
    fn atr_of(&self, kept: &Kept) -> Option<f64> {
        atr(&self.scratch.runs.get(kept.run)?.recent, ATR_PERIOD)
    }

    /// Every public field back to "nothing"; the scratch keeps its capacity.
    fn reset(&mut self) {
        self.best = None;
        self.nearest = None;
        self.lines = 0;
        self.rows_scanned = 0;
        self.rows_short = 0;
        self.short_history = false;
        self.last_price = None;
        self.cache_lag_ms = None;
    }
}

/// What the screener's filter can ask of a market.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScanFilter {
    /// No filter: every market passes, those short of history included.
    Any,
    /// The best event is a pressed squeeze.
    Squeeze,
    /// The nearest kept line is within `max_pct` % of the last price, either side.
    Approach { max_pct: f32 },
    /// The best event is a breakout.
    Breakout,
    /// The best event is a false break.
    FalseBreak,
}

/// Whether `result` passes `filter`.
///
/// The event filters read the market's BEST event — the one its column shows (LinKvo, 19.11.2026:
/// "the column shows the coin's best event; the filter goes by it"), so a filtered list never shows
/// a column that disagrees with the filter. An answer whose cache lags ([`ScanResult::cache_lag_ms`])
/// passes none of them, `Approach` included: what it found is of the moment the cache stops.
/// `Approach` is the exception on purpose: it reads the
/// distance to the nearest kept line against the filter's own `max_pct`, not the rows' `Approach`
/// event, because each row marks an approach at its own `approach_pct` (0.3 % by default) while the
/// screener's question is "which coins are within X % of a level", with X chosen in the screener. A
/// `max_pct` that is negative or not a number passes nothing.
///
/// The rule itself lives on [`ScanAnswer::matches`], so a caller holding only the copied-out answer
/// filters by the same code.
pub fn matches(result: &ScanResult, filter: &ScanFilter) -> bool {
    result.answer().matches(filter)
}

/// Scan one market: every row of `rows` over its 5-minute base, written into `out`.
///
/// The base is `bars_5m` with `ring_5m` in the buckets it leaves empty ([`with_ring_rows`]). Per
/// row: its closed bars resampled from the base, with the `native` candles of its timeframe where
/// the base makes no bar (see the module doc); fewer than [`history_full`] of `bars_needed` →
/// counted short and skipped (the chart's own rule, so a row the chart calls
/// short is never scanned here); otherwise the newest `bars_needed` of them go to `detect`. Then
/// each row's `take` keeps its lines against the last price at `now_ms`, and a formation two rows
/// both keep is one line ([`super::twins::select_rows`]): the survivor is the more precisely named,
/// shows the union of both rows' marks, and the row that lost it takes its next line. Then
/// `line_events` marks each kept line from the row's closed bars (it reads only the newest
/// `events::bars_read(policy)` valid ones). Then confluence across every row's kept lines, set
/// where a line's marks ask for it; then the best event and the nearest line.
///
/// Args:
///     rows: The rows to run ([`ScanRow::from_rows`] of Main's set).
///     bars_5m: The market's real 5-minute candles (the kline cache's kind 5), in any order —
///         the cache returns them ascending, and [`with_ring_rows`] sorts the assembled base when
///         they are not. Unreadable rows (non-finite or non-positive prices, `high < low`) are
///         dropped; nothing in them can panic the scan.
///     ring_5m: The market's rows of the core's 5-minute ring (the cache's ring kind), likewise;
///         read for their high and low only, in buckets `bars_5m` leaves empty.
///     native: The market's candles of the rows' own timeframes, one entry per timeframe the caller
///         read; empty to scan on the 5-minute rows alone, as the screener's column does. They
///         only add to a base: a market without 5-minute rows is short of history whatever is here.
///     now_ms: The reference time, Unix ms — what decides which bars are closed and where sloped
///         lines are projected to. Not a finite number: no bar is closed and every row is short.
///     live_price: The market's current price as the screener holds it, when it does; a value that
///         is not a positive finite number is ignored and the cache's last price used instead.
///     price_tick: The market's exchange tick, when known — the floor of every row's tolerance,
///         as on the chart (`super::DetectCtx::price_tick`).
///     out: Overwritten with the answer; its buffers are reused.
pub fn scan_market(
    rows: &[ScanRow],
    bars_5m: &[ChartCandle],
    ring_5m: &[ChartCandle],
    native: &[NativeBars<'_>],
    now_ms: f64,
    live_price: Option<f64>,
    price_tick: Option<f64>,
    out: &mut ScanResult,
) {
    out.reset();
    let Scratch {
        base,
        m5,
        bars,
        events,
        runs,
        kept,
        placed,
        near,
    } = &mut out.scratch;
    with_ring_rows(bars_5m, ring_5m, base);
    let cached_price = closed_5m(base, now_ms, m5);
    let last_price = live_price
        .filter(|p| p.is_finite() && *p > 0.0)
        .or(cached_price);
    runs.clear();
    kept.clear();
    let (scanned, short) = run_rows(rows, m5, native, now_ms, last_price, price_tick, bars, runs);
    let picks = pick_rows(rows, runs, last_price, now_ms);
    keep_lines(rows, runs, &picks, last_price, now_ms, events, kept);
    mark_confluence(kept, placed, near);
    let (best, nearest) = best_and_nearest(kept);
    out.best = best;
    out.nearest = nearest;
    out.lines = u32::try_from(kept.len()).unwrap_or(u32::MAX);
    out.rows_scanned = scanned;
    out.rows_short = short;
    out.short_history = scanned == 0 && short > 0;
    out.last_price = last_price;
    out.cache_lag_ms = m5.last().and_then(|b| {
        let lag = now_ms - (b.t_open_ms + KIND_5M_MS as f64);
        (lag > STALE_CACHE_MS as f64).then_some(lag as i64)
    });
}

/// Run every row's detector over its closed bars, into `runs`; returns `(scanned, short)`.
///
/// A row with fewer than [`history_full`] of its `bars_needed` closed bars counts as short and
/// does not run. A row with enough history counts as scanned; it runs its detector only when the
/// market has a `last_price` — without one nothing can be placed, so no row produces a run.
///
/// Args:
///     rows: The scan's rows.
///     m5: The base's valid closed 5-minute rows ([`closed_5m`]).
///     native: The market's candles of the rows' own timeframes, where the caller has them.
///     now_ms: The reference time, Unix ms.
///     last_price: The price lines are placed against, when the market has one.
///     price_tick: The market's exchange tick, when known.
///     bars: Scratch for one row's closed bars.
///     runs: Empty on entry; one [`RowRun`] appended per row that ran, in row order.
fn run_rows(
    rows: &[ScanRow],
    m5: &[ChartCandle],
    native: &[NativeBars<'_>],
    now_ms: f64,
    last_price: Option<f64>,
    price_tick: Option<f64>,
    bars: &mut Vec<ChartCandle>,
    runs: &mut Vec<RowRun>,
) -> (u32, u32) {
    let (mut scanned, mut short) = (0u32, 0u32);
    for (at, row) in rows.iter().enumerate() {
        let needed = row.params.bars_needed(row.tf);
        let tf_ms = row.tf.ms();
        closed_bars(m5, tf_ms, now_ms, bars);
        // The events get their OWN tail, not the detector's: a row needing one bar (round prices,
        // a period level) still judges a breakout by the closes before it. Every bar here is
        // valid (the 5-minute rows and the native candles are filtered), so `bars_read` of them is
        // exactly what `line_events` reads.
        let events_tail = u32::try_from(bars_read(row.params.broken_policy())).unwrap_or(u32::MAX);
        if let Some(own) = native.iter().find(|n| n.tf == row.tf) {
            fill_from_native(own, m5, needed.max(events_tail), bars);
        }
        let read = tail(bars, needed);
        if read.is_empty() || !history_full(read.len(), needed, &row.params) {
            short += 1;
            continue;
        }
        scanned += 1;
        if last_price.is_none() {
            continue;
        }
        let ctx = DetectCtx {
            tf_ms,
            now_ms,
            price_tick,
        };
        let found = detect(&row.params, read, &ctx);
        runs.push(RowRun {
            row: at,
            found,
            recent: tail(bars, events_tail).to_vec(),
        });
    }
    (scanned, short)
}

/// Each run's kept lines: the row's own `take`, then the cross-row twin pass; one pick per run.
///
/// One formation two rows both keep is one line, as on the chart: the twin under the less
/// precise name is neither counted, nor a confluence partner, nor a candidate for the best event —
/// so the column never names an event of a line the chart does not draw — and its row takes its
/// next line in the slot it leaves. No `last_price` → no picks.
///
/// Args:
///     rows: The scan's rows.
///     runs: The detector runs of [`run_rows`].
///     last_price: The price `take` keeps lines against.
///     now_ms: The reference time, Unix ms.
fn pick_rows(
    rows: &[ScanRow],
    runs: &[RowRun],
    last_price: Option<f64>,
    now_ms: f64,
) -> Vec<RowPick> {
    match last_price {
        Some(price) => {
            let twin_rows: Vec<TwinRow<'_>> = runs
                .iter()
                .map(|run| TwinRow {
                    tf: rows[run.row].tf,
                    found: &run.found,
                    marks: &rows[run.row].marks,
                })
                .collect();
            select_rows(&twin_rows, |r, skip| {
                let run = &runs[r];
                take::select_skipping(&run.found, &rows[run.row].take, price, now_ms, skip)
            })
        }
        None => Vec::new(),
    }
}

/// Place every picked line against the last price and mark its events from its row's closed bars.
///
/// Args:
///     rows: The scan's rows.
///     runs: The detector runs of [`run_rows`].
///     picks: The picks of [`pick_rows`], one per run.
///     last_price: The price lines are placed against.
///     now_ms: The reference time, Unix ms.
///     events: Scratch for one line's `line_events` output.
///     kept: Empty on entry; one [`Kept`] appended per placed line, in run and pick order.
fn keep_lines(
    rows: &[ScanRow],
    runs: &[RowRun],
    picks: &[RowPick],
    last_price: Option<f64>,
    now_ms: f64,
    events: &mut Vec<EventSet>,
    kept: &mut Vec<Kept>,
) {
    for (run_ix, (run, pick)) in runs.iter().zip(picks).enumerate() {
        let row = &rows[run.row];
        let Some(price) = last_price else {
            continue;
        };
        let policy = row.params.broken_policy();
        for &ix in &pick.kept {
            let Some(f) = run.found.get(ix) else {
                continue;
            };
            // A formation's distance is to its nearer side, the one `take` kept it by.
            let Some(line_price) = f.shape.price_near(now_ms, price) else {
                continue;
            };
            let line_marks = pick.joined_of(ix).copied().unwrap_or(row.marks);
            line_events(
                std::slice::from_ref(f),
                &run.recent,
                price,
                now_ms,
                &line_marks,
                policy,
                events,
            );
            kept.push(Kept {
                line: ScanLine {
                    row_ix: row.row_ix,
                    tf: row.tf,
                    price: line_price,
                    distance_pct: (line_price - price) / price * 100.0,
                },
                events: events.first().copied().unwrap_or_default(),
                marks: line_marks,
                run: run_ix,
                found_ix: ix,
            });
        }
    }
}

/// Run the confluence pass over every kept line and add `Confluence` where its marks ask for it.
///
/// Args:
///     kept: The kept lines; a line in confluence whose marks mark it gains the event.
///     placed: Scratch for the lines as the confluence pass reads them.
///     near: Scratch for the confluence pass's answer.
fn mark_confluence(kept: &mut [Kept], placed: &mut Vec<PlacedLine>, near: &mut Vec<bool>) {
    placed.clear();
    placed.extend(kept.iter().map(|k| PlacedLine {
        row: k.line.row_ix,
        tf: k.line.tf,
        price: k.line.price,
        pct: k.marks.confluence_pct,
    }));
    confluence(placed, near);
    for (k, &flag) in kept.iter_mut().zip(near.iter()) {
        if flag && k.marks.marks(AutoEvent::Confluence) {
            k.events.insert(AutoEvent::Confluence);
        }
    }
}

/// The best event over the kept lines and the nearest kept line — [`ScanResult::best`] and
/// [`ScanResult::nearest`], by the order their docs give.
///
/// Args:
///     kept: The kept lines, with their final events.
fn best_and_nearest(kept: &[Kept]) -> (Option<ScanHit>, Option<ScanLine>) {
    let nearer = |a: &ScanLine, b: &ScanLine| {
        a.distance_pct
            .abs()
            .total_cmp(&b.distance_pct.abs())
            .then(a.row_ix.cmp(&b.row_ix))
    };
    let mut best: Option<ScanHit> = None;
    let mut nearest: Option<ScanLine> = None;
    for k in kept.iter() {
        if nearest.is_none_or(|n| nearer(&k.line, &n).is_lt()) {
            nearest = Some(k.line);
        }
        for event in k.events.iter() {
            let better = best.is_none_or(|b| {
                event_rank(event)
                    .cmp(&event_rank(b.event))
                    .then_with(|| nearer(&k.line, &b.line))
                    .is_lt()
            });
            if better {
                best = Some(ScanHit {
                    event,
                    line: k.line,
                });
            }
        }
    }
    (best, nearest)
}

/// The valid 5-minute rows of `base` (the market's base, [`with_ring_rows`]: real candles, and
/// ring rows with an unknown open and close) that have closed by `now_ms`, in strictly ascending
/// open time, into `out`; returns the last price — the close of the newest valid row opening at or
/// before `now_ms`, or the middle of its range when that row has no close (`super::price_of`). The
/// recorder writes a row only once it has closed, so that is normally the newest closed row; a row
/// still forming at `now_ms` (a cache filled by another writer, or a clock a little behind the
/// recorder's) is read for the price but never resampled into a bar.
///
/// A row repeating an open time is dropped, from both answers, rather than letting `resample` fold
/// it into its bucket twice. `None` when no row qualifies or `now_ms` is not a number.
fn closed_5m(base: &[ChartCandle], now_ms: f64, out: &mut Vec<ChartCandle>) -> Option<f64> {
    out.clear();
    let mut after = f64::NEG_INFINITY;
    let mut last = None;
    for b in base {
        if !(bar_ok(b) && b.t_open_ms > after && b.t_open_ms <= now_ms) {
            continue;
        }
        after = b.t_open_ms;
        last = price_of(b);
        if b.t_open_ms + KIND_5M_MS as f64 <= now_ms {
            out.push(*b);
        }
    }
    last
}

/// The closed bars of `tf_ms` that `m5` (closed 5-minute rows, ascending) yields at `now_ms`, into
/// `out`: the partial first bucket, every bucket still forming, and a lagging newest bucket left
/// out (see the module doc).
fn closed_bars(m5: &[ChartCandle], tf_ms: i64, now_ms: f64, out: &mut Vec<ChartCandle>) {
    out.clear();
    let Some(first) = m5.first() else {
        return;
    };
    if tf_ms == KIND_5M_MS {
        out.extend_from_slice(m5);
        return;
    }
    if tf_ms <= 0 {
        return;
    }
    resample_5m(m5, tf_ms, out);
    if out.first().is_some_and(|b| first.t_open_ms > b.t_open_ms) {
        out.remove(0);
    }
    let tf = tf_ms as f64;
    while out.last().is_some_and(|b| b.t_open_ms + tf > now_ms) {
        out.pop();
    }
    if let Some(open) = out.last().map(|b| b.t_open_ms) {
        let expected = usize::try_from(tf_ms / KIND_5M_MS)
            .unwrap_or(usize::MAX)
            .max(1);
        let have = m5
            .iter()
            .rev()
            .take_while(|r| r.t_open_ms >= open)
            .filter(|r| r.t_open_ms < open + tf)
            .count();
        if have < expected && now_ms < open + tf + LAG_CAP_MS as f64 {
            out.pop();
        }
    }
}

/// Add `own`'s candles to `bars` (the closed bars `m5`, the closed 5-minute rows, make of the same
/// timeframe) in the buckets that have none, older than the newest of them and at most `look_back`
/// bars before it (module doc, "Where the 5-minute rows end").
///
/// Where `m5` makes no bar at all — 41 hours of it hold no whole UTC day at some hours of the day —
/// the candles end before the bucket its newest row is in. Without a 5-minute row nothing is added.
fn fill_from_native(
    own: &NativeBars<'_>,
    m5: &[ChartCandle],
    look_back: u32,
    bars: &mut Vec<ChartCandle>,
) {
    let tf_ms = own.tf.ms();
    let made = bars.last().map(|b| b.t_open_ms);
    let newest_row = || m5.last().map(|b| bucket_open_ms(b.t_open_ms, tf_ms));
    let Some(before) = made.or_else(newest_row) else {
        return;
    };
    let oldest = before - f64::from(look_back) * tf_ms as f64;
    let mut native: Vec<ChartCandle> = own
        .bars
        .iter()
        .copied()
        .filter(|b| bar_ok(b) && b.t_open_ms >= oldest && b.t_open_ms < before)
        .collect();
    // `merge_bases` folds neighbouring rows of one bucket, so it wants them in order.
    native.sort_by(|a, b| a.t_open_ms.total_cmp(&b.t_open_ms));
    let base = std::mem::take(bars);
    let part = |rows| BasePart { rows, tf_ms };
    // The later part wins a bucket.
    merge_bases(tf_ms, &[part(&native), part(&base)], bars);
}

/// The newest `n` bars of `bars`.
fn tail(bars: &[ChartCandle], n: u32) -> &[ChartCandle] {
    let n = usize::try_from(n).unwrap_or(usize::MAX).min(bars.len());
    &bars[bars.len() - n..]
}

#[cfg(test)]
mod tests;
