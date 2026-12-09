//! Drains coordinator commands: `CoreCmd::SetMarket` carries the complete desired market role,
//! while strategy, trading, asset, and settings commands are deltas or actions.

use std::sync::mpsc::{Receiver, TryRecvError};

use moonproto::{MoonClient, StrategyKind, StrategySchema, StrategySnapshot};

use super::account_reconciliation::BALANCE_TRACE_LEVEL;
use super::client_settings::{ClientSettingsSequence, ManualOrder, ManualOrderKind};
use super::market_role::MarketRoleState;
use super::shared_config::SharedConfigSequence;
use super::telegram;
use crate::config::ServerConfig;
use crate::feed::assets::to_exchange_kind;
use crate::feed::strategies::{fields_from_text, fv_from_str, storable_edits, strat_kind_name};
use crate::feed::{
    CoreCmd, CoreConfigEditEvent, FeedMsg, FeedTx, LatestMarketRole, MarketRoleAssignment,
    NewStrategySpec, UpdateTarget, order_edit, trade,
};
use crate::util::now_unix_ms as now_ms;

mod automation;
mod chart_text;
mod local_edits;
mod moon_streamer;
mod placement;
pub(crate) mod wire;
use wire::{StrategyView, StrategyWire};

pub(in crate::feed) use chart_text::ChartTextWanted;
pub(super) use local_edits::LocalStratEdits;
use local_edits::signaltype_to_kind_ordinal;
pub(super) use placement::StrategyPlacementGuard;
pub(crate) use placement::revision_stamp;
#[cfg(test)]
use placement::strategy_placements_unchanged;
use placement::{anchor_on_core, plan_insert_positions};

#[cfg(test)]
mod golden;
#[cfg(test)]
mod recording;
#[cfg(test)]
mod tests;

/// Guard every single-strategy deletion against the latest core state before queueing it.
///
/// Args:
///     wire: Client strategy state and submission surface.
///     id: Strategy to delete.
///
/// Returns:
///     `Ok` once moonproto took the delete; otherwise why it did not leave, for the log and for
///     [`DeleteNotSent::report`].
fn delete_stopped_strategy(wire: &impl StrategyWire, id: u64) -> Result<(), DeleteNotSent> {
    let fail = |name: Option<String>, stop_first: bool, error: String| DeleteNotSent {
        name: name.unwrap_or_else(|| format!("strat {id}")),
        stop_first,
        error,
    };
    let Some(strats) = wire.view() else {
        return Err(fail(None, false, "no live strategy snapshot".into()));
    };
    // A strategy the core no longer lists also fails the guard below, but "stop it and uncheck
    // it" would be the wrong remedy for it: it is gone already, deleted elsewhere or twice.
    let row = strats.snapshot(id);
    let Some(name) = row.map(crate::feed::strategies::strat_display_name) else {
        return Err(fail(
            None,
            false,
            "the core no longer has this strategy".into(),
        ));
    };
    let name = Some(name);
    if let Err(error) = crate::automation::require_deletable(
        row,
        strats.active_strategy_ids.as_deref(),
        strats.strategies_running,
        id,
    ) {
        return Err(fail(name, true, error.to_string()));
    }
    wire.delete(id, "")
        .map_err(|error| fail(name, false, error.to_string()))?;
    Ok(())
}

/// A single-strategy deletion that never left for the core.
///
/// Reported as an Engine-action failure, so the user sees a toast: the dialog's own check ran
/// against an older snapshot, and without the report a strategy the core started in between
/// would simply stay in the tree with no word why, only a log line. Only the user's own
/// `CoreCmd::DeleteStrategy` reports it; the Analytics purge shows its own failure.
#[derive(Debug)]
struct DeleteNotSent {
    /// Display name of the strategy, or `strat <id>` when the snapshot had no row for it.
    name: String,
    /// Whether the stopped-and-unchecked guard refused it, rather than the send failing.
    stop_first: bool,
    /// Why, as the log states it.
    error: String,
}

impl std::fmt::Display for DeleteNotSent {
    /// The log text: the reason alone, since the caller's line already names the strategy id.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.error)
    }
}

/// Lets the station's MCP delete (`commands/automation.rs`) return it through `anyhow` as the
/// tool's error, where no toast belongs.
impl std::error::Error for DeleteNotSent {}

