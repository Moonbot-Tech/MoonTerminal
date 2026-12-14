//! Strategy report cleanup: the exact-snapshot rows-only mode and the complete strategy purge with
//! its ordered core-confirmed sequence and optional empty-folder request.
//!
//! # Why this is a sequence and not a command batch
//!
//! The destructive commands do NOT keep their order on the wire. `TRepSetRowsDeleted` and
//! `TStratCheckedSync` are `Sliced` priority while `TStratDelete` is `High`; the protocol builds
//! sliced datagrams first but flushes the High bytes to the socket BEFORE transmitting the first
//! sliced block, so the delete overtakes the other two deterministically. Local queue acceptance
//! cannot prove delivery. Even a successful feed submission can still fail downstream.
//!
//! Each step waits for evidence from the core. It confirms the uncheck and inactivity,
//! then drops the strategy from its list. Only then may its rows leave the replica.
//! Each wait is bounded. A step that never confirms
//! stops the sequence rather than letting the next command race ahead of it.
//! Empty-folder cleanup has no separate acknowledgement. It is queued only after the strategy is
//! confirmed absent and a fresh snapshot shows no remaining strategy in that folder or its
//! descendants. The feed thread rechecks both MoonProto's live placements and any full-list sync
//! already accepted by its runtime queue; MoonProto itself has no atomic delete-if-empty
//! precondition.
//!
//! The ordering rule and its evidence policy are really a session-layer concern — the Strategies
//! window would want the same operation, and today it can only refuse to delete an enabled
//! strategy and leave the disable-and-wait to the user. Moving the driver into `moon-core` (a
//! plain `advance(&store) -> Progress` state machine, with the UI keeping only the timer and the
//! rendering) is the deeper shape; it is not done here.

use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AsyncApp, BackgroundExecutor, Context, Entity, FontWeight, IntoElement,
    ParentElement, Styled, WeakEntity, Window, div, px,
};
use moon_core::db;
use moon_core::feed::{ConnStatus, StrategyDisable, StrategyRow};
use moon_ui::{
    MoonAlert, MoonButton, MoonButtonVariant, MoonPalette, MoonWindowExt as _, h_flex, v_flex,
};
use rust_i18n::t;

use super::AnalyticsView;
use super::refresh::RefreshUrgency;
use crate::design;
use crate::design::{moon, moon_alpha};
use crate::strategies::tree::ops::has_row_under;
use moon_core::feed::folder_tree::sendable;
use moon_core::feed::strategy_path::{join_path, split_path};

/// How often a wait re-checks its evidence.
const POLL: Duration = Duration::from_millis(300);
/// How long one step may go unconfirmed before the sequence gives up on it.
///
/// Generous on purpose: a sliced payload of thousands of rec ids needs several round trips, and
/// giving up early would report a failure for an operation that then completes anyway.
const STEP_TIMEOUT: Duration = Duration::from_secs(30);
/// How many row reads one purge step may make before it gives up.
///
/// The first two reads may produce send-and-confirm batches; the last is a verification read only.
/// A second batch covers late reports without letting a busy core keep the dialog open forever.
const PURGE_PASSES: usize = 3;

/// Scope of one Analytics strategy-row deletion command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::analytics) enum PurgeMode {
    /// Hide only the exact report rows counted for confirmation.
    RowsOnly,
    /// Disable one strategy, confirm its deletion, hide its rows and clean its empty folder.
    Whole,
}

impl PurgeMode {
    /// Progress steps visible for this operation.
    fn steps(self) -> &'static [PurgeStep] {
        match self {
            Self::RowsOnly => &[PurgeStep::Rows],
            Self::Whole => &PurgeStep::ORDER,
        }
    }

    /// Confirmation-dialog title key.
    fn title_key(self) -> &'static str {
        match self {
            Self::RowsOnly => "analytics.purge.rows.title",
            Self::Whole => "analytics.purge.title",
        }
    }

    /// Confirmation explanation key.
    fn steps_key(self) -> &'static str {
        match self {
            Self::RowsOnly => "analytics.purge.rows.steps",
            Self::Whole => "analytics.purge.steps",
        }
    }

    /// Empty-count summary key.
    fn no_rows_key(self) -> &'static str {
        match self {
            Self::RowsOnly => "analytics.purge.rows.no_rows",
            Self::Whole => "analytics.purge.no_rows",
        }
    }

    /// Success message key.
    fn done_key(self) -> &'static str {
        match self {
            Self::RowsOnly => "analytics.purge.rows.done",
            Self::Whole => "analytics.purge.done",
        }
    }

    /// Locale key explaining a send or confirmation failure in this operation's scope.
    fn failure_key(self, fail: PurgeFail) -> &'static str {
        match (self, fail) {
            (Self::RowsOnly, PurgeFail::Send) => "analytics.purge.rows.send_failed",
            (Self::RowsOnly, PurgeFail::Confirm) => "analytics.purge.rows.timeout",
            (_, PurgeFail::Send) => "analytics.purge.send_failed",
            (_, PurgeFail::Confirm) => "analytics.purge.timeout",
            (_, PurgeFail::Activity) => "analytics.purge.state_unavailable",
            (_, PurgeFail::Conflict) => "analytics.purge.selection_conflict",
            (_, PurgeFail::LastActive) => "analytics.purge.last_active",
            (_, PurgeFail::CoreLost) => "analytics.purge.core_lost",
            // The Report's own words: refresh and select the deals again.
            (_, PurgeFail::ReportChanged) => "report.selection.changed",
            (_, PurgeFail::ReportSyncing) => "report.selection.syncing",
        }
    }
}

/// Stable strategy-row identity and captions captured when its context-menu action is chosen.
pub(in crate::analytics) struct PurgeTarget {
    core_uid: u64,
    sid: u64,
    name: String,
    core_name: String,
    period_trades: i64,
}

impl PurgeTarget {
    /// Capture one row without making the confirmation re-resolve mutable live labels.
    pub(in crate::analytics) fn new(
        core_uid: u64,
        sid: u64,
        name: String,
        core_name: String,
        period_trades: i64,
    ) -> Self {
        Self {
            core_uid,
            sid,
            name,
            core_name,
            period_trades,
        }
    }
}

/// Return whether a purge target remains inside the current Analytics workspace.
///
/// Args:
///     workspace: Concrete Auto core ids, or `None` for Classic.
///     core_uid: Core captured when the purge dialog opened.
///
/// Returns:
///     `true` in Classic or while Auto still exposes the captured core.
fn purge_core_visible(workspace: Option<&[u64]>, core_uid: u64) -> bool {
    workspace.is_none_or(|cores| cores.contains(&core_uid))
}

