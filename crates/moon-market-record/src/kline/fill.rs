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
//! the worker itself at most [`MAX_ATTEMPTS`] times, each as soon as the host is open again
//! ([`retry_wait`]); a turn that finds the host closed again sends nothing and is not one of them
//! ([`spends_attempt`]). A window that keeps failing after that is offered to the chart again only
//! once its own [`RETRY_AFTER`] ran out, so it costs at most [`MAX_ATTEMPTS`] attempts every few
//! minutes, never a storm.
//!
//! Every host has a queue and workers of its own ([`Lane`]); what a chart the user opened asks for
//! ([`Priority::Now`]) goes ahead of the background work in it.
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

use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::cache::{KlineCache, MergeItem};
use crate::candles::ChartCandle;
pub use crate::fetch::gate::Priority;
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

/// Attempts one window gets from the worker before it waits for the chart to ask again
/// ([`spends_attempt`] says which turns are one).
pub const MAX_ATTEMPTS: u32 = 3;

/// The longest wait between two attempts at a window that failed for a passing reason (refused,
/// overdue, transport), and the wait before the chart may ask for it again after the last one.
pub const RETRY_AFTER: Duration = Duration::from_secs(120);

/// Requests one host is asked at once. The pace is the gate's; a second worker is for the time an
/// answer takes: one page that hangs until its timeout leaves the other to go on. Not more, because
/// every request in flight when a host goes down lengthens the wait the gate imposes on it.
const LANE_WORKERS: usize = 2;

/// Workers of a host beyond [`LANE_WORKERS`] that take [`Priority::Now`] jobs only: the others may
/// each be in the middle of a long background walk.
const NOW_WORKERS: usize = 1;

/// No page of one attempt is sent after this long.
const JOB_DEADLINE: Duration = Duration::from_secs(60);

/// Jobs one host has waiting at most before it turns background work away, and twice as many before
/// it does [`Priority::Now`]; who is turned away asks again at its next look.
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
    priority: Priority,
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
    /// Attempts spent before this one, see [`spends_attempt`].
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
    /// Taken back before it was sent: `[asked.0, left_to)` may be asked for again at once.
    Withdrawn { left_to: i64 },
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
    /// Per host, asked windows not settled yet.
    queued: HashMap<&'static str, usize>,
    /// Per memo key, which of the `queued` windows are its own — what a caller that waits for
    /// ITS windows reads (the station's candle tool), so a neighbour's slow walk is not waited on.
    in_flight: HashMap<MemoKey, Vec<(i64, i64)>>,
}

impl FillState {
    /// Counts one asked window as queued, for its host and under its key.
    fn enqueue(&mut self, host: &'static str, key: &MemoKey, asked: (i64, i64)) {
        *self.queued.entry(host).or_default() += 1;
        self.in_flight.entry(key.clone()).or_default().push(asked);
    }

    /// Counts one queued window as settled (or never sent), dropping a key with none left so the
    /// map holds only keys with work in flight.
    fn release(&mut self, host: &'static str, key: &MemoKey, asked: (i64, i64)) {
        if let Some(count) = self.queued.get_mut(host) {
            *count = count.saturating_sub(1);
        }
        if let Some(windows) = self.in_flight.get_mut(key) {
            windows.retain(|window| *window != asked);
            if windows.is_empty() {
                self.in_flight.remove(key);
            }
        }
    }
}

