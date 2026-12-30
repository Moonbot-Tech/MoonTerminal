//! The shared scaffold of a background DB read: run a closure on the background
//! executor, then hand the result back to the view on the UI thread.
//!
//! Every Analytics recompute follows the same envelope: count the busy overlay,
//! spawn the read, let the caller validate and store the completed snapshot, then
//! balance the overlay and reconsider deferred report work. Applying the result
//! first is what prevents a newly scheduled refresh from retiring the completion
//! that just made progress. Every recompute path goes through here; what varies per
//! call, including its scope generation and destination, stays inside `store`. The
//! two filter suggestion sweeps and write paths keep their envelopes inline because
//! their completions coordinate multiple generations or send commands to cores.

use std::collections::HashMap;

use gpui::{AppContext as _, Context};
use moon_core::db::{ReadCancellation, with_read_cancellation};

use super::AnalyticsView;

/// Independently replaceable Analytics destinations.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) enum ReadLane {
    Summary,
    StrategyBase,
    Calendar,
    FilterKpi,
    FilterHistogram,
    Coins,
    CoinKpi,
    CoinPicked,
    /// The By coin axis' automatic pick.
    CoinPick,
    /// The strategy list's batch auto-pick (every strategy at once).
    CoinPickAll,
    Time,
    /// The Entry/Exit axis' database stage.
    Ticks,
    /// The Entry/Exit axis' replay stage.
    TicksReplay,
    /// The Entry/Exit axis' variant columns, rescored after an edit.
    TicksVariants,
    /// The Entry/Exit axis' search.
    TicksSearch,
    /// The strategy list's tuning readiness (every strategy, replayed one at a time).
    TicksReady,
    /// The strategies the Backtest page lists besides those of the report.
    Untraded,
    /// The Backtest axis' tapes of the period and the trades on them.
    Tapes,
    /// The Backtest axis' parameters: the selected strategies' values.
    TapesScope,
    /// The Backtest axis' look at the candles before its tapes.
    TapesFives,
    /// The Backtest axis' count of what its saved sets hold.
    TapesSets,
    /// The Backtest axis' rows of a chosen collection.
    TapesCut,
    /// The Backtest axis' count over the tapes, and the check against the strategy's own trades.
    TapesRun,
    /// The Backtest axis' search.
    TapesSearch,
    /// The Backtest axis' trade in focus: the way its orders went.
    TapesPicture,
}

impl ReadLane {
    /// Whether the lane's work reads the report database, which the refresh gate serializes
    /// (`AnalyticsView::db_ops`). A search and a count over tapes read none of it: a run of many
    /// minutes counted there held every other page unread. The strategies are a store of their own.
    fn reads_reports(self) -> bool {
        !matches!(
            self,
            Self::TicksSearch
                | Self::Untraded
                | Self::TapesFives
                | Self::TapesCut
                | Self::TapesRun
                | Self::TapesSearch
                | Self::TapesPicture
        )
    }
}

/// The Backtest lanes that work over what the page has already read: like a search, they outlive
/// leaving the page, and only a change of the scope stops them.
const TAPE_RUNS: [ReadLane; 5] = [
    ReadLane::TapesFives,
    ReadLane::TapesCut,
    ReadLane::TapesRun,
    ReadLane::TapesSearch,
    ReadLane::TapesPicture,
];

/// Active cancellation tokens keyed by the UI state each request may publish.
#[derive(Default)]
pub(super) struct LatestReads {
    active: HashMap<ReadLane, ReadCancellation>,
}

impl LatestReads {
    /// Whether a destination still owns a replaceable read that navigation can retire.
    pub(super) fn contains(&self, lane: ReadLane) -> bool {
        self.active.contains_key(&lane)
    }