/// One step of the purge, in the order the user is promised.
///
/// Declaration order IS the run order, and `Ord` derives from it — the progress list compares
/// steps directly instead of looking their positions up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum PurgeStep {
    /// Wait for both an unchecked and an inactive strategy before deleting it.
    Disable,
    /// Wait for the core to confirm removal before modifying its report.
    Delete,
    /// Hide the closed trades attributed to the strategy.
    Rows,
}

impl PurgeStep {
    /// Locale key naming this step in progress lines and failure messages.
    fn label_key(self) -> &'static str {
        match self {
            PurgeStep::Rows => "analytics.purge.step_rows",
            PurgeStep::Disable => "analytics.purge.step_disable",
            PurgeStep::Delete => "analytics.purge.step_delete",
        }
    }

    /// Every step, for rendering the progress list.
    const ORDER: [PurgeStep; 3] = [PurgeStep::Disable, PurgeStep::Delete, PurgeStep::Rows];
}

/// How a step ended badly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PurgeFail {
    /// The core has yet to provide the strategy list or execution state.
    Activity,
    /// Applying the current selection could affect another strategy.
    Conflict,
    /// Stopping the last strategy requires a separate core-wide action.
    LastActive,
    /// The command could not be queued on the local session channel.
    Send,
    /// The command was queued but the core never confirmed it.
    Confirm,
    /// The core dropped off before the step could be sent.
    CoreLost,
    /// The core rejected the hide because its report database changed after the rows were read
    /// (MoonBot 7.74 F6+), or the local replica was replaced while waiting: nothing is confirmed.
    ReportChanged,
    /// The replica has not yet saved a checkpoint to bind a hide to.
    ReportSyncing,
}

impl PurgeFail {
    /// Preserve the retryable missing-checkpoint reason if a pass loses its epoch after counting.
    fn from_send(error: &anyhow::Error) -> Self {
        if error.is::<moon_core::session::ReportEpochMissing>() {
            Self::ReportSyncing
        } else {
            Self::Send
        }
    }
}

/// Count addressable IDs for confirmation and each hide pass. An empty or legacy-only
/// result needs no checkpoint because it sends no hide.
fn purge_row_count(ids: &[i64], epoch: i32) -> Result<usize, PurgeFail> {
    if epoch == 0 && !ids.is_empty() {
        return Err(PurgeFail::ReportSyncing);
    }
    Ok(ids.len())
}

/// What one look at a pending hide concludes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HideVerdict {
    /// Nothing decisive yet.
    Wait,
    /// The core confirmed the request.
    Done,
    /// The core rejected it, or the replica now belongs to another report database.
    Rejected,
}

/// Decide a pending hide from the core's answer to its ticket and, failing that, the replica.
///
/// A rejection of the ticket (MoonBot 7.74 F6+) is never read as success, whatever the replica
/// shows, and neither is a replica rebuilt under another report epoch, which loses the ids without
/// any confirmation. Done is the sent ids leaving a replica still on their epoch: the local commit
/// of the core's echo, so a following pass never re-reads them. A core older than F6 answers no
/// ticket, and that commit is its only confirmation; on F6 it is the commit of the confirmed echo.
///
/// Args:
///     outcome: `SessionManager::report_rows_outcome` for this request's ticket.
///     sent_epoch: Report epoch the ids were read and sent under.
///     read: The replica's addressable ids and epoch, when it was re-read on this look.
///     sent: The ids the request carried.
pub(super) fn hide_verdict(
    outcome: Option<bool>,
    sent_epoch: i32,
    read: Option<(&[i64], i32)>,
    sent: &std::collections::HashSet<i64>,
) -> HideVerdict {
    if outcome == Some(false) {
        return HideVerdict::Rejected;
    }
    match read {
        Some((_, epoch)) if epoch != sent_epoch => HideVerdict::Rejected,
        Some((left, _)) if !left.iter().any(|id| sent.contains(id)) => HideVerdict::Done,
        _ => HideVerdict::Wait,
    }
}

/// A feed submission and the core's two acknowledgements can arrive in any order.
struct DisableWait {
    submission: Option<Receiver<StrategyDisable>>,
    ack_before: u64,
    needs_ack: bool,
}

impl DisableWait {
    /// A checkbox echo alone cannot prove execution stopped. An already unchecked
    /// strategy needs only runtime evidence because Start sends no checkbox delta.
    fn confirmed(&mut self, row: Option<&StrategyRow>, ack: u64) -> Result<bool, PurgeFail> {
        if let Some(reply) = &self.submission {
            match reply.try_recv() {
                Ok(StrategyDisable::Submitted { unchecked }) => self.needs_ack = unchecked,
                Ok(StrategyDisable::AwaitingSnapshot) => return Err(PurgeFail::Activity),
                Ok(StrategyDisable::Conflict) => return Err(PurgeFail::Conflict),
                Ok(StrategyDisable::LastActive) => return Err(PurgeFail::LastActive),
                Err(TryRecvError::Disconnected) => return Err(PurgeFail::Send),
                Err(TryRecvError::Empty) => return Ok(false),
            }
            self.submission = None;
        }
        // Catalogue and execution arrive independently. A disappearing row cannot
        // establish inactivity, even when the feed already submitted the change.
        let row = row.ok_or(PurgeFail::Confirm)?;
        Ok(!row.blocks_deletion() && (!self.needs_ack || ack != self.ack_before))
    }
}

/// Why a sequence stopped early.
enum PurgeStop {
    /// The dialog was closed or replaced; there is nobody left to report to.
    Abandoned,
    /// Auto ownership moved away from this operation's core between confirmed steps.
    ScopeMoved,
    /// A specific step could not be sent or confirmed.
    Failed(PurgeStep, PurgeFail),
    /// The strategy is already confirmed deleted, but its folder request was not locally queued.
    FolderSend,
}

/// What the dialog is showing right now.
#[derive(Debug, PartialEq)]
pub(super) enum PurgeState {
    /// Counting the strategy's trades for the confirmation text.
    Counting,
    /// The whole-history count is known and the operation can be confirmed.
    Ready { total: usize },
    /// The count failed or found rows to hide without a checkpoint.
    CountFailed(String),
    /// The named step has started but has not yet been confirmed.
    Running(PurgeStep),
    /// Every step completed and was confirmed where confirmation was required.
    Done,
    /// The confirmed sequence completed, but the optional folder request did not enter the queue.
    FolderSendFailed,
    /// The named step stopped for the stated reason.
    Failed { step: PurgeStep, fail: PurgeFail },
}

