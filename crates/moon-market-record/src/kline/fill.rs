//! Background top-up of chart history from the venue's own public kline REST.
//!
//! A chart's history has three sources, and all three leave holes:
//!
//! - the core answers `request_coin_card` with its ring of ~500 bars of ONE kind and takes no
//!   time range, so it can never reach further back than that ring;
//! - the core's 5-minute ring (`candles_5m`) reaches back ~41.6 hours;
//! - the local [`super::cache`] holds only what this terminal saw while it was RUNNING — the
//!   recorder aggregates live trades, and deep-history write-backs happen on an open chart.
//!
//! So every stretch the terminal was closed for, older than those two rings, stays empty for
//! good. The venue itself still serves those bars on its public, unauthenticated kline endpoint
//! — the same endpoint the trade window already pages through the fetch layer. This
//! module asks it for exactly the holes an open chart shows, stores the answer in the shared
//! cache under the venue's real exchange key, and bumps a landing counter the chart watches.
//!
//! # What it spends, and whose budget
//!
//! The request leaves from the machine the TERMINAL runs on, not from the core's server, and needs
//! no API key: the core's trading budget is never touched. Every page goes through the trade
//! window's own page protocol ([`crate::fetch::kline_walk`]) under the one process-wide
//! host gate, so a chart top-up and a trade window opened at the same time share one per-host
//! budget instead of each believing it has its own.
//!
//! The volume is bounded: the chart asks only for holes it actually draws, an answered window is
//! remembered for the session ([`FillMemo`]) so it is never asked again, a window is clamped to
//! what the venue serves at all ([`KlineRoute::depth_bars`]), and a failed window is retried by
//! the worker itself at most [`MAX_ATTEMPTS`] times, [`RETRY_AFTER`] apart. A window that keeps
//! failing after that is offered to the chart again only once its own [`RETRY_AFTER`] ran out, so
//! it costs at most [`MAX_ATTEMPTS`] attempts every few minutes, never a storm.
//!
//! # Which kind fills which chart
//!
//! [`plan_fill`] fetches the kind the chart's own cache read will pick up:
//!
//! - a chart of 30 minutes or coarser reads its NATIVE kind from the cache as candles of its own,
//!   and those kinds are kept for years ([`super::cache`] `retention_days`), so the native
//!   kind is fetched;
//! - a 1- or 5-minute chart reads the cache's 5-minute rows (natively, or as its 5-minute filler
//!   layer) and its daily filler layer. 5-minute rows are kept only 15 days, so holes younger
//!   than [`RECENT_5M_DAYS`] get 5-minute bars and older ones get daily bars — never rows the
//!   cache would delete at the next start.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::cache::{KlineCache, MergeItem};
use crate::candles::ChartCandle;
use crate::fetch::gate::{self, ReplayGate};
use crate::fetch::kline_walk::{KlineWalk, WalkEnd, walk_klines};
use crate::fetch::venue_caps::{KlineRoute, bybit_category, kline_route};
use crate::fetch::{paging::page_spans, rest};
use crate::venue::Venue;

#[cfg(test)]
mod tests;

/// Days back from now that a 1- or 5-minute chart's holes are filled with 5-minute bars.
///
/// One day inside the cache's 15-day retention of kind 5, so a row written today is not the one the
/// next start deletes.
pub const RECENT_5M_DAYS: i64 = 14;

/// The newest stretch a top-up never asks for.
///
/// The core's own rings cover it — its 5-minute ring reaches ~41.6 hours back, and its deep ring
/// covers the chart's own kind — and a hole there is almost always a market that did not trade,
/// which the venue cannot fill either. Leaving it alone keeps an illiquid coin's every quiet
/// minute from becoming a request.
pub const RECENT_GUARD_MS: i64 = 2 * 3_600_000;

/// Attempts one window gets from the worker before it waits for the chart to ask again.
pub const MAX_ATTEMPTS: u32 = 3;

/// Between two attempts at a window that failed for a passing reason (refused, overdue,
/// transport), and before the chart may ask for it again after the last one.
pub const RETRY_AFTER: Duration = Duration::from_secs(120);

/// No page of one attempt is sent after this long.
const JOB_DEADLINE: Duration = Duration::from_secs(60);

/// Jobs waiting at most; a chart asking beyond it asks again at its next look.
const MAX_QUEUED: usize = 64;

