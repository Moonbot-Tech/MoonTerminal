//! Strategy insertion plans and placement guards for queued submissions.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use moonproto::StrategySnapshot;

use crate::{order::resequence, view::StrategyView};

/// Resolve a spec's placement anchor for the core it is actually being applied to.
///
/// A foreign ID can belong to an unrelated strategy on this core. Such a match must append
/// rather than place the copy beside the wrong row.
pub fn anchor_on_core(insert_after: Option<(u64, u64)>, core: u64) -> Option<u64> {
    insert_after
        .filter(|(anchor_core, _)| *anchor_core == core)
        .map(|(_, id)| id)
}

/// One slot of the core's strategy list while a create batch is being applied.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    /// A strategy the core already has, identified by its id.
    Existing(u64),
    /// A strategy this batch adds, carrying the id it asked to sit after.
    Added(Option<u64>),
}

/// Plans where each new strategy lands in the core's list, honouring "put it after this one".
///
/// Resolved against a MIRROR of the list as it will look while the batch is applied, not against
/// one snapshot of the ids: every insertion shifts everything after it, so a batch with two
/// different anchors resolved from stale indexes drops the later one in front of its own anchor.
/// Specs sharing an anchor keep the order they were given, each landing after the sibling placed
/// before it rather than reversing the batch.
///
/// An anchor this core does not have — a stale id or a cross-core paste — appends, preserving the
/// safe fallback for callers without a valid placement request.
///
/// Args:
///     ids: Strategy ids currently in the core's list, in list order.
///     anchors: Per-spec `insert_after`, in the order the specs will be inserted.
///
/// Returns:
///     One index per spec, to be used with `Vec::insert` in that same order.
pub fn plan_insert_positions(ids: &[u64], anchors: &[Option<u64>]) -> Vec<usize> {
    let mut live: Vec<Slot> = ids.iter().map(|id| Slot::Existing(*id)).collect();
    let mut out = Vec::with_capacity(anchors.len());
    for anchor in anchors.iter().copied() {
        let at = match anchor.and_then(|a| live.iter().position(|s| *s == Slot::Existing(a))) {
            Some(pos) => {
                let mut at = pos + 1;
                while live.get(at) == Some(&Slot::Added(anchor)) {
                    at += 1;
                }
                at
            }
            None => live.len(),
        };
        live.insert(at, Slot::Added(anchor));
        out.push(at);
    }
    out
}

/// Compare complete strategy placements without depending on snapshot list order.
///
/// Args:
///     current: Placements in the feed thread's latest MoonProto snapshot.
///     expected: Placements captured by the caller before a conditional destructive command.
///
/// Returns:
///     `true` only when both snapshots contain the same strategy ids at the same raw paths.
pub fn strategy_placements_unchanged(
    mut current: Vec<(u64, String)>,
    mut expected: Vec<(u64, String)>,
) -> bool {
    current.sort_unstable();
    expected.sort_unstable();
    current == expected
}

/// Tracks placements and reserves newly queued IDs and names for one destination connection.
///
/// `MoonClient::snapshot()` changes only when that runtime later handles the queued batch. A guard
/// that reads only the public snapshot can therefore miss an earlier create or move from this same
/// feed thread. Pass the same guard to copy, create, restore and other mutations on a destination.
/// Start with a fresh guard when the destination connection is replaced.
/// A create stays reserved until confirmation, runtime removal, or 45 seconds after submission.
/// A newer full list alone only retires the ordering shadow.
#[derive(Default)]
pub struct PlacementGuard {
    queued_sync: Option<Vec<(u64, String)>>,
    queued_order: Option<QueuedOrder>,
    queued_folders: Option<QueuedFolders>,
    queued_creates: Vec<QueuedCreate>,
    reserved_strategy_ids: HashSet<u64>,
}

/// Maximum time to replay a reserved row without confirmation or an authoritative replacement.
const CREATE_RESERVATION_TTL: Duration = Duration::from_secs(45);

/// A locally queued row and the cutoff for carrying it into another full-list submission.
struct QueuedCreate {
    row: StrategySnapshot,
    submitted_at: Instant,
    seen_open: bool,
}

/// The folder tree the last accepted folder edit carried, and the confirmed tree it was built on.
///
/// The same shape as [`QueuedOrder`] and for the same reason: `folder_paths()` is what the CORE has
/// confirmed, and between an edit and its echo a second edit built on that list would drop the
/// first. The version is the folder tree's own — moonproto advances it only when the core publishes
/// one — so once it moves, the core has spoken and this is retired.
struct QueuedFolders {
    /// Paths in the tree last sent.
    paths: Vec<String>,
    /// `StratsState::folders_last_modified` at that moment.
    base_modified: i64,
}