impl DeleteNotSent {
    /// Queue the failure for the UI's Engine-action toast.
    ///
    /// Args:
    ///     tx: Feed channel of the core that was asked to delete.
    fn report(self, tx: &FeedTx) {
        let _ = tx.send(FeedMsg::EngineActions(vec![
            crate::feed::EngineActionResult::not_sent(
                crate::feed::EngineActionKind::DeleteStrategy {
                    name: self.name,
                    stop_first: self.stop_first,
                },
                self.error,
            ),
        ]));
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

/// Start the outgoing full-list sync from CONFIRMED state with every still-open edit's
/// DESIRED snapshot laid back over it, and every still-open create/restore appended.
///
/// Since MoonProto 9c7b3d73 `stage_local_strategies_owned` no longer overwrites local state,
/// `strats.snapshots()` is strictly core-confirmed. This guards against TWO distinct failure
/// modes, and a reader who has only seen the first must not "simplify" the second step away:
///
/// - **Reverted field.** Rebuilding from confirmed state alone would re-send the PRE-EDIT value
///   for every strategy whose previous edit has not yet been echoed, silently reverting the
///   user's change on the wire.
/// - **Vanished create/restore.** A still-open create or restore has, by construction, no
///   confirmed counterpart yet — it exists only as an entry in `strategy_edits()` — so it is
///   absent from `strats.snapshots()` entirely. Omitting step 2 below would drop it from the
///   NEXT unrelated outgoing sync altogether, since `stage_local_snapshot_batch` rebuilds its
///   whole `strategy_edits` map from whatever list this sends: a strategy missing from that list
///   is not merely reverted, it stops existing.
///
/// Applies to a `Pending` edit and a `TimedOut` one alike, in both steps: a timeout is
/// explicitly not a rejection in the upstream contract (a late core echo still confirms), so
/// dropping a timed-out desired value here would convert a lost echo into a real revert or a
/// real disappearance.
///
/// Returns the list, and whether the queued order it was given has been satisfied and can be
/// retired.
///
/// Appended entries are sorted by `(submitted_at, strategy_id)` because `strategy_edits()` is a
/// `HashMap` iterator with no stable order — an unsorted append would make the outgoing list
/// order vary between runs.
///
/// One accepted side effect: re-staging resets `submitted_at` and `deadline` for every still-
/// open edit, so an unrelated edit EXTENDS another's 45 s confirmation window. It can only ever
/// extend, never cause a false `TimedOut`. It is not fixed here — the fix belongs upstream.
fn overlay_pending_edits(
    strats: &StrategyView,
    order: Option<&[u64]>,
) -> (Vec<StrategySnapshot>, bool) {
    let mut full: Vec<StrategySnapshot> = strats
        .confirmed
        .iter()
        .map(|confirmed| {
            strats
                .open_edits
                .get(&confirmed.strategy_id)
                .map_or(confirmed, |edit| &edit.desired)
                .clone()
        })
        .collect();

    let confirmed_ids: std::collections::HashSet<_> =
        strats.confirmed.iter().map(|row| row.strategy_id).collect();
    let mut unconfirmed: Vec<_> = strats
        .open_edits
        .iter()
        .filter(|(id, _)| !confirmed_ids.contains(id))
        .map(|(_, edit)| (edit.submitted_at, &edit.desired))
        .collect();
    unconfirmed.sort_by_key(|(submitted_at, snapshot)| (*submitted_at, snapshot.strategy_id));
    full.extend(
        unconfirmed
            .into_iter()
            .map(|(_, snapshot)| snapshot.clone()),
    );

    // The order this terminal last sent and the core has not answered yet. Without it every command
    // here would rebuild the list in the CONFIRMED order and quietly undo a reorder still in
    // flight — see [`QueuedOrder`].
    if let Some(order) = order {
        let ranks: std::collections::HashMap<u64, usize> = order
            .iter()
            .enumerate()
            .map(|(rank, id)| (*id, rank))
            .collect();
        if crate::feed::strategy_order::resequence(&mut full, |sc| {
            ranks.get(&sc.strategy_id).copied()
        }) == 0
        {
            // The confirmed list already holds this sequence, so there is nothing left to owe. The
            // second retirement rule, and the one that covers a core whose Full carries no order
            // version at all: `last_modified` then never moves, and the version test alone would
            // keep re-asserting a sequence the core had already applied.
            return (full, true);
        }
    }

    (full, false)
}

/// Apply one folder-tree edit and send it, choosing the base and refusing what cannot be sent.
///
/// The base is the newest tree this terminal knows: the one it last sent while the core has not
/// answered, otherwise the core's confirmed one. That is the whole reason folder edits arrive here
/// as intents — a tree assembled upstream is assembled from a snapshot that may already be stale,
/// and the wire form deletes every folder it omits.
///
/// Refuses to send a tree moonproto would reject rather than discovering it as an error: some real
/// MoonBot folder names cannot survive its validator at all (see [`crate::feed::CoreFolders`]), and
/// on such a core a submission would be refused whole.
///
/// Args:
///     wire: Client strategy state and submission surface.
///     server_id: Core id, for the log.
///     action: Log label.
///     strategy_placements: Guard holding the tree this terminal last sent.
///     edit: Rewrites the base into the desired tree.
///
/// Returns:
///     Nothing; every refusal is logged where it happens.
fn folder_edit(
    wire: &impl StrategyWire,
    server_id: u64,
    action: &str,
    subject: &str,
    strategy_placements: &mut StrategyPlacementGuard,
    edit: impl FnOnce(&[String]) -> Vec<String>,
) {
    let Some(strats) = wire.view() else {
        log::warn!(
            "core {} {action} folder {subject:?} skipped: strategy state is not ready",
            crate::feed::core_label(server_id)
        );
        return;
    };
    let last_modified = strats.folders_last_modified;
    if last_modified == 0 {
        log::info!(
            "core {} {action} folder {subject:?} skipped: this core keeps no folder tree",
            crate::feed::core_label(server_id)
        );
        return;
    }
    let base = strategy_placements.folder_base(strats.folders, last_modified);
    let desired = edit(&base);
    // Validated the way moonproto validates it: a folder submission carries the tree, and the
    // library checks every current strategy path alongside it.
    let rows = strats.confirmed.iter().map(|sc| sc.path.as_ref());
    if !crate::feed::folder_tree::sendable(desired.iter().map(String::as_str).chain(rows)) {
        log::warn!(
            "core {} {action} folder {subject:?} skipped: this core's tree holds a path              MoonProto refuses",
            crate::feed::core_label(server_id)
        );
        return;
    }
    let count = desired.len();
    match wire.sync_local_folders(desired.clone()) {
        Ok(()) => {
            strategy_placements.note_queued_folders(desired, last_modified);
            log::info!(
                "core {} {action} folder {subject:?}, {count} in the tree",
                crate::feed::core_label(server_id)
            );
        }
        Err(error) => log::warn!(
            "core {} {action} folder {subject:?} failed: {error}",
            crate::feed::core_label(server_id)
        ),
    }
}

/// Join every relocated row to the run its destination folder ALREADY occupies.
///
/// Called after a move has rewritten `path`, so a folder the operator dropped rows into stays one
/// contiguous group rather than two — the core asks for that (moonproto `docs/strats.md`, "Strategy
/// Order"), and the tree places a folder where its first strategy appears, so a row left at its old
/// index can drag a whole folder to a new place from a gesture that named neither.
///
/// Three rules keep it from moving anything it was not asked to:
///
///   * Only rows whose path actually CHANGED are considered. A drag that includes rows already in
///     the destination leaves those exactly where they are.
///   * The anchor is a row that was NOT part of this move. So a folder RENAME — where every row
///     carrying the new name is one of the renamed ones — relocates nothing at all, and neither
///     does a move into a folder that does not exist yet.
///   * Rows joining the same run are placed in the order they were given, one after another.
///
/// Built as one rebuilding pass rather than a sequence of `remove`/`insert` calls. That is not a
/// matter of cost: every removal shifts every later index, so a plan expressed in positions goes
/// stale the moment two destinations interleave — which `ops::move_folder` and `ops::rename_folder`
/// both produce — and the rows then land one slot early, splitting the very runs this repairs.
/// Positions here are only ever read from the ORIGINAL list, and each row is emitted exactly once.
///
/// Args:
///     full: The complete strategy set, already carrying the new paths.
///     relocated: `(strategy id, new folder path)` for the rows whose folder actually changed.
///
/// Returns:
///     Nothing; a row with no existing destination run to join is left untouched.
fn regroup_moved(full: &mut Vec<StrategySnapshot>, relocated: &[(u64, String)]) {
    let moved: std::collections::HashSet<u64> = relocated.iter().map(|(id, _)| *id).collect();
    let index_of: std::collections::HashMap<u64, usize> = full
        .iter()
        .enumerate()
        .map(|(at, sc)| (sc.strategy_id, at))
        .collect();

    // Per anchor row, the ids that follow it. The anchor is the LAST row of that destination this
    // move did not touch; without one there is no run to join and the row is left alone.
    let mut following: std::collections::HashMap<usize, Vec<u64>> =
        std::collections::HashMap::new();
    let mut joining: std::collections::HashSet<u64> = std::collections::HashSet::new();
    for (id, path) in relocated {
        if !index_of.contains_key(id) {
            continue;
        }
        let anchor = full
            .iter()
            .rposition(|sc| sc.path.as_ref() == path && !moved.contains(&sc.strategy_id));
        if let Some(anchor) = anchor {
            following.entry(anchor).or_default().push(*id);
            joining.insert(*id);
        }
    }
    if joining.is_empty() {
        return;
    }

    let mut slots: Vec<Option<StrategySnapshot>> =
        std::mem::take(full).into_iter().map(Some).collect();
    let mut rebuilt: Vec<StrategySnapshot> = Vec::with_capacity(slots.len());
    for at in 0..slots.len() {
        let Some(id) = slots[at].as_ref().map(|sc| sc.strategy_id) else {
            continue;
        };
        if joining.contains(&id) {
            // Emitted behind its anchor instead, wherever that sits.
            continue;
        }
        let Some(row) = slots[at].take() else {
            continue;
        };
        rebuilt.push(row);
        let Some(ids) = following.get(&at) else {
            continue;
        };
        for id in ids {
            if let Some(row) = index_of.get(id).and_then(|from| slots[*from].take()) {
                rebuilt.push(row);
            }
        }
    }
    *full = rebuilt;
}

/// Shared strategy-sync path: load the COMPLETE current set, let `build` edit it (patch fields,
/// change paths, or add entries), and send ONE `sync_local_strategies` plus a log entry if
/// anything changed. `build` returns the number of affected entries and increments `last_date`
/// (the Delphi rollback guard) on changed snapshots itself.
/// Returns whether the sync was actually ACCEPTED by the client queue: a caller that records the
/// change somewhere else — `local_strat_edits`, say — must not claim it happened when the send
/// failed or when `build` changed nothing.
/// `apply_to_orders` selects the one-shot flagged sync for field edits, which carry no folders.
#[must_use]
fn rebuild_sync(
    wire: &impl StrategyWire,
    server_id: u64,
    action: &str,
    strategy_placements: &mut StrategyPlacementGuard,
    folders: Option<Vec<String>>,
    apply_to_orders: bool,
    build: impl FnOnce(&mut Vec<StrategySnapshot>, Option<&StrategySchema>) -> usize,
) -> bool {
    if let Some(strats) = wire.view() {
        let schema = strats.schema.as_ref();
        // Read before the list is built: it is both the baseline the queued order is judged against
        // and the one recorded with the next send.
        let last_modified = strats.last_modified;
        let (mut full, order_satisfied) =
            overlay_pending_edits(&strats, strategy_placements.pending_order(last_modified));
        if order_satisfied {
            strategy_placements.retire_order();
        }
        let changed = build(&mut full, schema);
        // A folder tree is worth a snapshot on its own: a rename whose rows all vanished between
        // queueing and here still has to take the emptied folder with it.
        if changed > 0 || folders.is_some() {
            let placements = full
                .iter()
                .map(|strategy| (strategy.strategy_id, strategy.path.to_string()))
                .collect();
            let sequence: Vec<u64> = full.iter().map(|strategy| strategy.strategy_id).collect();
            // One snapshot for both when a folder tree comes along: the core applies the
            // strategy changes first and the newer tree second, which is what removes a folder the
            // strategies have just left. Sent as two commands they could arrive the other way
            // round, and the core would then refuse to drop a folder that still held rows.
            let queued = match folders {
                Some(paths) => wire.sync_local_strategies_with_folders(full, paths),
                None if apply_to_orders => wire.sync_local_strategies_and_apply_to_orders(full),
                None => wire.sync_local_strategies(full),
            };
            match queued {
                Ok(()) => {
                    strategy_placements.note_queued_sync(placements, sequence, last_modified);
                    log::info!(
                        "core {} {action} {changed} strategies",
                        crate::feed::core_label(server_id)
                    );
                    return true;
                }
                Err(error) => log::warn!(
                    "core {} {action} strategies failed: {error}",
                    crate::feed::core_label(server_id)
                ),
            }
        }
    }
    false
}

/// Strategy IDs paired with their field changes.
type StrategyFieldEdits = [(u64, Vec<(String, String)>)];

/// The historical identity and fields supplied by the restore command.
struct RestoreStrategy<'a> {
    id: u64,
    kind_ordinal: u8,
    folder_path: &'a str,
    fields: &'a [(String, String)],
}

/// Stage checkbox edits before sending their delta or the requested engine action.
fn handle_strategies_action(
    wire: &impl StrategyWire,
    server_id: u64,
    _strategy_placements: &mut StrategyPlacementGuard,
    _now: u64,
    checks: &[(u64, bool)],
    start_stop: Option<bool>,
) {
    // Start/Stop carries the pending checkbox edits in the same command.
    for (id, checked) in checks {
        if let Err(error) = wire.set_checked(*id, *checked) {
            log::warn!(
                "core {} set strategy {id} checked={checked} failed: {error}",
                crate::feed::core_label(server_id)
            );
        }
    }
    if start_stop.is_none() && !checks.is_empty() {
        if let Err(error) = wire.send_checked_delta() {
            log::warn!(
                "core {} send checked delta failed: {error}",
                crate::feed::core_label(server_id)
            );
        }
    }
    // With no engine action the checkbox sync above is sufficient.
    match start_stop {
        Some(true) => {
            if let Err(error) = wire.start() {
                log::warn!(
                    "core {} start strategies failed: {error}",
                    crate::feed::core_label(server_id)
                );
            }
        }
        Some(false) => {
            if let Err(error) = wire.stop() {
                log::warn!(
                    "core {} stop strategies failed: {error}",
                    crate::feed::core_label(server_id)
                );
            }
        }
        None => {}
    }
}

/// Patch both fields and the kind, and return the IDs accepted by the wire.
fn handle_edit_fields(
    wire: &impl StrategyWire,
    server_id: u64,
    strategy_placements: &mut StrategyPlacementGuard,
    now: u64,
    edits: &StrategyFieldEdits,
    apply_to_orders: bool,
) -> Vec<u64> {
    // Which strategies this command actually changed, filled inside the rebuild below.
    // Claiming an id as locally edited before knowing that would hand `strat_db` a
    // 30 s window in which a genuinely EXTERNAL change is stamped `origin = "local"`.
    let mut edited_ids: Vec<u64> = Vec::new();
    // `sync_local_strategies` SYNCHRONIZES THE ENTIRE local set (moonproto calls
    // replace_with_snapshots). Patch EVERY entry listed in `edits` in one pass and
    // issue one sync; separate commands for one core's strategies would overwrite
    // each other.
    let queued = rebuild_sync(
        wire,
        server_id,
        "edit",
        strategy_placements,
        // No folder tree: these edit rows, never the set of folders.
        None,
        apply_to_orders,
        |full, schema| {
            let mut edited = 0usize;
            for sc in full.iter_mut() {
                let Some((_, changes)) = edits.iter().find(|(id, _)| *id == sc.strategy_id) else {
                    continue;
                };
                let mut applied = 0usize;
                // Visibility follows the kind the strategy has once this edit lands.
                let kind = changes
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case("SignalType"))
                    .and_then(|(_, sig)| signaltype_to_kind_ordinal(schema, sig))
                    .map_or(sc.kind(), StrategyKind::from_ordinal);
                let (storable, dropped) = storable_edits(schema, kind, changes);
                if !dropped.is_empty() {
                    log::warn!(
                        "core {} edit strategy {}: not sent, the core's schema has no such field for this kind: {}",
                        crate::feed::core_label(server_id),
                        sc.strategy_id,
                        dropped.join(", ")
                    );
                }
                for (name, val) in storable {
                    let existing = sc.fields.get(&name).cloned();
                    let stype = schema.and_then(|s| s.field(&name)).map(|f| f.type_id);
                    let Some(value) = fv_from_str(existing.as_ref(), stype, val) else {
                        // Leave the field at its current value. Inserting a fallback
                        // here would send a number the user never typed, and the core
                        // would answer with its own default for it.
                        log::warn!(
                            "core {} edit strategy {}: field {name} kept, {val:?} is not a value of its type",
                            crate::feed::core_label(server_id),
                            sc.strategy_id
                        );
                        continue;
                    };
                    sc.fields.insert(name.as_str(), value);
                    applied += 1;
                }
                // Every field was rejected: this strategy is untouched, so it must not
                // claim a new `last_date` and must not make the batch look changed.
                if applied == 0 {
                    continue;
                }
                edited_ids.push(sc.strategy_id);
                // Changing SignalType changes the strategy kind. The snapshot stores the
                // kind in a separate `pub(crate)` byte rather than a field, so rebuild it
                // with the new `kind`; otherwise the tree's kind badge stays stale.
                if let Some((_, sig)) = changes
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case("SignalType"))
                {
                    if let Some(ord) = signaltype_to_kind_ordinal(schema, sig) {
                        if ord != sc.kind().ordinal() {
                            *sc = StrategySnapshot::new(
                                sc.strategy_id,
                                sc.strategy_ver,
                                sc.last_date,
                                sc.checked,
                                StrategyKind::from_ordinal(ord),
                                sc.path.clone(),
                                sc.fields.clone(),
                            );
                        }
                    }
                }
                // Deliberately not bumping `strategy_ver`: moonproto's `same_revision`
                // compares `last_date` AND `strategy_ver`. We send back the last
                // core-confirmed `strategy_ver` untouched, so if the core preserves it
                // the echo matches and the edit resolves to `Confirmed`. Bumping it
                // locally would be strictly worse — if the core does not preserve it,
                // the echo matches neither `same_revision` nor
                // `revision_strictly_dominates`, the edit resolves to nothing, and every
                // successful edit would sit `Pending` until it reported `TimedOut` at
                // 45 s. The Delphi rollback guard is `>=` on both fields, so bumping
                // `last_date` alone already wins it.
                sc.last_date = now.max(sc.last_date + 1);
                edited += 1;
            }
            edited
        },
    );
    if queued { edited_ids } else { Vec::new() }
}