/// Bars kept clear of a venue's depth limit, so a page computed a moment ago is not refused for
/// the bar that aged out since.
const DEPTH_MARGIN_BARS: i64 = 10;

/// One stretch to fetch at one kind, half-open `[from_ms, to_ms)` in Unix milliseconds, both
/// aligned to the kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FillWindow {
    /// Bar length in minutes.
    pub kind_min: u32,
    /// First bar's open time.
    pub from_ms: i64,
    /// End of the last bar.
    pub to_ms: i64,
    /// Narrowest part of the window worth a request on its own — the width [`plan_fill`] held
    /// every hole to, so a sliver left between two tried windows is not asked for either.
    pub min_ms: i64,
}

/// The holes in a composed candle list over `[lo_ms, hi_ms)`.
///
/// Walks the list the chart draws — series candles and coarse fillers alike, each with its own
/// width — so a stretch already covered by any layer is not a hole.
///
/// Args:
///     composed: Ascending `(candle, width_ms)` pairs; a width of 0 means `series_tf_ms`.
///     series_tf_ms: The chart's timeframe.
///     lo_ms: Left edge of the window that matters.
///     hi_ms: Right edge, exclusive.
///
/// Returns:
///     Half-open holes, ascending and disjoint, each clipped to the window.
pub fn holes_in(
    composed: &[(ChartCandle, f32)],
    series_tf_ms: i64,
    lo_ms: i64,
    hi_ms: i64,
) -> Vec<(i64, i64)> {
    let mut holes = Vec::new();
    let mut cursor = lo_ms;
    for (candle, width) in composed {
        if cursor >= hi_ms {
            break;
        }
        let open = candle.t_open_ms as i64;
        let width = match *width > 0.0 {
            true => *width as i64,
            false => series_tf_ms,
        };
        if open > cursor {
            holes.push((cursor, open.min(hi_ms)));
        }
        cursor = cursor.max(open + width);
    }
    if cursor < hi_ms {
        holes.push((cursor, hi_ms));
    }
    holes
}

/// Which windows to fetch for a chart's holes.
///
/// Args:
///     holes: The chart's holes, from [`holes_in`].
///     native_kind_min: The kind the chart's cache read uses.
///     series_tf_ms: The chart's timeframe; a hole narrower than two of its candles is a quiet
///         market, not missing history.
///     now_ms: Current Unix time.
///
/// Returns:
///     At most one window per kind — the envelope of every hole that kind fills — aligned to
///     the kind, closed bars only.
pub fn plan_fill(
    holes: &[(i64, i64)],
    native_kind_min: u32,
    series_tf_ms: i64,
    now_ms: i64,
) -> Vec<FillWindow> {
    let recent_cut = now_ms - RECENT_5M_DAYS * 86_400_000;
    // `(kind, hole part)` — a native kind of 30 or more fills every hole itself; a finer chart
    // splits each hole at the 5-minute retention cut.
    let mut parts: Vec<(u32, i64, i64)> = Vec::new();
    for &(from, to) in holes {
        match native_kind_min >= 30 {
            true => parts.push((native_kind_min, from, to)),
            false => {
                if to > recent_cut {
                    parts.push((5, from.max(recent_cut), to));
                }
                if from < recent_cut {
                    parts.push((1440, from, to.min(recent_cut)));
                }
            }
        }
    }
    windows_of(&parts, series_tf_ms, now_ms)
}

/// The windows that bring `parts`, each a kind and the stretch it is to fill: at most one per kind, the
/// envelope of its parts, aligned to the kind, closed bars only.
///
/// For a caller that knows which kind it reads — a one-minute series of its own, which a chart's plan
/// never fetches.
pub fn windows_of(parts: &[(u32, i64, i64)], series_tf_ms: i64, now_ms: i64) -> Vec<FillWindow> {
    let mut out: Vec<FillWindow> = Vec::new();
    for &(kind, from, to) in parts {
        let kind_ms = kind as i64 * 60_000;
        // The chart's coarse layer is only offered a hole one of its bars wide, and a native hole
        // of under two candles is a quiet market.
        let min_ms = kind_ms.max(2 * series_tf_ms);
        // Only closed bars: the forming one is still changing, and the cache is shared history.
        let closed_end = now_ms.div_euclid(kind_ms) * kind_ms;
        let to = to.min(closed_end);
        if to - from < min_ms {
            continue;
        }
        let from = from.div_euclid(kind_ms) * kind_ms;
        let to = (to + kind_ms - 1).div_euclid(kind_ms) * kind_ms;
        match out.iter_mut().find(|w| w.kind_min == kind) {
            Some(w) => {
                w.from_ms = w.from_ms.min(from);
                w.to_ms = w.to_ms.max(to);
            }
            None => out.push(FillWindow {
                kind_min: kind,
                from_ms: from,
                to_ms: to,
                min_ms,
            }),
        }
    }
    out
}

