//! Drains coordinator commands: `CoreCmd::SetMarket` carries the complete desired market role,
//! while strategy, trading, asset, and settings commands are deltas or actions.

use std::sync::mpsc::{Receiver, TryRecvError};

use moonproto::MoonClient;

use super::account_reconciliation::BALANCE_TRACE_LEVEL;
use super::client_settings::{ClientSettingsSequence, ManualOrder, ManualOrderKind};
use super::market_role::MarketRoleState;
use super::shared_config::LiveSharedConfig;
use super::telegram;
use crate::config::ServerConfig;
use crate::feed::assets::to_exchange_kind;
use crate::feed::{
    CoreCmd, FeedMsg, FeedTx, LatestMarketRole, MarketRoleAssignment, NewStrategySpec,
    StrategyDisable, UpdateTarget, order_edit, trade,
};
use crate::util::now_unix_ms as now_ms;
use moon_core_settings::CoreConfigEditEvent;
use moon_strategy_ops::fields::{FieldOmission, OmittedField};
use moon_strategy_ops::ops::{
    self,
    checked::CheckedFailure,
    create::RestoreStrategy,
    delete::{
        DeleteRefused, delete_empty_folder as handle_delete_empty_folder,
        delete_folder as handle_delete_folder, delete_if_unchanged as handle_delete_if_unchanged,
    },
    edit::{EditRefusal, StrategyFieldEdits},
    folders::FolderOutcome,
};
use moon_strategy_ops::wire::StrategyWire;

mod automation;
mod chart_text;
mod local_edits;
mod moon_streamer;

pub(in crate::feed) use chart_text::ChartTextWanted;
pub(super) use local_edits::LocalStratEdits;
pub(super) use moon_strategy_ops::placement::PlacementGuard;
pub(crate) use moon_strategy_ops::stamp::revision_stamp;

#[cfg(test)]
mod golden_drain;
#[cfg(test)]
mod tests;

/// A single-strategy deletion that never left for the core.
///
/// Reported as an Engine-action failure, so the user sees a toast: the dialog's own check ran
/// against an older snapshot, and without the report a strategy the core started in between
/// would simply stay in the tree with no word why, only a log line. Only the user's own
/// `CoreCmd::DeleteStrategy` reports it; the Analytics purge shows its own failure.
#[derive(Debug)]
struct DeleteNotSent(DeleteRefused);

impl std::fmt::Display for DeleteNotSent {
    /// Forward the operation's reason to the terminal log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl DeleteNotSent {
    /// Queue the failure for the UI's Engine-action toast.
    ///
    /// Args:
    ///     tx: Feed channel of the core that was asked to delete.
    fn report(self, tx: &FeedTx) {
        let _ = tx.send(FeedMsg::EngineActions(vec![
            crate::feed::EngineActionResult::not_sent(
                crate::feed::EngineActionKind::DeleteStrategy {
                    name: self.0.name,
                    stop_first: self.0.stop_first,
                },
                self.0.error,
            ),
        ]));
    }
}

/// Ask the core for its complete strategy list, if the process answering NOW is known to take the
/// request.
///
/// The build is read from the client rather than from the UI's copy: the command can outlive the
/// core it was pressed for, and some older Linux builds crash on an Engine request they do not
/// know. `identity_is_current` is false while MoonProto re-reads the identity of a restarted core,
/// when the retained build still describes the departed process.
///
/// Args:
///     client: The core's client.
///     server_id: Core id, for the log.
///     tx: Feed channel; a request that did not leave is reported there as a failed action.
///
/// Returns:
///     The ticket of the request that left.
fn refresh_strategies(
    client: &MoonClient,
    server_id: u64,
    tx: &FeedTx,
) -> Option<moonproto::EngineActionTicket> {
    let supported = client.snapshot().is_some_and(|snap| {
        let info = snap.server_info();
        snap.identity_is_current()
            && crate::feed::strategies_snapshot_supported(
                info.server_version,
                info.version_suffix.as_deref(),
            )
    });
    let sent = if supported {
        client
            .strategies()
            .request_snapshot()
            .map_err(|error| error.to_string())
    } else {
        Err("the core has not confirmed a build that takes the request (MoonBot 7.72 L7)".into())
    };
    let label = crate::feed::core_label(server_id);
    match sent {
        Ok(ticket) => {
            log::info!("core {label} strategy list requested");
            Some(ticket)
        }
        Err(error) => {
            log::warn!("core {label} strategy list request failed: {error}");
            let _ = tx.send(FeedMsg::EngineActions(vec![
                crate::feed::EngineActionResult::not_sent(
                    crate::feed::EngineActionKind::RequestStrategiesSnapshot,
                    error,
                ),
            ]));
            None
        }
    }
}

/// Maximum commands processed before a coalesced market role is applied and control is yielded.
const MAX_COMMANDS_PER_DRAIN: usize = 256;

/// Result of one bounded command-drain pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CommandDrain {
    Disconnected,
    QueueEmpty,
    BudgetExhausted,
}

impl CommandDrain {
    /// Returns whether the live loop may block waiting for its next wake signal.
    pub(super) fn may_wait(self) -> bool {
        matches!(self, Self::QueueEmpty)
    }
}

/// Adopts the latest successfully queued market role while holding its publication lock.
///
/// The returned guard must remain alive until MoonProto receives the adopted role. This prevents a
/// concurrent sender from publishing account-only state between adoption and an older provider
/// apply.
pub(super) fn lock_and_adopt_latest_market_role<'a>(
    latest_market_role: &'a LatestMarketRole,
    market_role: &mut MarketRoleState,
    force_market_sample: &mut bool,
) -> std::sync::MutexGuard<'a, Option<MarketRoleAssignment>> {
    let latest = latest_market_role.lock();
    if let Some(assignment) = latest.as_ref() {
        if !market_role.is_desired(
            assignment.provider,
            &assignment.markets,
            &assignment.orderbook_markets,
            assignment.retain.as_deref(),
        ) {
            *force_market_sample |= market_role.update(
                assignment.provider,
                assignment.markets.clone(),
                assignment.orderbook_markets.clone(),
                assignment.retain.clone(),
            );
        }
    }
    latest
}

/// Applies the authoritative market-role snapshot to the current MoonProto client.
fn apply_latest_market_role(
    latest_market_role: &LatestMarketRole,
    market_role: &mut MarketRoleState,
    force_market_sample: &mut bool,
    client: &MoonClient,
    server_id: u64,
) {
    let _latest =
        lock_and_adopt_latest_market_role(latest_market_role, market_role, force_market_sample);
    market_role.apply_if_needed(client, server_id);
}

/// Report the same terminal log line for a shared full-list submission.
fn log_sync(server_id: u64, action: &str, outcome: ops::SyncOutcome) {
    match outcome.submission {
        Some(Ok(())) => log::info!(
            "core {} {action} {} strategies",
            crate::feed::core_label(server_id),
            outcome.changed
        ),
        Some(Err(error)) => log::warn!(
            "core {} {action} strategies failed: {error}",
            crate::feed::core_label(server_id)
        ),
        None => {}
    }
}

/// Hide/restore batches this connection sent, by request UID, mapped to the caller's ticket.
///
/// A request is split into batches by the library, each with its own UID; the core echoes or
/// rejects each one. A ticket is confirmed once every batch echoed back, and rejected on the first
/// rejection. Per connection: a lost connection answers nothing, so the map is reset with it.
#[derive(Default)]
pub(super) struct ReportRowTickets {
    /// Batch request UID -> (ticket, epoch the batch was sent under).
    batches: std::collections::HashMap<u64, (u64, i32)>,
    /// Monotonic ticket -> (remaining batches, caller waits for the outcome).
    pending: std::collections::BTreeMap<u64, (usize, bool)>,
}

/// Outstanding batches kept per connection; past it the oldest answers are given up on (their
/// callers time out), so a core that never answers cannot grow the map without bound.
const REPORT_ROW_BATCHES_MAX: usize = 4096;