/// Recheck that the strategy is stopped and unchecked before deleting it.
fn handle_delete(
    wire: &impl StrategyWire,
    _server_id: u64,
    _strategy_placements: &mut StrategyPlacementGuard,
    _now: u64,
    id: u64,
) -> Result<(), DeleteNotSent> {
    delete_stopped_strategy(wire, id)
}

/// Check both placement views before rechecking live strategy activity.
fn handle_delete_if_unchanged(
    wire: &impl StrategyWire,
    _server_id: u64,
    strategy_placements: &mut StrategyPlacementGuard,
    _now: u64,
    id: u64,
    expected_placements: Vec<(u64, String)>,
) -> Option<Result<(), DeleteNotSent>> {
    if strategy_placements.allows(wire, expected_placements) {
        Some(delete_stopped_strategy(wire, id))
    } else {
        None
    }
}

/// Queue a folder deletion using MoonProto's zero strategy ID.
fn handle_delete_folder(
    wire: &impl StrategyWire,
    _server_id: u64,
    _strategy_placements: &mut StrategyPlacementGuard,
    _now: u64,
    path: &str,
) -> Result<(), moonproto::MoonClientError> {
    // `TStratDelete(strategy_id=0, folder_path=path)` deletes an EMPTY folder; a
    // populated one is refused by the core with a log line and no reply event.
    wire.delete(0, path)
}

