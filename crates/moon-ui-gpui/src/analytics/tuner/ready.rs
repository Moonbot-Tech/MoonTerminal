//! Tuning readiness for EVERY strategy of the list: the "Tuning" column, its filter and the
//! progress line above the table — on the "Entry/Exit" axis only.
//!
//! The pass reads the list scope's deals once, then replays them strategy by strategy through
//! the card's own stage C (`ticks::fetch_batch` and `ticks::replay_fetched`) and counts each
//! strategy with the card's own [`Readiness::of_rows`]; the verdict is the card's
//! (`ticks::readiness_refusal`). It never runs the search. It runs only while the "Entry/Exit"
//! axis is on screen — the rows the list draws first, the reads of the next strategies beside
//! the replay of the current ones in the tuner's pool — and publishes to the view at most once
//! per progress tick —
//! never once per strategy: every `cx.notify()` rebuilds the whole Analytics tree.
//!
//! It reruns when the list's scope is reloaded by hand or the model settings change (at once),
//! and when the report moved — at most once per [`RERUN_GAP`], and never on top of a pass still
//! running. A tape filing recounts only the strategies with a row on that market the store does
//! not fully hold — no tape, a short tail or a hole — and a station refusal set or lifted those
//! with any row there; none at all when it touched none of them: leaving the tab and coming
//! back, or picking a row (the card's own replay files its markets), keeps the finished counts.
//! While the tape workers are filling deals, automatic counts yield to their replay. A single
//! wake checks for completion even when a cancelled or empty download files no new prints.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::*;
use moon_core::db::ReadFail;
use moon_core::db::tuner::ticks::{Deal, ModelSettings};
use rust_i18n::t;

use super::super::{AnalyticsView, Tab};
use super::auto_picks::AutoEmpty;
use super::ticks::Fetched;
use super::ticks::fetch::UnlistedMarkets;
use super::ticks::fetch::autoload::tape_work_active;
use super::ticks::readiness::Readiness;
use super::ticks::readiness_refusal;
use super::ticks::signature::SamplePolicy;
use super::ticks::state::{DealRow, RowAddress, TapeStatus, TicksData};
use crate::analytics::bg::{LatestReads, ReadLane};
use crate::analytics::cache::CacheKey;
use crate::analytics::refresh::CatchUpOutcome;

/// How long a burst of input changes keeps coalescing before the pass is launched.
const LAUNCH_DEBOUNCE: Duration = Duration::from_millis(400);
/// The shortest time between two passes started for a report or tape change: a busy fleet
/// moves the report every few seconds, and each pass replays the whole list.
const RERUN_GAP: Duration = Duration::from_secs(60);
/// How often the progress line repaints — and the partial results land — while a pass runs.
const PROGRESS_TICK: Duration = Duration::from_millis(250);
/// File-less completion has no revision to observe. Poll only while waiting, without painting.
const TAPE_RECHECK: Duration = Duration::from_secs(2);
/// Pause before a busy database is asked again.
const RETRY_AFTER: Duration = Duration::from_secs(5);

/// What one strategy's readiness says, as the column and the filter read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::analytics) enum ReadyClass {
    /// The card would offer the search; `fit` trades in the sample.
    Can { fit: usize },
    /// Some trades are covered by tape, but the sample is under the floor.
    Few { fit: usize },
    /// No trade of the strategy is covered by tape.
    NoTape,
    /// Not computed yet (running, or the strategy has no trades in the period).
    Pending,
    /// The pass's read failed; the progress line says why.
    Unread,
}

impl ReadyClass {
    /// Classify one strategy's counts by the card's own verdict.
    ///
    /// Args:
    ///     ready: The strategy's sample, covered and fetchable rows.
    ///
    /// Returns:
    ///     `Can` exactly when the card would not refuse ([`readiness_refusal`]); otherwise
    ///     `NoTape` when no row is covered, else `Few`.
    pub(in crate::analytics) fn of(ready: &Readiness) -> Self {
        if readiness_refusal(ready).is_none() {
            ReadyClass::Can { fit: ready.fit }
        } else if ready.covered == 0 {
            ReadyClass::NoTape
        } else {
            ReadyClass::Few { fit: ready.fit }
        }
    }

    /// Sort rank: tunable first, then the ones closest to it, everything else after.
    pub(in crate::analytics) fn rank(self) -> u8 {
        match self {
            ReadyClass::Can { .. } => 0,
            ReadyClass::Few { .. } => 1,
            ReadyClass::NoTape => 2,
            ReadyClass::Pending => 3,
            ReadyClass::Unread => 4,
        }
    }

    /// The sample inside a rank, so the bigger sample leads its group.
    pub(in crate::analytics) fn size(self) -> usize {
        match self {
            ReadyClass::Can { fit } | ReadyClass::Few { fit } => fit,
            _ => 0,
        }
    }
}

/// The strategy toolbar's "Tuning" filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::analytics) enum ReadyFilter {
    All,
    /// Only strategies the card would offer the search for.
    Can,
}

impl ReadyFilter {
    /// Every filter, in menu order.
    pub(in crate::analytics) const ALL: [ReadyFilter; 2] = [ReadyFilter::All, ReadyFilter::Can];

    /// Does a strategy of this class pass?
    pub(in crate::analytics) fn keeps(self, class: ReadyClass) -> bool {
        match self {
            ReadyFilter::All => true,
            ReadyFilter::Can => matches!(class, ReadyClass::Can { .. }),
        }
    }

    /// Stable, locale-independent element key.
    pub(in crate::analytics) fn key(self) -> &'static str {
        match self {
            ReadyFilter::All => "all",
            ReadyFilter::Can => "can",
        }
    }

    /// The menu item's text.
    pub(in crate::analytics) fn label(self) -> String {
        match self {
            ReadyFilter::All => t!("analytics.ready.filter_all").to_string(),
            ReadyFilter::Can => t!("analytics.ready.filter_can").to_string(),
        }
    }
}

/// The pass's classes as the list's filter-and-sort memo reads them.
///
/// Compared by generation and filter only: the class map is rebuilt exactly when the generation
/// moves.
#[derive(Clone, Debug)]
pub(in crate::analytics) struct ReadyView {
    pub(in crate::analytics) generation: u64,
    pub(in crate::analytics) filter: ReadyFilter,
    pub(in crate::analytics) classes: Arc<HashMap<String, ReadyClass>>,
    /// The class of a row the pass holds no count for.
    pub(in crate::analytics) missing: ReadyClass,
}

impl PartialEq for ReadyView {
    fn eq(&self, other: &Self) -> bool {
        self.generation == other.generation && self.filter == other.filter
    }
}

impl Default for ReadyView {
    fn default() -> Self {
        Self {
            generation: 0,
            filter: ReadyFilter::All,
            classes: Arc::default(),
            missing: ReadyClass::Pending,
        }
    }
}

impl ReadyView {
    /// The class of one strategy-list row.
    pub(in crate::analytics) fn class(&self, key: &str) -> ReadyClass {
        self.classes.get(key).copied().unwrap_or(self.missing)
    }
}

/// What a pass was launched for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::analytics) struct ReadyKey {
    /// Bumped on every hand-made reload of the strategy list (period, mode, metric, cores).
    pub(in crate::analytics) scope_gen: u64,
    /// The report generation: a trade closed or a row was rewritten. The valuation generation
    /// is left out — a revaluation moves no deal's tape or sample. A move recounts only the
    /// strategies whose deals changed ([`ReadyPass::recount_set`]).
    pub(in crate::analytics) report_gen: u64,
    /// The tape store's revision: prints were filed for some market. Only a filed market some
    /// listed strategy trades on makes counts stale ([`ReadyPass::stale_strategies`]).
    pub(in crate::analytics) tape_rev: u64,
    /// The model the rows are judged under.
    pub(in crate::analytics) model: ModelSettings,
    /// The sample policy the rows are read and judged under: the tail floor, the automatic
    /// sources, the model's margin and the long-position split — the card's own
    /// ([`SamplePolicy`]).
    pub(in crate::analytics) sample: SamplePolicy,
    /// The station's refusal revision: a refused or admitted row changes its verdict. Only the
    /// strategies with a row on a market whose refusals changed go stale
    /// ([`ReadyPass::trading_on`]).
    pub(in crate::analytics) refusal_revision: u64,
    /// The cores' catalogs: an address resolving where it did not (a core connecting, its
    /// catalog arriving) changes the groups' signatures, so the deals are read again.
    pub(in crate::analytics) addresses_rev: u64,
    /// The step-lag calibration ([`super::ticks::lags::revision`]): a group replayed on a core
    /// whose calibration moved is recounted ([`group_signature`]).
    pub(in crate::analytics) calibration_rev: u64,
    /// The strategies the pass counts under "recount on request only": the selected ones,
    /// folded ([`selection_signature`]); `0` with the switch off, when the pass counts the whole
    /// list.
    pub(in crate::analytics) selection: u64,
}

impl ReadyKey {
    /// Whether moving from `self` to `next` makes every count wrong at once (another scope,
    /// model, sample policy or counted selection), rather than a few strategies' counts stale (a
    /// report, tape, station refusal, address or calibration change).
    pub(in crate::analytics) fn restarts(&self, next: &ReadyKey) -> bool {
        self.scope_gen != next.scope_gen
            || self.model != next.model
            || self.sample != next.sample
            || self.selection != next.selection
    }

