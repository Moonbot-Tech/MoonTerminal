//! Daily WAL snapshots of independent archives: traces, executions and the backtest's sets.
//! Each domain has its own marker, staging directory and seven noon slots.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

use crate::backup_store::sqlite::{self, snapshot_stamp};
use crate::backup_store::{ExactPublication, SnapshotStore};
use crate::backups::{DAY_MS, DueOutcome, RETAIN_PERIODS, due_slot_ms};
use crate::config::paths;
use crate::util::utc_stamp_compact;

/// An exact file set prevents retention from deleting foreign directories.
struct Archive {
    files: [&'static str; 2],
    marker: &'static [u8],
}

const COMPLETION_NAME: &str = ".complete";
const TRACES: Archive = Archive {
    files: [paths::ORDER_TRACES_DB_FILE, COMPLETION_NAME],
    marker: b"moonterminal-order-traces-backup-v1\n",
};
const FILLS: Archive = Archive {
    files: [paths::EXIT_FILLS_DB_FILE, COMPLETION_NAME],
    marker: b"moonterminal-exit-fills-backup-v1\n",
};
const SETS: Archive = Archive {
    files: [paths::BACKTEST_SETS_DB_FILE, COMPLETION_NAME],
    marker: b"moonterminal-backtest-sets-backup-v1\n",
};
/// How long the snapshot read waits on a writer holding an exclusive lock (a checkpoint).
const BUSY_TIMEOUT: Duration = Duration::from_secs(30);

/// Return whether `dir` is a completed snapshot with a nonempty regular database file.
fn is_completed_snapshot(archive: &Archive, dir: &Path) -> bool {
    sqlite::is_completed_snapshot(dir, archive.files[0], COMPLETION_NAME, archive.marker)
}

/// Copy the live archive into `dst` through a read-only connection.
///
/// `VACUUM INTO` runs inside one read transaction, so it sees every frame the writer committed
/// to the WAL up to that point and none after; the source file is never copied byte for byte.
///
/// Args:
///     src: Live archive.
///     dst: Not-yet-existing destination file inside a staging directory.
///
/// Raises:
///     An error when the source cannot be opened read-only or the copy fails.
fn copy_consistent(src: &Path, dst: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(
        !dst.exists(),
        "archive backup file already exists: {}",
        dst.display()
    );
    let conn = Connection::open_with_flags(
        src,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.execute("VACUUM INTO ?1", [dst.to_string_lossy().as_ref()])?;
    Ok(())
}

/// Assemble one SQLite snapshot in a unique staging directory.
fn assemble_snapshot<'a>(
    archive: &'a Archive,
    src: &Path,
    backups: &'a Path,
) -> anyhow::Result<(SnapshotStore<'a>, PathBuf)> {
    let store = SnapshotStore::new(backups, &archive.files, true);
    let staging = store.create_staging()?;
    if let Err(error) = copy_consistent(src, &staging.join(archive.files[0])) {
        store.discard_staging(&staging);
        return Err(error);
    }
    if let Err(error) = std::fs::write(staging.join(COMPLETION_NAME), archive.marker) {
        store.discard_staging(&staging);
        return Err(error.into());
    }
    if !is_completed_snapshot(archive, &staging) {
        store.discard_staging(&staging);
        anyhow::bail!("staged archive backup failed completion validation")
    }
    Ok((store, staging))
}

/// Remove completed archive snapshots older than the latest seven UTC-noon periods.
fn prune(archive: &Archive, backups: &Path, current_slot_ms: i64) -> usize {
    let cutoff = utc_stamp_compact(current_slot_ms - (RETAIN_PERIODS - 1) * DAY_MS);
    let removed = SnapshotStore::new(backups, &archive.files, true).prune_where(
        |name| snapshot_stamp(name).is_some(),
        |name| snapshot_stamp(name).is_some_and(|stamp| stamp < cutoff.as_str()),
        |dir| is_completed_snapshot(archive, dir),
    );
    if removed > 0 {
        log::info!("archive backups: pruned {removed} snapshots older than seven UTC periods");
    }
    removed
}

/// Return whether `src` is present as a regular file; `Ok(false)` when it does not exist yet.
///
/// Raises:
///     An error when the path exists but is not a regular file or cannot be inspected.
fn source_present(src: &Path) -> anyhow::Result<bool> {
    match std::fs::symlink_metadata(src) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => Ok(true),
        Ok(_) => anyhow::bail!("archive database source is not a file: {}", src.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(anyhow::Error::from(error).context(format!(
            "archive database is not readable: {}",
            src.display()
        ))),
    }
}

/// Back up the latest scheduled slot, or report that the lazy archive is still absent.
fn backup_due_into(
    archive: &Archive,
    src: &Path,
    backups: &Path,
    now_ms: i64,
) -> anyhow::Result<DueOutcome> {
    let slot = due_slot_ms(now_ms);
    let stamp = utc_stamp_compact(slot);
    let destination = backups.join(&stamp);
    if is_completed_snapshot(archive, &destination) {
        prune(archive, backups, slot);
        return Ok(DueOutcome::Current(destination));
    }
    match std::fs::symlink_metadata(&destination) {
        Ok(_) => anyhow::bail!(
            "scheduled archive backup path is occupied by an incomplete or foreign entry: {}",
            destination.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    if !source_present(src)? {
        return Ok(DueOutcome::SourceMissing);
    }
    let (store, staging) = assemble_snapshot(archive, src, backups)?;
    let published =
        store.publish_exact(&staging, &stamp, |dir| is_completed_snapshot(archive, dir))?;
    prune(archive, backups, slot);
    Ok(match published {
        ExactPublication::Created(path) => DueOutcome::Created(path),
        ExactPublication::Existing(path) => DueOutcome::Current(path),
    })
}

/// Back up the latest due archive slot at the canonical paths.
pub(crate) fn backup_due_at(now_ms: i64) -> anyhow::Result<DueOutcome> {
    backup_due_into(
        &TRACES,
        &paths::order_traces_db_path(),
        &paths::order_traces_backups_dir(),
        now_ms,
    )
}

/// Use the same publication and retention rules even if no trace writer ever ran.
pub(crate) fn exit_fills_due_at(now_ms: i64) -> anyhow::Result<DueOutcome> {
    backup_due_into(
        &FILLS,
        &paths::exit_fills_db_path(),
        &paths::exit_fills_backups_dir(),
        now_ms,
    )
}

/// The same rules for the Backtest page's saved sets.
pub(crate) fn backtest_sets_due_at(now_ms: i64) -> anyhow::Result<DueOutcome> {
    backup_due_into(
        &SETS,
        &paths::backtest_sets_db_path(),
        &paths::backtest_sets_backups_dir(),
        now_ms,
    )
}

#[cfg(test)]
mod tests;