/// Queue a folder deletion only while both placement views match.
fn handle_delete_empty_folder(
    wire: &impl StrategyWire,
    _server_id: u64,
    strategy_placements: &mut StrategyPlacementGuard,
    _now: u64,
    path: &str,
    expected_placements: Vec<(u64, String)>,
) -> Option<Result<(), moonproto::MoonClientError>> {
    if strategy_placements.allows(wire, expected_placements) {
        // MoonProto has no atomic delete-if-empty precondition. An external client can
        // still change the folder after this check.
        Some(wire.delete(0, path))
    } else {
        None
    }
}

/// Place the new snapshots relative to anchors on the destination core.
fn handle_create(
    wire: &impl StrategyWire,
    server_id: u64,
    strategy_placements: &mut StrategyPlacementGuard,
    now: u64,
    specs: &[NewStrategySpec],
) {
    // Add new snapshots to the complete set. The id is max + 1 for the TARGET core,
    // which is safe for cross-core paste. Parse fields from strings according to the
    // schema type, as `fv_from_str` does for edits, with `existing=None`.
    //
    // The drain already marks wildcard local origin because these ids do not exist yet.
    let _ = rebuild_sync(
        wire,
        server_id,
        "create",
        strategy_placements,
        // No folder tree: these edit rows, never the set of folders.
        None,
        false,
        |full, schema| {
            let mut next_id = full.iter().map(|s| s.strategy_id).max().unwrap_or(0) + 1;
            let ver = revision_stamp(full);
            // Plan the whole batch before insertion because each insertion shifts every
            // later position; id assignment still scans the complete vector.
            let ids: Vec<u64> = full.iter().map(|s| s.strategy_id).collect();
            // The drain knows the destination core authoritatively, so it is the safe
            // boundary for rejecting a foreign placement anchor.
            let anchors: Vec<Option<u64>> = specs
                .iter()
                .map(|spec| anchor_on_core(spec.insert_after, server_id))
                .collect();
            let positions = plan_insert_positions(&ids, &anchors);
            // `next_id` is the next strategy id, not a loop index. The suggested zip
            // recomputes that start and is harder to see fail closed.
            #[allow(clippy::explicit_counter_loop)]
            for (spec, at) in specs.iter().zip(positions) {
                let id = next_id;
                next_id += 1;
                let fields = fields_from_text(
                    schema,
                    StrategyKind::from_ordinal(spec.kind_ordinal),
                    &spec.fields,
                    server_id,
                    &format!("create strategy {id}"),
                );
                full.insert(
                    at,
                    StrategySnapshot::new(
                        id,
                        ver,
                        now,
                        false,
                        StrategyKind::from_ordinal(spec.kind_ordinal),
                        spec.folder_path.clone(),
                        fields,
                    ),
                );
            }
            specs.len()
        },
    );
}