/// One open report-row cleanup or complete strategy-purge operation.
pub(super) struct PurgeOp {
    /// Identity of THIS operation. A completion belonging to a dialog the user already closed and
    /// reopened must not publish into the new one, and a bare `is_some()` check cannot tell them
    /// apart.
    seq: u64,
    mode: PurgeMode,
    core_uid: u64,
    sid: u64,
    name: String,
    /// Core label exactly as the clicked row rendered it, so the confirmation names the same core
    /// the user was looking at rather than re-resolving it from a store that may have moved.
    core_name: String,
    /// Trades the clicked row counts for the selected Analytics period.
    period_trades: i64,
    /// Matching rows the protocol cannot address, so they survive the purge.
    ///
    /// Kept on the operation rather than inside `PurgeState::Ready`: the caveat must still be on
    /// screen when the sequence reports success, or "done" would read as "every trade is gone"
    /// while these are still in the report.
    legacy_rows: i64,
    /// Exact addressable rows shown in the confirmation for a report-only operation.
    rec_ids: Vec<i64>,
    /// Report database epoch `rec_ids` were read under; their hide carries it (MoonBot 7.74 F6+).
    epoch: i32,
    state: PurgeState,
}

/// Assemble the confirmation's summary sentences, in fixed order.
///
/// Pure and separate from the layout so the legacy caveat cannot be dropped by an edit to the
/// rendering: the sentence exists or it does not, and that is testable without a window.
///
/// Args:
///     total: Soft-deletable trades found across the strategy's whole history.
///     period: Trades the clicked row counts for the selected period.
///     legacy: Matching rows in a legacy source, which cannot be addressed by the protocol.
///
/// Returns:
///     The count (or the "nothing to delete" line), then the legacy caveat when there is one.
pub(super) fn purge_summary_lines(
    mode: PurgeMode,
    total: usize,
    period: i64,
    legacy: i64,
) -> Vec<String> {
    let mut lines = Vec::new();
    if total == 0 {
        lines.push(t!(mode.no_rows_key()).to_string());
    } else {
        lines.push(t!("analytics.purge.counts", total = total, period = period).to_string());
    }
    if legacy > 0 {
        lines.push(t!("analytics.purge.legacy_note", n = legacy).to_string());
    }
    lines
}

/// Choose the containing folder that became empty after one live strategy disappeared.
///
/// The candidate must come from the live row captured immediately before deletion. Both the
/// occupancy check and the command target use the shared path parser, so a non-canonical spelling
/// cannot make the UI inspect one folder and ask the core to delete another. A path MoonProto
/// rejects names no folder the library can address, so it gets no cleanup command at all: guessing
/// its separators, or re-quoting the whole text as one name, would target a folder the core does
/// not hold — `"/"` would become a folder literally named `/`.
///
/// Args:
///     deleted_folder: Raw live folder path captured immediately before the delete command.
///     remaining: Fresh live strategy snapshot after the strategy disappeared.
///
/// Returns:
///     The canonical non-root folder path only when it has no direct or descendant strategies.
fn deletable_folder_after(
    deleted_folder: Option<&str>,
    remaining: &[StrategyRow],
) -> Option<String> {
    let raw = deleted_folder?;
    if !sendable(std::iter::once(raw)) {
        return None;
    }
    let path = split_path(raw);
    if path.is_empty() || has_row_under(remaining, &path) {
        return None;
    }
    Some(join_path(&path))
}

/// Read the strategy's addressable rows, reusing `reader` when it is still usable.
///
/// The connection is handed in and back rather than reopened per call: a wait polls this every few
/// hundred milliseconds, and `open_reader` is a file probe plus a fresh connection plus two
/// ATTACHes. A failed read returns no connection, so the next attempt reconnects rather than
/// reusing one that may be broken.
///
/// Both statements run inside one pinned snapshot, so the rec ids and the legacy count cannot
/// describe two different committed states — the dialog would otherwise promise a number that was
/// never true at any instant.
fn read_purge_rows(
    reader: Option<db::ReportReader>,
    key: db::ReportStrategyKey,
) -> (
    Option<db::ReportReader>,
    db::ReadResult<db::StrategyPurgeRows>,
) {
    let conn = match reader {
        Some(conn) => conn,
        None => match db::open_reader() {
            Ok(conn) => conn,
            Err(fail) => return (None, Err(fail)),
        },
    };
    let result =
        db::read_snapshot(&conn).and_then(|snapshot| db::strategy_purge_rows(&snapshot, key));
    match result {
        Ok(rows) => (Some(conn), Ok(rows)),
        Err(fail) => (None, Err(fail)),
    }
}

/// Handles and the reusable report reader shared by one running purge.
struct PurgeRun {
    view: WeakEntity<AnalyticsView>,
    executor: BackgroundExecutor,
    seq: u64,
    mode: PurgeMode,
    core_uid: u64,
    sid: u64,
    key: db::ReportStrategyKey,
    exact_rec_ids: Vec<i64>,
    /// Report database epoch `exact_rec_ids` were read under at confirmation.
    exact_epoch: i32,
    reader: Option<db::ReportReader>,
}

impl PurgeRun {
    /// Run `edit` against the view, or `None` once the window is gone.
    fn with_view<T>(
        &self,
        cx: &mut AsyncApp,
        edit: impl FnOnce(&mut AnalyticsView, &mut Context<AnalyticsView>) -> T,
    ) -> Option<T> {
        cx.update(|cx| self.view.update(cx, edit).ok())
    }

    /// Return whether this operation still owns the dialog and its core remains visible.
    ///
    /// Re-checked immediately before every send, not merely when a step opens: each step awaits a
    /// background scan first, and Cancel, Escape or a replacement operation can land during that
    /// await. Without this, a cancelled purge would still fire its destructive command, with no
    /// dialog left to report it.
    ///
    /// Args:
    ///     cx: Async application context used to resolve the current workspace and dialog owner.
    ///
    /// Returns:
    ///     `true` only while the same operation is visible in Classic or its core remains in Auto.
    fn still_mine(&self, cx: &mut AsyncApp) -> bool {
        self.with_view(cx, |view, _| {
            let Some(op) = view.strat_purge.as_ref().filter(|op| op.seq == self.seq) else {
                return false;
            };
            let workspace = view
                .workspace_scope
                .as_ref()
                .map(|scope| scope.core_ids.as_slice());
            purge_core_visible(workspace, op.core_uid)
        })
        .unwrap_or(false)
    }

