//! Strategy mutation operations and the shared full-list submission path.

use std::collections::HashMap;

use moonproto::{MoonClientError, StrategySchema, StrategySnapshot};

use crate::{overlay::overlay_pending_edits, placement::PlacementGuard, wire::StrategyWire};

pub mod checked;
pub mod create;
pub mod delete;
pub mod edit;
pub mod folders;
pub mod reorder;

#[cfg(test)]
mod golden;

/// Result of building and optionally submitting one full strategy list.
#[derive(Debug, Default)]
#[must_use]
pub struct SyncOutcome {
    /// Number of rows changed by the operation.
    pub changed: usize,
    /// Queue result. Absent when the snapshot was unavailable or nothing needed sending.
    pub submission: Option<Result<(), MoonClientError>>,
}

impl SyncOutcome {
    /// Whether MoonProto accepted the batch into its queue.
    pub fn queued(&self) -> bool {
        matches!(self.submission, Some(Ok(())))
    }
}

/// Overlay pending changes, apply a mutation, and submit one complete list when needed.
///
/// `build` returns the number of affected rows and owns their per-row edit dates. Folders use
/// the same submission so the core applies the rows before it removes their former folders.
pub fn rebuild_sync(
    wire: &impl StrategyWire,
    strategy_placements: &mut PlacementGuard,
    folders: Option<Vec<String>>,
    apply_to_orders: bool,
    build: impl FnOnce(&mut Vec<StrategySnapshot>, Option<&StrategySchema>) -> usize,
) -> SyncOutcome {
    let Some((full, last_modified, changed, before)) = wire.with_view(|strats| {
        let last_modified = strats.last_modified();
        let (mut full, order_satisfied) =
            overlay_pending_edits(strats, strategy_placements.pending_order(last_modified));
        strategy_placements.replay_creates(strats, &mut full);
        if order_satisfied
            && !full
                .iter()
                .any(|row| strategy_placements.pending_create(row.strategy_id))
        {
            strategy_placements.retire_order();
        }
        let before: HashMap<_, _> = full
            .iter()
            .map(|row| (row.strategy_id, row.last_date))
            .collect();
        let changed = build(&mut full, strats.schema());
        (full, last_modified, changed, before)
    }) else {
        return SyncOutcome::default();
    };
    if changed == 0 && folders.is_none() {
        return SyncOutcome::default();
    }

    let mut sequence = Vec::with_capacity(full.len());
    let mut creates = Vec::new();
    let mut edits = Vec::new();
    for row in &full {
        let id = row.strategy_id;
        sequence.push(id);
        if let Some(&date) = before
            .get(&id)
            .filter(|_| !strategy_placements.pending_create(id))
        {
            if row.last_date > date {
                edits.push((id, row.last_edit_time().unix_millis()));
            }
        } else {
            creates.push(row.clone());
        }
    }
    let submission = match folders {
        Some(paths) => wire.sync_local_strategies_with_folders(full, paths),
        None if apply_to_orders => wire.sync_local_strategies_and_apply_to_orders(full),
        None => wire.sync_local_strategies(full),
    };
    if submission.is_ok() {
        strategy_placements.note_queued_rows(creates, edits);
        strategy_placements.note_queued_order(sequence, last_modified);
    }
    SyncOutcome {
        changed,
        submission: Some(submission),
    }
}
