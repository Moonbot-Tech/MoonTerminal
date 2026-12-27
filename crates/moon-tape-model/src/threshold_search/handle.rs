//! Cooperative control of a running threshold search: cancellation, progress, and whether the
//! run got through everything it planned.
//!
//! The search runs on a background thread while its window stays live, so the two need a channel
//! that neither blocks nor allocates per check. A few atomics behind one `Arc` are enough: the
//! caller raises the cancel flag and polls progress, the search polls the flag between units of
//! work and publishes what it got through.
//!
//! "Did this run finish?" is answered by [`SearchHandle::abandoned`] rather than by comparing the
//! completed count against a requested one. A run may be composed of MANY searches — candidate
//! sets, folds, a final refit — so a caller counting restarts against the number it asked for is
//! comparing against the wrong denominator the moment more than one search runs behind the same
//! handle. Whoever drops a unit of work says so; nobody has to infer it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

/// Shared control and progress signals of one search run.
///
/// Cloning shares the same run: the caller keeps one clone to stop and observe the search, the
/// search holds another. Build a fresh handle per run — nothing here resets.
#[derive(Clone, Default)]
pub struct SearchHandle(Arc<Signals>);

/// The atomics behind a [`SearchHandle`].
#[derive(Default)]
struct Signals {
    cancelled: AtomicBool,
    keep: AtomicBool,
    completed: AtomicUsize,
    /// Set once any unit of work is dropped unfinished. See [`SearchHandle::abandoned`].
    abandoned: AtomicBool,
    /// Packed `(step, done, total)` of a multi-stage run. See [`SearchHandle::stage`].
    stage: AtomicU64,
    /// Outer points scored by a whole inner search. See [`SearchHandle::points`].
    points: AtomicUsize,
    /// Points scored by every restart, running or finished. See [`SearchHandle::scored`].
    scored: AtomicUsize,
    /// Points scored by the restarts that finished. See [`SearchHandle::finished_scored`].
    finished_scored: AtomicUsize,
    /// Test seam: finish at the first answer. See [`SearchHandle::finish_on_answer`].
    #[cfg(any(test, feature = "test-support"))]
    finish_on_answer: AtomicBool,
    /// Test seam: turn the armed finish into a hard cancel at the first answer.
    #[cfg(any(test, feature = "test-support"))]
    cancel_on_answer: AtomicBool,
}

/// Bits reserved for `done` and `total` in the packed stage word; `step` takes what is left.
///
/// A single 64-bit word rather than three counters so a reader cannot catch them mid-update and
/// render a `done` from one step against a `total` from the next.
const STAGE_FIELD_BITS: u32 = 24;

/// Largest value the packed `done`/`total` fields can hold.
const STAGE_FIELD_MAX: usize = (1 << STAGE_FIELD_BITS) - 1;

/// Pack one `(step, done, total)` into the stage word.
///
/// Values above what the packed fields hold are clamped rather than wrapped: this drives a
/// caption, and a clamped count merely stops rising while a wrapped one counts backwards. The top
/// bit is always set so a published stage is never zero, which is what lets zero mean "no stage".
fn pack_stage(step: usize, done: usize, total: usize) -> u64 {
    ((step as u64) << (2 * STAGE_FIELD_BITS))
        | ((done.min(STAGE_FIELD_MAX) as u64) << STAGE_FIELD_BITS)
        | total.min(STAGE_FIELD_MAX) as u64
        | 1 << 63
}

impl SearchHandle {
    /// Build a handle for one search run.
    pub fn new() -> Self {
        Self::default()
    }

    /// Ask the search to stop at its next check point.
    ///
    /// One-way: a cancelled handle stays cancelled. Restarts already abandoned cannot be revived,
    /// so a handle that could be un-cancelled would report a count nothing is still producing.
    ///
    /// A hard cancel also withdraws an earlier [`Self::finish`]: whoever drops the run after a
    /// Stop no longer wants its answer, so the trim aborts again instead of finishing for nobody.
    pub fn cancel(&self) {
        self.0.keep.store(false, Ordering::Relaxed);
        // Release publishes the dropped keep to whoever observes the cancel with Acquire.
        self.0.cancelled.store(true, Ordering::Release);
    }

    /// Stop the search while keeping its best answer for final scoring and trimming.
    ///
    /// A later [`Self::cancel`] still wins and drops the answer.
    pub fn finish(&self) {
        // Relaxed is enough: the Release store of `cancelled` below publishes it.
        self.0.keep.store(true, Ordering::Relaxed);
        self.0.cancelled.store(true, Ordering::Release);
    }

    /// Whether a stop should keep and finalize the best answer met so far.
    pub fn keeps(&self) -> bool {
        self.0.keep.load(Ordering::Acquire)
    }

    /// Abort trimming only when the caller discards the answer rather than keeping a Stop.
    pub fn aborts_trim(&self) -> bool {
        self.is_cancelled() && !self.keeps()
    }

