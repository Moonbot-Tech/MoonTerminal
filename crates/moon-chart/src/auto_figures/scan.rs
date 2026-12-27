//! The all-markets scan: one market's 5-minute candles + rows of an auto-figure set → the lines a
//! chart of that market draws, and how far they are from its price.
//!
//! The Screener's Levels grid runs this per market on a background thread, to rank the markets and
//! again for the ones in its cells; nothing here runs on a timer or per frame. It calls exactly the
//! functions the chart calls — [`super::detect`], [`super::take::select`],
//! [`super::events::line_events`] and [`super::confluence::confluence`] — so a coin the screener
//! picks shows the same lines and marks when the same rows are drawn on a chart. The chart's
//! cross-row rule is applied here too, in the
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
//! by (`super::coverage`). A row read from daily bars (a month's, a year's, all history's high and
//! low) then takes today so far as its newest bar ([`super::extremes::with_day_so_far`]), as on the
//! chart.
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
//! the row from the same 5-minute rows — and the one the scan without native bars gives.
//!
//! # Minutes
//!
//! Five-minute rows make no minute, so a one-minute row reads its bars from [`NativeBars`] alone:
//! the caller puts them together, from memory and the cache, up to now. What is asked of the base is
//! the same as for every other row — without a 5-minute row nothing is scanned, and it says how old
//! the market's data is. It says nothing of the minutes: yesterday's may be stored while memory holds
//! the last half an hour, and a level found across the night between them may have been gone past in
//! it. So a one-minute row reads the minutes after the last hole of more than an hour
//! (`super::coverage`), and none when the newest is that old.
//!
//! The same holds for a level that ends at the first wick (`LevelRule::FirstWick`) on any timeframe:
//! a hole in the cache may hold the wick that ended it. Such a row reads its bars after the last hole of
//! more than an hour among them ([`super::coverage::bars_to_search`], the chart's job applies the same); the holes a top-up fills come back with it. A row of clusters is read
//! across holes, as the chart reads it: its level ends at a close, and a cluster of touches is not
//! made by one bar a hole may hide.
//!
//! # The lines themselves
//!
//! A caller that draws them asks [`ScanResult::market_lines`] after the scan of that market, and one
//! that orders markets by how near a line is in the market's own volatility asks
//! [`ScanResult::nearest_atr`] ([`super::rank`]). Both are read out of the scratch on request: a
//! caller that does not ask computes and keeps nothing more.
//!
//! # Looking for an event
//!
//! A caller that picks markets by an event ([`Sought`]) scans with [`ScanRow::looking_for`] and reads
//! the lines that show it. A row that drops a line on the first close beyond it can show neither a
//! breakout nor a false break, so for those two it is scanned as if it kept the line for the few bars
//! the event layer reads; the row itself, and every scan that looks for nothing, stays as it was.
//!
//! # Levels price has just gone past
//!
//! Only closed bars are searched, and a level that lives until the first wick
//! (`super::first_wick`) would stand on four hours for as long as the bar that ended it. So the lines
//! found are asked what price did after the row's newest bar — the 5-minute rows of the bucket still
//! forming, the live price, and the 5-minute row still open where the caller has it (a cell's rows do, the
//! cache's do not) — before the row's `take`, which then keeps the
//! next line in the place of one that is gone.
//!
//! # Cost
//!
//! One market is O(rows × (resample of the input + the row's detector)), plus O(K²) for the twin
//! pass over the K formations the rows keep (and one more `take` for a row that lost one), plus
//! O(L log L) for the confluence pass over the L kept lines. Fifteen days of 5-minute rows is
//! 4 320 rows, so a thousand markets a minute is background work, not a stall.
//! [`ScanResult`] keeps its scratch buffers between calls; what still allocates per row is each
//! detector's own result, the copy of its events tail, held until the twin pass has seen every
//! row, and the twin pass's selections.

use moon_core::config::auto_figures::{
    ATR_PERIOD, AutoEvent, AutoFigureRow, BrokenPolicy, DetectorParams, EventMarks, Take, TfId,
    TfSource,
};
use moon_core::market::candles::{BasePart, ChartCandle, bucket_open_ms, merge_bases};
use moon_core::market::kline_cache::KIND_5M_MS;