impl ReportRowTickets {
    /// Record a complete request. Evict whole oldest requests so a partial echo can never
    /// confirm one. Keep even an oversized newest request intact until the next submission.
    fn sent(
        &mut self,
        ticket: u64,
        epoch: i32,
        awaited: bool,
        uids: impl IntoIterator<Item = u64>,
    ) {
        let mut count = 0;
        for uid in uids {
            self.batches.insert(uid, (ticket, epoch));
            count += 1;
        }
        if count == 0 {
            return;
        }
        self.pending.insert(ticket, (count, awaited));
        if self.batches.len() > REPORT_ROW_BATCHES_MAX {
            let mut size = self.batches.len();
            while size > REPORT_ROW_BATCHES_MAX && self.pending.len() > 1 {
                if let Some((_, (left, _))) = self.pending.pop_first() {
                    size -= left;
                }
            }
            self.batches
                .retain(|_, (t, _)| self.pending.contains_key(t));
        }
    }

    /// One batch echoed back. Only an echo under the batch's own epoch confirms it (an untagged or
    /// foreign-database echo cannot). Notify a waiter once all its batches have echoed.
    pub(super) fn confirmed(&mut self, uid: u64, epoch: i32) -> Option<u64> {
        if self
            .batches
            .get(&uid)
            .is_none_or(|&(_, sent)| sent != epoch)
        {
            return None;
        }
        let (ticket, _) = self.batches.remove(&uid)?;
        let (left, awaited) = self.pending.get_mut(&ticket)?;
        *left -= 1;
        if *left != 0 {
            return None;
        }
        let outcome = (*awaited).then_some(ticket);
        self.pending.remove(&ticket);
        outcome
    }

    /// Settle the entire request once, routing its rejection exclusively to its owner.
    pub(super) fn rejected(&mut self, uid: u64) -> Option<FeedMsg> {
        let (ticket, _) = self.batches.remove(&uid)?;
        let (_, awaited) = self.pending.remove(&ticket)?;
        self.batches.retain(|_, (t, _)| *t != ticket);
        Some(if awaited {
            FeedMsg::ReportRowsOutcome {
                ticket,
                confirmed: false,
            }
        } else {
            FeedMsg::EngineActions(vec![crate::feed::EngineActionResult {
                kind: crate::feed::EngineActionKind::ReportRowsRejected,
                success: false,
                error_code: 0,
                error_msg: "report database changed".into(),
            }])
        })
    }

    /// Forget every outstanding batch; their answers can no longer arrive.
    pub(super) fn connection_changed(&mut self) {
        *self = Self::default();
    }
}

/// A published SDK view can lag commands on the runtime queue. Keep their outstanding
/// effects per connection so an automatic Start cannot overtake another window's Stop
/// or apply checkbox changes that have yet to appear in the snapshot.
#[derive(Default)]
pub(super) struct SelectionGuard {
    full: bool,
    needs_check_sync: bool,
    checks: std::collections::HashMap<u64, bool>,
    stopping: bool,
    /// Strategy being disabled and the UID of that reapply, independent of the run control.
    disabling: Option<(u64, u64)>,
    /// Request UID of this connection's latest manual Start/Stop, until the core's receipt for it
    /// (`StratEvent::StartStopAck`, MoonBot 7.74 F6+) arrives. Older cores send none, so the
    /// latches above still clear from runtime reports alone there.
    start_stop_uid: Option<(u64, bool)>,
    /// The automation Start/Stop of this connection awaiting its receipt; the reset on a
    /// connection change drops it, which answers the operation unknown.
    pub(super) automation_start_stop: crate::automation::start_stop::AwaitedStartStop,
}

impl SelectionGuard {
    /// A resumed client can retain old checkboxes even on a full catalogue with
    /// unchanged strategy versions. Require a separate full checkbox sync then.
    pub(super) fn connection_changed(&mut self) {
        *self = Self {
            needs_check_sync: true,
            ..Self::default()
        };
    }

    /// A delta cannot vouch for the untouched checkboxes after reconnect.
    pub(super) fn checks_synced(&mut self) {
        self.needs_check_sync = false;
    }

    /// Require a complete list from this connection before trusting unchecked siblings.
    pub(super) fn observe_checks(&mut self, wire: &impl StrategyWire, full: bool) {
        self.full |= full;
        if !self.checks.is_empty() {
            wire.with_view(|view| {
                self.checks.retain(|&id, checked| {
                    view.confirmed_checked(id)
                        .is_some_and(|actual| actual != *checked)
                });
            });
        }
    }

    /// Runtime reports are independent of checked-state echoes.
    pub(super) fn observe_runtime(&mut self, running: bool, active: Option<&[u64]>) {
        if !running {
            self.stopping = false;
        }
        if !running
            || self
                .disabling
                .is_some_and(|(id, _)| active.is_some_and(|ids| !ids.contains(&id)))
        {
            self.disabling = None;
        }
    }

    /// A manual Start supersedes Stop. A repeated Start with no changed checks
    /// needs no latch because the core may send no reply for an unchanged set.
    fn queued(&mut self, checks: &[(u64, bool)], start_stop: Option<bool>) {
        self.checks.extend(checks.iter().copied());
        if let Some(start) = start_stop {
            self.stopping = !start;
            self.disabling = None;
        }
    }

    /// Remember the request UID of a Start (`true`) or Stop that left, replacing any earlier one:
    /// the core answers each, and only the latest is still awaited.
    fn sent_start_stop(&mut self, request_uid: Option<u64>, start: bool) {
        if let Some(uid) = request_uid {
            self.start_stop_uid = Some((uid, start));
        }
    }

    /// Only a manual receipt releases a run control. An automatic reapply can update the
    /// disable latch without consuming a manual command's UID. In both cases the
    /// latches settle against the run state published at that moment rather than waiting for
    /// a runtime report that an unchanged set never sends.
    ///
    /// Args:
    ///     request_uid: UID the receipt carries.
    ///     running: The engine run state published with the receipt, `None` when unknown.
    ///     active: The active strategy IDs published with it.
    ///
    /// Returns:
    ///     The manual command's direction (`true` = Start), or `None` for any other receipt.
    pub(super) fn observe_start_stop_ack(
        &mut self,
        request_uid: u64,
        running: Option<bool>,
        active: Option<&[u64]>,
    ) -> Option<bool> {
        let manual = self.start_stop_uid.filter(|(uid, _)| *uid == request_uid);
        if manual.is_none() && self.disabling.is_none_or(|(_, uid)| uid != request_uid) {
            return None;
        }
        // A receipt cannot say what is running; with no published state the latches stay.
        if let Some(running) = running {
            self.observe_runtime(running, active);
        }
        manual.map(|(_, start)| {
            self.start_stop_uid = None;
            start
        })
    }
}

/// Stage checkbox edits and report any individual wire refusals.
fn handle_strategies_action(
    wire: &impl StrategyWire,
    guard: &mut SelectionGuard,
    server_id: u64,
    checks: &[(u64, bool)],
    start_stop: Option<bool>,
) {
    guard.queued(checks, start_stop);
    let outcome = ops::checked::strategies_action(wire, checks, start_stop);
    if let Some(start) = start_stop {
        guard.sent_start_stop(outcome.request_uid, start);
    }
    for failure in outcome.failures {
        let label = crate::feed::core_label(server_id);
        match failure {
            CheckedFailure::Set { id, checked, error } => {
                log::warn!("core {label} set strategy {id} checked={checked} failed: {error}")
            }
            CheckedFailure::Delta(error) => {
                log::warn!("core {label} send checked delta failed: {error}")
            }
            CheckedFailure::Start(error) => {
                log::warn!("core {label} start strategies failed: {error}")
            }
            CheckedFailure::Stop(error) => {
                log::warn!("core {label} stop strategies failed: {error}")
            }
        }
    }
}