    /// Whether moving to `next` must read the deals again to know which strategies changed.
    fn rereads(&self, next: &ReadyKey) -> bool {
        self.report_gen != next.report_gen
            || self.addresses_rev != next.addresses_rev
            || self.calibration_rev != next.calibration_rev
    }
}

/// The running pass's progress and its counts not yet handed to the view.
#[derive(Default)]
pub(in crate::analytics) struct ReadyProgress {
    done: AtomicUsize,
    total: AtomicUsize,
    /// Strategies a partial pass keeps from the last one: counted as done from the start.
    kept: AtomicUsize,
    cancelled: AtomicBool,
    /// Tape bytes fetched and not yet counted, and the most ever held at once.
    inflight: AtomicUsize,
    peak: AtomicUsize,
    /// Signalled whenever the replay frees tape bytes, for a fetch thread waiting for room.
    room: (Mutex<()>, std::sync::Condvar),
    /// The size of every chunk the replay took, in order.
    #[cfg(test)]
    chunks: Mutex<Vec<usize>>,
    partial: Mutex<Vec<(String, Readiness)>>,
    /// `(strategy, (exchange key, market), tapeless)` of each replayed row, `tapeless` meaning
    /// the store does not fully hold it — no tape, a short tail, a hole: the only kind a later
    /// filing can change; any can change with the station's refusals (a short tail admitted or
    /// not).
    waiting: Mutex<Vec<(String, (String, String), bool)>>,
    /// Per counted strategy, the earliest moment the clock alone changes one of its rows'
    /// verdicts ([`verdict_deadline`]), and whether every held read behind it answered settled.
    deadlines: Mutex<Vec<(String, Option<i64>, bool)>>,
}

/// Remaining time at the observed pass speed, after a three-second warm-up.
fn eta(done_this_pass: usize, total_this_pass: usize, elapsed: Duration) -> Option<Duration> {
    if done_this_pass == 0 || elapsed < Duration::from_secs(3) || done_this_pass >= total_this_pass
    {
        return None;
    }
    Some(elapsed.mul_f64((total_this_pass - done_this_pass) as f64 / done_this_pass as f64))
}

impl ReadyProgress {
    /// Estimate remaining replay time using only work performed in this pass, excluding kept rows.
    fn remaining(&self, elapsed: Duration) -> Option<Duration> {
        eta(
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
            elapsed,
        )
    }

    /// Strategies counted so far and how many the pass holds, the kept ones included.
    pub(in crate::analytics) fn counts(&self) -> (usize, usize) {
        let kept = self.kept.load(Ordering::Relaxed);
        (
            self.done.load(Ordering::Relaxed) + kept,
            self.total.load(Ordering::Relaxed) + kept,
        )
    }