    /// Return whether the same dialog operation now falls outside the Auto workspace.
    ///
    /// Args:
    ///     cx: Async application context used to resolve the current workspace and dialog owner.
    ///
    /// Returns:
    ///     `true` only for a live matching operation whose captured core is no longer visible.
    fn scope_moved(&self, cx: &mut AsyncApp) -> bool {
        self.with_view(cx, |view, _| {
            let Some(op) = view.strat_purge.as_ref().filter(|op| op.seq == self.seq) else {
                return false;
            };
            let workspace = view
                .workspace_scope
                .as_ref()
                .map(|scope| scope.core_ids.as_slice());
            !purge_core_visible(workspace, op.core_uid)
        })
        .unwrap_or(false)
    }

    /// Revalidate ownership immediately before one operation in the running sequence.
    ///
    /// Args:
    ///     cx: Async application context used to resolve the current workspace and dialog owner.
    ///
    /// Returns:
    ///     Success while the operation is current, or the precise reason it must stop.
    fn guard_current(&self, cx: &mut AsyncApp) -> Result<(), PurgeStop> {
        if self.still_mine(cx) {
            Ok(())
        } else if self.scope_moved(cx) {
            Err(PurgeStop::ScopeMoved)
        } else {
            Err(PurgeStop::Abandoned)
        }
    }

    /// Is the core connected right now? A retained snapshot is not evidence — `CoreStore` keeps a
    /// disconnected core's last strategy list indefinitely.
    fn core_ready(&self, cx: &mut AsyncApp) -> bool {
        self.with_view(cx, |view, cx| {
            view.backend
                .read(cx)
                .session
                .store()
                .core(self.core_uid)
                .is_some_and(|core| core.status == ConnStatus::Ready)
        })
        .unwrap_or(false)
    }

    /// The report generation, which advances on every committed replica write.
    fn report_generation(&self, cx: &mut AsyncApp) -> u64 {
        self.with_view(cx, |view, _| view.current_report_generation())
            .unwrap_or(0)
    }

    /// The core's answer to one hide request of this purge, `None` while undecided.
    fn report_rows_outcome(&self, cx: &mut AsyncApp, ticket: u64) -> Option<bool> {
        self.with_view(cx, |view, cx| {
            view.backend
                .read(cx)
                .session
                .report_rows_outcome(self.core_uid, ticket)
        })
        .flatten()
    }

    /// Publish the step the sequence is entering after revalidating scope and connectivity.
    ///
    /// Args:
    ///     cx: Async application context used to validate and publish the step.
    ///     step: Destructive sequence step about to begin.
    ///
    /// Returns:
    ///     Success after publishing, or the reason the sequence must stop.
    fn open_step(&self, cx: &mut AsyncApp, step: PurgeStep) -> Result<(), PurgeStop> {
        self.guard_current(cx)?;
        if !self.core_ready(cx) {
            return Err(PurgeStop::Failed(step, PurgeFail::CoreLost));
        }
        let published = self
            .with_view(cx, |view, cx| {
                view.publish_purge(self.seq, cx, |op| op.state = PurgeState::Running(step));
                view.strat_purge
                    .as_ref()
                    .is_some_and(|op| op.seq == self.seq)
            })
            .unwrap_or(false);
        if published {
            Ok(())
        } else {
            Err(PurgeStop::Abandoned)
        }
    }

    /// Read the strategy's still-addressable rec ids after revalidating workspace ownership.
    ///
    /// Args:
    ///     cx: Async application context used to validate the current workspace.
    ///     step: Step that should own a database read failure.
    ///
    /// Returns:
    ///     The addressable record ids, or the reason the sequence must stop.
    async fn rec_ids(
        &mut self,
        cx: &mut AsyncApp,
        step: PurgeStep,
    ) -> Result<(Vec<i64>, i32), PurgeStop> {
        self.guard_current(cx)?;
        let (reader, key) = (self.reader.take(), self.key);
        let executor = self.executor.clone();
        let (reader, result) = executor
            .spawn(async move { read_purge_rows(reader, key) })
            .await;
        self.reader = reader;
        result
            .map(|rows| (rows.rec_ids, rows.epoch))
            .map_err(|_| PurgeStop::Failed(step, PurgeFail::Confirm))
    }

    /// Queue one command on the local session channel.
    ///
    /// Success proves only local queue acceptance. Any later serialization, socket, or protocol
    /// failure is logged on the feed thread and cannot reach this caller, so the caller must wait
    /// for separate core-originated evidence before advancing.
    ///
    /// Args:
    ///     cx: Async application context used to validate scope and reach the session.
    ///     step: Step that owns a local queue failure.
    ///     command: One atomic session command to queue after validation.
    ///
    /// Returns:
    ///     Success when the command entered the local queue, or the reason the sequence must stop.
    fn send<T>(
        &self,
        cx: &mut AsyncApp,
        step: PurgeStep,
        command: impl FnOnce(&moon_core::session::SessionManager) -> anyhow::Result<T>,
    ) -> Result<T, PurgeStop> {
        self.guard_current(cx)?;
        self.with_view(cx, |view, cx| command(&view.backend.read(cx).session))
            .ok_or(PurgeStop::Abandoned)?
            .map_err(|error| PurgeStop::Failed(step, PurgeFail::from_send(&error)))
    }

    /// Queue the conditional empty-folder intent after the confirmed strategy sequence.
    ///
    /// Unlike [`Self::send`], a local failure has its own outcome because the Delete step has
    /// already succeeded and reporting that whole step as unsent would misstate the partial result.
    ///
    /// Args:
    ///     cx: Async application context used to validate scope and reach the session.
    ///     folder: Canonical empty folder path to delete.
    ///     expected_placements: Live placement snapshot that makes deletion conditional.
    ///
    /// Returns:
    ///     Success when the request entered the local queue, or the reason cleanup must stop.
    fn send_empty_folder(
        &self,
        cx: &mut AsyncApp,
        folder: String,
        expected_placements: Vec<(u64, String)>,
    ) -> Result<(), PurgeStop> {
        self.guard_current(cx)?;
        let queued = self
            .with_view(cx, |view, cx| {
                view.backend
                    .read(cx)
                    .session
                    .delete_empty_folder(self.core_uid, folder, expected_placements)
                    .is_ok()
            })
            .unwrap_or(false);
        if queued {
            Ok(())
        } else {
            Err(PurgeStop::FolderSend)
        }
    }