/// The process-wide top-up service: a [`Lane`] per host, started on its first use.
pub struct KlineFill {
    state: Mutex<FillState>,
    /// Bumped whenever any top-up stored rows, so a chart can skip the keyed lookup on a frame
    /// where nothing landed anywhere.
    landed_any: AtomicU64,
    /// The hosts asked so far.
    lanes: Mutex<HashMap<&'static str, Arc<Lane>>>,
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
        lanes: Mutex::new(HashMap::new()),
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
    /// including one waiting for its next attempt.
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
    ///     priority: Who it is for. A [`Priority::Now`] request also moves up what background work
    ///         has queued of the same market and kind.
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
        priority: Priority,
    ) -> usize {
        self.request_pieces(cache, exchange, venue, market, window, priority)
            .len()
    }

    /// [`Self::request`] for a caller that may [`Self::withdraw`] what it queued: the stretches of
    /// its jobs.
    pub fn request_pieces(
        &self,
        cache: &KlineCache,
        exchange: &str,
        venue: Venue,
        market: &str,
        window: FillWindow,
        priority: Priority,
    ) -> Vec<(i64, i64)> {
        let Some(route) = kline_route(venue) else {
            return Vec::new();
        };
        let now_ms = crate::clock::now_unix_ms_i64();
        let Some(window) = clamp_to_depth(route, window, now_ms) else {
            return Vec::new();
        };
        let host = route.host();
        let Some(lane) = self.lane(host) else {
            return Vec::new();
        };
        let pieces = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let most = match priority {
                Priority::Now => 2 * MAX_QUEUED,
                Priority::Background => MAX_QUEUED,
            };
            let room = most.saturating_sub(state.queued.get(host).copied().unwrap_or(0));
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
            for &piece in &pieces {
                state.enqueue(host, &key, piece);
            }
            pieces
        };
        if priority == Priority::Now {
            lane.move_up(exchange, market, window.kind_min);
        }
        for &(from, to) in &pieces {
            log::info!(
                target: "moon_core::market::kline_fill", "kline fill: asked {exchange} {market} kind={} {from}..{to}",
                window.kind_min
            );
            lane.push(Job {
                priority,
                cache: cache.clone(),
                exchange: exchange.to_string(),
                market: market.to_string(),
                route,
                category: bybit_category(venue, market),
                kind_min: window.kind_min,
                asked: (from, to),
                left_to: to,
                attempt: 0,
            });
        }
        pieces
    }

    /// Take back background jobs of this market that no worker is on: they wait for their turn or for
    /// another attempt. A request on its way is left to end, and so is what a chart has asked for
    /// since.
    ///
    /// Args:
    ///     pieces: What [`Self::request_pieces`] answered this very caller: what another one has
    ///         queued there is not its to take.
    ///
    /// Returns:
    ///     Whether nothing of them is on its way any more, taken now or ended before.
    pub fn withdraw(
        &self,
        exchange: &str,
        venue: Venue,
        market: &str,
        kind_min: u32,
        pieces: &[(i64, i64)],
    ) -> bool {
        let Some(route) = kline_route(venue) else {
            return false;
        };
        let lane = {
            let lanes = self.lanes.lock().unwrap_or_else(|e| e.into_inner());
            lanes.get(route.host()).cloned()
        };
        let taken = lane.map_or_else(Vec::new, |lane| {
            lane.take_back(|job| {
                job.priority == Priority::Background
                    && job.kind_min == kind_min
                    && pieces.contains(&job.asked)
                    && job.market == market
                    && job.exchange == exchange
            })
        });
        for job in &taken {
            let left_to = job.left_to;
            self.settle(job, Settle::Withdrawn { left_to });
        }
        let key = (exchange.to_string(), market.to_string(), kind_min);
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let left = state.in_flight.get(&key).into_iter().flatten();
        !left.into_iter().any(|window| pieces.contains(window))
    }

    /// How long the host of `venue` will not be asked yet, seconds: it refused, or did not answer.
    /// `None` where it may be asked now.
    pub fn closed_for(&self, venue: Venue) -> Option<u32> {
        gate::shared().refused_for(kline_route(venue)?.host(), Instant::now())
    }

    /// The lane of `host`, started when it has none; `None` when it cannot be, and the next request
    /// tries again.
    fn lane(&self, host: &'static str) -> Option<Arc<Lane>> {
        let mut lanes = self.lanes.lock().unwrap_or_else(|e| e.into_inner());
        match lanes.entry(host) {
            Entry::Occupied(lane) => Some(lane.get().clone()),
            Entry::Vacant(slot) => Some(slot.insert(Lane::start(host)?).clone()),
        }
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
        state.release(job.route.host(), &key, job.asked);
        let memo = state.memo.entry(key).or_default();
        let (from, to) = job.asked;
        match settle {
            Settle::Answered => {}
            Settle::GaveUp { left_to } | Settle::Withdrawn { left_to } => {
                memo.forget(from, to);
                if left_to < to {
                    memo.mark(left_to, to, None);
                }
                if matches!(settle, Settle::GaveUp { .. }) {
                    memo.mark(from, left_to, Some(Instant::now() + RETRY_AFTER));
                }
            }
            Settle::Unlisted => memo.mark(i64::MIN, i64::MAX, None),
        }
    }
}