/// Start reapplies the entire checked set. Permit it only on a running engine when the
/// sole membership change would be dropping this ID. Unconfirmed edits, missing rows
/// and changes on another client can invalidate the UI's decision before dequeue.
fn disable_running_strategy(
    wire: &impl StrategyWire,
    guard: &mut SelectionGuard,
    id: u64,
    expected_active: &[u64],
) -> Result<StrategyDisable, moonproto::MoonClientError> {
    if expected_active == [id] {
        return Ok(StrategyDisable::LastActive);
    }
    if !guard.full || guard.needs_check_sync {
        return Ok(StrategyDisable::AwaitingSnapshot);
    }
    if !guard.checks.is_empty() || guard.stopping || guard.disabling.is_some() {
        return Ok(StrategyDisable::Conflict);
    }
    let checked = wire.with_view(|view| {
        if expected_active.len() < 2
            || !expected_active.contains(&id)
            || view.strategies_running() != Some(true)
            || view.active_strategy_ids().as_deref() != Some(expected_active)
            || view.open_edits().next().is_some()
        {
            return None;
        }
        let mut remaining = expected_active
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>();
        for row in view.confirmed() {
            let active = remaining.remove(&row.strategy_id);
            if view.confirmed_checked(row.strategy_id) != Some(row.checked)
                || (row.strategy_id != id && row.checked != active)
            {
                return None;
            }
        }
        if !remaining.is_empty() {
            return None;
        }
        Some(view.snapshot(id)?.checked)
    });
    let Some(checked) = checked.flatten() else {
        return Ok(StrategyDisable::Conflict);
    };
    // Start includes the checkbox delta. Never submit it if staging the uncheck failed.
    if checked {
        wire.set_checked(id, false)?;
        guard.checks.insert(id, false);
    }
    let request_uid = wire.start()?;
    guard.disabling = Some((id, request_uid));
    Ok(StrategyDisable::Submitted { unchecked: checked })
}

/// Report field refusals, mark accepted edits, and return the number of missing IDs handled.
fn handle_edit_fields(
    wire: &impl StrategyWire,
    server_id: u64,
    strategy_placements: &mut PlacementGuard,
    now: u64,
    edits: &StrategyFieldEdits,
    apply_to_orders: bool,
    local_strat_edits: &mut LocalStratEdits,
) -> usize {
    let outcome = ops::edit::edit_fields(wire, strategy_placements, now, edits, apply_to_orders);
    let mut missing = 0;
    for refusal in outcome.refusals {
        let label = crate::feed::core_label(server_id);
        match refusal {
            EditRefusal::Missing { id } => {
                log::warn!(
                    "core {label} edit strategy {id}: not sent, the core no longer has this strategy"
                );
                missing += 1;
            }
            EditRefusal::AbsentFields { id, names } => log::warn!(
                "core {label} edit strategy {id}: not sent, the core's schema has no such field for this kind: {}",
                names.join(", ")
            ),
            EditRefusal::InvalidValue { id, name, value } => log::warn!(
                "core {label} edit strategy {id}: field {name} kept, {value:?} is not a value of its type"
            ),
        }
    }
    log_sync(server_id, "edit", outcome.sync);
    for id in outcome.edited_ids {
        local_strat_edits.mark(id);
    }
    missing
}

/// Wrap a refused delete so the user command can emit its Engine-action report.
fn handle_delete(wire: &impl StrategyWire, id: u64) -> Result<(), DeleteNotSent> {
    ops::delete::delete_stopped(wire, id).map_err(DeleteNotSent)
}

/// Create the requested rows and log the shared submission outcome.
fn handle_create(
    wire: &impl StrategyWire,
    server_id: u64,
    strategy_placements: &mut PlacementGuard,
    now: u64,
    specs: &[NewStrategySpec],
) {
    let outcome = ops::create::create_batch(wire, server_id, strategy_placements, now, specs);
    for (spec, item) in specs.iter().zip(&outcome.items) {
        if *item == ops::create::CreateItem::FolderPathTooLong {
            let label = crate::feed::core_label(server_id);
            log::warn!(
                "core {label} create strategy: not sent, folder path is {} bytes (maximum 255)",
                spec.folder_path.len()
            );
        }
    }
    for refusal in outcome.refusals {
        log_omitted_fields(server_id, "create", refusal.id, &refusal.fields);
    }
    log_sync(server_id, "create", outcome.sync);
}

/// Log the restore attempt and let the drain mark local origin only on acceptance.
fn handle_restore(
    wire: &impl StrategyWire,
    server_id: u64,
    strategy_placements: &mut PlacementGuard,
    now: u64,
    restore: RestoreStrategy<'_>,
) -> bool {
    let id = restore.id;
    let outcome = ops::create::restore(wire, strategy_placements, now, restore);
    log_omitted_fields(server_id, "restore", id, &outcome.refusals);
    let queued = outcome.sync.queued();
    log_sync(server_id, "restore", outcome.sync);
    queued
}

/// Keep conversion diagnostics at the core boundary with the historical levels and wording.
fn log_omitted_fields(server_id: u64, operation: &str, id: u64, fields: &[OmittedField]) {
    if fields.is_empty() {
        return;
    }
    let label = crate::feed::core_label(server_id);
    let mut dropped = Vec::new();
    let mut service = Vec::new();
    for OmittedField {
        name,
        value,
        reason,
    } in fields
    {
        match reason {
            FieldOmission::Absent => dropped.push(name.as_str()),
            FieldOmission::Service => service.push(name.as_str()),
            FieldOmission::InvalidValue if !value.trim().is_empty() => log::warn!(
                "core {label} {operation} strategy {id}: field {name} omitted, {value:?} is not a value of its type"
            ),
            FieldOmission::InvalidValue => {}
        }
    }
    if !dropped.is_empty() {
        log::info!(
            "core {label} {operation} strategy {id}: dropped fields the schema does not show: {}",
            dropped.join(", ")
        );
    }
    if !service.is_empty() {
        log::debug!(
            "core {label} {operation} strategy {id}: dropped Moonbot service fields: {}",
            service.join(", ")
        );
    }
}

/// Report any omitted folder rebase and the row submission result.
fn handle_move(
    wire: &impl StrategyWire,
    server_id: u64,
    strategy_placements: &mut PlacementGuard,
    now: u64,
    moves: &[(u64, String)],
    rebase: Option<(String, String)>,
) {
    let outcome = ops::folders::move_strategies(wire, strategy_placements, now, moves, rebase);
    if let Some((old_key, new_key)) = outcome.omitted_rebase {
        log::warn!(
            "core {} move {old_key:?} -> {new_key:?}: folder tree left out, a                              path MoonProto refuses",
            crate::feed::core_label(server_id)
        );
    }
    log_sync(server_id, "move", outcome.sync);
}

/// Report a standalone folder-tree operation using the terminal's action text.
fn log_folder_edit(server_id: u64, action: &str, subject: &str, outcome: FolderOutcome) {
    let label = crate::feed::core_label(server_id);
    match outcome {
        FolderOutcome::StateUnavailable => log::warn!(
            "core {label} {action} folder {subject:?} skipped: strategy state is not ready"
        ),
        FolderOutcome::Unversioned => log::info!(
            "core {label} {action} folder {subject:?} skipped: this core keeps no folder tree"
        ),
        FolderOutcome::InvalidPath => log::warn!(
            "core {label} {action} folder {subject:?} skipped: this core's tree holds a path              MoonProto refuses"
        ),
        FolderOutcome::Submitted(count) => {
            log::info!("core {label} {action} folder {subject:?}, {count} in the tree")
        }
        FolderOutcome::Rejected(error) => {
            log::warn!("core {label} {action} folder {subject:?} failed: {error}")
        }
    }
}

