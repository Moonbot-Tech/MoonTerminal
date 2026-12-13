//! Daily snapshots of the authoritative strategy database.
//!
//! Scheduled snapshots are anchored to 12:00 UTC. An inherited database checks the latest due slot
//! at startup; a fresh database performs the same catch-up immediately after lazy initialization.
//! SQLite writes each consistent copy into a process-owned staging directory; one directory rename
//! then publishes the completed snapshot without exposing a partial database.

use std::path::{Path, PathBuf};

use crate::backup_store::sqlite::{self, snapshot_stamp};
use crate::backup_store::{ExactPublication, SnapshotStore};
use crate::backups::{DAY_MS, DueOutcome, RETAIN_PERIODS, due_slot_ms};
use crate::config::paths;
use crate::util::utc_stamp_compact;

/// Name of the SQLite file inside every completed snapshot directory.
const DATABASE_NAME: &str = paths::STRATEGIES_DB_FILE;
/// Marker written only after SQLite completes a valid staged copy.
const COMPLETION_NAME: &str = ".complete";
/// Versioned marker contents distinguish application snapshots from lookalike user directories.
const COMPLETION_CONTENT: &[u8] = b"moonterminal-strategy-backup-v1\n";
/// Complete file set required in every removable strategy snapshot.
const SNAPSHOT_FILES: [&str; 2] = [DATABASE_NAME, COMPLETION_NAME];

/// Return the newest completed strategy snapshot's UTC timestamp in milliseconds.
pub fn latest_snapshot_ms() -> Option<i64> {
    latest_snapshot_ms_in(&paths::strategies_backups_dir())
}

/// Inspect an injected backup root without counting foreign or partially staged directories.
fn latest_snapshot_ms_in(backups: &Path) -> Option<i64> {
    std::fs::read_dir(backups)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let stamp = snapshot_stamp(name.to_str()?)?;
            if !is_completed_snapshot(&entry.path()) {
                return None;
            }
            jiff::civil::DateTime::strptime("%Y%m%d-%H%M%S", stamp)
                .and_then(|time| jiff::tz::Offset::UTC.to_timestamp(time))
                .ok()
                .map(jiff::Timestamp::as_millisecond)
        })
        .max()
}
/// Return whether `dir` is a completed snapshot with a nonempty regular database file.
fn is_completed_snapshot(dir: &Path) -> bool {
    sqlite::is_completed_snapshot(dir, DATABASE_NAME, COMPLETION_NAME, COMPLETION_CONTENT)
}

/// Assemble one SQLite snapshot in a unique staging directory.
fn assemble_snapshot<'a>(
    src: &Path,
    backups: &'a Path,
) -> anyhow::Result<(SnapshotStore<'a>, PathBuf)> {
    let store = SnapshotStore::new(backups, &SNAPSHOT_FILES, true);
    let staging = store.create_staging()?;
    let staged_db = staging.join(DATABASE_NAME);
    if let Err(error) = crate::db::maint::backup_db(src, &staged_db) {
        store.discard_staging(&staging);
        return Err(error);
    }
    if let Err(error) = std::fs::write(staging.join(COMPLETION_NAME), COMPLETION_CONTENT) {
        store.discard_staging(&staging);
        return Err(error.into());
    }
    if !is_completed_snapshot(&staging) {
        store.discard_staging(&staging);
        anyhow::bail!("staged strategy backup failed completion validation")
    }
    Ok((store, staging))
}

/// Remove completed strategy snapshots older than the latest seven UTC-noon periods.
fn prune(backups: &Path, current_slot_ms: i64) -> usize {
    let cutoff = utc_stamp_compact(current_slot_ms - (RETAIN_PERIODS - 1) * DAY_MS);
    let removed = SnapshotStore::new(backups, &SNAPSHOT_FILES, true).prune_where(
        |name| snapshot_stamp(name).is_some(),
        |name| snapshot_stamp(name).is_some_and(|stamp| stamp < cutoff.as_str()),
        is_completed_snapshot,
    );
    if removed > 0 {
        log::info!("strategy backups: pruned {removed} snapshots older than seven UTC periods");
    }
    removed
}