use super::confluence::{PlacedLine, confluence};
use super::coverage::{bars_to_search, since_long_gap};
use super::events::{EventSet, bars_read, false_break_window, line_events};
use super::extremes::with_day_so_far;
use super::first_wick::{PriceSpan, closed_until, ends_at_once, swept};
use super::history::{history_full, needed_since_listing};
use super::rank::ranked_at;
use super::twins::{RowPick, TwinRow, select_rows};
use super::{DetectCtx, Found, atr, bar_ok, detect, price_of, resample_5m, take, with_ring_rows};

/// How long to wait for the newest closed bucket to receive its missing 5-minute bars, in ms.
///
/// The recorder can still be writing the last of an hour's twelve bars. Using the partial
/// bucket could leave a wrong high or low on screen until the next hour closes. The chart
/// retries while the bucket is withheld. After this interval both the chart and screener
/// use the available bars, since a quiet market may have no trades in the missing interval.
pub const LAG_CAP_MS: i64 = 5 * 60_000;

/// Longest a market's newest closed 5-minute row may have closed before `now_ms` for its lines to
/// be CURRENT, ms; past it the result is marked [`ScanResult::cache_lag_ms`].
///
/// Judged by the newest bar of the BASE — the cache's real candles and the core's ring rows
/// together. The recorder folds the trade stream into real candles once a minute while the
/// terminal runs, and stores the core's ring on every connect, which covers the hours before it;
/// so a current base ends a bar or two before now. What still lags is a market neither reaches: the
/// first minute after start, before a recorder pass; a provider that is down; a market that has not
/// traded for a while. The scan still finds the lines in those old bars, but an event on them is an
/// event of the moment the base stops, not of now, and must not be presented as today's.
/// Fifteen minutes is three bars: a live recorder's newest row closed at most five minutes ago plus
/// its write delay, and an illiquid market can miss a row or two, but not an hour of them.
pub const STALE_CACHE_MS: i64 = 15 * 60_000;

/// An event markets can be picked by. It is over when the next bar of its timeframe closes, or, for a
/// squeeze, when a bar closes with the line no longer pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sought {
    Breakout,
    FalseBreak,
    Squeeze,
}

impl Sought {
    /// The event as the lines show it.
    pub fn event(self) -> AutoEvent {
        match self {
            Self::Breakout => AutoEvent::Breakout,
            Self::FalseBreak => AutoEvent::FalseBreak,
            Self::Squeeze => AutoEvent::Squeeze,
        }
    }
}

/// What the scan needs from one row of the auto-figure set, with its timeframe already resolved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScanRow {
    /// The row's index in the set — what [`ScanLine::row_ix`] reports, and what tells two rows
    /// apart in the confluence pass.
    pub row_ix: usize,
    pub params: DetectorParams,
    /// The timeframe the row is scanned on: `Fixed` as is, `Auto` as the caller's, either brought
    /// within what the detector answers on ([`DetectorParams::tf_for`]).
    pub tf: TfId,
    pub take: Take,
    pub marks: EventMarks,
}

impl ScanRow {
    /// The scan row of `row`, the `row_ix`-th of the set, an `Auto` row on `auto` — the timeframe of
    /// the chart its lines are drawn on; `None` for a row the scan skips. A pinned row stays on its
    /// own timeframe.
    ///
    /// Skipped: a row that is not drawn (hidden, or a detector this build does not know —
    /// [`AutoFigureRow::is_drawn`]). The bounds of [`DetectorParams::tf_for`] are the ones the chart applies, so a `Day` extreme
    /// pinned to D1 by a hand-edited file is scanned on H4 here too, and a month's on D1 whatever the cell shows.
    pub fn from_row_on(row_ix: usize, row: &AutoFigureRow, auto: TfId) -> Option<Self> {
        if !row.is_drawn() {
            return None;
        }
        let params = *row.detector.known()?;
        let tf = params.tf_for(match row.tf {
            TfSource::Fixed(tf) => tf,
            TfSource::Auto => auto,
        });
        Some(Self {
            row_ix,
            params,
            tf,
            take: row.take,
            marks: row.events,
        })
    }