    /// Ask the running pass to stop at the next strategy.
    pub(in crate::analytics) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    /// Whether [`Self::cancel`] was called.
    pub(in crate::analytics) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Take the counts finished since the last call.
    pub(in crate::analytics) fn drain(&self) -> Vec<(String, Readiness)> {
        std::mem::take(
            &mut *self
                .partial
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// Take the markets noted since the last call.
    fn drain_waiting(&self) -> Vec<(String, (String, String), bool)> {
        std::mem::take(
            &mut *self
                .waiting
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// Note that a replayed row of `key` on `market` is not fully held — no tape, a short tail
    /// or a hole — so a filing there can change it.
    pub(in crate::analytics) fn wait_on(&self, key: &str, market: (String, String)) {
        self.note(key, market, true);
    }

    /// Note that a replayed row of `key` on `market` holds its whole tape.
    pub(in crate::analytics) fn trades_on(&self, key: &str, market: (String, String)) {
        self.note(key, market, false);
    }

    fn note(&self, key: &str, market: (String, String), tapeless: bool) {
        self.waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((key.to_string(), market, tapeless));
    }

    /// The most tape bytes the pass held at once.
    #[cfg(test)]
    pub(in crate::analytics) fn peak_bytes(&self) -> usize {
        self.peak.load(Ordering::Relaxed)
    }

    fn hold(&self, bytes: usize) {
        let now = self.inflight.fetch_add(bytes, Ordering::Relaxed) + bytes;
        self.peak.fetch_max(now, Ordering::Relaxed);
    }

    fn release(&self, bytes: usize) {
        self.inflight.fetch_sub(bytes, Ordering::Relaxed);
        let (lock, freed) = &self.room;
        let _held = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        freed.notify_all();
    }

    /// Tape bytes fetched and not yet counted.
    fn inflight(&self) -> usize {
        self.inflight.load(Ordering::Relaxed)
    }

    /// Wait until fewer than `budget` bytes are held, or `cancelled` says stop (the pass was
    /// cancelled or its replay side is gone).
    ///
    /// Returns:
    ///     `false` when told to stop while waiting.
    fn wait_for_room(&self, budget: usize, cancelled: &impl Fn() -> bool) -> bool {
        let (lock, freed) = &self.room;
        let mut held = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while self.inflight() >= budget {
            if cancelled() {
                return false;
            }
            held = freed
                .wait_timeout(held, Duration::from_millis(50))
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        !cancelled()
    }

    fn settle(&self, key: String, deadline: Option<i64>, settled: bool) {
        self.deadlines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((key, deadline, settled));
    }

    fn drain_deadlines(&self) -> Vec<(String, Option<i64>, bool)> {
        std::mem::take(
            &mut *self
                .deadlines
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    fn push(&self, key: String, ready: Readiness) {
        self.partial
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((key, ready));
        self.done.fetch_add(1, Ordering::Relaxed);
    }
}

/// Where the pass stands.
pub(in crate::analytics) enum ReadyRun {
    Idle,
    Running {
        progress: Arc<ReadyProgress>,
    },
    Done,
    /// The read failed; `retrying` when it was a busy database and a retry is armed.
    Failed {
        fail: ReadFail,
        retrying: bool,
    },
}

/// The pass's state on the view.
pub(in crate::analytics) struct ReadyPass {
    /// Generation of the pass allowed to publish; a superseded reply is dropped.
    pub(in crate::analytics) seq: u64,
    /// Inputs of the pass launched last (or armed to launch).
    pub(in crate::analytics) launched: Option<ReadyKey>,
    /// Inputs of the pass that actually started last.
    pub(in crate::analytics) ran: Option<ReadyKey>,
    /// When the last pass started, for [`RERUN_GAP`].
    pub(in crate::analytics) started: Option<Instant>,
    /// Inputs that came due while a pass was running; launched once it ends.
    pub(in crate::analytics) queued: bool,
    pub(in crate::analytics) run: ReadyRun,
    /// The counts per strategy-list row key: the last pass's, refreshed as the running one
    /// answers.
    pub(in crate::analytics) counts: HashMap<String, Readiness>,
    /// Which strategies trade on each `(exchange key, market)`, as the passes replayed them —
    /// a tape filing elsewhere leaves every count standing.
    markets: HashMap<(String, String), HashSet<String>>,
    /// Only a filing under one of these names can make an unlisted market addressable.
    archive: HashMap<(String, String), HashSet<String>>,
    /// Which strategies have any replayed row on each `(exchange key, market)`, covered or not:
    /// a station refusal set or lifted there recounts them ([`Self::trading_on`]).
    traded: HashMap<(String, String), HashSet<String>>,
    /// The running pass recounts only some strategies and merges into `counts`.
    partial: bool,
    /// Each counted strategy's deals and addresses, folded ([`group_signature`]): a report
    /// move recounts only the strategies whose signature changed.
    signatures: HashMap<String, u64>,
    /// The running pass's signatures of the strategies it recounts, adopted when it lands.
    pending: HashMap<String, u64>,
    /// When the clock alone flips a verdict of some strategy's rows (a retention edge, an
    /// archive retry); past it, that strategy is recounted.
    deadlines: HashMap<String, i64>,
    /// Strategies whose deadline passed and for which a pass is armed.
    due: HashSet<String>,
    /// Bumped whenever `counts` or `run` changes, so the list's memo knows to re-sort.
    pub(in crate::analytics) generation: u64,
    /// `counts` classified, shared with the list's memo.
    classes: Arc<HashMap<String, ReadyClass>>,
    /// The filter the user picked from the menu; `None` until then ("all").
    pub(in crate::analytics) chosen: Option<ReadyFilter>,
    /// Debounce timer, progress ticker and retry timer; dropping one cancels it.
    pub(in crate::analytics) launch_task: Option<Task<()>>,
    pub(in crate::analytics) ticker: Option<Task<()>>,
    /// Wakes the view at the earliest verdict deadline, so a passed one is acted on without
    /// waiting for an unrelated render.
    deadline_task: Option<Task<()>>,
    /// One cancellable wake for the whole download, also covering detached core archive work.
    tape_wait: Option<Task<()>>,
    /// A first automatic pass blocked by tape keeps the list usable until counts start landing.
    show_pending: bool,
    /// A recount asked for by hand (the Entry/Exit card's Refresh, a search start while behind):
    /// it lifts "recount on request only" for one launch, without the [`RERUN_GAP`] wait.
    pub(in crate::analytics) recount_asked: bool,
    /// "Recount on request only" is on: the pass counts the selected strategies alone, so a
    /// row without a count was never examined — it reads pending, never "no tape", and the
    /// "Tuning" filter, which would judge the whole list on a few counts, is off.
    pub(in crate::analytics) selective: bool,
    /// The selected strategy-list row keys the running selective pass counts: one it finds no
    /// trade for in the scope still gets a count — the card's own empty sample, "no tape" —
    /// rather than reading as never examined. Empty for a whole-list pass.
    pub(in crate::analytics) counted_selection: HashSet<String>,
}

impl Default for ReadyPass {
    fn default() -> Self {
        Self {
            seq: 0,
            launched: None,
            ran: None,
            started: None,
            queued: false,
            run: ReadyRun::Idle,
            counts: HashMap::new(),
            markets: HashMap::new(),
            archive: HashMap::new(),
            traded: HashMap::new(),
            partial: false,
            signatures: HashMap::new(),
            pending: HashMap::new(),
            deadlines: HashMap::new(),
            due: HashSet::new(),
            generation: 0,
            classes: Arc::default(),
            chosen: None,
            launch_task: None,
            ticker: None,
            deadline_task: None,
            tape_wait: None,
            show_pending: false,
            recount_asked: false,
            selective: false,
            counted_selection: HashSet::new(),
        }
    }
}

impl ReadyPass {
    /// The filter in force on one axis of the strategy list.
    ///
    /// Args:
    ///     ticks_axis: The list is on the "Entry/Exit" axis, where the column lives.
    ///
    /// Returns:
    ///     "all" on every other axis, whatever the menu holds: the filter is drawn only on
    ///     "Entry/Exit", so it must not narrow a list where it cannot be seen. "All" too while
    ///     the pass counts the selected strategies alone ([`Self::selective`]): the filter would
    ///     hide every row nobody counted, the ones still to be picked among them. Otherwise the
    ///     user's menu choice. The default opens up while the first counts await tape and
    ///     stays open through the following debounce so the list never blinks empty.
    pub(in crate::analytics) fn filter(&self, ticks_axis: bool) -> ReadyFilter {
        if ticks_axis && !self.selective {
            self.chosen.unwrap_or(if self.show_pending {
                ReadyFilter::All
            } else {
                ReadyFilter::Can
            })
        } else {
            ReadyFilter::All
        }
    }

    /// The classes and the filter, for the list's memo and its rows.
    pub(in crate::analytics) fn view(&self, ticks_axis: bool) -> ReadyView {
        ReadyView {
            generation: self.generation,
            filter: self.filter(ticks_axis),
            classes: self.classes.clone(),
            missing: self.view_missing(),
        }
    }

    /// The class of a row the pass holds no count for: unread after a failure; pending while
    /// the pass counts the selected strategies alone ([`Self::selective`]) — the row was never
    /// examined; after a finished pass over the whole list, a strategy without trades in the
    /// scope, which the card refuses as having nothing to tune on; pending otherwise.
    pub(in crate::analytics) fn view_missing(&self) -> ReadyClass {
        if matches!(self.run, ReadyRun::Failed { .. }) {
            ReadyClass::Unread
        } else if self.selective {
            ReadyClass::Pending
        } else if matches!(self.run, ReadyRun::Done) {
            ReadyClass::of(&Readiness::default())
        } else {
            ReadyClass::Pending
        }
    }

    /// The class of one row, as the cell draws it.
    pub(in crate::analytics) fn class(&self, key: &str) -> ReadyClass {
        self.counts
            .get(key)
            .map_or_else(|| self.view_missing(), ReadyClass::of)
    }

    /// What an EMPTY strategy list shows under the filter: `None` when it is off, "still
    /// pending" while waiting for tape or computing, "none can be tuned" once it answered.
    pub(in crate::analytics) fn empty_face(&self, filter: ReadyFilter) -> Option<AutoEmpty> {
        if filter == ReadyFilter::All {
            None
        } else if !self.waiting_for_tape()
            && matches!(self.run, ReadyRun::Done | ReadyRun::Failed { .. })
        {
            Some(AutoEmpty::NoFinding)
        } else {
            Some(AutoEmpty::Computing)
        }
    }

    /// Whether "recount on request only" keeps the counts as they stand for `key`: a pass has
    /// run on this scope, model, sample policy, catalogs and calibration without failing, and no
    /// recount was asked for by hand. A report, tape or station-refusal move, or a verdict
    /// deadline — the moves the card says it is behind on, or the clock — then recounts
    /// nothing; anything else still does.
    ///
    /// Args:
    ///     manual: Whether the switch is on (`TicksState::manual_refresh`).
    ///     key: The inputs now.
    pub(in crate::analytics) fn held_on_request(&self, manual: bool, key: &ReadyKey) -> bool {
        manual
            && !self.recount_asked
            // A failed pass counted nothing to hold: it may run again.
            && !matches!(self.run, ReadyRun::Failed { .. })
            && self.ran.is_some_and(|ran| {
                // A core's catalog or a calibration that moved resolves rows the pass could not
                // place; nothing on the card would say so, so those recount as before.
                !ran.restarts(key)
                    && ran.addresses_rev == key.addresses_rev
                    && ran.calibration_rev == key.calibration_rev
            })
    }

    /// Whether the column is waiting for the tape workers instead of counting rows.
    pub(super) fn waiting_for_tape(&self) -> bool {
        self.tape_wait.is_some()
    }

    /// Yield automatic work once per busy interval. A settled pass keeps its filing indexes.
    /// Interrupted counts remain visible but cannot certify a partial replay. The next launch
    /// must rebuild those indexes even if the tape revision did not move.
    fn pause_for_tape(
        &mut self,
        reads: &mut LatestReads,
        manual: bool,
        busy: impl FnOnce() -> bool,
        wait: impl FnOnce() -> Task<()>,
    ) -> bool {
        if manual || !busy() {
            self.tape_wait = None;
            return false;
        }
        if self.tape_wait.as_ref().is_some_and(|task| !task.is_ready()) {
            return true;
        }
        reads.cancel(&[ReadLane::TicksReady]);
        if let ReadyRun::Running { progress } = &self.run {
            progress.cancel();
            self.seq = self.seq.wrapping_add(1);
            self.run = ReadyRun::Idle;
            self.pending.clear();
            self.generation = self.generation.wrapping_add(1);
        }
        self.disarm();
        if !matches!(self.run, ReadyRun::Done) {
            self.started = None;
            self.show_pending = self.counts.is_empty();
        }
        self.tape_wait = Some(wait());
        true
    }

    /// Stop work owned by the hidden column. Only a finished pass has a complete set of
    /// counts and market indexes that the next visit can safely check for staleness.
    pub(super) fn leave_axis(&mut self, reads: &mut LatestReads) {
        if !matches!(self.run, ReadyRun::Done) {
            self.invalidate(reads);
            return;
        }
        // A pending refresh of an otherwise held selection was requested by hand. Preserve
        // that request for the next visit, without running its timer in the background.
        if let Some(key) = self.launched
            && let Some(task) = &self.launch_task
            && !task.is_ready()
            && self.held_on_request(self.selective, &key)
        {
            self.recount_asked = true;
        }
        self.disarm();
    }

    /// Cancel either stage's database token as well as the replay and its publication rights.
    pub(in crate::analytics) fn invalidate(&mut self, reads: &mut LatestReads) {
        reads.cancel(&[ReadLane::TicksReady]);
        self.retire_counts();
    }

    /// An open or hidden pass can outlive a civil-day boundary or a report-axis move.
    /// Retire the read and its counts together. Publications alone keep the incremental path.
    pub(in crate::analytics) fn check_scope(
        &mut self,
        previous: &CacheKey,
        current: &CacheKey,
        reads: &mut LatestReads,
    ) {
        if !previous.same_scope(current) {
            self.invalidate(reads);
        }
    }

    /// A selection or model can change on another axis without moving the base snapshot.
    /// Hide its old counts before the first paint, even during the next pass's debounce.
    fn resume_for(&mut self, key: &ReadyKey) {
        if self.launched.is_none() && self.ran.is_some_and(|ran| ran.restarts(key)) {
            self.retire_counts();
        }
    }

    /// Drop every scheduled callback. Clearing the launch key makes re-entry check deadlines
    /// and filings even when the last armed key happens to match the visible list again.
    fn disarm(&mut self) {
        self.launched = None;
        self.queued = false;
        self.launch_task = None;
        self.ticker = None;
        self.deadline_task = None;
        self.tape_wait = None;
        self.show_pending = false;
    }

    /// Retire every count and any pass armed or running. "Recount on request only" with nothing
    /// selected counts nothing, and a whole-list pass started before the switch went on must not
    /// go on replaying the list; a switch flipped either way leaves counts of the other kind,
    /// which would be read under the wrong rules until the next pass lands. Cheap and
    /// idempotent: the list calls it on every render while nothing is selected, and only a
    /// first call moves the generation the list re-sorts on.
    pub(in crate::analytics) fn retire_counts(&mut self) {
        if matches!(self.run, ReadyRun::Idle)
            && self.launched.is_none()
            && self.ran.is_none()
            && self.counts.is_empty()
            && !self.waiting_for_tape()
            && !self.show_pending
        {
            return;
        }
        self.counted_selection.clear();
        if let ReadyRun::Running { progress } = &self.run {
            progress.cancel();
        }
        // A reply of the retired pass is dropped by its generation.
        self.seq = self.seq.wrapping_add(1);
        self.run = ReadyRun::Idle;
        self.disarm();
        self.ran = None;
        self.started = None;
        self.counts.clear();
        self.classes = Arc::default();
        self.markets.clear();
        self.archive.clear();
        self.traded.clear();
        self.signatures.clear();
        self.pending.clear();
        self.deadlines.clear();
        self.due.clear();
        self.generation = self.generation.wrapping_add(1);
    }

    /// How long to wait before launching a pass for `key`.
    ///
    /// Args:
    ///     key: The inputs now.
    ///     now: The current instant.
    ///
    /// Returns:
    ///     The debounce for a first pass, a new scope or a new model; for a report or tape
    ///     change, whatever is left of [`RERUN_GAP`] since the last start, at least the debounce.
    pub(in crate::analytics) fn delay(&self, key: &ReadyKey, now: Instant) -> Duration {
        match (self.ran, self.started) {
            (Some(ran), Some(started)) if !ran.restarts(key) => RERUN_GAP
                .saturating_sub(now.saturating_duration_since(started))
                .max(LAUNCH_DEBOUNCE),
            _ => LAUNCH_DEBOUNCE,
        }
    }

    /// Start a pass of generation `seq + 1`, retiring whatever ran before.
    ///
    /// Args:
    ///     key: The inputs it runs with.
    ///     now: When it starts.
    ///
    /// Returns:
    ///     The new generation and its progress handle. The counts of the last pass stay on
    ///     screen until this one replaces them, unless the scope or the model moved: those
    ///     counts describe nothing any more.
    pub(in crate::analytics) fn begin(
        &mut self,
        key: ReadyKey,
        now: Instant,
    ) -> (u64, Arc<ReadyProgress>) {
        self.start(key, now, None)
    }

    /// Start a pass that recounts only `only`, keeping every other strategy's count.
    ///
    /// Args:
    ///     key: The inputs it runs with.
    ///     now: When it starts.
    ///     only: The strategies whose counts went stale ([`Self::stale_strategies`]).
    ///
    /// Returns:
    ///     As [`Self::begin`]; the progress counts the kept strategies as done.
    pub(in crate::analytics) fn begin_partial(
        &mut self,
        key: ReadyKey,
        now: Instant,
        only: &HashSet<String>,
    ) -> (u64, Arc<ReadyProgress>) {
        self.start(key, now, Some(only))
    }

    fn start(
        &mut self,
        key: ReadyKey,
        now: Instant,
        only: Option<&HashSet<String>>,
    ) -> (u64, Arc<ReadyProgress>) {
        if let ReadyRun::Running { progress } = &self.run {
            progress.cancel();
        }
        if self.ran.is_none_or(|ran| ran.restarts(&key)) {
            self.counts.clear();
            self.classes = Arc::default();
            self.signatures.clear();
            self.deadlines.clear();
        }
        self.partial = only.is_some();
        self.pending.clear();
        self.due.clear();
        for index in [&mut self.markets, &mut self.traded] {
            match only {
                None => index.clear(),
                // The recount files its strategies' rows afresh.
                Some(only) => index.retain(|_, keys| {
                    keys.retain(|k| !only.contains(k));
                    !keys.is_empty()
                }),
            }
        }
        let kept = only.map_or(0, |only| {
            self.counts.keys().filter(|k| !only.contains(*k)).count()
        });
        self.seq = self.seq.wrapping_add(1);
        self.launched = Some(key);
        self.ran = Some(key);
        self.started = Some(now);
        self.queued = false;
        let progress = Arc::new(ReadyProgress::default());
        progress.kept.store(kept, Ordering::Relaxed);
        // Until the replay stores its own total, the bar must not read as already full.
        if let Some(only) = only {
            progress.total.store(only.len(), Ordering::Relaxed);
        }
        self.run = ReadyRun::Running {
            progress: progress.clone(),
        };
        self.generation = self.generation.wrapping_add(1);
        (self.seq, progress)
    }

    /// Fold completed counts once per tick, restoring the default filter on the first batch.
    ///
    /// Returns:
    ///     Whether anything was folded (the list must re-sort).
    pub(in crate::analytics) fn absorb(&mut self, seq: u64) -> bool {
        let ReadyRun::Running { progress } = &self.run else {
            return false;
        };
        if seq != self.seq {
            return false;
        }
        let waiting = progress.drain_waiting();
        let batch = progress.drain();
        self.wait(waiting);
        if batch.is_empty() {
            return false;
        }
        self.counts.extend(batch);
        self.show_pending = false;
        self.reclassify();
        true
    }

    /// Publish a pass's reply, including a pass that settled before its first progress tick.
    ///
    /// Args:
    ///     seq: The generation the pass was launched under.
    ///     result: The background answer; `Ok(None)` is a cancelled pass.
    ///
    /// Returns:
    ///     Whether it landed (`false` for a superseded or cancelled reply) and, when it failed,
    ///     whether the failure is a busy database worth retrying.
    pub(in crate::analytics) fn land(
        &mut self,
        seq: u64,
        result: moon_core::db::ReadResult<Option<HashMap<String, Readiness>>>,
    ) -> (bool, bool) {
        if seq != self.seq {
            return (false, false);
        }
        self.show_pending = false;
        let mut deadlines = Vec::new();
        if let ReadyRun::Running { progress } = &self.run {
            let waiting = progress.drain_waiting();
            deadlines = progress.drain_deadlines();
            self.wait(waiting);
        }
        match result {
            Ok(Some(counts)) => {
                let mut pending = std::mem::take(&mut self.pending);
                // A strategy whose held reads did not all settle is not vouched for: no
                // signature is adopted for it, and its deadline asks again soon.
                for (key, _, settled) in &deadlines {
                    if !settled {
                        pending.remove(key);
                        self.signatures.remove(key);
                    }
                }
                if self.partial {
                    self.signatures.extend(pending);
                    self.deadlines.retain(|k, _| !counts.contains_key(k));
                    self.counts.extend(counts);
                } else {
                    self.signatures = pending;
                    self.deadlines.clear();
                    self.counts = counts;
                }
                // A selected strategy without a trade in the scope was examined all the same:
                // the card's empty sample, as a whole-list pass reads it.
                for key in &self.counted_selection {
                    self.counts.entry(key.clone()).or_default();
                }
                for (key, deadline, _) in deadlines {
                    match deadline {
                        Some(at) => self.deadlines.insert(key, at),
                        None => self.deadlines.remove(&key),
                    };
                }
                self.reclassify();
                self.run = ReadyRun::Done;
                (true, false)
            }
            Ok(None) => {
                self.run = ReadyRun::Idle;
                self.generation = self.generation.wrapping_add(1);
                (false, false)
            }
            Err(fail) => {
                let retrying = CatchUpOutcome::of_read::<()>(&Err(fail.clone())).is_transient();
                self.run = ReadyRun::Failed { fail, retrying };
                self.generation = self.generation.wrapping_add(1);
                (true, retrying)
            }
        }
    }

    /// What a pass for `key` would have to recount, measured against the finished one.
    ///
    /// Args:
    ///     key: The inputs now.
    ///     refiled: The markets filed since the finished pass's tape revision, as
    ///         `trade_cache::filed_since` names them. A station refusal change adds the
    ///         strategies [`Self::trading_on`] names.
    ///
    ///     now_ms: The clock, against the strategies' verdict deadlines.
    ///
    /// Returns:
    ///     `None` when only a whole pass answers it: no finished pass, another scope, model,
    ///     tail floor or source switch. Otherwise the strategies trading on a
    ///     refiled market or past a verdict deadline — empty when the move touched none of them
    ///     (a tab switch, a selection, a print filed for another list). A report move adds the
    ///     strategies whose deals changed once the pass has read them ([`Self::recount_set`]).
    pub(in crate::analytics) fn stale_strategies(
        &self,
        key: &ReadyKey,
        refiled: &HashSet<(String, String)>,
        now_ms: i64,
    ) -> Option<HashSet<String>> {
        let ran = self.ran?;
        if !matches!(self.run, ReadyRun::Done) || ran.restarts(key) {
            return None;
        }
        Some(
            refiled
                .iter()
                .filter_map(|m| self.markets.get(m))
                .chain(refiled.iter().filter_map(|m| self.archive.get(m)))
                .flatten()
                .chain(self.due.iter())
                .chain(
                    self.deadlines
                        .iter()
                        .filter(|(_, at)| **at <= now_ms)
                        .map(|(k, _)| k),
                )
                .cloned()
                .collect(),
        )
    }

    /// Whether the finished counts stand for `key` as they are: nothing went stale and neither
    /// the report, the addresses nor the calibration moved (a move must read the deals to know
    /// what changed).
    pub(in crate::analytics::tuner) fn stands(
        &self,
        key: &ReadyKey,
        stale: Option<&HashSet<String>>,
    ) -> bool {
        stale.is_some_and(HashSet::is_empty) && self.ran.is_some_and(|ran| !ran.rereads(key))
    }

    /// The earliest verdict deadline of a finished pass.
    pub(in crate::analytics::tuner) fn next_deadline(&self) -> Option<i64> {
        if !matches!(self.run, ReadyRun::Done) {
            return None;
        }
        self.deadlines.values().copied().min()
    }

    /// Move the strategies whose verdict deadline passed to `due`, once.
    ///
    /// Returns:
    ///     Whether any did — a finished pass then has strategies to recount though its
    ///     inputs did not move.
    pub(in crate::analytics::tuner) fn take_due(&mut self, now_ms: i64) -> bool {
        if !matches!(self.run, ReadyRun::Done) {
            return false;
        }
        let due: Vec<String> = self
            .deadlines
            .iter()
            .filter(|(_, at)| **at <= now_ms)
            .map(|(k, _)| k.clone())
            .collect();
        if due.is_empty() {
            return false;
        }
        for key in &due {
            self.deadlines.remove(key);
        }
        self.due.extend(due);
        true
    }

    /// Settle what the running pass recounts once its deals are read and grouped.
    ///
    /// Args:
    ///     groups: Every strategy of the scope with its rows ([`group_by_strategy`]).
    ///     only: For a partial pass, the strategies already known stale; `None` for a whole
    ///         pass.
    ///     progress: The running pass's handle; its kept and total counts are set here.
    ///
    /// Returns:
    ///     `None` for a whole pass. Otherwise `only` plus every strategy whose deals or
    ///     addresses changed and every new one. A strategy gone from the scope loses its count.
    pub(in crate::analytics::tuner) fn recount_set(
        &mut self,
        groups: &[StrategyRows],
        only: Option<&HashSet<String>>,
        progress: &ReadyProgress,
    ) -> Option<HashSet<String>> {
        let signatures: HashMap<String, u64> = groups
            .iter()
            .map(|(key, rows)| (key.clone(), group_signature(rows)))
            .collect();
        let Some(only) = only else {
            self.pending = signatures;
            return None;
        };
        let recount: HashSet<String> = signatures
            .iter()
            .filter(|(key, sig)| only.contains(*key) || self.signatures.get(*key) != Some(sig))
            .map(|(key, _)| key.clone())
            .collect();
        let before = self.counts.len();
        self.counts.retain(|k, _| signatures.contains_key(k));
        self.signatures.retain(|k, _| signatures.contains_key(k));
        self.deadlines.retain(|k, _| signatures.contains_key(k));
        for index in [&mut self.markets, &mut self.traded] {
            index.retain(|_, keys| {
                keys.retain(|k| signatures.contains_key(k) && !recount.contains(k));
                !keys.is_empty()
            });
        }
        if self.counts.len() != before {
            self.reclassify();
        }
        self.pending = signatures
            .into_iter()
            .filter(|(key, _)| recount.contains(key))
            .collect();
        let kept = self.counts.keys().filter(|k| !recount.contains(*k)).count();
        progress.kept.store(kept, Ordering::Relaxed);
        progress.total.store(recount.len(), Ordering::Relaxed);
        Some(recount)
    }

    /// Take `key` as the finished pass's own inputs: nothing it counted moved.
    pub(in crate::analytics) fn adopt(&mut self, key: ReadyKey) {
        self.launched = Some(key);
        self.ran = Some(key);
    }

    /// The strategies with any replayed row on one of `markets`: the ones whose station
    /// refusals changed (`station::refusals_since`).
    pub(in crate::analytics::tuner) fn trading_on(
        &self,
        markets: &HashSet<(String, String)>,
    ) -> HashSet<String> {
        markets
            .iter()
            .filter_map(|m| self.traded.get(m))
            .flatten()
            .cloned()
            .collect()
    }

    /// File replayed rows under their market: tapeless ones for [`Self::stale_strategies`],
    /// every one for [`Self::trading_on`].
    fn wait(&mut self, waiting: Vec<(String, (String, String), bool)>) {
        for (key, market, tapeless) in waiting {
            if tapeless {
                self.markets
                    .entry(market.clone())
                    .or_default()
                    .insert(key.clone());
            }
            self.traded.entry(market).or_default().insert(key);
        }
    }

    /// Rebuild the class map from `counts` and bump the generation.
    fn reclassify(&mut self) {
        self.classes = Arc::new(
            self.counts
                .iter()
                .map(|(k, r)| (k.clone(), ReadyClass::of(r)))
                .collect(),
        );
        self.generation = self.generation.wrapping_add(1);
    }

    /// The waiting or progress sentence and whether it is a warning.
    ///
    /// Args:
    ///     total: The strategies the pass counts, as the caller has them: the strategy list after
    ///         every filter but this one — the header's "of Y" — or, under "recount on request
    ///         only", the selected strategies.
    ///
    /// Returns:
    ///     `None` before the first pass, or when the database is simply absent.
    pub(in crate::analytics) fn status(&self, total: usize) -> Option<(String, bool)> {
        if self.waiting_for_tape() {
            return Some((t!("analytics.ready.waiting_tape").to_string(), false));
        }
        match &self.run {
            ReadyRun::Idle => None,
            ReadyRun::Running { progress } => {
                let (done, _) = progress.counts();
                let remaining = self
                    .started
                    .and_then(|start| progress.remaining(start.elapsed()));
                let text = match remaining {
                    Some(remaining) => t!(
                        "analytics.ready.progress_eta",
                        k = done.min(total),
                        m = total,
                        eta = super::ticks::estimate::duration_text(remaining)
                    )
                    .to_string(),
                    None => {
                        t!("analytics.ready.progress", k = done.min(total), m = total).to_string()
                    }
                };
                Some((text, false))
            }
            ReadyRun::Done => {
                let n = self
                    .classes
                    .values()
                    .filter(|c| ReadyFilter::Can.keeps(**c))
                    .count();
                Some((
                    t!("analytics.ready.done", n = n, m = total).to_string(),
                    false,
                ))
            }
            ReadyRun::Failed {
                fail: ReadFail::NotReady,
                ..
            } => None,
            ReadyRun::Failed { retrying: true, .. } => {
                Some((t!("analytics.ready.busy").to_string(), true))
            }
            ReadyRun::Failed { .. } => Some((t!("analytics.ready.failed").to_string(), true)),
        }
    }

    /// The running pass's progress as a 0..=1 fraction, for the thin bar.
    pub(in crate::analytics) fn fraction(&self) -> Option<f32> {
        match &self.run {
            ReadyRun::Running { progress } => {
                let (done, of) = progress.counts();
                Some(if of == 0 {
                    0.0
                } else {
                    (done as f32 / of as f32).min(1.0)
                })
            }
            _ => None,
        }
    }
}

/// The cell's hover text: the card's own sentence for a strategy it would refuse, the sample
/// against the floor for one it would tune.
///
/// Args:
///     ready: The strategy's counts.
pub(in crate::analytics) fn cell_tip(ready: &Readiness) -> String {
    let headline = readiness_refusal(ready).unwrap_or_else(|| {
        t!(
            "analytics.ready.tip_can",
            n = ready.fit,
            min = Readiness::min()
        )
        .to_string()
    });
    let mut lines = vec![
        headline,
        t!(
            "analytics.ticks.why.breakdown",
            deals = ready.deals,
            no_tape = ready.no_tape,
            short_tail = ready.short_tail,
            holed = ready.holed,
            missed = ready.missed,
            unjudged = ready.unjudged,
            fit = ready.fit
        )
        .to_string(),
        t!("analytics.ticks.why.floor", min = Readiness::min()).to_string(),
    ];
    if ready.fetchable > 0 {
        let key = super::plural_key("analytics.ticks.why.fetchable", ready.fetchable);
        lines.push(t!(key.as_str(), n = ready.fetchable).to_string());
    }
    // The count of deals still loading is the autoload's, not the yield above. Idle
    // autoload (`None`) keeps the sentence and drops the number; a strategy with nothing
    // left to fetch stays on the breakdown alone.
    if ready.fetchable > 0 || super::ticks::fetch::autoload::pending_rows().is_some() {
        lines.push(super::ticks::why::background_loading_line());
    }
    lines.join("\n")
}

/// One strategy's rows before their replay: the deals, each with where its prints live.
pub(in crate::analytics::tuner) type StrategyRows = (String, Vec<(Deal, Option<Arc<RowAddress>>)>);

/// Index a first archive filing even when no address could be verified yet. Keep candidates
/// separate from confirmed markets: a station refusal for a guessed name has no meaning.
fn archive_watch(
    deals: &[Deal],
    unlisted: &UnlistedMarkets,
) -> HashMap<(String, String), HashSet<String>> {
    let mut watch: HashMap<_, HashSet<_>> = HashMap::new();
    if unlisted.is_empty() {
        return watch;
    }
    // A delisted coin in a large report must not make us copy every other trade's coin.
    let candidates: HashMap<_, _> = unlisted
        .iter()
        .map(|((core, coin), names)| ((*core, coin.as_str()), names))
        .collect();
    let mut seen = HashSet::new();
    for deal in deals {
        let coin = (deal.core_uid, deal.coin.as_str());
        if let Some(markets) = candidates.get(&coin)
            && seen.insert((coin, deal.strategy_id))
        {
            for market in *markets {
                watch
                    .entry(market.clone())
                    .or_default()
                    .insert(format!("{}@{}", deal.strategy_id, deal.core_uid));
            }
        }
    }
    watch
}

/// Group the scope's deals per strategy-list row key, in the order `order` names first (the
/// list as drawn, so the rows on screen answer first), then the rest in key order.
///
/// Args:
///     deals: The scope's deals.
///     addresses: Where each `(core, coin)` lives, as the card resolves it.
///     order: Row keys in the order the list draws them.
pub(in crate::analytics::tuner) fn group_by_strategy(
    deals: Vec<Deal>,
    addresses: &HashMap<(u64, String), Option<Arc<RowAddress>>>,
    order: &[String],
) -> Vec<StrategyRows> {
    let mut groups: HashMap<String, Vec<(Deal, Option<Arc<RowAddress>>)>> = HashMap::new();
    for deal in deals {
        let address = addresses
            .get(&(deal.core_uid, deal.coin.clone()))
            .cloned()
            .flatten();
        groups
            .entry(format!("{}@{}", deal.strategy_id, deal.core_uid))
            .or_default()
            .push((deal, address));
    }
    let mut out: Vec<StrategyRows> = Vec::with_capacity(groups.len());
    for key in order {
        if let Some(rows) = groups.remove(key) {
            out.push((key.clone(), rows));
        }
    }
    let mut rest: Vec<StrategyRows> = groups.into_iter().collect();
    rest.sort_by(|a, b| a.0.cmp(&b.0));
    out.extend(rest);
    out
}

/// One strategy's deals, where their prints live and the step-lag calibration of their cores,
/// folded: equal signatures replay the same rows
/// ([`super::ticks::signature::signature_of`] over the deals, every address and core beside).
pub(in crate::analytics::tuner) fn group_signature(
    rows: &[(Deal, Option<Arc<RowAddress>>)],
) -> u64 {
    use std::hash::Hasher;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hasher.write_u64(super::ticks::signature::signature_of(
        rows.iter().map(|(deal, _)| deal),
    ));
    super::ticks::signature::hash_sorted(
        &mut hasher,
        rows.iter()
            .map(|(deal, address)| ((deal.core_uid, deal.report_uid), address)),
    );
    super::ticks::lags::hash_calibration(&mut hasher, rows.iter().map(|(deal, _)| deal.core_uid));
    hasher.finish()
}

/// The earliest moment past `now_ms` at which the clock alone changes a verdict among `rows`:
/// a retention edge of a covered short tail or a missing row (the card's own rule,
/// [`super::ticks::rows::next_verdict_flip`]) or an archive retry coming due.
pub(in crate::analytics::tuner) fn verdict_deadline<'a>(
    rows: impl IntoIterator<Item = &'a DealRow>,
    now_ms: i64,
    min_tail_s: u32,
) -> Option<i64> {
    rows.into_iter()
        .filter_map(|row| {
            let retry = match row.tape {
                TapeStatus::Refused(
                    moon_core::market::trade_replay::TickStatus::ArchivePending { retry_at_ms },
                ) => Some(retry_at_ms),
                _ => None,
            };
            [
                super::ticks::rows::next_verdict_flip(row, min_tail_s, now_ms),
                retry,
            ]
            .into_iter()
            .flatten()
            .filter(|&at| at > now_ms)
            .min()
        })
        .min()
}

/// Tape bytes a pass reads ahead of the replay: the fetch thread starts no further strategy
/// while the chunk being replayed and the ones fetched behind it hold this much. The check
/// comes before each strategy's fetch, so the most ever held is this budget plus the one
/// strategy fetched just under it.
pub(in crate::analytics::tuner) const READY_INFLIGHT_BYTES: usize = 256 << 20;

/// How a pass cuts its strategies into chunks.
#[derive(Clone, Copy, Debug)]
pub(in crate::analytics::tuner) struct ChunkLimits {
    /// Strategies in the first chunk, so the first counts land after a short read; each next
    /// chunk doubles, up to `max_count`.
    pub(in crate::analytics::tuner) first_count: usize,
    /// Most strategies in one chunk.
    pub(in crate::analytics::tuner) max_count: usize,
    /// Tape bytes in memory at which the fetch thread waits for the replay to free some
    /// ([`READY_INFLIGHT_BYTES`]).
    pub(in crate::analytics::tuner) max_bytes: usize,
}

impl ChunkLimits {
    /// The app's: four strategies first, then up to enough to keep every pool thread busy.
    pub(in crate::analytics::tuner) fn app() -> Self {
        Self {
            first_count: 4,
            max_count: (2 * moon_core::db::tuner::threshold_search::search_threads()).max(4),
            max_bytes: READY_INFLIGHT_BYTES,
        }
    }
}

/// One strategy of a chunk: its addressed rows as fetched (`None` when it has none - nothing
/// is asked or replayed for it) and its rows without an address.
struct Fetching {
    key: String,
    fetched: Option<Fetched>,
    unaddressed: Vec<DealRow>,
    bytes: usize,
}

/// Set when the replay side of a pass ends, by a return or a panic, so a fetch thread waiting
/// for room stops instead of waiting for bytes nobody will free.
struct ConsumerGone<'a>(&'a AtomicBool);

impl Drop for ConsumerGone<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// The raw prints a fetched batch holds.
fn tape_bytes(fetched: &Fetched) -> usize {
    fetched
        .tapes
        .values()
        .map(|(ticks, _, _)| ticks.len() * std::mem::size_of::<moon_core::feed::types::Tick>())
        .sum()
}

/// Count every strategy: its rows with an address fetched by `fetch` and replayed by `replay`
/// (the card's stage C), the others kept as the card keeps them (no address), then counted
/// with [`Readiness::of_rows`]. Each count is handed to `progress` as it is made.
///
/// The strategies go in `groups`' order, in chunks ([`ChunkLimits`]): one thread of its own
/// fetches the next chunk - the blocking waits on the tape worker stay off the pool - while
/// the tuner's pool replays the current one, one task per strategy. A strategy's rows are
/// counted alone, never mixed with another's, so the card's memory cap applies per strategy.
/// Chunks go in priority order; within a chunk each strategy pushes its count to `progress`
/// as it finishes, so counts inside one chunk land in any order.
///
/// Args:
///     groups: Each strategy's rows ([`group_by_strategy`]).
///     fetch: Reads a batch of addressed deals; `ticks::fetch_batch` in the app.
///     replay: Replays what `fetch` read; `ticks::replay_fetched` in the app.
///     progress: Takes each count; a cancel stops the pass at the next strategy - up to one
///         strategy's fetch later, since a fetch under way is not interrupted.
///     limits: The chunk cut ([`ChunkLimits::app`] in the app).
///     now_ms: One clock for the whole pass ([`Readiness::of_rows`]).
///     min_tail_s: One tail floor for the whole pass.
///
/// Returns:
///     Every strategy's counts, or `None` when the pass was cancelled midway.
pub(in crate::analytics::tuner) fn count_strategies(
    groups: Vec<StrategyRows>,
    fetch: impl Fn(Vec<(Deal, Arc<RowAddress>)>) -> Fetched + Sync,
    replay: impl Fn(Fetched) -> Vec<DealRow> + Sync,
    progress: &ReadyProgress,
    limits: ChunkLimits,
    now_ms: i64,
    min_tail_s: u32,
) -> Option<HashMap<String, Readiness>> {
    progress.total.store(groups.len(), Ordering::Relaxed);
    let cancelled = || progress.is_cancelled() || moon_core::db::current_is_cancelled();
    if cancelled() {
        return None;
    }
    let token = moon_core::db::current_read_cancellation();
    let budget = limits.max_bytes.max(1);
    let max_count = limits.max_count.max(1);
    let first_count = limits.first_count.clamp(1, max_count);
    // Depth zero: the fetch thread holds the chunk it fetched ahead until the replay takes it.
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<Fetching>>(0);
    let mut out = HashMap::with_capacity(groups.len());
    let gone = AtomicBool::new(false);
    let finished = std::thread::scope(|scope| {
        let fetch = &fetch;
        let gone = &gone;
        let stop = move || cancelled() || gone.load(Ordering::Relaxed);
        let fetcher = move || {
            let mut chunk: Vec<Fetching> = Vec::new();
            let mut cap = first_count;
            for (key, rows) in groups {
                if cancelled() {
                    return;
                }
                // Memory full: what is fetched goes to the replay, and nothing more is read
                // until the replay frees room.
                if progress.inflight() >= budget {
                    if !chunk.is_empty() {
                        if tx.send(std::mem::take(&mut chunk)).is_err() {
                            return;
                        }
                        cap = (cap * 2).min(max_count);
                    }
                    if !progress.wait_for_room(budget, &stop) {
                        return;
                    }
                }
                let mut targets = Vec::new();
                let mut unaddressed = Vec::new();
                for (deal, address) in rows {
                    match address {
                        Some(address) => targets.push((deal, address)),
                        None => unaddressed.push(DealRow {
                            deal,
                            tape: TapeStatus::NoAddress,
                            verdict: None,
                            address: None,
                            ticks: None,
                            entry_line: None,
                            held: None,
                        }),
                    }
                }
                let fetched = (!targets.is_empty()).then(|| fetch(targets));
                let item_bytes = fetched.as_ref().map_or(0, tape_bytes);
                progress.hold(item_bytes);
                chunk.push(Fetching {
                    key,
                    fetched,
                    unaddressed,
                    bytes: item_bytes,
                });
                // A full chunk goes at once, so nothing past it is read before it is taken.
                if chunk.len() >= cap {
                    if tx.send(std::mem::take(&mut chunk)).is_err() {
                        return;
                    }
                    cap = (cap * 2).min(max_count);
                }
            }
            if !chunk.is_empty() {
                let _ = tx.send(chunk);
            }
        };
        // Owned here, so returning early drops it and a fetch thread waiting to hand a chunk
        // over sees the send fail and ends.
        let rx = rx;
        let _gone = ConsumerGone(gone);
        scope.spawn(move || match token {
            Some(token) => moon_core::db::with_read_cancellation(token, fetcher),
            None => fetcher(),
        });
        loop {
            if cancelled() {
                return false;
            }
            let Ok(chunk) = rx.recv() else {
                break;
            };
            #[cfg(test)]
            progress.chunks.lock().unwrap().push(chunk.len());
            let counted = moon_core::db::tuner::threshold_search::par_map_job(chunk, |item| {
                if cancelled() {
                    return None;
                }
                let Fetching {
                    key,
                    fetched,
                    unaddressed,
                    bytes,
                } = item;
                let settled = fetched.as_ref().is_none_or(|fetched| {
                    fetched
                        .rows
                        .iter()
                        .all(|row| fetched.settled.contains(&row.deal.report_uid))
                });
                let replayed = fetched.map(&replay).unwrap_or_default();
                for row in &replayed {
                    let Some(address) = row.address.as_ref() else {
                        continue;
                    };
                    let market = (address.exchange_key.clone(), address.market.clone());
                    // A filing changes a row it does not fully hold: no tape, a tail short of
                    // the floor, or a hole between the buy and the close. A covered row whose
                    // tail a filing extends turns fit, and the card counts it at once.
                    let held_whole = row.tape == TapeStatus::Covered
                        && row.held.is_some_and(|(_, trail)| {
                            moon_core::db::tuner::ticks::tail::reaches(
                                trail,
                                i64::from(min_tail_s) * 1_000,
                            )
                        })
                        && row.deal.gap.is_none();
                    if held_whole {
                        progress.trades_on(&key, market);
                    } else {
                        progress.wait_on(&key, market);
                    }
                }
                // The card's memory cap on its tape, so a fit row the card would let go of is
                // not counted here either.
                let mut data = TicksData {
                    rows: replayed.into_iter().chain(unaddressed).collect(),
                    ..Default::default()
                };
                data.retain_within_cap();
                let ready = Readiness::of_rows(&data.rows, now_ms, min_tail_s);
                let mut deadline = verdict_deadline(&data.rows, now_ms, min_tail_s);
                if !settled {
                    let retry = now_ms.saturating_add(RETRY_AFTER.as_millis() as i64);
                    deadline = Some(deadline.map_or(retry, |at| at.min(retry)));
                }
                progress.settle(key.clone(), deadline, settled);
                progress.release(bytes);
                progress.push(key.clone(), ready);
                Some((key, ready))
            });
            for counted in counted {
                let Some((key, ready)) = counted else {
                    return false;
                };
                out.insert(key, ready);
            }
        }
        !cancelled()
    });
    finished.then_some(out)
}

/// The selected strategies a "recount on request only" pass counts, folded order-free into
/// [`ReadyKey::selection`]; never `0`, which stands for the whole list.
///
/// Args:
///     keys: The selected `(strategy id, core)` pairs.
pub(in crate::analytics) fn selection_signature(keys: &[(i64, Option<u64>)]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut sorted = keys.to_vec();
    sorted.sort_unstable();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    sorted.hash(&mut hasher);
    hasher.finish() | 1
}

/// A stopped download, station prefill or detached core filing may produce no final event.
/// Only completion wakes the view. Dropping the owner cancels the outstanding timer.
async fn wait_for_tape_idle(executor: &BackgroundExecutor, busy: impl Fn() -> bool) {
    loop {
        executor.timer(TAPE_RECHECK).await;
        if !busy() {
            return;
        }
    }
}

impl AnalyticsView {
    /// Recheck tape activity at each hand-off. A batch can start during the debounce, the
    /// database read or the replay itself, without a corresponding report publication.
    fn pause_ready_for_tape(&mut self, cx: &mut Context<Self>) -> bool {
        self.ready.pause_for_tape(
            &mut self.latest_reads,
            self.ticks.manual_refresh,
            tape_work_active,
            || {
                cx.spawn(async move |this, cx| {
                    let executor = cx.update(|cx| cx.background_executor().clone());
                    wait_for_tape_idle(&executor, tape_work_active).await;
                    cx.update(|cx| {
                        let _ = this.update(cx, |_, cx| cx.notify());
                    });
                })
            },
        )
    }

    /// The inputs a pass for the current view would run with.
    fn ready_key(&self, cx: &App) -> ReadyKey {
        ReadyKey {
            scope_gen: self.auto_picks.scope_gen,
            report_gen: self
                .report_generation
                .as_ref()
                .map_or(0, |generation| generation.load(Ordering::Relaxed)),
            tape_rev: moon_core::market::trade_replay::trade_cache::filed_since(u64::MAX).0,
            model: super::ticks::model_cfg::current(),
            sample: SamplePolicy::current(),
            refusal_revision: super::ticks::fetch::station::refusal_revision(),
            addresses_rev: self.catalogs_revision(cx),
            calibration_rev: super::ticks::lags::revision(),
            selection: if self.ticks.manual_refresh {
                selection_signature(&self.visible_target_keys(self.read_core_ids()))
            } else {
                0
            },
        }
    }

    /// Every configured core's catalog revision and whether it resolves an address, folded.
    fn catalogs_revision(&self, cx: &App) -> u64 {
        use std::hash::{Hash, Hasher};
        let backend = self.backend.read(cx);
        let source = backend.session.market_source();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for server in &backend.config.servers {
            server.id.hash(&mut hasher);
            source.catalog_revision(server.id).hash(&mut hasher);
            source.replay_address(server.id).is_ok().hash(&mut hasher);
        }
        hasher.finish()
    }

    /// Arm a pass when the list is loaded on "Entry/Exit" and its inputs moved since the last
    /// launch. Tape work defers automatic launches. Settled counts keep their deadline on return.
    pub(in crate::analytics::tuner) fn ensure_ready_pass(&mut self, cx: &mut Context<Self>) {
        if !self.strat_mode.shows_ready() {
            return;
        }
        if self.ready.selective != self.ticks.manual_refresh {
            self.ready.selective = self.ticks.manual_refresh;
            // The counts in force were taken under the other rules — a few selected strategies,
            // or the whole list — and the class of an uncounted row and the filter both moved:
            // the counts go, the next pass counts under the new rules, and the list's memo,
            // which compares the generation, sorts and filters again.
            self.ready.invalidate(&mut self.latest_reads);
            self.ready.generation = self.ready.generation.wrapping_add(1);
        }
        // A writer refresh keeps the old list visible until its replacement arrives. A pass
        // launched for a different clock or day would count the wrong rows and delay that read.
        if self.strategy_dirty
            && let Some(base) = &self.snapshot_keys[Tab::Strategies.snapshot_index()]
            && !base.same_window(&self.axis, self.strat_period.range(self.bound_zone()))
        {
            self.ready.invalidate(&mut self.latest_reads);
            return;
        }
        let loaded = self.strategy_data.data().is_some()
            && !matches!(
                self.strategy_data,
                crate::analytics::profit_load::ProfitLoadState::Loading
            );
        // "Recount on request only" counts the selected strategies alone: with none selected
        // there is nothing to count, and the whole list is never replayed — a pass armed or
        // running for an earlier selection, or for the whole list, is retired with its counts.
        if self.ticks.manual_refresh && self.visible_target_count(self.read_core_ids()) == 0 {
            // This branch runs on every paint with no selection. Avoid scanning every active
            // lane once the old read is gone. An armed timer can still own counts without a read.
            if self.latest_reads.contains(ReadLane::TicksReady) {
                self.latest_reads.cancel(&[ReadLane::TicksReady]);
            }
            self.ready.retire_counts();
            return;
        }
        let key = self.ready_key(cx);
        self.ready.resume_for(&key);
        if !loaded || self.pause_ready_for_tape(cx) {
            return;
        }
        if self.ready.held_on_request(self.ticks.manual_refresh, &key) {
            return;
        }
        // A recount asked for by hand runs once, after the debounce alone.
        let asked = std::mem::take(&mut self.ready.recount_asked);
        let now_ms = moon_core::util::time::now_unix_ms_i64();
        if self.ready.launched == Some(key) {
            // The inputs stand, but the clock may have flipped some strategy's verdict.
            if !self.ready.take_due(now_ms) {
                return;
            }
        }
        // A tab switch or a selection moves the tape revision (the card's own replay files its
        // markets) and nothing else; a finished pass none of whose markets were filed stands.
        if self
            .ready
            .stands(&key, self.ready_stale(&key, now_ms).as_ref())
        {
            self.ready.adopt(key);
            if self.ready.deadline_task.is_none() {
                self.arm_ready_deadline(cx);
            }
            return;
        }
        // Marked as launched now so the next render does not re-arm the timer.
        self.ready.launched = Some(key);
        let delay = if asked {
            LAUNCH_DEBOUNCE
        } else {
            self.ready.delay(&key, Instant::now())
        };
        self.ready.launch_task = Some(cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            executor.timer(delay).await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    // A later change re-armed the timer with its own key; this one is retired.
                    if this.ready.launched != Some(key) {
                        return;
                    }
                    // A report or tape change does not cut a running pass short — on a busy
                    // fleet it would never finish; it runs once the current one ends.
                    if matches!(this.ready.run, ReadyRun::Running { .. })
                        && this.ready.ran.is_some_and(|ran| !ran.restarts(&key))
                    {
                        this.ready.queued = true;
                        // A hand-asked recount waits with it rather than being held once the
                        // running pass ends.
                        this.ready.recount_asked |= asked;
                        return;
                    }
                    let stale = this.ready_stale(&key, moon_core::util::time::now_unix_ms_i64());
                    if this.ready.stands(&key, stale.as_ref()) {
                        this.ready.adopt(key);
                    } else {
                        this.run_ready_pass(key, stale, cx);
                    }
                });
            });
        }));
    }

    /// The strategies a pass for `key` must recount ([`ReadyPass::stale_strategies`]), with
    /// the markets filed and the markets whose station refusals changed since the finished pass,
    /// read off the tape store and the refusal set now.
    fn ready_stale(&self, key: &ReadyKey, now_ms: i64) -> Option<HashSet<String>> {
        let ran = self.ready.ran?;
        let (_, refiled) = moon_core::market::trade_replay::trade_cache::filed_since(ran.tape_rev);
        let refused = super::ticks::fetch::station::refusals_since(ran.refusal_revision)?;
        let mut stale = self.ready.stale_strategies(key, &refiled, now_ms)?;
        stale.extend(self.ready.trading_on(&refused));
        Some(stale)
    }

    /// Check the tape workers again after a debounce or busy retry, then read the scope's
    /// deals and resolve their addresses before starting the background replay.
    ///
    /// Args:
    ///     key: The inputs it runs with.
    ///     only: Recount just these strategies and keep the rest; `None` recounts all.
    ///     cx: Analytics context.
    fn run_ready_pass(
        &mut self,
        key: ReadyKey,
        only: Option<HashSet<String>>,
        cx: &mut Context<Self>,
    ) {
        if self.pause_ready_for_tape(cx) {
            cx.notify();
            return;
        }
        // "Recount on request only" reads the selected strategies' deals alone; the key carries
        // that selection, so a pass whose selection moved is retired before it runs.
        let q = if self.ticks.manual_refresh {
            self.tuner_query()
        } else {
            self.tuner_query_all()
        };
        // An empty strategy scope reads every strategy: a debounce or a retry that outlived
        // the selection must not turn into the whole-list pass the switch exists to avoid.
        if self.ticks.manual_refresh && q.strategies.is_empty() {
            return;
        }
        // The selected rows this pass covers, so one without a trade in the scope still reads
        // as examined when it lands (`ReadyPass::land`).
        self.ready.counted_selection = if self.ticks.manual_refresh {
            self.selected_row_keys()
        } else {
            HashSet::new()
        };
        let mut resolver = self.address_resolver(cx);
        let (seq, progress) = match &only {
            Some(only) => self.ready.begin_partial(key, Instant::now(), only),
            None => self.ready.begin(key, Instant::now()),
        };
        self.spawn_latest_db(
            &[ReadLane::TicksReady],
            false,
            cx,
            move || {
                moon_core::db::tuner::ticks::read_deals(&q).map(|read| {
                    super::ticks::fetch::station::note_axis(&read.axis);
                    let addresses = super::ticks::resolve_in(&mut resolver, &read.deals);
                    let watch = archive_watch(&read.deals, &resolver.unlisted);
                    (read.deals, addresses, watch)
                })
            },
            move |this, read, cx| {
                if this.ready.seq != seq {
                    return;
                }
                match read {
                    Ok((deals, addresses, watch)) => {
                        this.ready.archive = watch;
                        this.run_ready_replay(key, seq, deals, addresses, only, progress, cx)
                    }
                    Err(fail) => this.finish_ready_pass(key, seq, Err(fail), cx),
                }
            },
        );
        self.arm_ready_ticker(seq, cx);
        self.strat_visible = None;
        cx.notify();
    }

    /// The strategy-list keys in the order the pass counts them: the rows the user sees first
    /// in the list's current sort, whatever the tuning filter hides
    /// ([`super::list::ready_priority_indices`]).
    fn ready_priority_order(&self) -> Vec<String> {
        let Some(data) = self.strategy_data.data() else {
            return Vec::new();
        };
        let all = &data.strategies;
        super::list::ready_priority_indices(all, self.strat_visible_key(all))
            .into_iter()
            .filter_map(|i| all.get(i))
            .map(|g| g.key.clone())
            .collect()
    }

    /// Start the replay only if the tape workers stayed idle through the database read.
    fn run_ready_replay(
        &mut self,
        key: ReadyKey,
        seq: u64,
        deals: Vec<Deal>,
        addresses: HashMap<(u64, String), Option<Arc<RowAddress>>>,
        only: Option<HashSet<String>>,
        progress: Arc<ReadyProgress>,
        cx: &mut Context<Self>,
    ) {
        if self.pause_ready_for_tape(cx) {
            cx.notify();
            return;
        }
        let order = self.ready_priority_order();
        let mut groups = group_by_strategy(deals, &addresses, &order);
        if let Some(recount) = self.ready.recount_set(&groups, only.as_ref(), &progress) {
            groups.retain(|(key, _)| recount.contains(key));
        }
        let defaults = self.filter_defaults(cx);
        let klines = self.backend.read(cx).session.market_source().kline_cache();
        let model = key.model;
        let min_tail_s = key.sample.min_tail_s;
        self.spawn_latest_db(
            &[ReadLane::TicksReady],
            false,
            cx,
            move || {
                let long_position_ms = key.sample.long_position_ms;
                let now_ms = moon_core::util::now_unix_ms_i64();
                // One strategy reader for the whole pass.
                let reads = super::ticks::PassReads::new();
                // The reads on a thread of their own, the replay in the tuner's pool: there it
                // shares the search's CPU budget instead of adding threads on top.
                count_strategies(
                    groups,
                    |targets| super::ticks::fetch_batch(targets, long_position_ms),
                    |fetched| {
                        super::ticks::replay_fetched(
                            fetched,
                            &defaults,
                            model,
                            klines.as_ref(),
                            now_ms,
                            Some(&reads),
                        )
                    },
                    &progress,
                    ChunkLimits::app(),
                    now_ms,
                    min_tail_s,
                )
            },
            move |this, counts, cx| this.finish_ready_pass(key, seq, Ok(counts), cx),
        );
    }

    /// Publish a pass's end without letting a cancelled reply consume a newer pass's queue.
    fn finish_ready_pass(
        &mut self,
        key: ReadyKey,
        seq: u64,
        result: moon_core::db::ReadResult<Option<HashMap<String, Readiness>>>,
        cx: &mut Context<Self>,
    ) {
        if seq != self.ready.seq {
            return;
        }
        let (landed, retry) = self.ready.land(seq, result);
        self.ready.ticker = None;
        self.arm_ready_deadline(cx);
        // A finished pass changes what the list filters and sorts by.
        self.strat_visible = None;
        if landed && retry {
            self.arm_ready_retry(key, cx);
        } else if std::mem::take(&mut self.ready.queued) {
            // The next render re-arms the timer for the inputs now in force.
            self.ready.launched = None;
        }
        cx.notify();
    }

    /// Stop a replay when tape filling starts, even before any row lands. Otherwise publish
    /// just once per tick, however many strategies answered in it.
    fn arm_ready_ticker(&mut self, seq: u64, cx: &mut Context<Self>) {
        self.ready.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                let executor = cx.update(|cx| cx.background_executor().clone());
                executor.timer(PROGRESS_TICK).await;
                let running = cx.update(|cx| {
                    this.update(cx, |this, cx| {
                        if this.ready.seq != seq {
                            return false;
                        }
                        if this.pause_ready_for_tape(cx) {
                            cx.notify();
                            return false;
                        }
                        if this.ready.absorb(seq) {
                            this.strat_visible = None;
                        }
                        cx.notify();
                        matches!(this.ready.run, ReadyRun::Running { .. })
                    })
                    .unwrap_or(false)
                });
                if !running {
                    break;
                }
            }
        }));
    }

    /// Wake the view at the finished pass's earliest verdict deadline: the next render takes
    /// the due strategies ([`ReadyPass::take_due`]) and launches their recount.
    fn arm_ready_deadline(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.ready.next_deadline() else {
            self.ready.deadline_task = None;
            return;
        };
        let wait = at
            .saturating_sub(moon_core::util::time::now_unix_ms_i64())
            .max(0) as u64;
        self.ready.deadline_task = Some(cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            executor.timer(Duration::from_millis(wait)).await;
            cx.update(|cx| {
                let _ = this.update(cx, |_, cx| cx.notify());
            });
        }));
    }

    /// Ask a busy database again after a pause, unless the inputs moved meanwhile.
    fn arm_ready_retry(&mut self, key: ReadyKey, cx: &mut Context<Self>) {
        self.ready.launch_task = Some(cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            executor.timer(RETRY_AFTER).await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.ready.launched == Some(key)
                        && matches!(this.ready.run, ReadyRun::Failed { .. })
                    {
                        this.run_ready_pass(key, None, cx);
                    }
                });
            });
        }));
    }
}

#[cfg(test)]
mod tests;