    /// Inspect the current live strategy snapshot after proving the core can receive commands.
    ///
    /// Args:
    ///     cx: Async application context used to read the owning Analytics view.
    ///     step: Step that should own any connection failure.
    ///     inspect: Projection that copies only the strategy evidence needed after this UI read.
    ///
    /// Returns:
    ///     The caller's projection over every live strategy row for the ready core.
    fn inspect_strategies<T>(
        &self,
        cx: &mut AsyncApp,
        step: PurgeStep,
        inspect: impl FnOnce(&[StrategyRow]) -> T,
    ) -> Result<T, PurgeStop> {
        self.guard_current(cx)?;
        let result = self.with_view(cx, |view, cx| {
            let backend = view.backend.read(cx);
            let core = backend.session.store().core(self.core_uid)?;
            (core.status == ConnStatus::Ready).then(|| inspect(&core.strategies))
        });
        match result {
            None => Err(PurgeStop::Abandoned),
            Some(None) => Err(PurgeStop::Failed(step, PurgeFail::CoreLost)),
            Some(Some(result)) => Ok(result),
        }
    }

    /// Send soft-deletes until the strategy has no addressable rows left.
    ///
    /// Late report rows can arrive after strategy deletion. Each pass confirms just the ids
    /// it sent so a later pass can pick up trades that arrived during the wait.
    async fn purge_rows(&mut self, cx: &mut AsyncApp, step: PurgeStep) -> Result<(), PurgeStop> {
        // Epoch the previous pass's ids were sent under: an empty read from a replica rebuilt under
        // another report database is not a finished purge, its trades come back on resync.
        let mut sent_epoch: Option<i32> = None;
        for pass in 0..PURGE_PASSES {
            let (ids, epoch) = self.rec_ids(cx, step).await?;
            let total =
                purge_row_count(&ids, epoch).map_err(|fail| PurgeStop::Failed(step, fail))?;
            if sent_epoch.is_some_and(|sent| sent != epoch) {
                return Err(PurgeStop::Failed(step, PurgeFail::ReportChanged));
            }
            if total == 0 {
                return Ok(());
            }
            sent_epoch = Some(epoch);
            if pass + 1 == PURGE_PASSES {
                // The final pass only verifies the previous batches.
                return Err(PurgeStop::Failed(step, PurgeFail::Confirm));
            }
            let sent: std::collections::HashSet<i64> = ids.iter().copied().collect();
            // Baseline read BEFORE the send: the report writer runs on its own thread, so its
            // commit can land between the send and a baseline taken after it. The wait would then
            // see no further commit, never re-read, and report a timeout for rows the core had
            // already cleared.
            let baseline = self.report_generation(cx);
            let ticket = self.send(cx, step, |session| {
                session.hide_report_rows_for_purge(self.core_uid, epoch, ids)
            })?;
            self.await_rows_gone(cx, step, &sent, (ticket, epoch), baseline)
                .await?;
        }
        Ok(())
    }

    /// Hide the exact report-row snapshot shown by a report-only confirmation.
    ///
    /// The strategy remains active, so rows closed after confirmation deliberately survive. A
    /// multi-pass sweep would chase new inflow and could turn a correct cleanup into a timeout.
    async fn purge_exact_rows(&mut self, cx: &mut AsyncApp) -> Result<(), PurgeStop> {
        let ids = std::mem::take(&mut self.exact_rec_ids);
        if ids.is_empty() {
            return Ok(());
        }
        let sent: std::collections::HashSet<i64> = ids.iter().copied().collect();
        let baseline = self.report_generation(cx);
        let epoch = self.exact_epoch;
        let ticket = self.send(cx, PurgeStep::Rows, |session| {
            session.hide_report_rows_for_purge(self.core_uid, epoch, ids)
        })?;
        self.await_rows_gone(cx, PurgeStep::Rows, &sent, (ticket, epoch), baseline)
            .await
    }

    /// Wait until none of `sent` is addressable any more.
    ///
    /// The core's confirmation or rejection of this request's ticket decides first; without one,
    /// the ids leaving a replica still on the same report epoch is the confirmation
    /// ([`hide_verdict`]).
    ///
    /// Args:
    ///     cx: Async application context used for workspace and report reads.
    ///     step: Purge step whose confirmation is awaited.
    ///     sent: Exact record ids queued by the completed atomic send.
    ///     request: The send's ticket and the report epoch its ids were read under.
    ///     baseline: Report generation observed before that send.
    ///
    /// Returns:
    ///     Success after every sent id disappears, or the reason the sequence must stop.
    async fn await_rows_gone(
        &mut self,
        cx: &mut AsyncApp,
        step: PurgeStep,
        sent: &std::collections::HashSet<i64>,
        request: (u64, i32),
        baseline: u64,
    ) -> Result<(), PurgeStop> {
        let (ticket, sent_epoch) = request;
        // Wall-clock, because a slow scan advances no counter of its own.
        let deadline = Instant::now() + STEP_TIMEOUT;
        let mut seen_generation = baseline;
        loop {
            self.executor.timer(POLL).await;
            self.guard_current(cx)?;
            let expired = Instant::now() >= deadline;
            // Re-reading costs a scan of this core's history, so only look when something was
            // committed since the last look. The counter is global to the reports writer, so this
            // thins the reads rather than making them exact.
            let outcome = self.report_rows_outcome(cx, ticket);
            let generation = self.report_generation(cx);
            let read = if outcome != Some(false) && generation != seen_generation {
                seen_generation = generation;
                Some(self.rec_ids(cx, step).await?)
            } else {
                None
            };
            let read = read.as_ref().map(|(left, epoch)| (left.as_slice(), *epoch));
            match hide_verdict(outcome, sent_epoch, read, sent) {
                HideVerdict::Done => return Ok(()),
                HideVerdict::Rejected => {
                    return Err(PurgeStop::Failed(step, PurgeFail::ReportChanged));
                }
                // Checked after this look, so an answer that arrived in the last poll still counts.
                HideVerdict::Wait if expired => {
                    return Err(PurgeStop::Failed(step, PurgeFail::Confirm));
                }
                HideVerdict::Wait => {}
            }
        }
    }