    /// The scan rows of a whole set, in set order ([`Self::from_row_on`]), so the skip rules live
    /// here and not in the caller.
    pub fn from_rows_on(rows: &[AutoFigureRow], auto: TfId) -> Vec<Self> {
        rows.iter()
            .enumerate()
            .filter_map(|(ix, row)| Self::from_row_on(ix, row, auto))
            .collect()
    }

    /// Whether a line of this row can show `sought` at all: a squeeze is a figure of its own kind,
    /// any line can be broken.
    pub fn can_show(&self, sought: Sought) -> bool {
        match sought {
            Sought::Breakout | Sought::FalseBreak => true,
            Sought::Squeeze => matches!(self.params, DetectorParams::Squeeze(_)),
        }
    }

    /// The row as a scan that looks for `sought` reads it (module doc): the event is marked whatever
    /// the row's own marks say — they choose what is written on its lines — and for the two events of
    /// a broken line, a row that gives a return no time keeps its lines for the default few bars.
    pub fn looking_for(mut self, sought: Sought) -> Self {
        match sought {
            Sought::Breakout => self.marks.breakout = true,
            Sought::FalseBreak => self.marks.false_break = true,
            Sought::Squeeze => {
                self.marks.squeeze = true;
                return self;
            }
        }
        let policy = match &mut self.params {
            DetectorParams::Swing(p) => &mut p.broken,
            DetectorParams::Trend(p) => &mut p.broken,
            DetectorParams::Squeeze(p) => &mut p.level.broken,
            DetectorParams::Formation(p) => &mut p.broken,
            // Lines a break never drops.
            DetectorParams::PeriodExtreme(_)
            | DetectorParams::VolumeProfile(_)
            | DetectorParams::PeriodLevel(_)
            | DetectorParams::RoundLevels(_) => return self,
        };
        if false_break_window(*policy) == 0 {
            *policy = BrokenPolicy::default();
        }
        self
    }
}

/// A market's candles of one timeframe as the exchange itself cut them — the kline cache's rows of
/// that kind — for the rows scanned on it (module doc, "Where the 5-minute rows end").
#[derive(Debug, Clone, Copy)]
pub struct NativeBars<'a> {
    pub tf: TfId,
    /// In any order; an unreadable one is left out.
    pub bars: &'a [ChartCandle],
    /// The open of the market's first bar on its venue, when the caller knows the venue holds
    /// nothing older (`super::DetectCtx::listed_ms`); read by the rows on this timeframe that are
    /// read from daily bars. `None` for every other caller.
    pub listed_ms: Option<f64>,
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

/// One market's lines, and the scratch the next call reuses.
///
/// Build it once with `Default` and hand the same value to [`scan_market`] for every market: each
/// call overwrites the last one's answer, and the scratch keeps its capacity.
#[derive(Debug, Clone, Default)]
pub struct ScanResult {
    /// The price sides and distances are measured from: the market's LIVE price when the caller
    /// has one ([`scan_market`]'s `live_price`), else the freshest price the cache holds — the
    /// close of the newest valid 5-minute row opening at or before `now_ms`, or the middle of its
    /// range when it is a ring row without a close (`super::last_price`).
    pub last_price: Option<f64>,
    /// How long before `now_ms` the newest closed 5-minute row closed, ms — set only when that is
    /// more than [`STALE_CACHE_MS`]: the cache is behind, and the lines and events found are of the
    /// moment it stops, not current. `None` for a cache that is current, and for one with no closed
    /// row at all, where nothing is found either.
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

impl MarketLine {
    /// The distance the line is ranked by ([`ranked_at`]); `None` without an ATR.
    pub fn ranked_atr(&self) -> Option<f64> {
        Some(ranked_at(&self.found, self.distance_atr?))
    }
}

impl ScanResult {
    /// The rows that had the history they need ([`history_full`]), as indices into the ones handed to
    /// [`scan_market`]. No line of any other row says that there was nothing to look at, not that
    /// nothing was found.
    pub fn rows_run(&self) -> impl Iterator<Item = usize> + '_ {
        self.scratch.runs.iter().map(|run| run.row)
    }