/// Drains one bounded coordinator-command batch while applying the latest market role separately.
///
/// `SetMarket` queue entries are wake/order markers; their payloads can be stale behind an action
/// backlog, so the shared authoritative snapshot is adopted before and after the batch. The return
/// value tells the live loop whether it disconnected, emptied the queue, or must poll again without
/// blocking. `problems_relist` is raised by an operator-requested diagnostics re-read and consumed
/// by the caller's own publish block, so a burst of presses costs one snapshot read rather than
/// one per press. `core_config_events` collects any shared-config edit lifecycle events a queue-drain
/// send produced; the caller sends them as `FeedMsg::CoreConfigEdit` and stamps their clock, the
/// same as the events an event-batch-driven `LiveSharedConfig::drive` produces.
/// `strategies_refresh` holds the ticket of a strategy-list request a drained command sent, so the
/// caller can tell its answer from any other.
/// `strategy_proof` carries scoped runtime, saved-list and schema coverage for Station automation.
pub(super) fn drain_commands(
    cmd_rx: &Receiver<crate::feed::QueuedCmd>,
    tx: &FeedTx,
    client: &MoonClient,
    server: &ServerConfig,
    latest_market_role: &LatestMarketRole,
    market_role: &mut MarketRoleState,
    force_market_sample: &mut bool,
    orders_mutated: &mut bool,
    problems_relist: &mut bool,
    local_strat_edits: &mut LocalStratEdits,
    strategy_placements: &mut PlacementGuard,
    selection_guard: &mut SelectionGuard,
    strategies_refresh: &mut Option<moonproto::EngineActionTicket>,
    client_settings_sequence: &mut ClientSettingsSequence,
    shared_config_sequence: &mut LiveSharedConfig,
    core_config_events: &mut Vec<CoreConfigEditEvent>,
    chart_text: &mut ChartTextWanted,
    market_probes: &mut super::market_probes::MarketProbes,
    trace_asks: &mut Vec<i64>,
    report_tickets: &mut ReportRowTickets,
    stop_moves: &mut trade::StopMoves,
    ready_since: Option<std::time::Instant>,
    strategy_proof: crate::automation::StrategyProofs<'_>,
) -> CommandDrain {
    apply_latest_market_role(
        latest_market_role,
        market_role,
        force_market_sample,
        client,
        server.id,
    );
    let mut drained = 0usize;
    loop {
        // A live action that waited out a lost connection is dropped here, never delivered late.
        // A tracked service action dropped this way is reported, so its banner stops waiting.
        let mut on_drop = |cmd: &CoreCmd, reason: super::stale::Stale| {
            if let CoreCmd::Automation(request) = cmd {
                let _ = request.reply.try_send(Err(reason.text().into()));
            }
            if let CoreCmd::MarketProbe(request) = cmd {
                let _ =
                    request
                        .reply
                        .try_send(crate::automation::markets::MarketProbeReceipt::Failed(
                            reason.text().into(),
                        ));
            }
            if let CoreCmd::ObserveBook(request) = cmd {
                request.end("connection_changed", true);
            }
            if let Some(msg) = super::service::dropped(cmd, reason.text()) {
                let _ = tx.send(msg);
            }
        };
        match super::stale::recv_fresh(cmd_rx, ready_since, server.id, &mut on_drop) {
            Ok(CoreCmd::MarketProbe(request)) => market_probes.queued.push(request),
            Ok(CoreCmd::ObserveBook(request)) => market_probes.queue_book(*request),
            Ok(CoreCmd::Automation(request)) => {
                if matches!(
                    request.action,
                    crate::automation::Action::SettingsPatch { .. }
                ) {
                    if let Err(error) = shared_config_sequence.submit_automation(
                        client,
                        &request,
                        client_settings_sequence.is_idle(),
                    ) {
                        let _ = request.reply.try_send(Err(error.to_string()));
                    }
                } else {
                    let result = automation::execute(
                        client,
                        server,
                        &request,
                        strategy_proof,
                        strategy_placements,
                        local_strat_edits,
                        &mut selection_guard.automation_start_stop,
                    )
                    .map_err(|e| e.to_string());
                    *orders_mutated |= result.is_ok();
                    let _ = request.reply.try_send(result);
                }
            }
            Ok(CoreCmd::SetMarket { .. }) => {}
            Ok(CoreCmd::StrategiesAction { checks, start_stop }) => {
                handle_strategies_action(client, selection_guard, server.id, &checks, start_stop);
                log::info!(
                    "core {} strategies action: checks={} start_stop={:?}",
                    crate::feed::core_label(server.id),
                    checks.len(),
                    start_stop
                );
            }
            Ok(CoreCmd::RefreshStrategies) => {
                // A newer request supersedes an older one in MoonProto, so its ticket replaces
                // the older ticket here. One that did not leave leaves the older wait alone.
                if let Some(ticket) = refresh_strategies(client, server.id, tx) {
                    *strategies_refresh = Some(ticket);
                }
            }
            Ok(CoreCmd::DisableRunningStrategy {
                id,
                expected_active,
                reply,
            }) => match disable_running_strategy(client, selection_guard, id, &expected_active) {
                Ok(submitted) => {
                    let _ = reply.send(submitted);
                }
                Err(error) => log::warn!(
                    "core {} disable strategy {id} failed: {error}",
                    crate::feed::core_label(server.id)
                ),
            },
            Ok(CoreCmd::EditStrategyFields {
                edits,
                apply_to_orders,
            }) => {
                handle_edit_fields(
                    client,
                    server.id,
                    strategy_placements,
                    now_ms() as u64,
                    &edits,
                    apply_to_orders,
                    local_strat_edits,
                );
            }
            Ok(CoreCmd::DeleteStrategy { id }) => match handle_delete(client, id) {
                Ok(()) => log::info!(
                    "core {} delete strategy {id}",
                    crate::feed::core_label(server.id)
                ),
                Err(error) => {
                    log::warn!(
                        "core {} delete strategy {id} failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                    error.report(tx);
                }
            },
            Ok(CoreCmd::DeleteStrategyIfUnchanged {
                id,
                expected_placements,
            }) => {
                if let Some(result) =
                    handle_delete_if_unchanged(client, strategy_placements, id, expected_placements)
                {
                    if let Err(error) = result {
                        log::warn!(
                            "core {} delete unchanged strategy {id} failed: {error}",
                            crate::feed::core_label(server.id)
                        );
                        // No toast: the Analytics purge, this command's one sender, waits for
                        // the row to leave and shows its own failure; a toast would say it twice.
                    } else {
                        log::info!(
                            "core {} delete unchanged strategy {id}",
                            crate::feed::core_label(server.id)
                        );
                    }
                } else {
                    log::warn!(
                        "core {} delete unchanged strategy {id} skipped: live or queued placements changed",
                        crate::feed::core_label(server.id)
                    );
                }
            }
            Ok(CoreCmd::DeleteFolder { path }) => {
                if let Err(error) = handle_delete_folder(client, &path) {
                    log::warn!(
                        "core {} delete folder {path} failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                }
                log::info!(
                    "core {} delete folder {path}",
                    crate::feed::core_label(server.id)
                );
            }
            Ok(CoreCmd::DeleteEmptyFolder {
                path,
                expected_placements,
            }) => {
                if let Some(result) = handle_delete_empty_folder(
                    client,
                    strategy_placements,
                    &path,
                    expected_placements,
                ) {
                    if let Err(error) = result {
                        log::warn!(
                            "core {} delete empty folder {path} failed: {error}",
                            crate::feed::core_label(server.id)
                        );
                    } else {
                        log::info!(
                            "core {} delete empty folder {path}",
                            crate::feed::core_label(server.id)
                        );
                    }
                } else {
                    log::warn!(
                        "core {} delete empty folder {path} skipped: live or queued placements changed",
                        crate::feed::core_label(server.id)
                    );
                }
            }
            Ok(CoreCmd::CreateStrategies { specs }) => {
                strategy_placements
                    .reserve_strategy_ids(crate::strat_db::known_strategy_ids(server.uid));
                // The new IDs are assigned by the batch, so mark an edit to any ID.
                local_strat_edits.mark_all();
                handle_create(
                    client,
                    server.id,
                    strategy_placements,
                    now_ms() as u64,
                    &specs,
                );
            }
            Ok(CoreCmd::RestoreStrategy {
                id,
                kind_ordinal,
                folder_path,
                fields,
            }) => {
                if handle_restore(
                    client,
                    server.id,
                    strategy_placements,
                    now_ms() as u64,
                    RestoreStrategy {
                        id,
                        kind_ordinal,
                        folder_path: &folder_path,
                        fields: &fields,
                    },
                ) {
                    local_strat_edits.mark(id);
                }
            }
            Ok(CoreCmd::MoveStrategies { moves, rebase }) => {
                handle_move(
                    client,
                    server.id,
                    strategy_placements,
                    now_ms() as u64,
                    &moves,
                    rebase,
                );
            }
            Ok(CoreCmd::AddFolder { path }) => {
                let outcome = ops::folders::add_folder(client, strategy_placements, &path);
                log_folder_edit(server.id, "add", &path, outcome);
            }
            Ok(CoreCmd::RemoveFolder { path }) => {
                let outcome = ops::folders::remove_folder(client, strategy_placements, &path);
                log_folder_edit(server.id, "remove", &path, outcome);
            }
            Ok(CoreCmd::ReorderStrategies { order }) => {
                let outcome = ops::reorder::reorder(client, strategy_placements, &order);
                log_sync(server.id, "reorder", outcome);
            }
            Ok(CoreCmd::TransferAsset {
                asset,
                qty,
                from,
                to,
            }) => {
                // Transfer strictly within THIS core because the client belongs to one core.
                if let Err(error) = client.balances().transfer_asset(
                    &asset,
                    qty,
                    to_exchange_kind(from),
                    to_exchange_kind(to),
                ) {
                    log::warn!(
                        "core {} transfer {qty} {asset} {from:?}->{to:?} failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                }
                // Request a fresh list after the transfer so the UI sees the new balances.
                if let Err(error) = client.balances().refresh_transfer_assets() {
                    log::warn!(
                        "core {} refresh transfer assets failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                }
                log::info!(
                    "core {} transfer {qty} {asset} {from:?}->{to:?}",
                    crate::feed::core_label(server.id)
                );
            }
            Ok(CoreCmd::RefreshTransferAssets) => {
                if let Err(error) = client.balances().refresh_transfer_assets() {
                    log::warn!(
                        "core {} refresh transfer assets failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                }
                // Also request a fresh balance snapshot as a manual nudge against phantom Assets
                // entries (a sold coin that remains stuck). Clicking the core in the window is the
                // user's request to reread balances. This is cheap: it queries the core, not the
                // exchange.
                if let Err(error) = client.balances().refresh() {
                    log::warn!(
                        "core {} balance refresh request failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                } else {
                    // Same level as the automatic path, and for a sharper reason than "a click is
                    // rare": the Assets panel re-requests for every scoped core on every cache
                    // rebuild while `transfer_rev == 0` (`panels/assets/cache.rs`), which measured
                    // 5250 of these lines a day with whole groups of cores stamped in the same
                    // millisecond. That re-request is a defect of its own; this keeps it out of the
                    // log until it is fixed — and the message says "refresh" rather than "click"
                    // because a click is not what usually produces it.
                    log::log!(
                        BALANCE_TRACE_LEVEL,
                        "core {} balance refresh requested (assets refresh)",
                        crate::feed::core_label(server.id)
                    );
                }
            }
            Ok(CoreCmd::ConvertDust) => {
                // Convert small balances to BNB through the Engine API; this is irreversible.
                if let Err(error) = client.balances().convert_dust_bnb() {
                    log::warn!(
                        "core {} convert dust failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                }
                if let Err(error) = client.balances().refresh_transfer_assets() {
                    log::warn!(
                        "core {} refresh transfer assets failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                }
                log::info!("core {} convert dust", crate::feed::core_label(server.id));
            }
            Ok(CoreCmd::ChartAlertUpsert {
                market,
                obj_uid,
                blob,
            }) => {
                if let Err(error) = client.chart_alerts().upsert(market.clone(), obj_uid, blob) {
                    log::warn!(
                        "core {} chart alert upsert {market} uid={obj_uid} failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                } else {
                    log::info!(
                        "core {} chart alert upsert {market} uid={obj_uid}",
                        crate::feed::core_label(server.id)
                    );
                }
            }
            Ok(CoreCmd::SetChartText {
                market,
                need_filters,
            }) => {
                let selection_changed =
                    chart_text.market != market || chart_text.need_filters != need_filters;
                if selection_changed {
                    // One market is selected per core; clear the old store rows before its answer.
                    let _ = tx.send(FeedMsg::ChartText(Vec::new()));
                }
                if chart_text.wants(market, need_filters, std::time::Instant::now())
                    && !market_probes.chart_active()
                {
                    chart_text.send(client, server.id);
                }
            }
            Ok(CoreCmd::ChartAlertDelete { market, obj_uid }) => {
                if let Err(error) = client.chart_alerts().delete(market.clone(), obj_uid) {
                    log::warn!(
                        "core {} chart alert delete {market} uid={obj_uid} failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                } else {
                    log::info!(
                        "core {} chart alert delete {market} uid={obj_uid}",
                        crate::feed::core_label(server.id)
                    );
                }
            }
            // Order commands have different local visibility. Some edits of retained orders update
            // the local model synchronously, while new/join/split/close/sell commands are enqueued
            // without inserting their result locally. For flagged commands, `orders_mutated` asks
            // the feed loop for an immediate best-effort snapshot publish; that snapshot may still
            // precede an asynchronous mutation or omit a newly created row.
            Ok(CoreCmd::PlaceOrder {
                market,
                short,
                price,
                size,
                strategy_id,
                exit,
                planned_sell,
                sync_exit,
            }) => {
                client_settings_sequence.enqueue_order(ManualOrder {
                    market,
                    short,
                    price,
                    size,
                    strategy_id,
                    exit,
                    kind: ManualOrderKind::Immediate { planned_sell },
                    sync_exit,
                });
            }
            Ok(CoreCmd::PlacePendingOrder {
                market,
                short,
                trigger_price,
                size,
                strategy_id,
                exit,
                sync_exit,
            }) => {
                // Behind the SAME barrier as an immediate order: a bare pending is priced from the
                // core's own exit generation when it fires, so releasing it ahead of that generation
                // would create it under the TP/SL the trader just replaced.
                client_settings_sequence.enqueue_order(ManualOrder {
                    market,
                    short,
                    price: trigger_price,
                    size,
                    strategy_id,
                    exit,
                    kind: ManualOrderKind::Pending,
                    sync_exit,
                });
            }
            Ok(CoreCmd::MoveOrder { uid, new_price }) => {
                trade::move_order(client, server.id, uid, new_price);
                *orders_mutated = true;
            }
            Ok(CoreCmd::CancelOrder { uid }) => {
                trade::cancel_order(client, server.id, uid);
                *orders_mutated = true;
            }
            Ok(CoreCmd::ForceCancelOrder { uid }) => {
                trade::force_cancel_order(client, server.id, uid);
                *orders_mutated = true;
            }
            Ok(CoreCmd::SetOrderStop { uid, kind, on }) => {
                trade::set_order_stop(client, server.id, uid, kind, on, stop_moves);
                *orders_mutated = true;
            }
            Ok(CoreCmd::MoveOrderStopPrice { uid, kind, price }) => {
                trade::move_order_stop_price(client, server.id, uid, kind, price, stop_moves);
                *orders_mutated = true;
            }
            Ok(CoreCmd::UpdateOrderStopsForm { uid, form }) => {
                order_edit::update_order_stops_form(client, server.id, uid, form, stop_moves);
                *orders_mutated = true;
            }
            Ok(CoreCmd::SetReportRowsDeleted {
                epoch,
                ticket,
                awaited,
                deleted,
                ranges,
                singles,
            }) => {
                // Soft-delete/restore intent. The core commits it and echoes
                // `ReportEvent::RowsDeleted`, which flips the local `deleted` flag; nothing is
                // written locally here. Not an order mutation, so no snapshot is forced.
                match client
                    .reports()
                    .set_rows_deleted(epoch, deleted, &ranges, &singles)
                {
                    // Each batch carries this epoch; a core whose report database changed since
                    // answers `RowsChangeRejected`, surfaced to the user by the event loop.
                    Ok(batches) => {
                        report_tickets.sent(
                            ticket,
                            epoch,
                            awaited,
                            batches.iter().map(|b| b.request_uid),
                        );
                        log::info!(
                            "core {} set report rows deleted={deleted} epoch={epoch} -> {} батч(ей)",
                            crate::feed::core_label(server.id),
                            batches.len()
                        );
                    }
                    Err(error) => {
                        log::warn!(
                            "core {} set_rows_deleted failed: {error}",
                            crate::feed::core_label(server.id)
                        )
                    }
                }
            }
            Ok(CoreCmd::RequestReportTraces { report_uid }) => {
                // Not sent here: the loop's pacer sends it, ahead of the backfill, at the rate
                // the core is asked at for everything else. The answer is matched by `report_uid`
                // when `TraceReady`/`TraceFailed` arrives.
                trace_asks.push(report_uid);
            }
            Ok(CoreCmd::RequestOrderLines { market }) => {
                // The answer comes back as `Event::OrderLines` with this ticket's market; nothing
                // here waits for it.
                if let Err(error) = client.orders().request_lines(Some(&market)) {
                    log::warn!(
                        "core {} request_lines({market}) failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                }
            }
            Ok(CoreCmd::PanicSellMarket { market, on }) => {
                trade::panic_sell_market(client, server.id, market, on);
                *orders_mutated = true;
            }
            Ok(CoreCmd::TurnOrderPanicSell { uid, on }) => {
                trade::turn_order_panic_sell(client, server.id, uid, on);
                *orders_mutated = true;
            }
            Ok(CoreCmd::SetClickImmunity { target, on }) => {
                trade::set_click_immunity(client, server.id, target, on);
                *orders_mutated = true;
            }
            Ok(CoreCmd::MarketSellPosition { market }) => {
                trade::market_sell_position(client, server.id, market);
            }
            Ok(CoreCmd::LimitClosePosition { market }) => {
                trade::limit_close_position(client, server.id, market);
            }
            Ok(CoreCmd::MarketSellToken { market, qty, price }) => {
                trade::market_sell_token(client, server.id, market, qty, price);
            }
            Ok(CoreCmd::LimitSellToken { market, qty, price }) => {
                trade::limit_sell_token(client, server.id, market, qty, price);
            }
            Ok(CoreCmd::CancelMarketBuys { market }) => {
                trade::cancel_market_buys(client, server.id, &market);
            }
            Ok(CoreCmd::JoinSells { market, short }) => {
                trade::join_sells(client, server.id, market, short);
            }
            Ok(CoreCmd::SplitOrder { uid, parts }) => {
                trade::split_order(client, server.id, uid, parts);
            }
            Ok(CoreCmd::SplitOrderForMarket { market, parts }) => {
                trade::split_order_for_market(client, server.id, market, parts);
            }
            Ok(CoreCmd::ShiftOrdersPercent {
                market,
                sell,
                percent,
            }) => {
                trade::shift_orders_percent(client, server.id, market, sell, percent);
            }
            Ok(CoreCmd::MoveOrdersToPrice {
                market,
                price,
                moves,
                hedge_short,
            }) => {
                trade::move_orders_to_price(client, server.id, market, price, &moves, hedge_short);
            }
            Ok(CoreCmd::SellsToZone {
                market,
                min_price,
                max_price,
                short,
            }) => {
                trade::sells_to_zone(client, server.id, market, min_price, max_price, short);
            }
            Ok(CoreCmd::EditClientSettings(edit)) => {
                client_settings_sequence.enqueue_edit(edit);
            }
            Ok(CoreCmd::EditCoreConfig { config, touched }) => {
                shared_config_sequence.enqueue(config, touched);
            }
            Ok(CoreCmd::SetFavMarket { market, on }) => {
                shared_config_sequence.enqueue_fav_market(market, on);
            }
            Ok(CoreCmd::RefreshSharedConfig) => {
                if let Err(error) = client.settings().refresh_shared_config() {
                    log::warn!(
                        "core {} refresh shared config failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                }
            }
            Ok(CoreCmd::SyncGroupExit(exit)) => {
                client_settings_sequence.enqueue_group_exit(exit);
            }
            Ok(CoreCmd::SetHedgeMode(on)) => {
                // This performs a REAL exchange action through the Engine API. Ignore the ticket;
                // its outcome arrives as an `Event::EngineAction`, NOT as a HedgeModeUpdated —
                // only `refresh_hedge_mode` produces that one. The event loop therefore re-reads
                // the mode when the action reports success; see the `Event::EngineAction` arm.
                match client.account().set_hedge_mode(on) {
                    Ok(_ticket) => log::info!(
                        "core {} set hedge mode -> {on}",
                        crate::feed::core_label(server.id)
                    ),
                    Err(error) => {
                        log::warn!(
                            "core {} set hedge mode -> {on} failed: {error}",
                            crate::feed::core_label(server.id)
                        )
                    }
                }
            }
            Ok(CoreCmd::SetLeverage { market, leverage }) => {
                // This performs a REAL exchange action through the Engine API. Ignore the ticket;
                // the new leverage arrives in a market balance push (`leverage_x`) and updates
                // the leverage map in Assets.
                match client.account().set_leverage(&market, leverage) {
                    Ok(_ticket) => {
                        log::info!(
                            "core {} set leverage {market} -> {leverage}x",
                            crate::feed::core_label(server.id)
                        )
                    }
                    Err(error) => log::warn!(
                        "core {} set leverage {market} -> {leverage}x failed: {error}",
                        crate::feed::core_label(server.id)
                    ),
                }
            }
            Ok(CoreCmd::RestartNow) => {
                // Start or restart the runtime; the result reaches the store via RuntimeStateUpdated.
                if let Err(error) = client.settings().restart_now() {
                    log::warn!(
                        "core {} restart_now failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                } else {
                    log::info!(
                        "core {} restart_now sent",
                        crate::feed::core_label(server.id)
                    );
                }
            }
            Ok(CoreCmd::RestartProcess) => {
                // MoonBot 7.73 N10+: the UID is what the core's answer carries. Sent on the feed
                // channel before the answer can exist, so the store has the wait open by then.
                let sent = client
                    .settings()
                    .request_core_restart()
                    .map_err(|error| error.to_string());
                match &sent {
                    Ok(uid) => log::info!(
                        "core {} process restart sent, request {uid:016x}",
                        crate::feed::core_label(server.id)
                    ),
                    Err(error) => log::warn!(
                        "core {} process restart failed: {error}",
                        crate::feed::core_label(server.id)
                    ),
                }
                let _ = tx.send(FeedMsg::CoreRestartSent(sent));
            }
            Ok(CoreCmd::SetExtremeMemoryMode(on)) => {
                // MoonBot 7.73 N7+. The answer arrives as an `Event::EngineAction` the store
                // toasts; a success means the mode was saved and the restart accepted, and the
                // Ping reports the new mode only after the restart.
                match client.settings().set_extreme_memory_mode(on) {
                    Ok(_ticket) => log::info!(
                        "core {} set extreme memory mode -> {on}",
                        crate::feed::core_label(server.id)
                    ),
                    Err(error) => {
                        log::warn!(
                            "core {} set extreme memory mode -> {on} failed: {error}",
                            crate::feed::core_label(server.id)
                        );
                        // The confirmation has closed already: without this the press would
                        // look accepted while nothing left.
                        let _ = tx.send(FeedMsg::EngineActions(vec![
                            crate::feed::EngineActionResult::not_sent(
                                crate::feed::EngineActionKind::ExtremeMemoryMode { on },
                                error.to_string(),
                            ),
                        ]));
                    }
                }
            }
            Ok(CoreCmd::ChangeConnectionKey {
                current,
                replacement,
            }) => {
                // Neither result is reported back: the sender reads the outcome from the connection,
                // which a core that takes the key drops. The error names no key.
                match client
                    .settings()
                    .request_key_change(current.expose(), replacement.expose())
                {
                    Ok(()) => log::info!(
                        "core {} connection key change requested",
                        crate::feed::core_label(server.id)
                    ),
                    Err(error) => log::warn!(
                        "core {} connection key change not sent: {error}",
                        crate::feed::core_label(server.id)
                    ),
                }
            }
            Ok(CoreCmd::MoonStreamer(cmd)) => {
                moon_streamer::send(client, crate::feed::core_label(server.id), cmd, tx);
            }
            Ok(CoreCmd::SetSpotCurrency(name)) => {
                // MoonBot 7.73 N11. Resolved here, against the answer this client holds now: the
                // list the header showed may predate a handshake that has since replaced it.
                let offered = client.snapshot().and_then(|snap| {
                    crate::venue::market::offered_spot_currency(snap.server_info(), &name)
                });
                let sent = match offered {
                    Some(currency) => client
                        .settings()
                        .set_spot_currency(currency)
                        .map(|_ticket| ())
                        .map_err(|error| error.to_string()),
                    None => Err(format!("the core does not offer {name}")),
                };
                match sent {
                    Ok(()) => log::info!(
                        "core {} set quote currency -> {name}",
                        crate::feed::core_label(server.id)
                    ),
                    Err(error) => {
                        log::warn!(
                            "core {} set quote currency -> {name} failed: {error}",
                            crate::feed::core_label(server.id)
                        );
                        // The confirmation has closed already: without this the pick would look
                        // accepted while nothing left.
                        let _ = tx.send(FeedMsg::EngineActions(vec![
                            crate::feed::EngineActionResult::not_sent(
                                crate::feed::EngineActionKind::SpotCurrency { currency: name },
                                error,
                            ),
                        ]));
                    }
                }
            }
            Ok(CoreCmd::SwitchDex(name)) => {
                // Resolved here, against the answer this client holds now, like the currency
                // switch: the list the header showed may predate a handshake that replaced it, and
                // the core ignores a name it does not list without a word.
                let listed = client.snapshot().is_some_and(|snap| {
                    matches!(
                        crate::venue::market::CoreMarket::from_handshake(snap.server_info()),
                        Some(crate::venue::market::CoreMarket::Deployer(_))
                    ) && snap.auth_info().is_some_and(|auth| {
                        auth.known_dexes
                            .iter()
                            .any(|dex| dex.name.eq_ignore_ascii_case(&name))
                    })
                });
                let sent = if listed {
                    client
                        .settings()
                        .switch_dex(name.clone())
                        .map_err(|error| error.to_string())
                } else {
                    Err(format!("the core does not list deployer {name:?}"))
                };
                match sent {
                    Ok(()) => {
                        log::info!(
                            "core {} switch deployer -> {name:?}",
                            crate::feed::core_label(server.id)
                        );
                        let _ = tx.send(FeedMsg::DexSwitchSent(name));
                    }
                    Err(error) => {
                        log::warn!(
                            "core {} switch deployer -> {name:?} failed: {error}",
                            crate::feed::core_label(server.id)
                        );
                        // The confirmation has closed already: without this the pick would look
                        // accepted while nothing left.
                        let _ = tx.send(FeedMsg::EngineActions(vec![
                            crate::feed::EngineActionResult::not_sent(
                                crate::feed::EngineActionKind::DexSwitch { deployer: name },
                                error,
                            ),
                        ]));
                    }
                }
            }
            Ok(CoreCmd::UpdateVersion {
                target,
                addressed: true,
            }) => {
                // MoonBot 7.73 N6+: only this core, and the returned UID is what the answer and
                // the reported stages carry. On the feed channel before either can exist.
                let (name, is_release) = match target {
                    UpdateTarget::Release | UpdateTarget::ReleaseVersion(_) => {
                        (String::new(), true)
                    }
                    UpdateTarget::Named(n) => (n, false),
                };
                let sent = client
                    .settings()
                    .request_core_update(name, is_release)
                    .map_err(|error| error.to_string());
                match &sent {
                    Ok(uid) => log::info!(
                        "core {} addressed update sent, request {uid:016x}",
                        crate::feed::core_label(server.id)
                    ),
                    Err(error) => log::warn!(
                        "core {} addressed update failed: {error}",
                        crate::feed::core_label(server.id)
                    ),
                }
                let _ = tx.send(FeedMsg::CoreUpdateSent(sent));
            }
            Ok(CoreCmd::UpdateVersion {
                target,
                addressed: false,
            }) => {
                // Fire-and-forget: no ack, and MoonProto expects the link to drop. Completion is
                // observed only as a version change through the store; see `CoreCmd::UpdateVersion`.
                let result = match target {
                    UpdateTarget::Release | UpdateTarget::ReleaseVersion(_) => {
                        client.settings().request_release_update()
                    }
                    UpdateTarget::Named(n) => client.settings().request_version_update(n),
                };
                if let Err(error) = result {
                    log::warn!(
                        "core {} update_version failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                } else {
                    log::info!(
                        "core {} update_version sent",
                        crate::feed::core_label(server.id)
                    );
                }
            }
            Ok(CoreCmd::CheckTestBuild) => {
                // Queued, not answered: the state it starts arrives as `TestUpdateChanged`. Sent
                // only to a core this client holds a discovery state of, which is how a core says
                // it knows the request at all.
                let knows = client
                    .snapshot()
                    .is_some_and(|snap| snap.settings().test_update.is_some());
                let sent = if knows {
                    client
                        .settings()
                        .check_test_update()
                        .map_err(|error| error.to_string())
                } else {
                    Err("the core reported no test-build state (needs MoonBot 7.73 N8)".into())
                };
                match sent {
                    Ok(()) => log::info!(
                        "core {} test build check requested",
                        crate::feed::core_label(server.id)
                    ),
                    Err(error) => log::warn!(
                        "core {} test build check not sent: {error}",
                        crate::feed::core_label(server.id)
                    ),
                }
            }
            Ok(CoreCmd::TestProblem { text }) => {
                // The reply is a diagnostic row arriving through the normal problems events, not a
                // response to this call — the library promises no request-specific answer. So the
                // log names only that it was sent, and the panel is where success is read.
                if let Err(error) = client.settings().test_problem(text.as_str()) {
                    log::warn!(
                        "core {} test_problem failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                } else {
                    log::info!(
                        "core {} test_problem sent: {text:?}",
                        crate::feed::core_label(server.id)
                    );
                }
            }
            Ok(CoreCmd::ClearProblems) => {
                // Logged at WARN even when it succeeds, unlike its neighbours: this drops confirmed
                // findings for every terminal watching the core and they cannot be restored, so the
                // log has to carry a trace of who asked for it.
                match client.settings().clear_problems() {
                    Err(error) => log::warn!(
                        "core {} clear_problems failed: {error}",
                        crate::feed::core_label(server.id)
                    ),
                    Ok(()) => log::warn!(
                        "core {} clear_problems sent — every confirmed diagnostic on this core is \
                         dropped for all terminals",
                        crate::feed::core_label(server.id)
                    ),
                }
            }
            Ok(CoreCmd::RefreshProblems) => {
                // Deliberately sends NOTHING: see `CoreCmd::RefreshProblems` for why no request
                // exists. The flag makes the live loop republish from the retained snapshot once
                // this batch is drained.
                *problems_relist = true;
                log::debug!(
                    "core {} problems re-read requested",
                    crate::feed::core_label(server.id)
                );
            }
            Ok(CoreCmd::Telegram(cmd)) => {
                // An outgoing-bot or channel action reports its request id, as an observer one does.
                if let Some(msg) = telegram::handle(client, server.id, cmd) {
                    let _ = tx.send(msg);
                }
            }
            Ok(CoreCmd::Watchdog(cmd)) => {
                // Sent on the feed channel the moment the request is queued: its acknowledgement
                // cannot exist before that, and travels the same channel later, so the store
                // always learns the request id ahead of the answer.
                if let Some(msg) = super::watchdog::handle(client, server.id, cmd) {
                    let _ = tx.send(msg);
                }
            }
            Ok(CoreCmd::LinuxUpdate { action, revision }) => {
                // On the feed channel before the answer can exist, as an observer request is.
                let msg = super::linux_update::handle(client, server.id, action, revision);
                let _ = tx.send(msg);
            }
            Ok(CoreCmd::SetAutoDetect(on)) => {
                // Passive mode off/on; the new value reaches the store via RuntimeStateUpdated,
                // the same command that carries `is_started`.
                if let Err(error) = client.settings().set_auto_detect_active(on) {
                    log::warn!(
                        "core {} set_auto_detect_active({on}) failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                } else {
                    log::info!(
                        "core {} set_auto_detect_active({on}) sent",
                        crate::feed::core_label(server.id)
                    );
                }
            }
            Ok(CoreCmd::ResetProfit(kind)) => {
                let proto_kind = match kind {
                    crate::feed::ResetProfitKind::Session => {
                        moonproto::ResetProfitKind::CurrentProfit
                    }
                    crate::feed::ResetProfitKind::All => moonproto::ResetProfitKind::AllProfit,
                };
                if let Err(error) = client.settings().reset_profit(proto_kind) {
                    log::warn!(
                        "core {} reset_profit({kind:?}) failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                } else {
                    log::info!(
                        "core {} reset_profit({kind:?}) sent",
                        crate::feed::core_label(server.id)
                    );
                }
            }
            Ok(CoreCmd::ResetMarketSession { market }) => {
                // An empty name is "all markets" on the wire; one coin's reset must never widen.
                if market.trim().is_empty() {
                    log::warn!(
                        "core {} reset_sessions dropped: no market named",
                        crate::feed::core_label(server.id)
                    );
                } else if let Err(error) = client.settings().reset_sessions(Some(&market), false) {
                    log::warn!(
                        "core {} reset_sessions({market}) failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                } else {
                    log::info!(
                        "core {} reset_sessions({market}) sent",
                        crate::feed::core_label(server.id)
                    );
                }
            }
            Ok(CoreCmd::ManageTriggers { arm, keys, coins }) => {
                let label = crate::feed::core_label(server.id);
                let what = if arm { "set" } else { "clear" };
                let in_range = |k: &u16| {
                    (crate::feed::trigger_keys::KEY_MIN..=crate::feed::trigger_keys::KEY_MAX)
                        .contains(k)
                };
                if keys.is_empty() || !keys.iter().all(in_range) {
                    log::warn!("core {label} {what}_triggers dropped: keys {keys:?} invalid");
                } else if matches!(&coins, crate::feed::TriggerCoins::Named(names) if names.is_empty())
                {
                    // An empty list is never "every coin": that takes TriggerCoins::All.
                    log::warn!("core {label} {what}_triggers dropped: no coin named");
                } else {
                    let settings = client.settings();
                    let result = match (&coins, arm) {
                        (crate::feed::TriggerCoins::All, true) => {
                            settings.set_triggers_for_all(&keys)
                        }
                        (crate::feed::TriggerCoins::All, false) => {
                            settings.clear_triggers_for_all(&keys)
                        }
                        (crate::feed::TriggerCoins::Named(names), true) => {
                            settings.set_triggers_for_markets(names, &keys)
                        }
                        (crate::feed::TriggerCoins::Named(names), false) => {
                            settings.clear_triggers_for_markets(names, &keys)
                        }
                    };
                    match result {
                        // Queued to the client's runtime; the core sends no answer either way.
                        Ok(()) => {
                            log::info!("core {label} {what}_triggers({keys:?}, {coins:?}) queued")
                        }
                        Err(error) => {
                            log::warn!(
                                "core {label} {what}_triggers({keys:?}, {coins:?}) failed: {error}"
                            );
                            // The popup has closed on "sent" already: without this a coin the
                            // core does not list, or a catalog not yet synchronized, would look
                            // armed while nothing left.
                            let _ = tx.send(FeedMsg::EngineActions(vec![
                                crate::feed::EngineActionResult::not_sent(
                                    crate::feed::EngineActionKind::TriggerKeys { arm, keys },
                                    error.to_string(),
                                ),
                            ]));
                        }
                    }
                }
            }
            Ok(CoreCmd::CancelAllOrders) => {
                // This performs a REAL exchange action. Ignore the ticket; the result arrives in
                // an order snapshot.
                match client.account().cancel_all_orders() {
                    Ok(_ticket) => log::info!(
                        "core {} cancel_all_orders sent",
                        crate::feed::core_label(server.id)
                    ),
                    Err(error) => {
                        log::warn!(
                            "core {} cancel_all_orders failed: {error}",
                            crate::feed::core_label(server.id)
                        )
                    }
                }
            }
            Ok(CoreCmd::CancelAllExchangeBuys) => {
                // No `orders_mutated`: nothing local changes, the core's order updates do.
                trade::cancel_all_exchange_buys(client, server.id);
            }
            Ok(CoreCmd::SetBlacklist { on, text }) => {
                client_settings_sequence.enqueue_blacklist(on, text);
            }
            Ok(CoreCmd::SetTempBlacklist { adds, removes }) => {
                client_settings_sequence.enqueue_temp_blacklist(adds, removes);
            }
            Ok(CoreCmd::SetDeltasByTrades(on)) => {
                if let Err(error) = client.streams().set_deltas_by_trades(on) {
                    log::warn!(
                        "core {} set deltas by trades failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                }
            }
            Ok(CoreCmd::SetExcludeBlacklistedDelta(on)) => {
                if let Err(error) = client
                    .settings()
                    .set_exclude_blacklisted_markets_from_exchange_delta(on)
                {
                    log::warn!(
                        "core {} set exclude blacklisted delta failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                }
            }
            Err(TryRecvError::Empty) => {
                apply_latest_market_role(
                    latest_market_role,
                    market_role,
                    force_market_sample,
                    client,
                    server.id,
                );
                if !market_probes.chart_active() && chart_text.due(std::time::Instant::now()) {
                    chart_text.send(client, server.id);
                }
                *orders_mutated |= client_settings_sequence.drive(client, server.id);
                // Held back while a compact settings write is unechoed: a full-config packet
                // built on the stale retained snapshot would revert it. See
                // `ClientSettingsSequence::is_idle`.
                if client_settings_sequence.is_idle() || shared_config_sequence.automation_pending()
                {
                    shared_config_sequence.drive(client, server.id, core_config_events);
                } else {
                    shared_config_sequence.note_gated(server.id);
                }
                return CommandDrain::QueueEmpty;
            }
            Err(TryRecvError::Disconnected) => {
                let _ = client.disconnect();
                return CommandDrain::Disconnected;
            }
        }
        drained += 1;
        if drained >= MAX_COMMANDS_PER_DRAIN {
            apply_latest_market_role(
                latest_market_role,
                market_role,
                force_market_sample,
                client,
                server.id,
            );
            *orders_mutated |= client_settings_sequence.drive(client, server.id);
            if client_settings_sequence.is_idle() || shared_config_sequence.automation_pending() {
                shared_config_sequence.drive(client, server.id, core_config_events);
            } else {
                shared_config_sequence.note_gated(server.id);
            }
            return CommandDrain::BudgetExhausted;
        }
    }
}