    /// Wait until the core's snapshot of this strategy satisfies `check`.
    ///
    /// A core that leaves `Ready`, or disappears from the store entirely, fails as `CoreLost`:
    /// `store.core(..)` would otherwise yield `None`, which both predicates would read as "the
    /// strategy is gone" and report as success for a command that may never have left the machine.
    ///
    /// Args:
    ///     cx: Async application context used for workspace and strategy reads.
    ///     step: Step whose core acknowledgement is awaited.
    ///     check: Predicate over the current strategy and core acknowledgement revision.
    ///
    /// Returns:
    ///     Success once the predicate holds, or the reason the sequence must stop.
    async fn await_strategy(
        &self,
        cx: &mut AsyncApp,
        step: PurgeStep,
        mut check: impl FnMut(Option<&StrategyRow>, u64) -> Result<bool, PurgeFail>,
    ) -> Result<(), PurgeStop> {
        let deadline = Instant::now() + STEP_TIMEOUT;
        loop {
            self.guard_current(cx)?;
            let outcome = self
                .with_view(cx, |view, cx| {
                    let backend = view.backend.read(cx);
                    let store = backend.session.store();
                    let core = store.core(self.core_uid)?;
                    if core.status != ConnStatus::Ready {
                        return None;
                    }
                    let strategy = core.strategies.iter().find(|s| s.id == self.sid);
                    Some(check(strategy, core.strategies_ack_rev))
                })
                .ok_or(PurgeStop::Abandoned)?
                .unwrap_or(Err(PurgeFail::CoreLost))
                .map_err(|fail| PurgeStop::Failed(step, fail))?;
            if outcome {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(PurgeStop::Failed(step, PurgeFail::Confirm));
            }
            self.executor.timer(POLL).await;
        }
    }

    /// The whole ordered sequence.
    async fn run(&mut self, cx: &mut AsyncApp) -> Result<(), PurgeStop> {
        if self.mode == PurgeMode::RowsOnly {
            self.open_step(cx, PurgeStep::Rows)?;
            return self.purge_exact_rows(cx).await;
        }
        self.open_step(cx, PurgeStep::Disable)?;
        // Read BEFORE the send: the core's acknowledgement is the only proof the checkbox change
        // was committed, and `StrategyRow.checked` is not — the protocol library flips its own
        // snapshot the instant `set_checked` is called, before anything is transmitted.
        let before = self.with_view(cx, |view, cx| {
            let backend = view.backend.read(cx);
            let core = backend.session.store().core(self.core_uid)?;
            let row = core.strategies.iter().find(|s| s.id == self.sid)?;
            Some((core.strategies_ack_rev, row.checked, row.active))
        });
        let (ack_before, was_checked, running) = match before.flatten() {
            Some((ack, checked, Some(false))) => (ack, checked, false),
            Some((ack, checked, Some(true))) => (ack, checked, true),
            Some((_, _, None)) => {
                return Err(PurgeStop::Failed(PurgeStep::Disable, PurgeFail::Activity));
            }
            None => return Err(PurgeStop::Failed(PurgeStep::Disable, PurgeFail::CoreLost)),
        };
        let (core_uid, sid) = (self.core_uid, self.sid);
        let submission = if running {
            Some(self.send(cx, PurgeStep::Disable, |session| {
                session.disable_running_strategy(core_uid, sid)
            })?)
        } else if was_checked {
            self.send(cx, PurgeStep::Disable, |session| {
                // An inactive strategy needs only the checkbox delta.
                session.apply_strategies(core_uid, vec![(sid, false)], None)
            })?;
            None
        } else {
            None
        };
        // The ack revision is core-wide. The conditional delete also checks this ID's
        // acknowledged checkbox and runtime membership on the feed before sending.
        let mut wait = DisableWait {
            submission,
            ack_before,
            needs_ack: was_checked,
        };
        self.await_strategy(cx, PurgeStep::Disable, |strategy, ack| {
            wait.confirmed(strategy, ack)
        })
        .await?;

        self.open_step(cx, PurgeStep::Delete)?;
        // Capture provenance immediately before deletion. Analytics labels and report rows do not
        // carry the core's authoritative folder spelling, and a strategy already absent here must
        // never fabricate a folder target.
        let (deleted_folder, before_delete) =
            self.inspect_strategies(cx, PurgeStep::Delete, |strategies| {
                let folder = strategies
                    .iter()
                    .find(|strategy| strategy.id == sid)
                    .map(|strategy| strategy.folder_path.clone());
                let placements = strategies
                    .iter()
                    .map(|strategy| (strategy.id, strategy.folder_path.clone()))
                    .collect();
                (folder, placements)
            })?;
        if deleted_folder.is_some() {
            self.send(cx, PurgeStep::Delete, |session| {
                session.delete_strategy_if_unchanged(core_uid, sid, before_delete)
            })?;
        }
        self.await_strategy(cx, PurgeStep::Delete, |strategy, _| Ok(strategy.is_none()))
            .await?;

        self.open_step(cx, PurgeStep::Rows)?;
        self.purge_rows(cx, PurgeStep::Rows).await?;

        // Folder deletion has no dedicated acknowledgement. Capture the complete placement state
        // with the fresh post-delete snapshot so the feed thread can fail closed if this terminal
        // queues a create, move, or delete before it serializes the folder-wide command.
        let cleanup = self.inspect_strategies(cx, PurgeStep::Delete, |remaining| {
            let folder = deletable_folder_after(deleted_folder.as_deref(), remaining)?;
            let expected_placements = remaining
                .iter()
                .map(|strategy| (strategy.id, strategy.folder_path.clone()))
                .collect();
            Some((folder, expected_placements))
        })?;
        if let Some((folder, expected_placements)) = cleanup {
            self.send_empty_folder(cx, folder, expected_placements)?;
        }
        Ok(())
    }
}

impl AnalyticsView {
    /// Drop the open purge operation, whatever state it is in.
    pub(super) fn close_purge(&mut self, cx: &mut Context<Self>) {
        self.strat_purge = None;
        cx.notify();
    }

    /// Publish into the open operation only when it is still the one that started the work.
    fn publish_purge(&mut self, seq: u64, cx: &mut Context<Self>, edit: impl FnOnce(&mut PurgeOp)) {
        if let Some(op) = self.strat_purge.as_mut().filter(|op| op.seq == seq) {
            edit(op);
            cx.notify();
        }
    }