    /// Every line the latest [`scan_market`] kept, whole, in row order and each row's own order: the
    /// ones a chart of the market draws.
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
    /// timeframe and placed as [`ranked_at`] says, signed like its percentage; `None` when no line
    /// counts or none has an ATR ([`MarketLine::distance_atr`]). What a grid of markets is ordered by
    /// ([`super::rank`]), and nothing to print.
    ///
    /// Not always the line nearest in percent: a 4-hour line 1 % away can be half a bar's move, and a
    /// 15-minute one 0.9 % away five of them.
    ///
    /// Args:
    ///     counts: Which lines are asked about, by the line and the events it shows: those of the rows
    ///         that follow a cell's timeframe, when the question is which timeframe to show, or those
    ///         with the event markets are picked by.
    pub fn nearest_atr(&self, counts: impl Fn(&ScanLine, EventSet) -> bool) -> Option<f64> {
        let Scratch { kept, runs, .. } = &self.scratch;
        kept.iter()
            .filter(|k| counts(&k.line, k.events))
            .filter_map(|k| {
                let line = runs.get(k.run)?.found.get(k.found_ix)?;
                Some(ranked_at(line, self.distance_atr(k)?))
            })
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
}

/// Scan one market: every row of `rows` over its 5-minute base, written into `out`.
///
/// The base is `bars_5m` with `ring_5m` in the buckets it leaves empty ([`with_ring_rows`]). Per
/// row: its closed bars resampled from the base, with the `native` candles of its timeframe where
/// the base makes no bar (see the module doc); fewer than [`history_full`] of `bars_needed` → the
/// row is skipped (the chart's own rule, so a row the chart calls
/// short is never scanned here); otherwise the newest `bars_needed` of them go to `detect`. Then
/// each row's `take` keeps its lines against the last price at `now_ms`, and a formation two rows
/// both keep is one line ([`super::twins::select_rows`]): the survivor is the more precisely named,
/// shows the union of both rows' marks, and the row that lost it takes its next line. Then
/// `line_events` marks each kept line from the row's closed bars (it reads only the newest
/// `events::bars_read(policy)` valid ones). Then confluence across every row's kept lines, set
/// where a line's marks ask for it.
///
/// Args:
///     rows: The rows to run ([`ScanRow::from_rows_on`]).
///     bars_5m: The market's real 5-minute candles (the kline cache's kind 5), in any order —
///         the cache returns them ascending, and [`with_ring_rows`] sorts the assembled base when
///         they are not. Unreadable rows (non-finite or non-positive prices, `high < low`) are
///         dropped; nothing in them can panic the scan.
///     ring_5m: The market's rows of the core's 5-minute ring (the cache's ring kind), likewise;
///         read for their high and low only, in buckets `bars_5m` leaves empty.
///     native: The market's candles of the rows' own timeframes, one entry per timeframe the caller
///         read; empty to scan on the 5-minute rows alone. They only add to a base: a market
///         without 5-minute rows is short of history whatever is here.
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
    if let Some(price) = last_price {
        run_rows(rows, m5, native, now_ms, price_tick, bars, runs);
        drop_swept(rows, base, native, price, now_ms, runs);
        let picks = pick_rows(rows, runs, price, now_ms);
        keep_lines(rows, runs, &picks, price, now_ms, events, kept);
        mark_confluence(kept, placed, near);
    }
    out.last_price = last_price;
    out.cache_lag_ms = m5.last().and_then(|b| {
        let lag = now_ms - (b.t_open_ms + KIND_5M_MS as f64);
        (lag > STALE_CACHE_MS as f64).then_some(lag as i64)
    });
}