/// Restore a missing snapshot under its historical ID and keep it unchecked.
fn handle_restore(
    wire: &impl StrategyWire,
    server_id: u64,
    strategy_placements: &mut StrategyPlacementGuard,
    now: u64,
    restore: RestoreStrategy<'_>,
) -> bool {
    let RestoreStrategy {
        id,
        kind_ordinal,
        folder_path,
        fields,
    } = restore;
    rebuild_sync(
        wire,
        server_id,
        "restore",
        strategy_placements,
        // No folder tree: these edit rows, never the set of folders.
        None,
        false,
        |full, schema| {
            // It is already live (double-click in the menu or an echo), so do not duplicate it.
            if full.iter().any(|s| s.strategy_id == id) {
                return 0;
            }
            let f = fields_from_text(
                schema,
                StrategyKind::from_ordinal(kind_ordinal),
                fields,
                server_id,
                &format!("restore strategy {id}"),
            );
            full.push(StrategySnapshot::new(
                id,
                revision_stamp(full),
                now,
                false, // A restored strategy is always UNCHECKED and must be enabled deliberately.
                StrategyKind::from_ordinal(kind_ordinal),
                folder_path,
                f,
            ));
            1
        },
    )
}

/// Relocate snapshots and, when supported, rebase the folder tree in the same submission.
fn handle_move(
    wire: &impl StrategyWire,
    server_id: u64,
    strategy_placements: &mut StrategyPlacementGuard,
    now: u64,
    moves: &[(u64, String)],
    rebase: Option<(String, String)>,
) {
    // The folder half, built HERE from the newest tree this terminal knows. Declined
    // whole — leaving the strategies to travel alone — when the result is something
    // MoonProto would refuse, because it validates the bundle as one: a tree it will
    // not take would otherwise turn a working rename into a refusal that moves nothing.
    let planned = rebase.and_then(|(old_key, new_key)| {
        let strats = wire.view()?;
        let last_modified = strats.folders_last_modified;
        if last_modified == 0 {
            return None;
        }
        let base = strategy_placements.folder_base(strats.folders, last_modified);
        let desired = crate::feed::folder_tree::rebase(&base, &old_key, &new_key);
        // Every path the submission carries goes through the same validator as the
        // tree — the folders, the rows as they stand, and the paths this move is about
        // to give them, which is where a name the operator just typed shows up.
        let rows = strats.confirmed.iter().map(|sc| sc.path.as_ref());
        let targets = moves.iter().map(|(_, path)| path.as_str());
        let sendable = crate::feed::folder_tree::sendable(
            desired
                .iter()
                .map(String::as_str)
                .chain(rows)
                .chain(targets),
        );
        if !sendable {
            log::warn!(
                "core {} move {old_key:?} -> {new_key:?}: folder tree left out, a                              path MoonProto refuses",
                crate::feed::core_label(server_id)
            );
            return None;
        }
        Some((desired, last_modified))
    });
    let folders = planned.as_ref().map(|(desired, _)| desired.clone());
    // Change `path` and increment `last_date` for the selected strategies in one sync.
    let queued = rebuild_sync(
        wire,
        server_id,
        "move",
        strategy_placements,
        folders,
        false,
        |full, _schema| {
            let mut changed = 0usize;
            let mut relocated: Vec<(u64, String)> = Vec::new();
            for sc in full.iter_mut() {
                if let Some((_, new_path)) = moves.iter().find(|(id, _)| *id == sc.strategy_id) {
                    if sc.path.as_ref() != new_path.as_str() {
                        relocated.push((sc.strategy_id, new_path.clone()));
                    }
                    sc.path = new_path.as_str().into();
                    sc.last_date = now.max(sc.last_date + 1);
                    changed += 1;
                }
            }
            regroup_moved(full, &relocated);
            changed
        },
    );
    // Recorded only once the queue has taken it. A tree noted before the send would
    // become the base of the NEXT folder edit while the core never received it.
    if let (true, Some((desired, base))) = (queued, planned) {
        strategy_placements.note_queued_folders(desired, base);
    }
}