/// `window` clamped to the bars `route` serves at all, or `None` when nothing of it is left.
///
/// Gate refuses a window past its depth outright, so a request reaching beyond it would lose the
/// part it could have had; Hyperliquid answers empty there, so asking costs pages for nothing.
pub fn clamp_to_depth(route: KlineRoute, window: FillWindow, now_ms: i64) -> Option<FillWindow> {
    let kind_ms = window.kind_min as i64 * 60_000;
    let from_ms = match route.depth_bars() {
        Some(depth) => {
            let oldest = now_ms - (depth - DEPTH_MARGIN_BARS) * kind_ms;
            let oldest = (oldest + kind_ms - 1).div_euclid(kind_ms) * kind_ms;
            window.from_ms.max(oldest)
        }
        None => window.from_ms,
    };
    (window.to_ms - from_ms >= window.min_ms).then_some(FillWindow { from_ms, ..window })
}

/// The windows already asked for one `(exchange, market, kind)`, so a hole is asked once.
#[derive(Default)]
pub(crate) struct FillMemo {
    /// Half-open windows; `retry_at` is when a window that failed may be asked again, `None` for
    /// one answered or still being worked on, which stays asked for the session.
    tried: Vec<(i64, i64, Option<Instant>)>,
}

impl FillMemo {
    /// The parts of `[from, to)` not asked yet, each at least `min_ms` wide.
    ///
    /// Expired retries are forgotten first. Each part is its own request: an envelope spanning
    /// two parts would re-ask the asked window between them, and skip that window's retry wait.
    pub(crate) fn untried(
        &mut self,
        from: i64,
        to: i64,
        min_ms: i64,
        now: Instant,
    ) -> Vec<(i64, i64)> {
        self.tried.retain(|t| t.2.is_none_or(|at| at > now));
        let covered = self.tried.iter().map(|t| (t.0, t.1)).collect();
        uncovered(covered, from, to, min_ms)
    }

    /// Whether no part of `[from, to)` worth a request is left without an answer, a window still
    /// being worked on counting as answered: a part never asked — the queue was full — and one the
    /// worker gave up on are not.
    fn answered(&self, from: i64, to: i64, min_ms: i64) -> bool {
        let covered = self
            .tried
            .iter()
            .filter(|t| t.2.is_none())
            .map(|t| (t.0, t.1))
            .collect();
        uncovered(covered, from, to, min_ms).is_empty()
    }

    /// Records `[from, to)` as asked; `retry_at` as in the field.
    pub(crate) fn mark(&mut self, from: i64, to: i64, retry_at: Option<Instant>) {
        self.forget(from, to);
        self.tried.push((from, to, retry_at));
    }

    /// Drops the record of exactly `[from, to)`.
    pub(crate) fn forget(&mut self, from: i64, to: i64) {
        self.tried.retain(|t| !(t.0 == from && t.1 == to));
    }
}

/// The parts of `[from, to)` outside every one of the `covered` windows, each at least `min_ms`
/// wide.
fn uncovered(mut covered: Vec<(i64, i64)>, from: i64, to: i64, min_ms: i64) -> Vec<(i64, i64)> {
    covered.retain(|(start, end)| *end > from && *start < to);
    covered.sort_unstable();
    let mut left: Vec<(i64, i64)> = Vec::new();
    let mut cursor = from;
    for (start, end) in covered {
        if start > cursor {
            left.push((cursor, start.min(to)));
        }
        cursor = cursor.max(end);
    }
    if cursor < to {
        left.push((cursor, to));
    }
    left.retain(|(a, b)| b - a >= min_ms);
    left
}

/// One queued fetch: an asked window, and the part of it this attempt still has to fetch.
struct Job {
    cache: KlineCache,
    exchange: String,
    market: String,
    route: KlineRoute,
    category: Option<&'static str>,
    kind_min: u32,
    /// The window as recorded in the memo.
    asked: (i64, i64),
    /// End of what is left to fetch. Pages go newest first, so what is left is always
    /// `[asked.0, left_to)`.
    left_to: i64,
    /// Attempts made before this one.
    attempt: u32,
}