/// Run every row's detector over its closed bars, into `runs`. A row with fewer than
/// [`history_full`] of its `bars_needed` closed bars does not run.
///
/// Args:
///     rows: The scan's rows.
///     m5: The base's valid closed 5-minute rows ([`closed_5m`]).
///     native: The market's candles of the rows' own timeframes, where the caller has them.
///     now_ms: The reference time, Unix ms.
///     price_tick: The market's exchange tick, when known.
///     bars: Scratch for one row's closed bars.
///     runs: Empty on entry; one [`RowRun`] appended per row that ran, in row order.
fn run_rows(
    rows: &[ScanRow],
    m5: &[ChartCandle],
    native: &[NativeBars<'_>],
    now_ms: f64,
    price_tick: Option<f64>,
    bars: &mut Vec<ChartCandle>,
    runs: &mut Vec<RowRun>,
) {
    for (at, row) in rows.iter().enumerate() {
        let needed = row.params.bars_needed(row.tf);
        let tf_ms = row.tf.ms();
        // The events get their OWN tail, not the detector's: a row needing one bar (round prices,
        // a period level) still judges a breakout by the closes before it. Every bar here is
        // valid (the 5-minute rows and the native candles are filtered), so `bars_read` of them is
        // exactly what `line_events` reads.
        let events_tail = u32::try_from(bars_read(row.params.broken_policy())).unwrap_or(u32::MAX);
        let own = native.iter().find(|n| n.tf == row.tf);
        let look_back = needed.max(events_tail);
        assemble_bars(&row.params, row.tf, m5, own, now_ms, look_back, bars);
        let listed_ms = own.and_then(|own| own.listed_ms);
        // A level that ends at the first wick is never one of the bars before a hole: price may
        // have gone past it in there.
        let read = bars_to_search(&row.params, newest_bars(bars, needed), tf_ms);
        let full_at = needed_since_listing(needed, &row.params, listed_ms, now_ms);
        if read.is_empty() || !history_full(read.len(), full_at, &row.params) {
            continue;
        }
        let ctx = DetectCtx {
            tf_ms,
            now_ms,
            price_tick,
            listed_ms,
        };
        let found = detect(&row.params, read, &ctx);
        runs.push(RowRun {
            row: at,
            found,
            recent: newest_bars(bars, events_tail).to_vec(),
        });
    }
}

/// Take the levels out of `runs` that price has gone past since their row's newest closed bar (module
/// doc).
///
/// Args:
///     rows: The scan's rows.
///     base: The market's 5-minute base, the row still forming included.
///     native: The caller's candles of the rows' own timeframes: a one-minute row's minute still
///         forming is in its minutes, and in no 5-minute row after the last closed one.
///     price: The last price.
///     now_ms: The reference time, Unix ms.
///     runs: The detector runs of [`run_rows`].
fn drop_swept(
    rows: &[ScanRow],
    base: &[ChartCandle],
    native: &[NativeBars<'_>],
    price: f64,
    now_ms: f64,
    runs: &mut [RowRun],
) {
    for run in runs {
        let row = &rows[run.row];
        let Some(from) = closed_until(&run.recent, row.tf.ms()) else {
            continue;
        };
        if !ends_at_once(&row.params) {
            continue;
        }
        let minutes = native
            .iter()
            .filter(|own| own.tf == row.tf && row.tf.ms() < KIND_5M_MS)
            .flat_map(|own| own.bars.iter())
            .filter(|b| b.t_open_ms >= from && bar_ok(b));
        let since = base
            .iter()
            .rev()
            .take_while(|b| b.t_open_ms >= from)
            .chain(minutes)
            .filter(|b| b.t_open_ms <= now_ms)
            .fold(
                PriceSpan::default().with(price as f32, price as f32),
                |span, b| span.with(b.low, b.high),
            );
        run.found.retain(|line| !swept(&row.params, line, since));
    }
}

/// Each run's kept lines: the row's own `take`, then the cross-row twin pass; one pick per run.
///
/// One formation two rows both keep is one line, as on the chart: the twin under the less
/// precise name is neither kept nor a confluence partner, and its row takes its next line in the
/// slot it leaves.
///
/// Args:
///     rows: The scan's rows.
///     runs: The detector runs of [`run_rows`].
///     price: The price `take` keeps lines against.
///     now_ms: The reference time, Unix ms.
fn pick_rows(rows: &[ScanRow], runs: &[RowRun], price: f64, now_ms: f64) -> Vec<RowPick> {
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

/// Place every picked line against the last price and mark its events from its row's closed bars.
///
/// Args:
///     rows: The scan's rows.
///     runs: The detector runs of [`run_rows`].
///     picks: The picks of [`pick_rows`], one per run.
///     price: The price lines are placed against.
///     now_ms: The reference time, Unix ms.
///     events: Scratch for one line's `line_events` output.
///     kept: Empty on entry; one [`Kept`] appended per placed line, in run and pick order.
fn keep_lines(
    rows: &[ScanRow],
    runs: &[RowRun],
    picks: &[RowPick],
    price: f64,
    now_ms: f64,
    events: &mut Vec<EventSet>,
    kept: &mut Vec<Kept>,
) {
    for (run_ix, (run, pick)) in runs.iter().zip(picks).enumerate() {
        let row = &rows[run.row];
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

/// One row's closed bars of `tf`, into `out`: what `m5` (closed 5-minute rows, ascending,
/// [`closed_5m_rows`]) yields of that timeframe, the `native` candles of it where those make no bar
/// (module doc), and for a row read from daily bars today so far as the newest bar
/// ([`with_day_so_far`]).
///
/// The one assembly the scan reads every row by, and the chart's job its rows read from daily bars
/// (`moon-ui-gpui`, `chartdx::auto_figures_sync::job`), so the two find the same month high.
///
/// Args:
///     params: The row's detector.
///     tf: The row's timeframe.
///     m5: The market's closed 5-minute rows.
///     native: The market's own candles of `tf`, when the caller has them.
///     now_ms: The reference time, Unix ms.
///     look_back: Bars of `tf` the native candles may reach back before the newest bar.
///     out: Overwritten.
pub fn assemble_bars(
    params: &DetectorParams,
    tf: TfId,
    m5: &[ChartCandle],
    native: Option<&NativeBars<'_>>,
    now_ms: f64,
    look_back: u32,
    out: &mut Vec<ChartCandle>,
) {
    closed_bars(m5, tf.ms(), now_ms, out);
    if let Some(own) = native {
        fill_from_native(own, m5, now_ms, look_back, out);
    }
    if params.reads_day_so_far() {
        with_day_so_far(out, m5, now_ms);
    }
}

/// The valid 5-minute rows of `base` that have closed by `now_ms`, strictly ascending, into `out`:
/// what [`assemble_bars`] reads, for a caller holding a base of its own (the chart's job).
pub fn closed_5m_rows(base: &[ChartCandle], now_ms: f64, out: &mut Vec<ChartCandle>) {
    closed_5m(base, now_ms, out);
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
    // Minutes are in none of them.
    if tf_ms < KIND_5M_MS {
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
/// the candles end before the bucket its newest row is in; the minutes, which it never makes, before
/// the one forming at `now_ms`. Without a 5-minute row nothing is added.
fn fill_from_native(
    own: &NativeBars<'_>,
    m5: &[ChartCandle],
    now_ms: f64,
    look_back: u32,
    bars: &mut Vec<ChartCandle>,
) {
    let tf_ms = own.tf.ms();
    let made = bars.last().map(|b| b.t_open_ms);
    let newest_row = || {
        let newest = match tf_ms < KIND_5M_MS {
            true => now_ms,
            false => m5.last()?.t_open_ms,
        };
        (!m5.is_empty()).then(|| bucket_open_ms(newest, tf_ms))
    };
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
    let native = match tf_ms < KIND_5M_MS {
        true => since_long_gap(&native, before, tf_ms as f64),
        false => &native,
    };
    let base = std::mem::take(bars);
    let part = |rows| BasePart { rows, tf_ms };
    // The later part wins a bucket.
    merge_bases(tf_ms, &[part(native), part(&base)], bars);
}

/// The newest `n` bars of `bars`.
pub fn newest_bars(bars: &[ChartCandle], n: u32) -> &[ChartCandle] {
    let n = usize::try_from(n).unwrap_or(usize::MAX).min(bars.len());
    &bars[bars.len() - n..]
}

#[cfg(test)]
mod tests;