/// The queue of one host and the workers that serve it.
///
/// Hosts are apart because their budgets are: a venue that answers slowly, or not at all, holds up
/// only the charts of its own markets. Within a host the [`ReplayGate`] books the instant of every
/// request, so its workers send no faster together than one would be allowed to.
#[derive(Default)]
struct Lane {
    work: Mutex<LaneWork>,
    wake: Condvar,
}

/// What a [`Lane`] has to do.
#[derive(Default)]
struct LaneWork {
    queue: VecDeque<Job>,
    /// Attempts put off, each with the instant it is due.
    waiting: Vec<(Instant, Job)>,
}

impl LaneWork {
    /// The next job due at `now` for a worker that serves `priorities`, in their order: of one
    /// priority, a job that waited goes before one that has just come. Otherwise when to look again,
    /// `None` with nothing waiting.
    ///
    /// Background work goes in the order it was asked. Of the [`Priority::Now`] jobs those of the
    /// market asked last go first, in their own order: it is the one looked at, and a trader who steps
    /// through coins has left the others behind.
    fn next(&mut self, now: Instant, priorities: &[Priority]) -> Result<Job, Option<Instant>> {
        for &priority in priorities {
            let due = |(at, job): &(Instant, Job)| *at <= now && job.priority == priority;
            if let Some(due) = self.waiting.iter().position(due) {
                return Ok(self.waiting.remove(due).1);
            }
            let mut of_priority = self.queue.iter().filter(|job| job.priority == priority);
            let first = match priority {
                Priority::Now => of_priority.next_back(),
                Priority::Background => of_priority.next(),
            };
            let queued = first.and_then(|first| {
                let same = |job: &Job| {
                    job.priority == priority
                        && job.market == first.market
                        && job.exchange == first.exchange
                };
                self.queue.iter().position(same)
            });
            if let Some(job) = queued.and_then(|at| self.queue.remove(at)) {
                return Ok(job);
            }
        }
        let served = |(_, job): &&(Instant, Job)| priorities.contains(&job.priority);
        Err(self.waiting.iter().filter(served).map(|(at, _)| *at).min())
    }
}

impl Lane {
    /// Starts the workers of `host`, or `None` when not one of them would start.
    fn start(host: &'static str) -> Option<Arc<Self>> {
        let lane = Arc::new(Self::default());
        // One client, so that the workers share the connections it keeps open.
        let agent = rest::agent();
        let started = (0..LANE_WORKERS + NOW_WORKERS)
            .filter(|&worker| {
                let priorities: &[Priority] = match worker < LANE_WORKERS {
                    true => &[Priority::Now, Priority::Background],
                    false => &[Priority::Now],
                };
                let (lane, agent) = (lane.clone(), agent.clone());
                let spawned = std::thread::Builder::new()
                    .name(format!("kline-fill:{host}"))
                    .spawn(move || lane.run(&agent, priorities));
                if let Err(error) = &spawned {
                    log::warn!(target: "moon_core::market::kline_fill", "kline fill: a worker of {host} did not start: {error}");
                }
                spawned.is_ok()
            })
            .count();
        (started > 0).then_some(lane)
    }

    /// Queues a job behind those already waiting.
    fn push(&self, job: Job) {
        self.lock().queue.push_back(job);
        // All: the one woken might not serve this priority.
        self.wake.notify_all();
    }

    /// Makes the jobs still queued of one market and kind [`Priority::Now`] ones, asked last.
    fn move_up(&self, exchange: &str, market: &str, kind_min: u32) {
        let mut work = self.lock();
        let LaneWork { queue, waiting } = &mut *work;
        let asked = |job: &Job| {
            job.market == market && job.kind_min == kind_min && job.exchange == exchange
        };
        let (mut last, before): (VecDeque<Job>, VecDeque<Job>) =
            std::mem::take(queue).into_iter().partition(asked);
        *queue = before;
        queue.append(&mut last);
        for job in queue
            .iter_mut()
            .chain(waiting.iter_mut().map(|(_, job)| job))
        {
            if asked(job) {
                job.priority = Priority::Now;
            }
        }
        drop(work);
        self.wake.notify_all();
    }

