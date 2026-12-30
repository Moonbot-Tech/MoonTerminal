//! Crash-recoverable joint persistence for Classic dock topology and detached-panel ownership.

use std::io::ErrorKind;
use std::path::Path;

use serde::{Deserialize, Serialize};

use moon_core::config::{is_sealed, paths, write_file_atomic};

use crate::persistence::dock_persist::{self, DockMap};
use crate::window::detached::{self, DetachedSpec};

#[cfg(test)]
mod tests;

/// Complete Classic window ownership snapshot staged before either public file changes.
#[derive(Deserialize, Serialize)]
struct WindowStateSnapshot {
    docks: DockMap,
    detached: Vec<DetachedSpec>,
}

/// Load a pending joint snapshot when present, otherwise load the two normal authorities.
///
/// A valid pending file means a prior process may have stopped between the two atomic replacements.
/// It is therefore authoritative for both maps and is replayed idempotently before window creation.
///
/// Returns:
///     Complete Classic dock and detached state from recovery or the normal files.
pub(crate) fn load_all() -> (DockMap, Vec<DetachedSpec>) {
    let pending = paths::window_state_pending_path();
    let Some(snapshot) = recover_pending(&pending, &paths::docks_path(), &paths::detached_path())
    else {
        return (dock_persist::load_all(), detached::load_all());
    };
    (snapshot.docks, detached::deduplicated(snapshot.detached))
}

/// Never let an older pending pair overwrite an acknowledged preset stage on the next boot.
pub(super) fn finish_previous() -> anyhow::Result<()> {
    let pending = paths::window_state_pending_path();
    if pending.try_exists()? {
        anyhow::ensure!(
            std::fs::symlink_metadata(&pending)?.is_file(),
            "not a Classic desktop marker"
        );
        if recover_pending(&pending, &paths::docks_path(), &paths::detached_path()).is_none() {
            // A malformed or unreadable older marker has no replayable snapshot. Preserve
            // each original, without moving a valid pair whose public files are merely busy.
            let mut aside = pending.with_extension("invalid");
            let mut suffix = 0u32;
            while aside.try_exists()? {
                suffix = suffix
                    .checked_add(1)
                    .ok_or_else(|| anyhow::anyhow!("too many pending snapshots"))?;
                aside = pending.with_extension(format!("invalid.{suffix}"));
            }
            std::fs::rename(&pending, &aside)?;
            log::warn!("set aside unreadable Classic desktop marker");
        }
        anyhow::ensure!(
            !pending.try_exists()?,
            "previous Classic desktop is still pending"
        );
    }
    Ok(())
}

/// Read, validate and finish the older two-file desktop if present.
fn recover_pending(
    pending_path: &Path,
    docks_path: &Path,
    detached_path: &Path,
) -> Option<WindowStateSnapshot> {
    let text = std::fs::read_to_string(pending_path).ok()?;
    let snapshot: WindowStateSnapshot = match serde_json::from_str(&text) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            log::warn!("window-state pending snapshot is invalid: {error}");
            return None;
        }
    };
    if !finish_snapshot(&snapshot, pending_path, docks_path, detached_path) {
        log::warn!("window-state recovery remains pending for the next flush or restart");
    }
    Some(snapshot)
}

/// Persist the two Classic ownership maps as one recoverable logical commit.
///
/// Args:
///     docks: Complete Classic dock topology and panel payload map.
///     detached_specs: Complete Classic detached-panel ownership list.
///
/// Returns:
///     `true` only when the journal, both public files, and journal removal all succeed.
pub(crate) fn save_all(docks: &DockMap, detached_specs: &[DetachedSpec]) -> bool {
    super::preset_commit::ready_for_write()
        && save_all_to_paths(
            docks,
            detached_specs,
            &paths::window_state_pending_path(),
            &paths::docks_path(),
            &paths::detached_path(),
        )
}

/// Write one pending snapshot, then finish both public file replacements.
///
/// Args:
///     docks: Complete Classic dock topology and panel payload map.
///     detached_specs: Complete Classic detached-panel ownership list.
///     pending_path: Journal destination written before either public authority.
///     docks_path: Public Classic dock-state destination.
///     detached_path: Public Classic detached-spec destination.
///
/// Returns:
///     `true` only when the journaled logical commit finishes completely.
fn save_all_to_paths(
    docks: &DockMap,
    detached_specs: &[DetachedSpec],
    pending_path: &Path,
    docks_path: &Path,
    detached_path: &Path,
) -> bool {
    // The journal replays both halves on startup. Never stage fallback
    // contents for a file whose original this process failed to read.
    if is_sealed(docks_path) || is_sealed(detached_path) {
        return false;
    }
    let snapshot = WindowStateSnapshot {
        docks: docks.clone(),
        detached: detached::deduplicated(detached_specs.to_vec()),
    };
    let text = match serde_json::to_string_pretty(&snapshot) {
        Ok(text) => text,
        Err(error) => {
            log::warn!("could not serialize window-state snapshot: {error}");
            return false;
        }
    };
    if let Err(error) = write_file_atomic(pending_path, text.as_bytes(), "window-state pending") {
        log::warn!("could not stage window-state snapshot: {error}");
        return false;
    }
    finish_snapshot(&snapshot, pending_path, docks_path, detached_path)
}

/// Replay one staged snapshot and remove its marker only after both public files succeed.
///
/// Args:
///     snapshot: Complete journaled Classic window-state authority.
///     pending_path: Journal marker removed after both public writes succeed.
///     docks_path: Public Classic dock-state destination.
///     detached_path: Public Classic detached-spec destination.
///
/// Returns:
///     `true` only when both public authorities match the snapshot and no marker remains.
fn finish_snapshot(
    snapshot: &WindowStateSnapshot,
    pending_path: &Path,
    docks_path: &Path,
    detached_path: &Path,
) -> bool {
    if !dock_persist::save_all_to_path(&snapshot.docks, docks_path)
        || !detached::save_all_to_path(&snapshot.detached, detached_path)
    {
        return false;
    }
    match std::fs::remove_file(pending_path) {
        Ok(()) => true,
        Err(error) if error.kind() == ErrorKind::NotFound => true,
        Err(error) => {
            log::warn!("could not clear completed window-state snapshot: {error}");
            false
        }
    }
}