    /// Replace every listed destination with one new shared request token.
    ///
    /// A compound request may own several lanes. Replacing any one cancels its connection and
    /// retires every lane owned by that same token, allowing the caller to reschedule components
    /// that remain required.
    ///
    /// Args:
    ///     lanes: Destinations produced by the new request.
    ///
    /// Returns:
    ///     New token shared by every listed destination.
    pub(super) fn replace(&mut self, lanes: &[ReadLane]) -> ReadCancellation {
        self.retire(lanes);
        let token = ReadCancellation::new();
        for lane in lanes {
            self.active.insert(*lane, token.clone());
        }
        token
    }

    /// Cancel and remove every request that owns one of the supplied destinations.
    ///
    /// Args:
    ///     lanes: Destinations whose owning requests must be retired.
    ///
    /// Returns:
    ///     Every lane removed through direct or compound ownership.
    fn retire(&mut self, lanes: &[ReadLane]) -> Vec<ReadLane> {
        let replaced = lanes
            .iter()
            .filter_map(|lane| self.active.get(lane).cloned())
            .fold(Vec::<ReadCancellation>::new(), |mut tokens, token| {
                if !tokens.iter().any(|seen| seen.same_request(&token)) {
                    tokens.push(token);
                }
                tokens
            });
        for token in &replaced {
            token.cancel();
        }
        let mut retired = Vec::new();
        self.active.retain(|lane, token| {
            let remove = replaced.iter().any(|replaced| replaced.same_request(token));
            if remove {
                retired.push(*lane);
            }
            !remove
        });
        retired
    }

    /// Cancel requests owning any listed destination.
    ///
    /// Args:
    ///     lanes: Invalidated destinations.
    ///
    /// Returns:
    ///     Every lane retired through direct or compound ownership.
    pub(super) fn cancel(&mut self, lanes: &[ReadLane]) -> Vec<ReadLane> {
        self.retire(lanes)
    }

    /// Forget a completed request without disturbing a newer replacement.
    ///
    /// Args:
    ///     completed: Token carried by the completion.
    pub(super) fn finish(&mut self, completed: &ReadCancellation) {
        self.active
            .retain(|_, current| !current.same_request(completed));
    }
}

impl Drop for LatestReads {
    /// Cancel every detached worker whose Analytics destination is being destroyed.
    fn drop(&mut self) {
        for cancellation in self.active.values() {
            cancellation.cancel();
        }
    }
}

/// Every lane a shared scope change retires, the tape searches and [`TAPE_RUNS`] aside.
const SCOPE_LANES: [ReadLane; 16] = [
    ReadLane::Summary,
    ReadLane::StrategyBase,
    ReadLane::Calendar,
    ReadLane::FilterKpi,
    ReadLane::FilterHistogram,
    ReadLane::Coins,
    ReadLane::CoinKpi,
    ReadLane::CoinPicked,
    ReadLane::CoinPick,
    ReadLane::Time,
    ReadLane::Ticks,
    ReadLane::TicksReplay,
    ReadLane::TicksVariants,
    ReadLane::Tapes,
    ReadLane::TapesScope,
    ReadLane::TapesSets,
];

impl AnalyticsView {
    /// Cancel every replaceable read affected by a shared Analytics scope change.
    pub(super) fn cancel_latest_reads(&mut self) {
        self.latest_reads.cancel(&SCOPE_LANES);
        self.latest_reads.cancel(&[ReadLane::TicksSearch]);
        self.latest_reads.cancel(&TAPE_RUNS);
    }

    /// Cancel every read a report-axis move retires — all of [`Self::cancel_latest_reads`]'
    /// but the Entry/Exit search, which outlives the move (`TicksState::invalidate_for_axis`).
    pub(super) fn cancel_reads_for_axis_move(&mut self) {
        self.latest_reads.cancel(&SCOPE_LANES);
    }