/// The strategy sequence the last accepted sync carried, and the confirmed order it was built on.
///
/// MoonProto changes the confirmed order on the core's own Full echo. Apply the queued sequence
/// to each outgoing list until then so an intervening edit cannot send back the previous order.
struct QueuedOrder {
    /// Strategy ids in the order last sent.
    ids: Vec<u64>,
    /// `StratsState::last_modified` at that moment: the version moonproto advances ONLY in
    /// `apply_server_order` — that is, only when the core publishes a full snapshot. Once it moves,
    /// the core has ruled, whether it accepted this order or overruled it, and re-asserting ours
    /// past that point would be an argument with no end.
    ///
    /// KNOWN LIMIT: that version belongs to the snapshot, not to the order, and moonproto exposes
    /// no order-specific one. So an unrelated full snapshot racing the send retires the sequence
    /// before the core has applied it, and the reorder is lost — the window goes on drawing it
    /// until its own confirmation window closes. The alternative, ignoring the version, is the
    /// endless argument above.
    base_modified: u64,
}

impl PlacementGuard {
    /// Create an empty guard before the feed thread has queued any full-list synchronization.
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep IDs already observed on this destination, including IDs retained in local history.
    pub fn reserve_strategy_ids(&mut self, ids: impl IntoIterator<Item = u64>) {
        self.reserved_strategy_ids.extend(ids);
    }

    /// IDs that a fresh strategy must avoid even if no corresponding row is currently live.
    pub fn reserved_strategy_ids(&self) -> &HashSet<u64> {
        &self.reserved_strategy_ids
    }

    /// Carry unpublished creates once, preferring confirmed rows and runtime-owned edits.
    pub(crate) fn replay_creates(
        &mut self,
        view: StrategyView<'_>,
        full: &mut Vec<StrategySnapshot>,
    ) {
        if self.queued_creates.is_empty() {
            return;
        }
        let now = Instant::now();
        let confirmed: HashSet<_> = view.confirmed().map(|row| row.strategy_id).collect();
        let open: HashSet<_> = view.open_edits().map(|(id, _, _)| id).collect();
        self.queued_creates.retain_mut(|pending| {
            let id = pending.row.strategy_id;
            if confirmed.contains(&id)
                || now.duration_since(pending.submitted_at) >= CREATE_RESERVATION_TTL
            {
                return false;
            }
            if open.contains(&id) {
                pending.seen_open = true;
                return true;
            }
            // An edit removed by the runtime must never be resubmitted.
            !pending.seen_open
        });
        let mut pending: HashMap<_, _> = self
            .queued_creates
            .iter()
            .filter(|create| !open.contains(&create.row.strategy_id))
            .map(|create| (create.row.strategy_id, &create.row))
            .collect();
        let mut next = 0;
        if let Some(order) = &self.queued_order {
            for id in &order.ids {
                if let Some(position) = full.iter().position(|row| row.strategy_id == *id) {
                    next = position + 1;
                } else if let Some(row) = pending.remove(id) {
                    full.insert(next, row.clone());
                    next += 1;
                }
            }
        }
        // The reservation outlives the optional queued sequence. Append the remaining rows
        // in reservation order without rearranging the core's published rows.
        full.extend(
            self.queued_creates
                .iter()
                .filter_map(|create| pending.remove(&create.row.strategy_id).cloned()),
        );
        if self.queued_order.is_none() {
            // The runtime's open-edit map has no within-batch order. Keep the known
            // submission order even after the full-list order shadow retires.
            let ranks: HashMap<_, _> = self
                .queued_creates
                .iter()
                .enumerate()
                .map(|(index, create)| (create.row.strategy_id, index))
                .collect();
            if ranks.len() > 1 {
                resequence(full, |row| ranks.get(&row.strategy_id).copied());
            }
        }
    }

    /// Refresh still-reserved rows and reserve any new IDs only after the wire accepted the batch.
    pub(crate) fn note_queued_creates(
        &mut self,
        rows: Vec<StrategySnapshot>,
        before: &HashSet<u64>,
    ) {
        let submitted_at = Instant::now();
        for row in rows {
            if let Some(pending) = self
                .queued_creates
                .iter_mut()
                .find(|pending| pending.row.strategy_id == row.strategy_id)
            {
                pending.row = row;
            } else if !before.contains(&row.strategy_id) {
                self.reserved_strategy_ids.insert(row.strategy_id);
                self.queued_creates.push(QueuedCreate {
                    row,
                    submitted_at,
                    seen_open: false,
                });
            }
        }
    }