    /// Whether a stop was requested.
    ///
    /// Acquire pairs with `finish` so observing cancellation also observes its keep decision.
    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Acquire)
    }

    /// Record an incomplete restart when a stop interrupts its work.
    pub(crate) fn continue_restart(&self) -> Option<()> {
        if self.is_cancelled() {
            self.note_abandoned();
            return None;
        }
        Some(())
    }

    /// Whether both handles control the SAME run.
    ///
    /// A caller that keeps one handle per run needs this to tell its own search from the one that
    /// replaced it: two runs are never equal by their counters, which can coincide by chance.
    pub fn same_run(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Restarts finished so far, used as plain-search progress or composition's internal work
    /// counter.
    pub fn completed(&self) -> usize {
        self.0.completed.load(Ordering::Relaxed)
    }

    /// Record one finished restart. An abandoned restart never calls this.
    #[doc(hidden)]
    pub fn record_restart(&self) {
        self.0.completed.fetch_add(1, Ordering::Relaxed);
    }

    /// Points of an outer search each scored by a whole inner one — the Entry/Exit axis' entry
    /// points, each with the exit searched under it — so a run whose restarts take minutes
    /// still shows it is moving. Zero for a search with no inner one.
    pub fn points(&self) -> usize {
        self.0.points.load(Ordering::Relaxed)
    }

    /// Record one outer point scored by a whole inner search.
    #[doc(hidden)]
    pub fn record_point(&self) {
        self.0.points.fetch_add(1, Ordering::Relaxed);
    }

    /// Points the restarts have scored so far, the ones still running included — the work a
    /// search has done between two finished restarts. An Entry/Exit restart replays the whole
    /// sample per point and runs for minutes, all of them side by side, so the restart count
    /// alone stands at zero for most of a run (2026-12-06: 0 of 100 after a minute and 5 276
    /// points). Zero for a search that does not count its points.
    pub fn scored(&self) -> usize {
        self.0.scored.load(Ordering::Relaxed)
    }

    /// Record one point scored by a restart.
    #[doc(hidden)]
    pub fn record_scored(&self) {
        self.0.scored.fetch_add(1, Ordering::Relaxed);
    }

    /// Points scored by the restarts that finished: with [`Self::completed`], what one restart
    /// costs on this run, and with [`Self::scored`], what the running ones have done.
    pub fn finished_scored(&self) -> usize {
        self.0.finished_scored.load(Ordering::Relaxed)
    }

    /// Record the points of a restart that finished, just before [`Self::record_restart`]: a
    /// reader then never sees a finished restart whose points are missing from the sum.
    #[doc(hidden)]
    pub fn record_finished_scored(&self, points: usize) {
        self.0.finished_scored.fetch_add(points, Ordering::Relaxed);
    }

    /// Whether any unit of work was dropped unfinished, i.e. the answer is less than was asked
    /// for.
    ///
    /// This is the honest "was it cut short", and it is deliberately NOT
    /// `is_cancelled()`: a stop that arrives after the last unit has finished abandons nothing,
    /// and reporting it as a stop would tell the user their search was truncated when it was
    /// complete. It is equally deliberately not `completed() < requested`, which stops being
    /// meaningful as soon as several searches run behind one handle.
    pub fn abandoned(&self) -> bool {
        self.0.abandoned.load(Ordering::Relaxed)
    }

    /// Mark that a unit of work was dropped unfinished. One-way, like cancellation.
    #[doc(hidden)]
    pub fn note_abandoned(&self) {
        self.0.abandoned.store(true, Ordering::Relaxed);
    }

    /// Publish the stage of a multi-stage run: `step` is the outer iteration, `done` of `total`
    /// the progress within it.
    ///
    /// The unconditional publisher, for the stages that are reached in sequence by one thread.
    /// Concurrent publishers take [`Self::advance_stage`] instead.
    pub(super) fn set_stage(&self, step: usize, done: usize, total: usize) {
        self.0
            .stage
            .store(pack_stage(step, done, total), Ordering::Relaxed);
    }

    /// Publish a stage that may not move BACKWARD inside the step already standing.
    ///
    /// For the concurrent publishers. Composition scores one beam depth's masks in parallel, so
    /// two of them can take their progress numbers in one order and publish them in the other; a
    /// plain store would then let the caption count down, which reads as work being redone rather
    /// than as arrival order. A lower `done` for the step that already stands is dropped instead.
    ///
    /// A LATER step always replaces whatever stood before it, whatever its `done` — that is a move
    /// forward through the run, not a regression within one stage. The comparison is one unsigned
    /// compare over the packed word above the `total` field, which orders it by `(step, done)`
    /// exactly because the two sit in that order inside it.
    pub(super) fn advance_stage(&self, step: usize, done: usize, total: usize) {
        let next = pack_stage(step, done, total);
        let mut current = self.0.stage.load(Ordering::Relaxed);
        loop {
            // Same step and an equal-or-higher count already published: nothing to say.
            if current >> STAGE_FIELD_BITS >= next >> STAGE_FIELD_BITS {
                return;
            }
            match self.0.stage.compare_exchange_weak(
                current,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return,
                Err(seen) => current = seen,
            }
        }
    }

    /// Withdraw the published stage: the run continues, but no longer has a step to report.
    ///
    /// The alternative — leaving the last stage standing — is worse than showing nothing. A
    /// caption frozen on "step 7, field 12 of 24" for the whole final refit does not read as
    /// stale; it reads as a search stuck on field 12.
    pub(super) fn clear_stage(&self) {
        self.0.stage.store(0, Ordering::Relaxed);
    }

    /// The stage of a multi-stage run as `(step, done, total)`, or `None` before the first one is
    /// published or after it is withdrawn — also the normal state of the plain single-stage
    /// search.
    pub fn stage(&self) -> Option<(usize, usize, usize)> {
        let packed = self.0.stage.load(Ordering::Relaxed);
        if packed == 0 {
            return None;
        }
        let field = |shift: u32| (packed >> shift) as usize & STAGE_FIELD_MAX;
        let step = (packed & !(1 << 63)) >> (2 * STAGE_FIELD_BITS);
        Some((step as usize, field(STAGE_FIELD_BITS), field(0)))
    }
}

#[cfg(any(test, feature = "test-support"))]
mod test_seams;
#[cfg(test)]
mod tests;
