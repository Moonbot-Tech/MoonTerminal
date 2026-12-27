//! Edit versioned folder trees and relocate strategy rows.

use moonproto::MoonClientError;

use crate::{
    folders, order::regroup_moved, path::split_path, placement::PlacementGuard, wire::StrategyWire,
};

use super::{SyncOutcome, rebuild_sync};

/// Result of a standalone folder-tree edit.
#[derive(Debug)]
#[must_use]
pub enum FolderOutcome {
    StateUnavailable,
    Unversioned,
    InvalidPath,
    Submitted(usize),
    Rejected(MoonClientError),
}

/// Edit the newest known versioned tree and remember the result only when the wire accepts it.
pub fn folder_edit(
    wire: &impl StrategyWire,
    placements: &mut PlacementGuard,
    edit: impl FnOnce(&[String]) -> Vec<String>,
) -> FolderOutcome {
    let Some(planned) = wire.with_view(|strats| {
        let last_modified = strats.folders_last_modified();
        if last_modified == 0 {
            return Err(FolderOutcome::Unversioned);
        }
        let base =
            placements.folder_base(strats.folders().map(str::to_owned).collect(), last_modified);
        let desired = edit(&base);
        // MoonProto validates the current row paths alongside the new folder tree.
        let rows = strats.confirmed().map(|sc| sc.path.as_ref());
        if !folders::sendable(desired.iter().map(String::as_str).chain(rows)) {
            return Err(FolderOutcome::InvalidPath);
        }
        Ok((desired, last_modified))
    }) else {
        return FolderOutcome::StateUnavailable;
    };
    let (desired, last_modified) = match planned {
        Ok(tree) => tree,
        Err(outcome) => return outcome,
    };
    let count = desired.len();
    match wire.sync_local_folders(desired.clone()) {
        Ok(()) => {
            placements.note_queued_folders(desired, last_modified);
            FolderOutcome::Submitted(count)
        }
        Err(error) => FolderOutcome::Rejected(error),
    }
}

/// Add a path to the versioned folder tree.
pub fn add_folder(
    wire: &impl StrategyWire,
    placements: &mut PlacementGuard,
    path: &str,
) -> FolderOutcome {
    folder_edit(wire, placements, |base| folders::with_added(base, path))
}

/// Remove a path from the versioned folder tree.
pub fn remove_folder(
    wire: &impl StrategyWire,
    placements: &mut PlacementGuard,
    path: &str,
) -> FolderOutcome {
    folder_edit(wire, placements, |base| folders::without(base, path))
}

/// Row submission and any folder rebase omitted due to invalid paths.
#[derive(Debug)]
#[must_use]
pub struct MoveOutcome {
    pub sync: SyncOutcome,
    pub omitted_rebase: Option<(String, String)>,
}

/// Relocate snapshots and, when supported, rebase the folder tree in the same submission.
pub fn move_strategies(
    wire: &impl StrategyWire,
    strategy_placements: &mut PlacementGuard,
    now: u64,
    moves: &[(u64, String)],
    rebase: Option<(String, String)>,
) -> MoveOutcome {
    // The folder half, built HERE from the newest tree this terminal knows. Declined
    // whole — leaving the strategies to travel alone — when the result is something
    // MoonProto would refuse, because it validates the bundle as one: a tree it will
    // not take would otherwise turn a working rename into a refusal that moves nothing.
    let mut omitted_rebase = None;
    let planned = rebase.and_then(|(old_key, new_key)| {
        if split_path(&old_key) == split_path(&new_key) {
            return None;
        }
        wire.with_view(|strats| {
            let last_modified = strats.folders_last_modified();
            if last_modified == 0 {
                return None;
            }
            let base = strategy_placements
                .folder_base(strats.folders().map(str::to_owned).collect(), last_modified);
            let desired = folders::rebase(&base, &old_key, &new_key);
            // Every path the submission carries goes through the same validator as the
            // tree — the folders, the rows as they stand, and the paths this move is about
            // to give them, which is where a name the operator just typed shows up.
            let rows = strats.confirmed().map(|sc| sc.path.as_ref());
            let targets = moves.iter().map(|(_, path)| path.as_str());
            let sendable = folders::sendable(
                desired
                    .iter()
                    .map(String::as_str)
                    .chain(rows)
                    .chain(targets),
            );
            if !sendable {
                omitted_rebase = Some((old_key, new_key));
                return None;
            }
            Some((desired, last_modified))
        })
        .flatten()
    });
    let folders = planned.as_ref().map(|(desired, _)| desired.clone());
    // Rebuild reads the current rows separately from the versioned folder base.
    // Change `path` and increment `last_date` for the selected strategies in one sync.
    let sync = rebuild_sync(
        wire,
        strategy_placements,
        folders,
        false,
        |full, _schema| {
            let mut relocated: Vec<(u64, String)> = Vec::new();
            for sc in full.iter_mut() {
                if let Some((_, new_path)) = moves.iter().find(|(id, _)| *id == sc.strategy_id) {
                    if split_path(&sc.path) == split_path(new_path) {
                        continue;
                    }
                    relocated.push((sc.strategy_id, new_path.clone()));
                    sc.path = new_path.as_str().into();
                    sc.last_date = now.max(sc.last_date + 1);
                }
            }
            regroup_moved(full, &relocated);
            relocated.len()
        },
    );
    // Recorded only once the queue has taken it. A tree noted before the send would
    // become the base of the NEXT folder edit while the core never received it.
    if let (true, Some((desired, base))) = (sync.queued(), planned) {
        strategy_placements.note_queued_folders(desired, base);
    }
    MoveOutcome {
        sync,
        omitted_rebase,
    }
}