/// How an asked window settled, for the memo.
#[derive(Debug, PartialEq, Eq)]
enum Settle {
    /// The venue answered all of it, or all it keeps — rows or not.
    Answered,
    /// The last attempt failed: `[asked.0, left_to)` waits [`RETRY_AFTER`] for the chart to ask
    /// again; the newer rest was answered.
    GaveUp { left_to: i64 },
    /// The venue does not list the market: every window of this kind is pointless.
    Unlisted,
}

/// Memo key: exchange key, market, kind.
type MemoKey = (String, String, u32);

/// Shared state between the charts and the worker.
#[derive(Default)]
struct FillState {
    memo: HashMap<MemoKey, FillMemo>,
    /// Per [`market_key`], how many stores of top-up bars landed.
    landed: HashMap<u64, u64>,
    /// Asked windows not settled yet.
    queued: usize,
    /// Per memo key, how many of the `queued` windows are its own — what a caller that waits for
    /// ITS windows reads (the station's candle tool), so a neighbour's slow walk is not waited on.
    in_flight: HashMap<MemoKey, usize>,
}

impl FillState {
    /// Counts one asked window as queued, globally and under its key.
    fn enqueue(&mut self, key: &MemoKey) {
        self.queued += 1;
        *self.in_flight.entry(key.clone()).or_default() += 1;
    }

    /// Counts one queued window as settled (or never sent), dropping a key with none left so the
    /// map holds only keys with work in flight.
    fn release(&mut self, key: &MemoKey) {
        self.queued = self.queued.saturating_sub(1);
        if let Some(count) = self.in_flight.get_mut(key) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.in_flight.remove(key);
            }
        }
    }
}

/// The process-wide top-up service: one worker thread, started on first use.
pub struct KlineFill {
    state: Mutex<FillState>,
    /// Bumped whenever any top-up stored rows, so a chart can skip the keyed lookup on a frame
    /// where nothing landed anywhere.
    landed_any: AtomicU64,
    /// The worker's queue; `None` when the thread could not be started.
    tx: OnceLock<Option<Sender<Job>>>,
}

/// The key one market's landings are counted under, so a chart can look its own up per frame
/// without building strings.
pub fn market_key(exchange: &str, market: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    exchange.hash(&mut hasher);
    market.hash(&mut hasher);
    hasher.finish()
}

/// The single service shared by every chart.
pub fn shared() -> &'static KlineFill {
    static FILL: OnceLock<KlineFill> = OnceLock::new();
    FILL.get_or_init(|| KlineFill {
        state: Mutex::new(FillState::default()),
        landed_any: AtomicU64::new(0),
        tx: OnceLock::new(),
    })
}

impl KlineFill {
    /// Counter of every top-up that stored rows, process-wide.
    pub fn landed_any(&self) -> u64 {
        self.landed_any.load(Ordering::Relaxed)
    }

    /// How many top-up stores landed for one market, keyed by [`market_key`].
    pub fn landed(&self, market_key: u64) -> u64 {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.landed.get(&market_key).copied().unwrap_or(0)
    }