    /// Cancel replaceable Strategy-axis reads when its selection scope changes.
    pub(super) fn cancel_axis_reads(&mut self) {
        self.latest_reads.cancel(&[
            ReadLane::FilterKpi,
            ReadLane::FilterHistogram,
            ReadLane::Coins,
            ReadLane::CoinKpi,
            ReadLane::CoinPicked,
            ReadLane::CoinPick,
            ReadLane::Time,
            ReadLane::Ticks,
            ReadLane::TicksReplay,
            ReadLane::TicksVariants,
            ReadLane::TicksSearch,
            ReadLane::Tapes,
            ReadLane::TapesScope,
        ]);
        self.latest_reads.cancel(&TAPE_RUNS);
    }

    /// Run `db` on the background executor and `store` its result on the view.
    ///
    /// `overlay` — whether the read counts toward the blocking busy overlay
    /// (`op_started`/`op_finished`); a read that must not dim the window (a selection
    /// cue, a debounced rescan) passes `false`.
    ///
    /// `store` runs before the overlay is balanced and before deferred report work is scheduled,
    /// on every completion — stale ones included. It must check its own scope generation before
    /// publishing the result.
    ///
    /// Every task increments `db_ops`, including `overlay = false` selection and coin-KPI scans.
    /// The automatic report refresh gate uses that count to avoid overlapping full-period work.
    ///
    /// Args:
    ///     overlay: Whether the task participates in the delayed blocking overlay.
    ///     cx: GPUI context used to run the task and publish its result.
    ///     db: Database work executed on the background executor.
    ///     store: UI-thread completion that validates and stores the result.
    pub(super) fn spawn_db<R: Send + 'static>(
        &mut self,
        overlay: bool,
        cx: &mut Context<Self>,
        db: impl FnOnce() -> R + Send + 'static,
        store: impl FnOnce(&mut Self, R, &mut Context<Self>) + 'static,
    ) {
        self.cancel_prefetch();
        self.db_ops += 1;
        if overlay {
            self.op_started(cx);
        }
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { db() }).await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.db_ops = this.db_ops.saturating_sub(1);
                    store(this, result, cx);
                    if overlay {
                        this.op_finished(cx);
                    }
                    // Adopt an axis move deferred while this read was a first load.
                    this.observe_report_axis(cx);
                    this.schedule_report_refresh(cx);
                    this.schedule_prefetch(cx);
                });
            });
        })
        .detach();
    }

    /// Run a replaceable database read with SQLite cancellation tied to its destination lanes.
    ///
    /// Args:
    ///     lanes: UI destinations whose previous requests must be cancelled.
    ///     overlay: Whether the task participates in the delayed blocking overlay.
    ///     cx: GPUI context used to run the task and publish its result.
    ///     db: Synchronous database work executed on the background executor.
    ///     store: UI-thread completion that validates and stores the result.
    pub(super) fn spawn_latest_db<R: Send + 'static>(
        &mut self,
        lanes: &[ReadLane],
        overlay: bool,
        cx: &mut Context<Self>,
        db: impl FnOnce() -> R + Send + 'static,
        store: impl FnOnce(&mut Self, R, &mut Context<Self>) + 'static,
    ) {
        self.cancel_prefetch();
        let cancellation = self.latest_reads.replace(lanes);
        let lane_names = format!("{lanes:?}");
        let started = std::time::Instant::now();
        let worker_cancellation = cancellation.clone();
        let charged = usize::from(lanes.iter().any(|lane| lane.reads_reports()));
        self.db_ops += charged;
        if overlay {
            self.latest_overlay_ops += 1;
            self.op_started(cx);
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { with_read_cancellation(worker_cancellation, db) })
                .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    log::debug!(
                        "analytics: read {lane_names} took {} ms",
                        started.elapsed().as_millis()
                    );
                    this.latest_reads.finish(&cancellation);
                    this.db_ops = this.db_ops.saturating_sub(charged);
                    store(this, result, cx);
                    if overlay {
                        this.latest_overlay_ops = this.latest_overlay_ops.saturating_sub(1);
                        this.op_finished(cx);
                    }
                    // Adopt an axis move deferred while this read was a first load.
                    this.observe_report_axis(cx);
                    this.schedule_report_refresh(cx);
                    this.schedule_prefetch(cx);
                });
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests;