    /// Open the confirmation for one strategy row and start counting its trades.
    ///
    /// Args:
    ///     mode: Report-only cleanup or the complete strategy purge.
    ///     target: Stable strategy identity and row captions captured by the context menu.
    ///     window: Analytics owner window.
    ///     cx: Analytics context.
    pub(in crate::analytics) fn open_purge_dialog(
        &mut self,
        mode: PurgeMode,
        target: PurgeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let PurgeTarget {
            core_uid,
            sid,
            name,
            core_name,
            period_trades,
        } = target;
        self.purge_seq = self.purge_seq.wrapping_add(1);
        let seq = self.purge_seq;
        self.strat_purge = Some(PurgeOp {
            seq,
            mode,
            core_uid,
            sid,
            name,
            core_name,
            period_trades,
            legacy_rows: 0,
            rec_ids: Vec::new(),
            epoch: 0,
            state: PurgeState::Counting,
        });
        self.purge_dialog(window, cx);

        let key = db::ReportStrategyKey {
            core_uid,
            strategy_id: sid as i64,
        };
        // `overlay = false`: counting a few thousand rec ids must not dim the whole window behind
        // a dialog the user is already looking at.
        self.spawn_db(
            false,
            cx,
            move || read_purge_rows(None, key).1,
            move |this, rows, cx| {
                this.publish_purge(seq, cx, |op| {
                    op.state = match rows {
                        Ok(rows) => match purge_row_count(&rows.rec_ids, rows.epoch) {
                            Ok(total) => {
                                op.legacy_rows = rows.legacy_rows;
                                op.rec_ids = rows.rec_ids;
                                op.epoch = rows.epoch;
                                PurgeState::Ready { total }
                            }
                            Err(fail) => {
                                PurgeState::CountFailed(t!(op.mode.failure_key(fail)).to_string())
                            }
                        },
                        // A read failure must never render as "0 trades": the user would confirm a
                        // deletion whose size nobody knows.
                        Err(fail) => PurgeState::CountFailed(fail.to_string()),
                    };
                });
            },
        );
    }

    /// Open the MoonUI Root-owned confirmation dialog.
    ///
    /// Everything that changes while the operation runs lives inside the content closure: the
    /// dialog's own `footer` takes a value built once, which would freeze the buttons on the state
    /// they had when the dialog opened.
    fn purge_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity();
        let title = self
            .strat_purge
            .as_ref()
            .map(|op| t!(op.mode.title_key()).to_string())
            .unwrap_or_default();
        window.open_unique_moon_dialog(
            "an-strategy-purge-dialog",
            cx,
            move |dialog, _window, cx| {
                let p = MoonPalette::active(cx);
                let (content_view, cancel_view, close_view) =
                    (view.clone(), view.clone(), view.clone());
                // Facet skin: the fill and the border are not overridden, so MoonUI's popup
                // surface shows, and the rule under the title fades toward the dialog's edges.
                let facet = design::is_facet(cx);
                dialog
                    .w(px(460.0))
                    // A destructive confirmation offers Cancel, not a bare dismiss.
                    .close_button(false)
                    .overlay(true)
                    .overlay_closable(true)
                    .when(!facet, |dialog| {
                        dialog.bg(moon(p.shell_high)).border_color(moon(p.border))
                    })
                    .rounded(design::r_container(cx))
                    .text_color(moon(p.text))
                    .header(
                        div()
                            .w_full()
                            .py_2()
                            .border_b_1()
                            .border_color(moon(p.border))
                            .when(facet, |header| {
                                design::facet_bottom_rule(
                                    header,
                                    design::facet_ink(p, design::FACET_PANEL_RULE),
                                )
                            })
                            .child(title.clone()),
                    )
                    .on_cancel(move |_, _, cx| {
                        cancel_view.update(cx, |this, cx| this.close_purge(cx));
                        true
                    })
                    .on_close(move |_, _, cx| {
                        close_view.update(cx, |this, cx| this.close_purge(cx));
                    })
                    .content(move |content, _window, cx| {
                        content.child(purge_body(content_view.clone(), cx))
                    })
            },
        );
    }

    /// Start the ordered sequence for the open operation.
    ///
    /// Args:
    ///     cx: Analytics context used to validate scope and spawn the sequence.
    ///
    /// Returns:
    ///     Nothing; stale or non-ready confirmations remain command-free and visibly refused.
    fn confirm_purge(&mut self, cx: &mut Context<Self>) {
        let Some(op) = self
            .strat_purge
            .as_ref()
            .filter(|op| matches!(op.state, PurgeState::Ready { .. }))
        else {
            return;
        };
        let (seq, core_uid, sid, mode, exact_rec_ids, exact_epoch) = (
            op.seq,
            op.core_uid,
            op.sid,
            op.mode,
            op.rec_ids.clone(),
            op.epoch,
        );
        let workspace = self
            .workspace_scope
            .as_ref()
            .map(|scope| scope.core_ids.as_slice());
        if !purge_core_visible(workspace, core_uid) {
            self.publish_purge(seq, cx, |op| {
                op.state =
                    PurgeState::CountFailed(t!("analytics.write_failed_stale", n = 1).to_string());
            });
            return;
        }
        let Some(op) = self.strat_purge.as_mut().filter(|op| op.seq == seq) else {
            return;
        };
        op.state = PurgeState::Running(mode.steps()[0]);
        cx.notify();

        // The sequence's own reads bypass `spawn_db`, so count them here: the refresh gate uses
        // `db_ops` to keep a full-period Analytics reload from overlapping other database work.
        self.db_ops += 1;
        cx.spawn(async move |view, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            let mut run = PurgeRun {
                view: view.clone(),
                executor,
                seq,
                mode,
                core_uid,
                sid,
                key: db::ReportStrategyKey {
                    core_uid,
                    strategy_id: sid as i64,
                },
                exact_rec_ids,
                exact_epoch,
                reader: None,
            };
            let outcome = run.run(cx).await;
            cx.update(|cx| {
                let _ = view.update(cx, |this, cx| {
                    this.db_ops = this.db_ops.saturating_sub(1);
                    match outcome {
                        Ok(()) => {
                            this.publish_purge(seq, cx, |op| op.state = PurgeState::Done);
                            // The row aggregate changed in both modes: report rows are now hidden,
                            // and a complete purge also removed the strategy. Refresh immediately
                            // instead of waiting for the next periodic pass.
                            this.mark_report_data_stale();
                            this.request_report_refresh(RefreshUrgency::User, false, cx);
                        }
                        Err(PurgeStop::Abandoned) => {}
                        Err(PurgeStop::ScopeMoved) => {
                            this.publish_purge(seq, cx, |op| {
                                op.state = PurgeState::CountFailed(
                                    t!("analytics.write_failed_stale", n = 1).to_string(),
                                );
                            });
                        }
                        Err(PurgeStop::FolderSend) => {
                            this.publish_purge(seq, cx, |op| {
                                op.state = PurgeState::FolderSendFailed;
                            });
                            this.mark_report_data_stale();
                            this.request_report_refresh(RefreshUrgency::User, false, cx);
                        }
                        Err(PurgeStop::Failed(step, fail)) => {
                            this.publish_purge(seq, cx, |op| {
                                op.state = PurgeState::Failed { step, fail };
                            });
                        }
                    }
                });
            });
        })
        .detach();
    }
}