    /// Whether any window asked for this market and kind is still queued or being fetched,
    /// including one waiting out [`RETRY_AFTER`] before its next attempt.
    ///
    /// For a caller that waits for its own top-up to settle before reading the cache (the
    /// station's candle tool); a chart never waits, it watches [`Self::landed`].
    pub fn in_flight(&self, exchange: &str, market: &str, kind_min: u32) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .in_flight
            .contains_key(&(exchange.to_string(), market.to_string(), kind_min))
    }

    /// Whether there is nothing more to wait for in `window` of this market: the venue answered every
    /// part of it, with bars or without, or serves none of it.
    ///
    /// For a caller that would otherwise keep a record of its own of what it asked. Until this holds
    /// it calls [`Self::request`] again now and then — a part the full queue turned away is queued
    /// then, one the worker gave up on once its [`RETRY_AFTER`] ran out, and nothing is asked twice.
    pub fn settled(&self, exchange: &str, venue: Venue, market: &str, window: FillWindow) -> bool {
        let now_ms = crate::clock::now_unix_ms_i64();
        let Some(window) =
            kline_route(venue).and_then(|route| clamp_to_depth(route, window, now_ms))
        else {
            return true;
        };
        let key = (exchange.to_string(), market.to_string(), window.kind_min);
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        !state.in_flight.contains_key(&key)
            && state
                .memo
                .get(&key)
                .is_some_and(|memo| memo.answered(window.from_ms, window.to_ms, window.min_ms))
    }

    /// Queues the parts of `window` not asked yet for this market. Never blocks on the network.
    ///
    /// Args:
    ///     cache: Where the bars are stored.
    ///     exchange: The cache's exchange key for this venue.
    ///     venue: The venue the market trades on; one with no public route asks nothing.
    ///     market: Exchange-native market name.
    ///     window: What to fetch, from [`plan_fill`].
    ///
    /// Returns:
    ///     How many jobs were queued.
    pub fn request(
        &self,
        cache: &KlineCache,
        exchange: &str,
        venue: Venue,
        market: &str,
        window: FillWindow,
    ) -> usize {
        let Some(route) = kline_route(venue) else {
            return 0;
        };
        let Some(tx) = self.tx.get_or_init(spawn_worker).as_ref() else {
            return 0;
        };
        let now_ms = crate::clock::now_unix_ms_i64();
        let Some(window) = clamp_to_depth(route, window, now_ms) else {
            return 0;
        };
        let pieces = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let room = MAX_QUEUED.saturating_sub(state.queued);
            let key = (exchange.to_string(), market.to_string(), window.kind_min);
            let memo = state.memo.entry(key.clone()).or_default();
            let mut pieces =
                memo.untried(window.from_ms, window.to_ms, window.min_ms, Instant::now());
            // Newest first: the part nearest the live edge is the part most likely looked at.
            pieces.reverse();
            pieces.truncate(room);
            for &(from, to) in &pieces {
                memo.mark(from, to, None);
            }
            for _ in &pieces {
                state.enqueue(&key);
            }
            pieces
        };
        let mut sent = 0usize;
        for (from, to) in pieces {
            let job = Job {
                cache: cache.clone(),
                exchange: exchange.to_string(),
                market: market.to_string(),
                route,
                category: bybit_category(venue, market),
                kind_min: window.kind_min,
                asked: (from, to),
                left_to: to,
                attempt: 0,
            };
            if tx.send(job).is_err() {
                // The worker is gone: nothing was asked, so nothing may stay recorded as asked.
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let key = (exchange.to_string(), market.to_string(), window.kind_min);
                state.release(&key);
                if let Some(memo) = state.memo.get_mut(&key) {
                    memo.forget(from, to);
                }
                continue;
            }
            sent += 1;
            log::info!(
                target: "moon_core::market::kline_fill", "kline fill: asked {exchange} {market} kind={} {from}..{to}",
                window.kind_min
            );
        }
        sent
    }

    /// Records that a store of top-up bars landed for this market.
    fn note_landed(&self, exchange: &str, market: &str) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        *state
            .landed
            .entry(market_key(exchange, market))
            .or_default() += 1;
        self.landed_any.fetch_add(1, Ordering::Relaxed);
    }

    /// Settles an asked window: the memo and the queue count.
    fn settle(&self, job: &Job, settle: Settle) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let key = (job.exchange.clone(), job.market.clone(), job.kind_min);
        state.release(&key);
        let memo = state.memo.entry(key).or_default();
        let (from, to) = job.asked;
        match settle {
            Settle::Answered => {}
            Settle::GaveUp { left_to } => {
                memo.forget(from, to);
                if left_to < to {
                    memo.mark(left_to, to, None);
                }
                memo.mark(from, left_to, Some(Instant::now() + RETRY_AFTER));
            }
            Settle::Unlisted => memo.mark(i64::MIN, i64::MAX, None),
        }
    }
}

/// Starts the worker thread and hands back its queue, or `None` when the thread would not start.
fn spawn_worker() -> Option<Sender<Job>> {
    let (tx, rx) = mpsc::channel::<Job>();
    match std::thread::Builder::new()
        .name("kline-fill".into())
        .spawn(move || run(rx))
    {
        Ok(_) => Some(tx),
        Err(error) => {
            log::warn!(target: "moon_core::market::kline_fill", "kline fill: worker did not start, top-ups are off: {error}");
            None
        }
    }
}

