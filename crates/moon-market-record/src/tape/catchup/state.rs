//! Recorder-owned planning, latches and settlements; the fetch thread never owns a tape cache.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc,
    atomic::Ordering,
    mpsc::{self, Sender},
};

use super::control::Control;
use super::executor::{Failure, Fault, PassResult};
use super::{CatchupJob, CatchupPlan, CatchupTrade, Latch, PlanningWindow, Shape};
use super::{control, known::Known, tail_only};
use crate::ids::{KeepMap, TradeId};
use crate::settings::LiveWindow;
use crate::store::trade::TradeCache;
use crate::wire::CatchupFailReason;
use moon_tape_model::coverage::Coverage;

const HOUR_MS: i64 = 3_600_000;

/// Warn lines one pass writes per failure reason; the summary line counts the rest.
pub(super) const WARN_PER_REASON: usize = 5;

/// Jobs one pass carries; the rest stay pending for the next pass, which starts as soon as this
/// one settles. Under the shared venue gate (100 ms per request, a few pages per job) a pass of
/// this size settles in minutes, so the station's counters and log move while a backlog drains.
pub(super) const PASS_JOBS: usize = 200;

#[cfg(test)]
thread_local! {
    /// Recount span reads issued on this thread, so tests can count them.
    pub(super) static SPAN_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Start the recount's read of every span one market holds.
fn read_spans(
    cache: &TradeCache,
    (exchange, market): &(String, String),
) -> mpsc::Receiver<rusqlite::Result<Vec<(i64, i64)>>> {
    #[cfg(test)]
    SPAN_READS.with(|reads| reads.set(reads.get() + 1));
    cache.held_spans_start(exchange, market, i64::MIN, i64::MAX)
}

/// The version a queue entry plans with: its own copy, else the protection set's. `None` only
/// for an entry whose trade the protection set no longer holds, which no path creates.
fn queued<'a>(known: &'a Known, id: &TradeId, entry: &'a Queued) -> Option<&'a CatchupTrade> {
    entry.as_deref().or_else(|| known.get(id))
}

/// A queued trade's own copy, or `None` when it is the version [`RecorderCatchup::known`] holds.
///
/// The queues used to hold a full clone of every trade, so a station with tens of cores kept each
/// historical trade resident two or three times (#1081). `None` costs one pointer. A queue entry
/// keeps its own copy only where the protection set has since been overwritten with a different
/// version of that trade (a live close's `protect` after the listing queued it), so what the
/// queue plans with stays exactly what it was queued with.
type Queued = Option<Box<CatchupTrade>>;

/// Pending rows and refusals are owned by the recorder, alongside its sole cache handle.
pub struct RecorderCatchup {
    host: Host,
    pending: HashMap<TradeId, Queued>,
    latched: HashMap<TradeId, Latch>,
    complete: HashSet<TradeId>,
    /// Cap clean core answers for tails and unlisted gaps independently of hourly retries.
    core_gap_tries: HashMap<TradeId, u8>,
    /// Final tail IDs remain countable until a setting change or retention expires them.
    tail_final: HashSet<TradeId>,
    /// Retained coverage can outlive catch-up's shorter archive-reach settlement horizon.
    tape_complete: HashSet<TradeId>,
    /// Resolved identities also protect retained tape during later purge planning.
    known: Known,
    /// Skipped trades ([`control::skipped`]) remain known but never enter the fetch queue.
    skipped: HashMap<TradeId, Queued>,
    /// The skip rule (`record_emulator`, `tuner_only`) the queues were last routed under; `None`
    /// forces the next [`Self::route_skipped`] to walk them. Every row entering a queue is routed
    /// as it enters, so only a rule change or a wholesale refill can leave one in the wrong
    /// queue — walking both queues on every 250 ms tick found nothing to move otherwise.
    routed: Option<(bool, bool)>,
    worker: Option<Sender<Pass>>,
    active: bool,
    hour: Option<i64>,
    archive_bytes: u64,
    /// Last applied generation; settings changes invalidate settled source decisions.
    switch_gen: u64,
    /// Markets whose fetched tape the disk reserve refused to file during the running pass.
    refused: HashSet<(String, String)>,
    /// Poll-only maintenance runs before another historical pass may start.
    retention: crate::tape::retention::Retention,
    /// Completion timestamps support a rolling catch-up throughput estimate.
    completions: std::collections::VecDeque<(i64, u32)>,
    rate_started: Option<i64>,
    /// Settlements cannot synchronously read coverage behind cache maintenance.
    deferred_finish: Option<(PassResult, i64)>,
    /// Rows [`Self::prune`] dropped from the protection set since the recorder last took them
    /// ([`Self::take_expired`]): a listed row may still owe a deal-chart reader the rest of its
    /// hour, which the recorder's closed-trade map then serves from its own copy.
    expired_rows: Vec<CatchupTrade>,
    /// The running pass's trades not counted as filled yet, with their missing windows, by
    /// market: a window stored while the pass is still out counts at once ([`Self::filed`]).
    in_flight: HashMap<(String, String), Vec<(TradeId, Coverage)>>,
    /// Trades of the running pass [`Self::filed`] already counted, which the settlement must not
    /// count again.
    counted_early: HashSet<TradeId>,
    /// Coverage reads [`Self::filed`] queued behind its market's writes, answered on a later
    /// [`Self::tick`] so the recorder thread never waits on them.
    filed_reads: Vec<FiledRead>,
}

/// A market's span read queued behind the writes of one filing.
type FiledRead = (
    (String, String),
    mpsc::Receiver<rusqlite::Result<Vec<(i64, i64)>>>,
);

/// One serial fetch pass; continuation pages in the same UTC hour share the archive budget.
pub struct Pass {
    pub jobs: Vec<CatchupJob>,
    pub archive_bytes: u64,
}

/// Host services used at their original call sites, without coupling to the session queue.
pub struct Host {
    pub window: LiveWindow,
    pub control: Arc<Control>,
    pub line: fn(&str),
    pub memory_now: fn() -> String,
    pub apply_price_keep: fn(Arc<KeepMap>),
    pub db_path: fn() -> std::path::PathBuf,
    pub start_worker: fn() -> Option<Sender<Pass>>,
}

impl RecorderCatchup {
    /// Create an idle scheduler without opening storage or starting a fetcher.
    pub fn new(host: Host) -> Self {
        Self {
            host,
            pending: Default::default(),
            latched: Default::default(),
            complete: Default::default(),
            core_gap_tries: Default::default(),
            tail_final: Default::default(),
            tape_complete: Default::default(),
            known: Default::default(),
            skipped: Default::default(),
            routed: Default::default(),
            worker: Default::default(),
            active: Default::default(),
            hour: Default::default(),
            archive_bytes: Default::default(),
            switch_gen: Default::default(),
            refused: Default::default(),
            retention: Default::default(),
            completions: Default::default(),
            rate_started: Default::default(),
            deferred_finish: Default::default(),
            expired_rows: Default::default(),
            in_flight: Default::default(),
            counted_early: Default::default(),
            filed_reads: Default::default(),
        }
    }

    /// Plan against the captured address policy and the current retention horizon.
    fn plan_refs<H: std::borrow::Borrow<Coverage>>(
        &self,
        trades: &[&CatchupTrade],
        held: impl Fn(&CatchupTrade) -> H,
        now_ms: i64,
        shape: &Shape,
        archives: bool,
    ) -> CatchupPlan {
        super::plan_refs(
            trades,
            held,
            &self.latched,
            shape,
            PlanningWindow {
                now_ms,
                edge: control::edge_ms(&self.host.window, now_ms),
                archives,
            },
            |trade| self.host.control.skipped(trade),
        )
    }

    /// Whether `id` is among the trades the catch-up and the retention know of.
    #[cfg(any(test, feature = "test-support"))]
    pub fn knows(&self, id: TradeId) -> bool {
        self.known.contains_key(&id)
    }

    /// The protection set's row for `id`, which answers a deal-chart reader for a listed trade
    /// through the tape peek path.
    pub fn known_trade(&self, id: &TradeId) -> Option<&CatchupTrade> {
        self.known.get(id)
    }

    /// Trades in the protection set, the fetch queue and the skipped set, for the recorder's
    /// summary line: what a station holds per trade inside its keep window (#1081).
    pub fn sizes(&self) -> (usize, usize, usize) {
        (self.known.len(), self.pending.len(), self.skipped.len())
    }

    /// Hand over the rows the protection set dropped past the retention edge since the last call.
    pub fn take_expired(&mut self) -> Vec<CatchupTrade> {
        std::mem::take(&mut self.expired_rows)
    }

    /// Merge live closes into the protection set independently of the fetch queue.
    pub fn protect(&mut self, trades: Vec<CatchupTrade>) {
        let busy = self.maintenance_busy();
        for trade in trades {
            if busy {
                self.retention
                    .recount_stale
                    .insert((trade.exchange.clone(), trade.market.clone()));
            }
            self.set_known(trade);
        }
    }

    /// Overwrite the protection set's version of `trade`. Each queue entry still reading the
    /// version being replaced first takes its own copy of it, so the overwrite changes what
    /// retention protects and never what the queue plans with — as when every queue held its
    /// own clone.
    fn set_known(&mut self, trade: CatchupTrade) {
        let id = trade.id;
        let shared = matches!(self.pending.get(&id), Some(None))
            || matches!(self.skipped.get(&id), Some(None));
        if let Some(old) = self.known.get(&id).filter(|_| shared) {
            let old = Box::new(old.clone());
            for entry in [self.skipped.get_mut(&id), self.pending.get_mut(&id)]
                .into_iter()
                .flatten()
            {
                if entry.is_none() {
                    *entry = Some(old.clone());
                }
            }
        }
        self.known.insert(id, trade);
    }
    /// Each distinct market of the known trades, once.
    fn known_markets(&self) -> HashSet<(String, String)> {
        self.known
            .values()
            .map(|t| (t.exchange.clone(), t.market.clone()))
            .collect()
    }

    /// Whether cache maintenance can currently delay synchronous readers.
    pub fn maintenance_busy(&self) -> bool {
        use crate::tape::retention::Phase;
        matches!(
            self.retention.phase,
            Phase::Inventory { .. } | Phase::Trim { .. } | Phase::Recount { .. }
        )
    }

    /// Poll retention without waiting on the cache worker; queued narrowing keeps catch-up paused.
    pub fn retention_tick(
        &mut self,
        cache: &TradeCache,
        now: i64,
        live: &HashMap<crate::tape::Key, Coverage>,
        shape: &Shape,
    ) -> bool {
        use crate::store::trade::{Compact, CompactFail, TrimProgress};
        use crate::tape::retention::{self, Phase};
        use crate::wire::{PurgeFail, TapePurge};
        use std::sync::mpsc::TryRecvError;
        if !self.host.control.enabled() {
            return false;
        }
        let wanted = self.host.control.take_purge_wanted();
        if wanted {
            self.host
                .control
                .status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .purge = Some(TapePurge::Running { done: 0, total: 0 });
        }
        if self.host.control.record_emulator() && !self.host.control.tuner_only() {
            self.retention.attributed_deferred = false;
        }
        let deferred = self.retention.attributed_deferred
            && self
                .host
                .control
                .listings_complete(self.host.control.relist_gen())
            && self.retention.retry_at.is_none_or(|at| now >= at);
        let hourly = self.host.window.retention_edge_ms(now).is_some()
            && self.retention.hour != Some(now.div_euclid(HOUR_MS))
            && self.retention.retry_at.is_none_or(|at| now >= at);
        let retry = self.retention.retry_at.is_some_and(|at| now >= at);
        if wanted || hourly || retry || deferred {
            if matches!(self.retention.phase, Phase::Idle) {
                self.retention.phase = Phase::Listing {
                    since: now,
                    generation: self.host.control.relist_gen(),
                };
            } else if wanted {
                // Preserve a narrowing request arriving during maintenance for the next pass.
                self.host.control.request_purge();
            }
        }
        let phase = std::mem::replace(&mut self.retention.phase, Phase::Idle);
        let mut status = None;
        self.retention.phase = match phase {
            Phase::Idle => Phase::Idle,
            Phase::Listing { since, generation } => {
                let since = if generation == self.host.control.relist_gen() {
                    since
                } else {
                    now
                };
                let generation = if generation == self.host.control.relist_gen() {
                    generation
                } else {
                    self.host.control.relist_gen()
                };
                let complete = self.host.control.listings_complete(generation);
                if !self.active && (complete || now.saturating_sub(since) >= 600_000) {
                    if !complete {
                        // This pass keeps all tape of every market; say which cores held it.
                        let cores = self.host.control.unlisted(generation).map_or_else(
                            || "core list not received yet".to_string(),
                            |cores| format!("cores not listed: {cores:?}"),
                        );
                        (self.host.line)(&format!(
                            "retention: listings incomplete after 10 min, nothing is deleted \
                             this pass; {cores}"
                        ));
                    }
                    self.retention.hour = Some(now.div_euclid(HOUR_MS));
                    self.retention.pass_started = Some(now);
                    status = Some(TapePurge::Running { done: 0, total: 0 });
                    Phase::Inventory {
                        rx: cache.inventory_start(),
                        generation,
                        complete,
                    }
                } else {
                    Phase::Listing { since, generation }
                }
            }
            Phase::Inventory {
                rx,
                generation,
                complete,
            } => match rx.try_recv() {
                Ok(Ok(inventory)) if generation == self.host.control.relist_gen() => {
                    self.retention.attributed_deferred = !complete
                        && (!self.host.control.record_emulator() || self.host.control.tuner_only());
                    let incomplete = if complete {
                        HashSet::new()
                    } else {
                        inventory
                            .keys
                            .iter()
                            .cloned()
                            .chain(live.keys().cloned())
                            .chain(
                                self.known
                                    .values()
                                    .map(|t| (t.exchange.clone(), t.market.clone())),
                            )
                            .collect()
                    };
                    // Borrowed, not cloned: a copy of the whole set here was the hourly step
                    // toward the out-of-memory kill on a 70-core station (#1081).
                    self.host.control.publish_phase(retention::KEEP_MAP);
                    let built = std::time::Instant::now();
                    let keep = retention::keep_map(
                        &inventory,
                        self.known.values(),
                        live,
                        &incomplete,
                        retention::KeepPolicy {
                            edge: self.host.window.retention_edge_ms(now),
                            listed_from: control::edge_ms(&self.host.window, now),
                            record_emulator: self.host.control.record_emulator(),
                            tuner_only: self.host.control.tuner_only(),
                            shape: *shape,
                        },
                    );
                    log::info!(
                        "tape retention: keep map of {} market(s), {} span(s) from {} known trade(s) built in {:.1} s, {}",
                        keep.len(),
                        keep.values().map(|held| held.spans().len()).sum::<usize>(),
                        self.known.len(),
                        built.elapsed().as_secs_f64(),
                        (self.host.memory_now)()
                    );
                    let keep = Arc::new(keep);
                    // The price history follows the tape's switches: once the listing is whole,
                    // a narrowed rule drops the same trades' prices.
                    let rule = (
                        self.host.control.record_emulator(),
                        self.host.control.tuner_only(),
                    );
                    if complete && (!rule.0 || rule.1) {
                        (self.host.apply_price_keep)(Arc::clone(&keep));
                    }
                    let progress = Arc::new(TrimProgress::default());
                    let rx = cache.trim_start(keep, Compact::Incremental, Some(progress.clone()));
                    Phase::Trim { rx, progress }
                }
                Ok(Ok(_)) => Phase::Listing {
                    since: now,
                    generation: self.host.control.relist_gen(),
                },
                Err(TryRecvError::Empty) => Phase::Inventory {
                    rx,
                    generation,
                    complete,
                },
                result => {
                    status = Some(self.retention_delete_failed(result, now));
                    Phase::Idle
                }
            },
            Phase::Trim { rx, progress } => match rx.try_recv() {
                Ok(Ok(outcome)) => {
                    self.sync_switches();
                    self.complete.clear();
                    self.tape_complete.clear();
                    // Reads issued now already see every protect that landed during the trim.
                    self.retention.recount_stale.clear();
                    self.retention.recount_all = false;
                    let mut recount = retention::Recount::default();
                    for key in self.known_markets() {
                        let rx = read_spans(cache, &key);
                        recount.reads.insert(key, rx);
                    }
                    log::info!(
                        "tape retention: trim done {:.1} s into the pass, file {} -> {} bytes; reading the spans of {} market(s), {}",
                        self.pass_seconds(now),
                        outcome.bytes_before,
                        outcome.bytes_after,
                        recount.reads.len(),
                        (self.host.memory_now)()
                    );
                    Phase::Recount {
                        recount,
                        failure: outcome.compacted.err(),
                        freed: outcome.bytes_before.saturating_sub(outcome.bytes_after),
                    }
                }
                Err(TryRecvError::Empty) => {
                    status = Some(TapePurge::Running {
                        done: progress.done.load(Ordering::Relaxed),
                        total: progress.total.load(Ordering::Relaxed),
                    });
                    Phase::Trim { rx, progress }
                }
                result => {
                    status = Some(self.retention_delete_failed(result, now));
                    Phase::Idle
                }
            },
            Phase::Recount {
                mut recount,
                mut failure,
                freed,
            } => {
                // Only the markets a protect or an eviction touched are read again; the rest keep
                // their answers, so the phase converges however often live trades close.
                let mut stale = std::mem::take(&mut self.retention.recount_stale);
                if std::mem::take(&mut self.retention.recount_all) {
                    stale.extend(self.known_markets());
                }
                for key in stale {
                    if !recount.reread.insert(key.clone()) {
                        // One re-read per market per recount bounds the phase under any close
                        // rate; a later close is judged from that answer and at worst stays
                        // pending, which the next catch-up pass checks against the cache again.
                        continue;
                    }
                    match recount.reads.entry(key) {
                        // One read per market at a time: a close faster than a read answers
                        // queues the re-read instead of discarding the one in flight.
                        Entry::Occupied(open) => {
                            recount.rerun.insert(open.key().clone());
                        }
                        Entry::Vacant(slot) => {
                            let rx = read_spans(cache, slot.key());
                            slot.insert(rx);
                        }
                    }
                }
                recount.reads.retain(|key, rx| match rx.try_recv() {
                    Ok(Ok(spans)) => {
                        recount.spans += spans.len();
                        recount
                            .held
                            .insert(key.clone(), Some(Coverage::from_spans(spans)));
                        false
                    }
                    Err(TryRecvError::Empty) => true,
                    _ => {
                        failure = Some(CompactFail::Other);
                        recount.held.insert(key.clone(), None);
                        false
                    }
                });
                let due: Vec<_> = recount
                    .rerun
                    .iter()
                    .filter(|key| !recount.reads.contains_key(*key))
                    .cloned()
                    .collect();
                for key in due {
                    recount.rerun.remove(&key);
                    let rx = read_spans(cache, &key);
                    recount.reads.insert(key, rx);
                }
                if !recount.reads.is_empty() {
                    // A re-read market keeps its earlier answer here, so the bar never moves back.
                    let done = recount.held.len() as u64;
                    let unread = recount
                        .reads
                        .keys()
                        .filter(|key| !recount.held.contains_key(*key))
                        .count() as u64;
                    status = Some(TapePurge::Running {
                        done,
                        total: done + unread,
                    });
                    Phase::Recount {
                        recount,
                        failure,
                        freed,
                    }
                } else {
                    let complete: HashSet<TradeId> = self
                        .known
                        .values()
                        .filter(|t| {
                            recount
                                .held
                                .get(&(t.exchange.clone(), t.market.clone()))
                                .and_then(Option::as_ref)
                                .is_some_and(|held| held.covers(&super::needed(t, shape)))
                        })
                        .map(|t| t.id)
                        .collect();
                    log::info!(
                        "tape retention: recount read {} span(s) of {} market(s) and judged {} known trade(s), {} complete; pass done in {:.1} s, {}",
                        recount.spans,
                        recount.held.len(),
                        self.known.len(),
                        complete.len(),
                        self.pass_seconds(now),
                        (self.host.memory_now)()
                    );
                    self.tape_complete = complete.clone();
                    self.complete = complete;
                    // Every rebuilt entry reads the protection set's version, as the clones did.
                    self.pending = self
                        .known
                        .iter()
                        .filter(|(id, t)| {
                            !self.complete.contains(id)
                                && self.latched.get(id) != Some(&Latch::Permanent)
                                && !self.host.control.skipped(t)
                                && t.close_ms >= control::edge_ms(&self.host.window, now)
                        })
                        .map(|(id, _)| (*id, None))
                        .collect();
                    self.publish_pending();
                    self.retention.hour = Some(now.div_euclid(HOUR_MS));
                    self.retention.retry_at = failure
                        .filter(|failure| *failure != CompactFail::NotShrinkable)
                        .map(|_| now + 60_000);
                    status = Some(match failure {
                        None => TapePurge::Done {
                            at_ms: now,
                            freed_bytes: freed,
                        },
                        Some(f) => TapePurge::Failed {
                            at_ms: now,
                            reason: match f {
                                CompactFail::NoRoom => PurgeFail::NoRoom,
                                CompactFail::NotShrinkable => PurgeFail::NotShrinkable,
                                CompactFail::Deferred => PurgeFail::Deferred,
                                CompactFail::Other => PurgeFail::Other,
                            },
                        },
                    });
                    self.retention.summary_minute = None;
                    Phase::Idle
                }
            }
        };
        if self.retention.summary_minute != Some(now.div_euclid(60_000)) {
            self.publish_storage(now);
            self.retention.summary_minute = Some(now.div_euclid(60_000));
        }
        let purging =
            !matches!(self.retention.phase, Phase::Idle) || self.host.control.purge_wanted();
        if purging && !matches!(status, Some(TapePurge::Running { .. })) {
            // Listing, inventory, recount and queued passes must not expose a prior Done.
            status = Some(TapePurge::Running { done: 0, total: 0 });
        }
        if let Some(purge) = status {
            self.host
                .control
                .status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .purge = Some(purge);
        }
        self.host.control.publish_phase(self.retention.phase.code());
        if !self.maintenance_busy() {
            if let Some((result, at)) = self.deferred_finish.take() {
                self.finish(cache, result, at);
            }
        }
        purging
    }

    /// Seconds since the running retention pass left its listing wait, for its log lines.
    fn pass_seconds(&self, now: i64) -> f64 {
        self.retention
            .pass_started
            .map_or(0.0, |started| now.saturating_sub(started) as f64 / 1000.0)
    }

    /// Inventory and delete failures share room-pressure reporting and the same retry backoff.
    fn retention_delete_failed<T>(
        &mut self,
        result: Result<rusqlite::Result<T>, mpsc::TryRecvError>,
        now: i64,
    ) -> crate::wire::TapePurge {
        use crate::wire::{PurgeFail, TapePurge};
        let no_room = matches!(result, Ok(Err(ref error))
            if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull));
        self.retention.retry_at = Some(now + if no_room { HOUR_MS } else { 60_000 });
        TapePurge::Failed {
            at_ms: now,
            reason: if no_room {
                PurgeFail::DeleteNoRoom
            } else {
                PurgeFail::DeleteFailed
            },
        }
    }

    /// Report complete known trades by close age, and main plus WAL bytes once per minute.
    fn publish_storage(&self, now: i64) {
        self.publish_storage_at(now, &(self.host.db_path)());
    }

    /// Read a specified cache file so reporting can be verified against isolated fixtures.
    fn publish_storage_at(&self, now: i64, path: &std::path::Path) {
        let mut ages = std::collections::BTreeMap::<u16, (u32, u32)>::new();
        let mut count = 0u32;
        for trade in self
            .known
            .values()
            .filter(|t| self.tape_complete.contains(&t.id))
        {
            count = count.saturating_add(1);
            let days = (now.saturating_sub(trade.close_ms).max(0) / 86_400_000).min(u16::MAX as i64)
                as u16;
            let row = ages.entry(days).or_default();
            if trade.emulator {
                row.1 += 1;
            } else {
                row.0 += 1;
            }
        }
        let mut wal = path.as_os_str().to_os_string();
        wal.push("-wal");
        let bytes = [path, std::path::Path::new(&wal)]
            .iter()
            .filter_map(|p| std::fs::metadata(p).ok())
            .map(|m| m.len())
            .sum();
        let mut status = self
            .host
            .control
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        status.db_bytes = Some(bytes);
        status.tape_trades = Some(count);
        status.tape_ages = ages
            .into_iter()
            .map(|(days, (plain, emulator))| crate::wire::TapeAge {
                days,
                plain,
                emulator,
            })
            .collect();
    }
    /// Merge session pages without duplicating a trade already waiting for recovery.
    pub fn submit(&mut self, trades: Vec<CatchupTrade>) {
        if !self.active {
            self.sync_switches();
        }
        for trade in trades {
            let id = trade.id;
            if self.host.control.skipped(&trade) {
                self.pending.remove(&id);
                self.skipped.insert(id, None);
                self.known.insert(id, trade);
                continue;
            }
            self.skipped.remove(&id);
            if !self.complete.contains(&id) && self.latched.get(&id) != Some(&Latch::Permanent) {
                self.pending.insert(id, None);
                self.known.insert(id, trade);
            } else {
                // A pending entry left in place keeps the version it was queued with.
                self.set_known(trade);
            }
        }
        self.publish_pending();
    }

    /// Plan borrowed pending rows with a coverage answer owned by each test or caller.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn prepare(
        &mut self,
        held: impl Fn(&CatchupTrade) -> Coverage,
        now_ms: i64,
        shape: &Shape,
        archives: bool,
    ) -> CatchupPlan {
        self.prepare_with(held, now_ms, shape, archives)
    }

    /// Plan with reference-counted coverage shared by every trade of one market.
    pub(super) fn prepare_shared(
        &mut self,
        held: impl Fn(&CatchupTrade) -> std::rc::Rc<Coverage>,
        now_ms: i64,
        shape: &Shape,
        archives: bool,
    ) -> CatchupPlan {
        self.prepare_with(held, now_ms, shape, archives)
    }

    /// Apply one plan and its freshness/completion settlements without cloning pending rows.
    /// `archives` comes from the caller's switch snapshot, so one tick never mixes generations.
    fn prepare_with<H: std::borrow::Borrow<Coverage>>(
        &mut self,
        held: impl Fn(&CatchupTrade) -> H,
        now_ms: i64,
        shape: &Shape,
        archives: bool,
    ) -> CatchupPlan {
        self.prune(now_ms);
        self.route_skipped();
        let ready: Vec<_> = self
            .pending
            .iter()
            .filter_map(|(id, entry)| queued(&self.known, id, entry))
            .collect();
        let batch = if archives {
            self.plan_refs(&ready, held, now_ms, shape, true)
        } else {
            self.plan_refs(&ready, held, now_ms, shape, false)
        };
        for &(id, retry_at) in &batch.too_fresh_ids {
            self.latched.insert(id, Latch::Fresh(retry_at));
        }
        for &id in &batch.permanent_ids {
            self.latched.insert(id, Latch::Permanent);
            self.pending.remove(&id);
        }
        self.tail_final.extend(&batch.tail_final_ids);
        for &id in &batch.complete_ids {
            self.complete.insert(id);
            self.tape_complete.insert(id);
            self.pending.remove(&id);
            self.core_gap_tries.remove(&id);
        }
        self.publish_pending();
        batch
    }

    /// Queue a read of this market's stored spans behind the writes just filed, so the running
    /// pass's trades whose whole window is now stored count before the pass settles (#1258).
    pub fn filed(&mut self, cache: &TradeCache, exchange: &str, market: &str) {
        let key = (exchange.to_owned(), market.to_owned());
        let Some(jobs) = self.in_flight.get(&key) else {
            return;
        };
        let bounds = jobs
            .iter()
            .flat_map(|(_, missing)| missing.spans().iter().copied())
            .reduce(|(from, to), (f, t)| (from.min(f), to.max(t)));
        if let Some((from, to)) = bounds {
            let read = cache.held_spans_start(exchange, market, from, to);
            self.filed_reads.push((key, read));
        }
    }

    /// Count the trades the answered [`Self::filed`] reads show complete; unanswered reads wait
    /// for a later tick, failed ones leave the count to the settlement.
    fn collect_filed(&mut self) {
        let mut filled = 0_u32;
        let mut index = 0;
        while index < self.filed_reads.len() {
            let spans = match self.filed_reads[index].1.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    index += 1;
                    continue;
                }
                Ok(Ok(spans)) => Some(spans),
                Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => None,
            };
            let (key, _) = self.filed_reads.swap_remove(index);
            let (Some(spans), Some(jobs)) = (spans, self.in_flight.get_mut(&key)) else {
                continue;
            };
            let mut held = Coverage::none();
            for span in spans {
                held.add(span);
            }
            jobs.retain(|(id, missing)| {
                if !missing.minus(&held).is_empty() {
                    return true;
                }
                if self.complete.insert(*id) {
                    self.tape_complete.insert(*id);
                    self.counted_early.insert(*id);
                    filled += 1;
                }
                false
            });
        }
        if filled > 0 {
            let mut status = self
                .host
                .control
                .status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            status.filled = status.filled.saturating_add(filled);
        }
    }

    /// The disk reserve refused to file fetched tape: its job fails as `no_room`, not unnamed.
    pub fn filing_refused(&mut self, exchange: String, market: String) {
        self.refused.insert((exchange, market));
    }

    /// Evicted tape invalidates settled IDs so the next session listing checks coverage again.
    pub fn evicted(&mut self) {
        self.complete.clear();
        self.tape_complete.clear();
        if self.maintenance_busy() {
            self.retention.recount_all = true;
        }
    }

    /// Reconsider permanent refusals and completed IDs when source choices change.
    fn sync_switches(&mut self) -> (bool, bool) {
        let (generation, auto, archives) = self.host.control.switches();
        if self.switch_gen != generation {
            self.latched
                .retain(|_, latch| matches!(latch, Latch::RetryAfter(_)));
            self.complete.clear();
            self.tape_complete.clear();
            self.core_gap_tries.clear();
            self.tail_final.clear();
            for id in self.known.keys() {
                self.pending.insert(*id, None);
            }
            // The refill queued skipped rows too; route every entry again.
            self.routed = None;
            self.switch_gen = generation;
        }
        self.route_skipped();
        self.publish_pending();
        (auto, archives)
    }

    /// Keep skipped rows out of pending and return the ones the current choices admit again.
    /// Walks both queues only when the skip rule changed or a refill asked for it
    /// ([`Self::routed`]); otherwise every entry already sits where this walk would put it.
    fn route_skipped(&mut self) {
        let rule = (
            self.host.control.record_emulator(),
            self.host.control.tuner_only(),
        );
        if self.routed == Some(rule) {
            return;
        }
        let admitted: Vec<_> = self
            .skipped
            .iter()
            .filter(|(id, entry)| {
                queued(&self.known, id, entry).is_some_and(|t| !self.host.control.skipped(t))
            })
            .map(|(id, _)| *id)
            .collect();
        for id in admitted {
            if let Some(entry) = self.skipped.remove(&id) {
                self.pending.insert(id, entry);
            }
        }
        let known = &self.known;
        let skipped = &mut self.skipped;
        self.pending.retain(|id, entry| {
            if queued(known, id, entry).is_some_and(|trade| self.host.control.skipped(trade)) {
                skipped.insert(*id, entry.take());
                false
            } else {
                true
            }
        });
        self.routed = Some(rule);
    }

    /// Expire catch-up settlements at archive reach while retaining protection until its own edge.
    fn prune(&mut self, now_ms: i64) {
        let cutoff = self
            .host
            .window
            .retention_edge_ms(now_ms)
            .unwrap_or(i64::MIN);
        let catchup_cutoff = control::edge_ms(&self.host.window, now_ms);
        // The close index visits only trades past the edge, the same ones a filter over the
        // whole set selected; this runs on every 250 ms tick.
        for trade in self.known.closed_before(catchup_cutoff) {
            self.complete.remove(&trade.id);
            self.latched.remove(&trade.id);
            self.core_gap_tries.remove(&trade.id);
            self.tail_final.remove(&trade.id);
        }
        let expired: Vec<_> = self
            .known
            .closed_before(cutoff)
            .map(|trade| trade.id)
            .collect();
        for id in expired {
            self.complete.remove(&id);
            self.latched.remove(&id);
            self.core_gap_tries.remove(&id);
            self.tail_final.remove(&id);
            if !self.pending.contains_key(&id) {
                if let Some(row) = self.known.remove(&id) {
                    self.expired_rows.push(row);
                }
                self.skipped.remove(&id);
                self.tape_complete.remove(&id);
            }
        }
    }

    /// Read one shared coverage answer per market with work eligible for this planning pass.
    fn market_coverages(
        &self,
        cache: &TradeCache,
        now_ms: i64,
        shape: &Shape,
    ) -> Vec<(String, String, std::rc::Rc<Coverage>)> {
        let edge = control::edge_ms(&self.host.window, now_ms);
        let mut bounds = HashMap::<(&str, &str), (i64, i64)>::new();
        for (id, entry) in &self.pending {
            let Some(trade) = queued(&self.known, id, entry) else {
                continue;
            };
            if self.host.control.skipped(trade)
                || trade.close_ms < edge
                || self.latched.get(id).is_some_and(|latch| match latch {
                    Latch::Permanent => true,
                    Latch::RetryAfter(at) | Latch::Fresh(at) => now_ms < *at,
                })
            {
                continue;
            }
            let Some((from, to)) = super::needed(trade, shape).hull() else {
                continue;
            };
            bounds
                .entry((trade.exchange.as_str(), trade.market.as_str()))
                .and_modify(|held| {
                    held.0 = held.0.min(from);
                    held.1 = held.1.max(to);
                })
                .or_insert((from, to));
        }
        let mut bounds: Vec<_> = bounds.into_iter().collect();
        bounds.sort_by_key(|(key, _)| *key);
        bounds
            .into_iter()
            .map(|((exchange, market), (from, to))| {
                let held = cache
                    .held_spans(exchange, market, from, to)
                    .unwrap_or_default();
                (
                    exchange.to_owned(),
                    market.to_owned(),
                    std::rc::Rc::new(Coverage::from_spans(held)),
                )
            })
            .collect()
    }

    /// Lazily start one fetch thread and submit work only after the prior pass settled.
    pub fn tick(&mut self, cache: &TradeCache, now_ms: i64, shape: &Shape) {
        self.prune(now_ms);
        if self.active {
            self.collect_filed();
            return;
        }
        let (auto, archives) = self.sync_switches();
        if !auto || self.pending.is_empty() {
            return;
        }
        let coverage = self.market_coverages(cache, now_ms, shape);
        let batch = self.prepare_shared(
            |trade| {
                let key = (trade.exchange.as_str(), trade.market.as_str());
                coverage
                    .binary_search_by(|(exchange, market, _)| {
                        (exchange.as_str(), market.as_str()).cmp(&key)
                    })
                    .map(|index| coverage[index].2.clone())
                    .unwrap_or_else(|_| std::rc::Rc::new(Coverage::none()))
            },
            now_ms,
            shape,
            archives,
        );
        {
            let mut status = self
                .host
                .control
                .status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            status.filled = status.filled.saturating_add(batch.complete);
            status.no_route = status.no_route.saturating_add(batch.no_route);
            status.out_of_reach = status.out_of_reach.saturating_add(batch.out_of_reach);
        }
        self.publish_pending();
        let hour = now_ms.div_euclid(HOUR_MS);
        if self.hour != Some(hour) {
            self.hour = Some(hour);
            self.archive_bytes = 0;
        }
        // Plan order is soonest expiry first; untaken jobs stay pending and unlatched.
        let jobs = admissible(batch.jobs);
        if jobs.is_empty() {
            return;
        }
        if self.worker.is_none() {
            self.worker = (self.host.start_worker)();
        }
        let mut in_flight = HashMap::<(String, String), Vec<(TradeId, Coverage)>>::new();
        for job in &jobs {
            in_flight
                .entry((job.trade.exchange.clone(), job.trade.market.clone()))
                .or_default()
                .push((job.trade.id, job.missing.clone()));
        }
        let pass = Pass {
            jobs,
            archive_bytes: self.archive_bytes,
        };
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.send(pass).is_ok())
        {
            self.active = true;
            self.in_flight = in_flight;
            self.counted_early.clear();
            self.rate_started.get_or_insert(now_ms);
            let mut status = self
                .host
                .control
                .status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // `failed` keeps describing the last settled pass until this one settles.
            status.running = true;
            status.last_pass_ms = Some(now_ms);
            status.archive_bytes = self.archive_bytes;
        } else {
            self.worker = None;
            for id in self.pending.keys() {
                self.latched
                    .insert(*id, Latch::RetryAfter(next_pass(now_ms)));
            }
            (self.host.line)("catch-up thread unavailable; pending trades wait for the next pass");
        }
    }

    /// Settle after filing; cap clean unfilled core-only gaps while keeping failed writes retryable.
    pub fn finish(&mut self, cache: &TradeCache, result: PassResult, now_ms: i64) {
        if self.maintenance_busy() {
            self.deferred_finish = Some((result, now_ms));
            return;
        }
        self.archive_bytes = result.archive_bytes;
        self.in_flight.clear();
        self.filed_reads.clear();
        let mut counted_early = std::mem::take(&mut self.counted_early);
        let mut filled = 0_u32;
        let mut filled_early = 0_u32;
        let mut failed = 0_u32;
        let mut failures = Vec::new();
        for finished in result.finished {
            let job = finished.job;
            if finished.failure == Some(Failure::Permanent) {
                self.latched.insert(job.trade.id, Latch::Permanent);
                self.pending.remove(&job.trade.id);
                if finished.attempted {
                    failed += 1;
                    failures.push((job, finished.fault));
                }
                continue;
            }
            let mut held = Coverage::none();
            let mut read_answered = true;
            for &(from, to) in job.missing.spans() {
                match cache.held_spans(&job.trade.exchange, &job.trade.market, from, to) {
                    Some(spans) => {
                        for span in spans {
                            held.add(span);
                        }
                    }
                    None => read_answered = false,
                }
            }
            let remaining = job.missing.minus(&held);
            let complete = read_answered && remaining.is_empty();
            let expired_core_gap = job.trade.venue.is_none()
                && read_answered
                && !remaining.is_empty()
                && remaining.spans().iter().all(|&(_, to)| {
                    to < now_ms.saturating_sub(crate::ids::CORE_ARCHIVE_RETENTION_MS)
                });
            if expired_core_gap {
                // Keep retained recovery successful without calling expired coverage complete.
                self.pending.remove(&job.trade.id);
                self.latched.insert(job.trade.id, Latch::Permanent);
                self.core_gap_tries.remove(&job.trade.id);
                if tail_only(&remaining, job.tail_start_ms) {
                    self.tail_final.insert(job.trade.id);
                }
            } else if complete {
                self.pending.remove(&job.trade.id);
                self.latched.remove(&job.trade.id);
                self.core_gap_tries.remove(&job.trade.id);
                let early = counted_early.remove(&job.trade.id);
                if self.complete.insert(job.trade.id) || early {
                    filled += 1;
                }
                if early {
                    // Already in the status since its window was stored mid-pass.
                    filled_early += 1;
                }
                self.tape_complete.insert(job.trade.id);
            } else {
                let is_tail = tail_only(&remaining, job.tail_start_ms);
                let clean_core_gap = finished.attempted
                    && finished.failure.is_none()
                    && finished.fault.is_none()
                    && read_answered
                    && held.covers(&finished.filed)
                    && !self
                        .refused
                        .contains(&(job.trade.exchange.clone(), job.trade.market.clone()))
                    && (is_tail || job.trade.venue.is_none());
                let final_gap = clean_core_gap && {
                    let tries = self.core_gap_tries.entry(job.trade.id).or_default();
                    *tries = tries.saturating_add(1);
                    *tries >= 2
                };
                if final_gap {
                    if is_tail {
                        self.tail_final.insert(job.trade.id);
                    }
                    self.pending.remove(&job.trade.id);
                    self.latched.insert(job.trade.id, Latch::Permanent);
                } else {
                    // The job's own version, as before: the protection set may have changed
                    // under the pass.
                    self.pending
                        .insert(job.trade.id, Some(Box::new(job.trade.clone())));
                    self.latched
                        .insert(job.trade.id, Latch::RetryAfter(next_pass(now_ms)));
                }
                if finished.attempted {
                    failed += 1;
                    let fault = finished.fault.or_else(|| {
                        self.refused
                            .contains(&(job.trade.exchange.clone(), job.trade.market.clone()))
                            .then(|| Fault {
                                reason: CatchupFailReason::NoRoom,
                                detail: "disk reserve refused filing the fetched tape".into(),
                            })
                    });
                    failures.push((job, fault));
                }
            }
        }
        // A trade counted mid-pass that the settlement does not find complete is uncounted.
        let uncounted = counted_early.len().min(u32::MAX as usize) as u32;
        for id in &counted_early {
            self.complete.remove(id);
            self.tape_complete.remove(id);
        }
        self.refused.clear();
        self.active = false;
        self.rate_started.get_or_insert(now_ms);
        self.completions.push_back((now_ms, filled));
        while self
            .completions
            .front()
            .is_some_and(|(at, _)| *at < now_ms - HOUR_MS)
        {
            self.completions.pop_front();
        }
        let elapsed = now_ms
            .saturating_sub(self.rate_started.unwrap_or(now_ms))
            .clamp(1_000, HOUR_MS);
        let per_hour = self
            .completions
            .iter()
            .map(|(_, n)| u64::from(*n))
            .sum::<u64>()
            .saturating_mul(HOUR_MS as u64)
            / elapsed as u64;
        let pending = self.pending.len().min(u32::MAX as usize) as u32;
        let report = pass_report(filled, pending, &failures);
        log::info!("{}", report.summary);
        for warn in &report.warns {
            log::warn!("{warn}");
        }
        // A job was planned only if the skip rule admitted it, so under an unchanged rule its
        // trade stays queued; a changed rule makes this call walk both queues again.
        self.sync_switches();
        let pending = self.pending.len().min(u32::MAX as usize) as u32;
        let mut status = self
            .host
            .control
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        status.filled = status
            .filled
            .saturating_add(filled - filled_early)
            .saturating_sub(uncounted);
        status.failed = failed;
        status.failed_by = report.counts;
        status.running = false;
        status.archive_bytes = self.archive_bytes;
        status.pending = pending;
        status.catchup_rate_per_hour = Some(per_hour.min(u32::MAX as u64) as u32);
    }

    /// Keep queued and retrying trades visible while a pass is running or waiting for its hour.
    fn publish_pending(&self) {
        self.host.control.tail_final.store(
            self.tail_final.len().min(u32::MAX as usize) as u32,
            std::sync::atomic::Ordering::Relaxed,
        );
        self.host
            .control
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pending = self.pending.len().min(u32::MAX as usize) as u32;
    }
}