/// Render the dialog: the subject, then either the confirmation or the running progress.
fn purge_body(view: Entity<AnalyticsView>, cx: &mut gpui::App) -> AnyElement {
    let p = MoonPalette::active(cx);
    let Some(op) = view.read(cx).strat_purge.as_ref() else {
        return div().into_any_element();
    };

    let mut body = v_flex().w_full().gap_2().text_color(moon(p.text)).child(
        div()
            .w_full()
            .child(format!("{} — {}", op.name, op.core_name)),
    );

    match &op.state {
        PurgeState::Counting => {
            body = body.child(
                div()
                    .text_color(moon(p.text_muted))
                    .child(t!("analytics.purge.counting").to_string()),
            );
        }
        PurgeState::CountFailed(msg) => {
            body = body.child(MoonAlert::error("an-purge-count-error", msg.clone()));
        }
        PurgeState::Ready { total } => {
            for (index, line) in
                purge_summary_lines(op.mode, *total, op.period_trades, op.legacy_rows)
                    .into_iter()
                    .enumerate()
            {
                // The legacy caveat is the only line after the count, and it is a warning.
                let color = if index == 0 { p.text } else { p.orange };
                body = body.child(div().text_color(moon(color)).child(line));
            }
            // Only what the operation will DO. An "it can be restored" note used to sit here and
            // was removed deliberately: the terminal offers no route back for these rows, so the
            // sentence promised the user something that does not exist.
            body = body.child(
                div()
                    .text_size(design::t_caption(cx))
                    .text_color(moon(p.text_muted))
                    .child(t!(op.mode.steps_key()).to_string()),
            );
        }
        state @ (PurgeState::Running(_)
        | PurgeState::Done
        | PurgeState::FolderSendFailed
        | PurgeState::Failed { .. }) => {
            body = body.child(purge_progress(state, op.mode, p));
            if matches!(state, PurgeState::Done) {
                body = body.child(
                    div()
                        .text_color(moon(p.green))
                        .child(t!(op.mode.done_key()).to_string()),
                );
                // The rows the protocol could not address are still there; saying so beside the
                // success line is what keeps "done" from reading as "every trade is gone".
                if op.legacy_rows > 0 {
                    body =
                        body.child(div().text_color(moon(p.orange)).child(
                            t!("analytics.purge.legacy_note", n = op.legacy_rows).to_string(),
                        ));
                }
            }
            if let PurgeState::Failed { step, fail } = state {
                let key = op.mode.failure_key(*fail);
                let message = match fail {
                    PurgeFail::CoreLost
                    | PurgeFail::ReportChanged
                    | PurgeFail::ReportSyncing
                    | PurgeFail::Activity
                    | PurgeFail::Conflict
                    | PurgeFail::LastActive => t!(key).to_string(),
                    _ => t!(key, step = t!(step.label_key())).to_string(),
                };
                body = body.child(MoonAlert::error("an-purge-error", message));
            }
            if matches!(state, PurgeState::FolderSendFailed) {
                body = body.child(MoonAlert::error(
                    "an-purge-folder-error",
                    t!("analytics.purge.folder_send_failed").to_string(),
                ));
            }
        }
    }

    body.child(purge_actions(view, &op.state, p))
        .into_any_element()
}

/// The operation's steps with their state: confirmed, in flight, failed, or still ahead.
///
/// Everything before the step in flight has been confirmed by the core, which is what makes it
/// safe to tell the user those steps stand.
fn purge_progress(state: &PurgeState, mode: PurgeMode, p: MoonPalette) -> AnyElement {
    let stopped_at = match state {
        PurgeState::Running(step) => Some((*step, false)),
        PurgeState::Failed { step, .. } => Some((*step, true)),
        _ => None,
    };
    let mut list = v_flex().w_full().gap_1();
    for &step in mode.steps() {
        // Colour alone does not say WHICH step is running — the finished ones are coloured too,
        // and on a fast core the whole list can look uniformly "coloured in". The marker is the
        // part that reads at a glance; it is composed here rather than stored in the dictionary,
        // which never holds glyphs.
        let (marker, color, weight) = match stopped_at {
            Some((at, failed)) if step == at => {
                if failed {
                    ("x", p.red, FontWeight::SEMIBOLD)
                } else {
                    (">", p.text, FontWeight::SEMIBOLD)
                }
            }
            Some((at, _)) if step < at => ("+", p.green, FontWeight::NORMAL),
            Some(_) => ("-", p.text_muted, FontWeight::NORMAL),
            // Nothing in flight and nothing failed: the whole sequence is behind us.
            None => ("+", p.green, FontWeight::NORMAL),
        };
        list = list.child(
            h_flex()
                .w_full()
                .gap_2()
                .items_start()
                .text_color(moon(color))
                .font_weight(weight)
                // Fixed width so the labels line up whatever marker each row carries.
                .child(div().flex_none().w(px(12.0)).child(marker))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(t!(step.label_key()).to_string()),
                ),
        );
    }
    list.into_any_element()
}

/// Cancel / confirm, or a single Close once the sequence has ended.
fn purge_actions(view: Entity<AnalyticsView>, state: &PurgeState, p: MoonPalette) -> AnyElement {
    let confirmable = matches!(state, PurgeState::Ready { .. });
    let ended = matches!(
        state,
        PurgeState::Done
            | PurgeState::FolderSendFailed
            | PurgeState::Failed { .. }
            | PurgeState::CountFailed(_)
    );

    let close_view = view.clone();
    let confirm_view = view;
    let mut row = h_flex()
        .w_full()
        .pt_2()
        .justify_end()
        .gap_2()
        .border_t_1()
        .border_color(moon_alpha(p.border, 0.6))
        .child(
            MoonButton::new("an-purge-cancel")
                .ghost()
                .label(if ended {
                    t!("dialogs.close").to_string()
                } else {
                    t!("dialogs.cancel").to_string()
                })
                .on_click(move |_, window, cx| {
                    close_view.update(cx, |this, cx| this.close_purge(cx));
                    window.close_dialog(cx);
                })
                .render(),
        );
    if !ended {
        row = row.child(
            MoonButton::new("an-purge-ok")
                .variant(MoonButtonVariant::Danger)
                // Never confirm a deletion whose size is still unknown or already under way.
                .disabled(!confirmable)
                .label(t!("analytics.purge.ok").to_string())
                .on_click(move |_, _window, cx| {
                    confirm_view.update(cx, |this, cx| this.confirm_purge(cx));
                })
                .render(),
        );
    }
    row.into_any_element()
}

#[cfg(test)]
mod tests;