    /// Identify rows that need to survive the gap between submission and runtime publication.
    pub(crate) fn pending_create(&self, id: u64) -> bool {
        self.queued_creates
            .iter()
            .any(|pending| pending.row.strategy_id == id)
    }

    /// The newest folder tree this terminal knows: the one it last sent, or the core's own.
    ///
    /// Args:
    ///     confirmed: The core's confirmed tree.
    ///     last_modified: That tree's version.
    ///
    /// Returns:
    ///     The base a folder edit must be applied to.
    pub fn folder_base(&mut self, confirmed: Vec<String>, last_modified: i64) -> Vec<String> {
        if self
            .queued_folders
            .as_ref()
            .is_some_and(|queued| queued.base_modified != last_modified)
        {
            self.queued_folders = None;
        }
        match &self.queued_folders {
            Some(queued) => queued.paths.clone(),
            None => confirmed,
        }
    }

    /// Remember a folder tree accepted by MoonProto's queue.
    pub fn note_queued_folders(&mut self, paths: Vec<String>, base_modified: i64) {
        self.queued_folders = Some(QueuedFolders {
            paths,
            base_modified,
        });
    }

    /// Remember what a full-list synchronization accepted by MoonProto's queue carried.
    ///
    /// Args:
    ///     placements: `(strategy id, raw folder path)` for every row in that list.
    ///     order: The same rows' ids, in the sequence they were sent.
    ///     base_modified: The confirmed order's version at the moment of sending.
    pub fn note_queued_sync(
        &mut self,
        placements: Vec<(u64, String)>,
        order: Vec<u64>,
        base_modified: u64,
    ) {
        self.queued_sync = Some(placements);
        self.queued_order = Some(QueuedOrder {
            ids: order,
            base_modified,
        });
    }

    /// The sequence still owed to the core, or `None` once the core has published its own.
    ///
    /// Args:
    ///     last_modified: The confirmed order's current version.
    ///
    /// Returns:
    ///     Ids in the order last sent, while that send is still the newest word on the subject.
    pub fn pending_order(&mut self, last_modified: u64) -> Option<&[u64]> {
        if self
            .queued_order
            .as_ref()
            .is_some_and(|queued| queued.base_modified != last_modified)
        {
            self.queued_order = None;
        }
        self.queued_order
            .as_ref()
            .map(|queued| queued.ids.as_slice())
    }

    /// Drop the queued sequence, once something has established that the core no longer owes it.
    pub fn retire_order(&mut self) {
        self.queued_order = None;
    }

    /// Stop owing the core the order and folder tree last sent, because its whole list has just
    /// been adopted in place of this client's.
    ///
    /// Their versions cannot say so: they move only when the core publishes a change, and a
    /// core that dropped a reorder without a word answers with the version it already had. Kept,
    /// the dropped order would go out again with the next edit. Creates stay reserved: one sent
    /// just before the answer may still be on its way, and a full-list edit must not omit it.
    pub fn core_list_adopted(&mut self) {
        self.queued_order = None;
        self.queued_folders = None;
    }

    /// Return whether live and still-pending placement views both match the caller's snapshot.
    ///
    /// Once the live snapshot catches up exactly, the redundant queued shadow is discarded. A
    /// later external mutation is then checked solely against the new live snapshot.
    pub fn allows_snapshot(
        &mut self,
        live: Option<Vec<(u64, String)>>,
        expected: Vec<(u64, String)>,
    ) -> bool {
        let Some(live) = live else {
            return false;
        };
        if self
            .queued_sync
            .as_ref()
            .is_some_and(|queued| strategy_placements_unchanged(live.clone(), queued.clone()))
        {
            self.queued_sync = None;
        }
        strategy_placements_unchanged(live, expected.clone())
            && self
                .queued_sync
                .as_ref()
                .is_none_or(|queued| strategy_placements_unchanged(queued.clone(), expected))
    }
}

/// Capture strategy IDs and raw paths for a placement guard.
pub fn snapshot_strategy_placements(rows: &[StrategySnapshot]) -> Vec<(u64, String)> {
    iter_strategy_placements(rows.iter())
}

/// Capture the placements of borrowed rows without collecting the rows themselves.
pub(crate) fn iter_strategy_placements<'a>(
    rows: impl Iterator<Item = &'a StrategySnapshot>,
) -> Vec<(u64, String)> {
    rows.map(|row| (row.strategy_id, row.path.to_string()))
        .collect()
}

#[cfg(test)]
mod tests;