/// What one settled pass tells the station log and its status.
pub(super) struct PassReport {
    /// Failed jobs per reason, in the reasons' order.
    pub(super) counts: Vec<(CatchupFailReason, u32)>,
    /// The one info line for the pass.
    pub(super) summary: String,
    /// Up to [`WARN_PER_REASON`] lines per reason naming the job and the error's own text.
    pub(super) warns: Vec<String>,
}

/// Count the pass's failed jobs by reason and word its bounded log; a job failed with no named
/// fault (fetched in full, yet not held after filing) counts as `other`.
pub(super) fn pass_report(
    filled: u32,
    pending: u32,
    failures: &[(CatchupJob, Option<Fault>)],
) -> PassReport {
    let mut counts = std::collections::BTreeMap::<CatchupFailReason, u32>::new();
    let mut warns = Vec::new();
    for (job, fault) in failures {
        let reason = fault
            .as_ref()
            .map_or(CatchupFailReason::Other, |f| f.reason);
        let seen = counts.entry(reason).or_default();
        *seen = seen.saturating_add(1);
        if (*seen as usize) <= WARN_PER_REASON {
            let detail = fault
                .as_ref()
                .map_or("fetched tape not held after filing", |f| f.detail.as_str());
            warns.push(ascii(&format!(
                "catch-up failed ({}): {} {} window {}: {detail}",
                reason.key(),
                job.trade.exchange,
                job.trade.market,
                job.missing
            )));
        }
    }
    let failed: u32 = counts.values().fold(0, |sum, n| sum.saturating_add(*n));
    let breakdown = counts
        .iter()
        .map(|(reason, n)| format!("{}: {n}", reason.key()))
        .collect::<Vec<_>>()
        .join(", ");
    let summary = if failed == 0 {
        format!("catch-up pass: filled {filled}, failed 0, pending {pending}")
    } else {
        format!("catch-up pass: filled {filled}, failed {failed} ({breakdown}), pending {pending}")
    };
    PassReport {
        counts: counts.into_iter().collect(),
        summary,
        warns,
    }
}

/// Keep a venue's own error text to ASCII so the station log stays ASCII.
fn ascii(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() {
                c
            } else {
                '?'
            }
        })
        .collect()
}

/// Take at most one pass of jobs in plan order, independent of downloaded byte telemetry.
pub fn admissible(jobs: Vec<CatchupJob>) -> Vec<CatchupJob> {
    jobs.into_iter().take(PASS_JOBS).collect()
}

/// Anchor recoverable retries to the next UTC hour rather than to each failure's elapsed delay.
fn next_pass(now_ms: i64) -> i64 {
    now_ms
        .div_euclid(HOUR_MS)
        .saturating_add(1)
        .saturating_mul(HOUR_MS)
}

#[cfg(test)]
mod tests;