/// Back up the latest scheduled slot, or report that the lazy database is still absent.
fn backup_due_into(
    src: &Path,
    backups: &Path,
    now_ms: i64,
    topology_generation: u64,
    publish_if_current: impl FnOnce(
        u64,
        &SnapshotStore<'_>,
        &Path,
        &str,
    ) -> anyhow::Result<Option<ExactPublication>>,
) -> anyhow::Result<DueOutcome> {
    let slot = due_slot_ms(now_ms);
    let stamp = utc_stamp_compact(slot);
    let destination = backups.join(&stamp);
    if is_completed_snapshot(&destination) {
        prune(backups, slot);
        return Ok(DueOutcome::Current(destination));
    }
    match std::fs::symlink_metadata(&destination) {
        Ok(_) => anyhow::bail!(
            "scheduled strategy backup path is occupied by an incomplete or foreign entry: {}",
            destination.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    match std::fs::symlink_metadata(src) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {}
        Ok(_) => anyhow::bail!("strategy database source is not a file: {}", src.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(DueOutcome::SourceMissing);
        }
        Err(error) => {
            return Err(anyhow::Error::from(error).context(format!(
                "strategy database is not readable: {}",
                src.display()
            )));
        }
    }
    let (store, staging) = assemble_snapshot(src, backups)?;
    let Some(published) = publish_if_current(topology_generation, &store, &staging, &stamp)? else {
        store.discard_staging(&staging);
        return Ok(DueOutcome::Pending);
    };
    prune(backups, slot);
    Ok(match published {
        ExactPublication::Created(path) => DueOutcome::Created(path),
        ExactPublication::Existing(path) => DueOutcome::Current(path),
    })
}

/// Back up the latest due strategy slot for one ready topology generation.
pub(crate) fn backup_due_at(now_ms: i64, topology_generation: u64) -> anyhow::Result<DueOutcome> {
    backup_due_into(
        &paths::strategies_db_path(),
        &paths::strategies_backups_dir(),
        now_ms,
        topology_generation,
        |generation, store, staging, stamp| {
            crate::backups::with_current_strategy_topology(generation, || {
                store.publish_exact(staging, stamp, is_completed_snapshot)
            })
            .transpose()
        },
    )
}

/// Save a snapshot right now, outside the daily schedule, beside the scheduled ones.
///
/// Published under a `-manual` name, which the pruning treats like any other snapshot.
///
/// Returns:
///     The snapshot's directory.
pub(crate) fn snapshot_now() -> anyhow::Result<PathBuf> {
    // Assembly and the daily compaction exclude each other, as for a scheduled snapshot.
    let _guard = crate::backups::STRATEGY_MAINTENANCE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let backups = paths::strategies_backups_dir();
    let (store, staging) = assemble_snapshot(&paths::strategies_db_path(), &backups)?;
    let name = format!(
        "{}-manual",
        utc_stamp_compact(crate::util::now_unix_ms_i64())
    );
    match store.publish_exact(&staging, &name, is_completed_snapshot)? {
        ExactPublication::Created(path) | ExactPublication::Existing(path) => Ok(path),
    }
}

/// Return whether the existing strategy database contains at least one durable head row.
pub(crate) fn source_has_strategy_rows() -> bool {
    let path = paths::strategies_db_path();
    source_has_strategy_rows_at(&path)
}

/// Probe one database path read-only for at least one durable strategy head row.
fn source_has_strategy_rows_at(path: &Path) -> bool {
    if !std::fs::symlink_metadata(path)
        .map(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
        .unwrap_or(false)
    {
        return false;
    }
    super::open_ro(path)
        .and_then(|connection| {
            connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM strategies LIMIT 1)",
                [],
                |row| row.get::<_, i64>(0),
            )
        })
        .map(|exists| exists != 0)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests;