/// The worker loop: one attempt at a time; a failed attempt's remainder waits [`RETRY_AFTER`].
fn run(rx: Receiver<Job>) {
    let agent = rest::agent();
    let gate = gate::shared();
    let mut waiting: Vec<(Instant, Job)> = Vec::new();
    loop {
        let now = Instant::now();
        let job = match waiting.iter().position(|(at, _)| *at <= now) {
            Some(due) => waiting.swap_remove(due).1,
            None => {
                let next = waiting.iter().map(|(at, _)| *at).min();
                let received = match next {
                    Some(at) => rx.recv_timeout(at.saturating_duration_since(now)),
                    None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                };
                match received {
                    Ok(job) => job,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        };
        if let Some(retry) = attempt(&agent, gate, job) {
            waiting.push((Instant::now() + RETRY_AFTER, retry));
        }
    }
}

/// Makes one attempt at a job's remaining window and stores what it fetched.
///
/// Returns:
///     The job again, for the remainder still to fetch, when the attempt failed for a passing
///     reason and attempts are left; `None` once the window is settled.
fn attempt(agent: &ureq::Agent, gate: &ReplayGate, job: Job) -> Option<Job> {
    let host = job.route.host();
    let kind_ms = job.kind_min as i64 * 60_000;
    // Newest page first: a stop leaves an OLDER remainder, and a venue that keeps only so much
    // history stops at its edge having answered everything it has.
    let mut spans = page_spans(job.asked.0, job.left_to - 1, kind_ms, job.route.max_rows());
    spans.reverse();
    let asked_at = Instant::now();
    let walk = match gate.claim(host, asked_at) {
        Ok(()) => walk_klines(
            agent,
            gate,
            job.route,
            job.kind_min,
            &job.market,
            job.category,
            &spans,
            asked_at,
            asked_at + JOB_DEADLINE,
            &AtomicBool::new(false),
        ),
        Err(_) => KlineWalk {
            rows: Vec::new(),
            answered: 0,
            end: WalkEnd::RateLimited,
        },
    };
    store(&job, walk.rows, kind_ms);
    let left_to = spans.get(walk.answered).map_or(job.asked.0, |s| s.1 + 1);
    let fill = shared();
    match walk.end {
        WalkEnd::Done | WalkEnd::Cancelled | WalkEnd::OutOfRetention => {
            fill.settle(&job, Settle::Answered);
            None
        }
        WalkEnd::UnknownSymbol => {
            fill.settle(&job, Settle::Unlisted);
            None
        }
        WalkEnd::RateLimited | WalkEnd::Overdue | WalkEnd::Failed(_) => {
            if let WalkEnd::Failed(diagnostic) = &walk.end {
                log::info!(target: "moon_core::market::kline_fill", "kline fill: {} on {host}: {diagnostic}", job.market);
            }
            if job.attempt + 1 < MAX_ATTEMPTS {
                return Some(Job {
                    left_to,
                    attempt: job.attempt + 1,
                    ..job
                });
            }
            fill.settle(&job, Settle::GaveUp { left_to });
            None
        }
    }
}

/// Keeps the closed bars inside the asked window and stores them where the cache has none, noting
/// a landing. The window spans every hole of its kind, so the bars between them are the terminal's
/// own, aggregated from the trades it received; those stay as they are.
fn store(job: &Job, mut rows: Vec<ChartCandle>, kind_ms: i64) {
    let now_ms = crate::clock::now_unix_ms_i64();
    let (from, to) = (job.asked.0 as f64, job.asked.1 as f64);
    // A venue may overshoot a page edge, and some send the forming bar; neither is settled
    // history inside this window.
    rows.retain(|c| {
        c.t_open_ms >= from
            && c.t_open_ms < to
            && (now_ms <= 0 || c.t_open_ms as i64 + kind_ms <= now_ms)
    });
    if rows.is_empty() {
        return;
    }
    rows.sort_by(|a, b| a.t_open_ms.total_cmp(&b.t_open_ms));
    let count = rows.len();
    let stored = job
        .cache
        .fill_missing_confirmed(vec![MergeItem {
            exchange: job.exchange.clone(),
            market: job.market.clone(),
            kind_min: job.kind_min,
            rows,
        }])
        .first()
        .copied()
        .unwrap_or(false);
    log::info!(
        target: "moon_core::market::kline_fill", "kline fill: {} {} kind={} stored {count} bars: {stored}",
        job.exchange,
        job.market,
        job.kind_min
    );
    if stored {
        shared().note_landed(&job.exchange, &job.market);
    }
}