/// Add a path to the newest known versioned tree.
fn handle_add_folder(
    wire: &impl StrategyWire,
    server_id: u64,
    strategy_placements: &mut StrategyPlacementGuard,
    _now: u64,
    path: &str,
) {
    folder_edit(wire, server_id, "add", path, strategy_placements, |base| {
        crate::feed::folder_tree::with_added(base, path)
    });
}

/// Remove a path from the newest known versioned tree.
fn handle_remove_folder(
    wire: &impl StrategyWire,
    server_id: u64,
    strategy_placements: &mut StrategyPlacementGuard,
    _now: u64,
    path: &str,
) {
    folder_edit(
        wire,
        server_id,
        "remove",
        path,
        strategy_placements,
        |base| crate::feed::folder_tree::without(base, path),
    );
}

/// Send the new sequence without advancing per-strategy edit dates.
fn handle_reorder(
    wire: &impl StrategyWire,
    server_id: u64,
    strategy_placements: &mut StrategyPlacementGuard,
    _now: u64,
    order: &[u64],
) {
    // The new SEQUENCE is the whole edit: no field is patched and no `last_date` moves,
    // because moonproto versions strategy order separately from per-strategy edit
    // dates and reads the order off the row sequence of the Full snapshot this sends.
    let _ = rebuild_sync(
        wire,
        server_id,
        "reorder",
        strategy_placements,
        None,
        false,
        |full, _schema| {
            let ranks: std::collections::HashMap<u64, usize> = order
                .iter()
                .enumerate()
                .map(|(rank, id)| (*id, rank))
                .collect();
            // Counted against the list as this terminal last left it — `full`
            // arrives already carrying any order still owed to the core — so pressing
            // Down and then Up inside one round trip is seen for what it is: a real
            // change back, rather than a no-op against a confirmed order the core is
            // no longer holding.
            crate::feed::strategy_order::resequence(full, |sc| ranks.get(&sc.strategy_id).copied())
        },
    );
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
/// same as the events an event-batch-driven `SharedConfigSequence::drive` produces.
/// `strategy_runtime` is the station automation's proof that a strategy runtime packet arrived on
/// this connection; only a station `StrategyDelete` reads it, and no terminal command does.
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
    strategy_placements: &mut StrategyPlacementGuard,
    client_settings_sequence: &mut ClientSettingsSequence,
    shared_config_sequence: &mut SharedConfigSequence,
    core_config_events: &mut Vec<CoreConfigEditEvent>,
    chart_text: &mut ChartTextWanted,
    trace_asks: &mut Vec<i64>,
    ready_since: Option<std::time::Instant>,
    strategy_runtime: Option<&crate::automation::ConnectionOrigin>,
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
            if let Some(msg) = super::service::dropped(cmd, reason.text()) {
                let _ = tx.send(msg);
            }
        };
        match super::stale::recv_fresh(cmd_rx, ready_since, server.id, &mut on_drop) {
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
                        server.id,
                        &request,
                        strategy_runtime,
                        strategy_placements,
                        local_strat_edits,
                    )
                    .map_err(|e| e.to_string());
                    *orders_mutated |= result.is_ok();
                    let _ = request.reply.try_send(result);
                }
            }
            Ok(CoreCmd::SetMarket { .. }) => {}
            Ok(CoreCmd::StrategiesAction { checks, start_stop }) => {
                handle_strategies_action(
                    client,
                    server.id,
                    strategy_placements,
                    now_ms() as u64,
                    &checks,
                    start_stop,
                );
                log::info!(
                    "core {} strategies action: checks={} start_stop={:?}",
                    crate::feed::core_label(server.id),
                    checks.len(),
                    start_stop
                );
            }
            Ok(CoreCmd::EditStrategyFields {
                edits,
                apply_to_orders,
            }) => {
                for id in handle_edit_fields(
                    client,
                    server.id,
                    strategy_placements,
                    now_ms() as u64,
                    &edits,
                    apply_to_orders,
                ) {
                    local_strat_edits.mark(id);
                }
            }
            Ok(CoreCmd::DeleteStrategy { id }) => {
                match handle_delete(client, server.id, strategy_placements, now_ms() as u64, id) {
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
                }
            }
            Ok(CoreCmd::DeleteStrategyIfUnchanged {
                id,
                expected_placements,
            }) => {
                if let Some(result) = handle_delete_if_unchanged(
                    client,
                    server.id,
                    strategy_placements,
                    now_ms() as u64,
                    id,
                    expected_placements,
                ) {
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
                if let Err(error) = handle_delete_folder(
                    client,
                    server.id,
                    strategy_placements,
                    now_ms() as u64,
                    &path,
                ) {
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
                    server.id,
                    strategy_placements,
                    now_ms() as u64,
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
                // New ids are assigned inside `rebuild_sync` (max + 1), so mark an edit to any id.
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
                handle_add_folder(
                    client,
                    server.id,
                    strategy_placements,
                    now_ms() as u64,
                    &path,
                );
            }
            Ok(CoreCmd::RemoveFolder { path }) => {
                handle_remove_folder(
                    client,
                    server.id,
                    strategy_placements,
                    now_ms() as u64,
                    &path,
                );
            }
            Ok(CoreCmd::ReorderStrategies { order }) => {
                handle_reorder(
                    client,
                    server.id,
                    strategy_placements,
                    now_ms() as u64,
                    &order,
                );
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
                if chart_text.wants(market, need_filters, std::time::Instant::now()) {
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
                trade::set_order_stop(client, server.id, uid, kind, on);
                *orders_mutated = true;
            }
            Ok(CoreCmd::MoveOrderStopPrice { uid, kind, price }) => {
                trade::move_order_stop_price(client, server.id, uid, kind, price);
                *orders_mutated = true;
            }
            Ok(CoreCmd::UpdateOrderStopsForm { uid, form }) => {
                order_edit::update_order_stops_form(client, server.id, uid, form);
                *orders_mutated = true;
            }
            Ok(CoreCmd::SetReportRowsDeleted {
                deleted,
                ranges,
                singles,
            }) => {
                // Soft-delete/restore intent. The core commits it and echoes
                // `ReportEvent::RowsDeleted`, which flips the local `deleted` flag; nothing is
                // written locally here. Not an order mutation, so no snapshot is forced.
                match client
                    .reports()
                    .set_rows_deleted(deleted, &ranges, &singles)
                {
                    Ok(n) => log::info!(
                        "core {} set report rows deleted={deleted} -> {n} батч(ей)",
                        crate::feed::core_label(server.id)
                    ),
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
                if chart_text.due(std::time::Instant::now()) {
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