    /// Takes out the jobs `of` names, those waiting for another attempt among them.
    fn take_back(&self, of: impl Fn(&Job) -> bool) -> Vec<Job> {
        let mut work = self.lock();
        let (mut taken, queue): (VecDeque<Job>, VecDeque<Job>) =
            std::mem::take(&mut work.queue).into_iter().partition(&of);
        work.queue = queue;
        let put_off = work.waiting.extract_if(.., |(_, job)| of(job));
        taken.extend(put_off.map(|(_, job)| job));
        taken.into()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, LaneWork> {
        self.work.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One worker: an attempt at a time, the remainder of a failed one put off.
    fn run(&self, agent: &ureq::Agent, priorities: &[Priority]) {
        let gate = gate::shared();
        loop {
            let job = self.take(priorities);
            if let Some((wait, retry)) = attempt(agent, gate, job) {
                self.lock().waiting.push((Instant::now() + wait, retry));
                // Another worker may be asleep until a later instant than this one.
                self.wake.notify_all();
            }
        }
    }

    /// Waits for the next job of `priorities` that is due.
    fn take(&self, priorities: &[Priority]) -> Job {
        let mut work = self.lock();
        loop {
            let now = Instant::now();
            work = match work.next(now, priorities) {
                Ok(job) => return job,
                Err(Some(at)) => {
                    let wait = at.saturating_duration_since(now);
                    let woken = self.wake.wait_timeout(work, wait);
                    woken.unwrap_or_else(|e| e.into_inner()).0
                }
                Err(None) => self.wake.wait(work).unwrap_or_else(|e| e.into_inner()),
            };
        }
    }
}

/// How long the remainder of a failed attempt waits: as long as the host is closed (`closed_s`, from
/// [`ReplayGate::refused_for`]), and [`RETRY_AFTER`] where it is open and the failure was the
/// attempt's own. Never longer than that: a ban of hours must not hold a queue slot for hours.
fn retry_wait(closed_s: Option<u32>) -> Duration {
    closed_s.map_or(RETRY_AFTER, |s| {
        Duration::from_secs(u64::from(s)).min(RETRY_AFTER)
    })
}

/// Whether an attempt counts toward [`MAX_ATTEMPTS`]. One the gate stopped before anything was sent
/// (`closed_s`, how long the host is closed yet) does not: a host that is down for a minute would use up all
/// three on a window nobody has asked it for. Unless the host is closed for so long that the window
/// is better given back to who asked than kept waiting.
fn spends_attempt(closed_s: Option<u32>) -> bool {
    closed_s.is_none_or(|s| u64::from(s) >= RETRY_AFTER.as_secs())
}

/// Makes one attempt at a job's remaining window and stores what it fetched.
///
/// Returns:
///     The job again, for the remainder still to fetch, and how long it is to wait, when the attempt
///     failed for a passing reason and attempts are left; `None` once the window is settled.
fn attempt(agent: &ureq::Agent, gate: &ReplayGate, job: Job) -> Option<(Duration, Job)> {
    let host = job.route.host();
    let kind_ms = job.kind_min as i64 * 60_000;
    // Newest page first: a stop leaves an OLDER remainder, and a venue that keeps only so much
    // history stops at its edge having answered everything it has.
    let page_bars = job.route.page_bars(job.kind_min);
    let mut spans = page_spans(job.asked.0, job.left_to - 1, kind_ms, page_bars);
    spans.reverse();
    let asked_at = Instant::now();
    let walk = match gate.claim(host, asked_at) {
        Ok(()) => walk_klines(
            agent,
            gate,
            job.priority,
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
            sent: false,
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
        // Nothing failed: the pages did not fit into one attempt, and the rest goes on.
        WalkEnd::Overdue if walk.answered > 0 => Some((Duration::ZERO, Job { left_to, ..job })),
        WalkEnd::RateLimited | WalkEnd::Overdue | WalkEnd::Failed(_) => {
            // One stopped by the gate was not sent at all, and that shows nowhere else.
            log::info!(
                target: "moon_core::market::kline_fill", "kline fill: {} kind={} on {host}, attempt {}: {:?}",
                job.market,
                job.kind_min,
                job.attempt + 1,
                walk.end
            );
            let closed_s = gate.refused_for(host, Instant::now());
            // A host that has just opened again was closed all the same.
            let unsent_s = (!walk.sent).then_some(closed_s.unwrap_or(0));
            let attempt = job.attempt + u32::from(spends_attempt(unsent_s));
            if attempt < MAX_ATTEMPTS {
                let wait = retry_wait(closed_s);
                let rest = Job {
                    left_to,
                    attempt,
                    ..job
                };
                return Some((wait, rest));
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
