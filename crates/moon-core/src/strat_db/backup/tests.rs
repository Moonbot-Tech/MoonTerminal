//! Regression tests for scheduled strategy backup timing, publication, and retention.

use std::sync::atomic::{AtomicU32, Ordering};

use rusqlite::Connection;

use super::*;
use crate::backups::NOON_MS;

/// Test-only sequence for isolated temporary roots.
static TEST_SEQ: AtomicU32 = AtomicU32::new(0);

/// Selecting by directory name alone would expose unfinished or foreign snapshots in Settings.
#[test]
fn latest_snapshot_ignores_foreign_and_incomplete_directories() {
    let root = temp_root("latest");
    assert_eq!(latest_snapshot_ms_in(&root), None);
    create_snapshot_dir(&root, "20260101-120000");
    create_snapshot_dir(&root, "20260102-130000-manual");
    let foreign = root.join("20260104-120000-manual");
    std::fs::create_dir(&foreign).unwrap();
    std::fs::write(foreign.join(DATABASE_NAME), b"SQLite format 3\0").unwrap();
    create_snapshot_dir(&root, ".incoming-20260105-120000");
    assert_eq!(latest_snapshot_ms_in(&root), Some(1_767_358_800_000));
    let _ = std::fs::remove_dir_all(root);
}

/// Create a unique temporary directory without adding a test-only dependency.
fn temp_root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "moonterminal-strategy-backup-{}-{tag}-{}",
        std::process::id(),
        TEST_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

/// Create a minimal live SQLite strategy database.
fn create_database(path: &Path) {
    let connection = Connection::open(path).unwrap();
    connection
        .execute("CREATE TABLE strategies (name TEXT NOT NULL)", [])
        .unwrap();
    connection
        .execute("INSERT INTO strategies VALUES ('alpha')", [])
        .unwrap();
}

/// Treating a schema-only database as inherited data would recreate the observed empty snapshot.
#[test]
fn the_first_noon_with_a_strategy_row_needs_no_live_cores() {
    let root = temp_root("row-probe");
    let source = root.join("strategies.sqlite");
    let connection = Connection::open(&source).unwrap();
    connection
        .execute("CREATE TABLE strategies (name TEXT NOT NULL)", [])
        .unwrap();
    drop(connection);
    let backups = root.join("backups");
    let noon = 20_000 * DAY_MS + NOON_MS;
    assert_eq!(
        backup_due_into(&source, &backups, noon - 1).unwrap(),
        DueOutcome::Empty
    );
    assert!(!backups.exists());

    let connection = Connection::open(&source).unwrap();
    connection
        .execute("INSERT INTO strategies VALUES ('alpha')", [])
        .unwrap();
    drop(connection);
    assert_eq!(
        backup_due_into(&source, &backups, noon).unwrap(),
        DueOutcome::Created(backups.join(utc_stamp_compact(noon)))
    );
    let _ = std::fs::remove_dir_all(root);
}

/// Create one completed-looking snapshot directory for retention tests.
fn create_snapshot_dir(backups: &Path, name: &str) {
    let dir = backups.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(DATABASE_NAME), b"SQLite format 3\0").unwrap();
    std::fs::write(dir.join(COMPLETION_NAME), COMPLETION_CONTENT).unwrap();
}

/// Replacing the due slot with `now_ms` would publish catch-up under the launch time and fail to
/// mark the missed noon slot complete, causing another backup on every five-minute retry.
#[test]
fn a_late_start_publishes_the_missing_noon_slot_once() {
    let root = temp_root("catch-up");
    let src = root.join("strategies.sqlite");
    let backups = root.join("backups");
    create_database(&src);
    let day = 20_000 * DAY_MS;
    let now = day + NOON_MS + 3 * 60 * 60 * 1_000;

    let first = backup_due_into(&src, &backups, now).unwrap();
    let second = backup_due_into(&src, &backups, now + 1_000).unwrap();

    assert!(matches!(first, DueOutcome::Created(_)));
    assert_eq!(
        second,
        DueOutcome::Current(backups.join(utc_stamp_compact(day + NOON_MS)))
    );
    let copied = Connection::open_with_flags(
        backups
            .join(utc_stamp_compact(day + NOON_MS))
            .join(DATABASE_NAME),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let name: String = copied
        .query_row("SELECT name FROM strategies", [], |row| row.get(0))
        .unwrap();
    assert_eq!(name, "alpha");
    let _ = std::fs::remove_dir_all(root);
}

/// Never create a lazy database in order to decide whether it needs a copy.
#[test]
fn missing_and_empty_strategy_files_skip_the_slot() {
    let root = temp_root("missing");
    let backups = root.join("backups");
    let source = root.join("strategies.sqlite");
    let due = || backup_due_into(&source, &backups, 20_000 * DAY_MS);
    assert_eq!(due().unwrap(), DueOutcome::Empty);
    assert!(!source.exists());
    std::fs::write(&source, []).unwrap();
    assert_eq!(due().unwrap(), DueOutcome::Empty);
    std::fs::write(&source, b"not a database").unwrap();
    assert!(due().is_err());
    assert!(!backups.exists());
    let _ = std::fs::remove_dir_all(root);
}

/// Changing the cutoff from `RETAIN_PERIODS - 1` to `RETAIN_PERIODS` would retain eight UTC
/// periods, while pruning by count would incorrectly delete one of multiple manual snapshots in
/// a retained day.
#[test]
fn retention_keeps_every_snapshot_in_the_latest_seven_utc_periods() {
    let root = temp_root("retention");
    let backups = root.join("backups");
    std::fs::create_dir_all(&backups).unwrap();
    let current = 20_000 * DAY_MS + NOON_MS;
    for age in 0..=7 {
        create_snapshot_dir(&backups, &utc_stamp_compact(current - age * DAY_MS));
    }
    let retained_manual = utc_stamp_compact(current - 6 * DAY_MS + 60_000);
    create_snapshot_dir(&backups, &retained_manual);
    std::fs::create_dir_all(backups.join("2026-08-04")).unwrap();

    let removed = prune(&backups, current);

    assert_eq!(removed, 1);
    assert!(
        !backups
            .join(utc_stamp_compact(current - 7 * DAY_MS))
            .exists()
    );
    assert!(
        backups
            .join(utc_stamp_compact(current - 6 * DAY_MS))
            .exists()
    );
    assert!(backups.join(retained_manual).exists());
    assert!(backups.join("2026-08-04").exists());
    let _ = std::fs::remove_dir_all(root);
}

/// Deleting expected files before checking the directory would destroy a usable old snapshot when
/// a cloud client or user had placed one unrelated file beside it.
#[test]
fn an_unexpected_file_preserves_the_entire_snapshot() {
    let root = temp_root("foreign-file");
    let backups = root.join("backups");
    let current = 20_000 * DAY_MS + NOON_MS;
    let old = utc_stamp_compact(current - 7 * DAY_MS);
    create_snapshot_dir(&backups, &old);
    std::fs::write(backups.join(&old).join("notes.txt"), b"keep").unwrap();

    assert_eq!(prune(&backups, current), 0);
    assert!(backups.join(&old).join(DATABASE_NAME).exists());
    assert!(backups.join(&old).join(COMPLETION_NAME).exists());
    assert!(backups.join(&old).join("notes.txt").exists());
    let _ = std::fs::remove_dir_all(root);
}

/// Removing the completion-marker or SQLite-header checks would let a foreign lookalike suppress
/// the real daily copy by being accepted as `Current` under the canonical noon name.
#[test]
fn a_foreign_lookalike_cannot_satisfy_the_scheduled_slot() {
    let root = temp_root("lookalike");
    let src = root.join("strategies.sqlite");
    let backups = root.join("backups");
    create_database(&src);
    let noon = 20_000 * DAY_MS + NOON_MS;
    let occupied = backups.join(utc_stamp_compact(noon));
    std::fs::create_dir_all(&occupied).unwrap();
    std::fs::write(occupied.join(DATABASE_NAME), b"not sqlite at all").unwrap();
    std::fs::write(occupied.join(COMPLETION_NAME), COMPLETION_CONTENT).unwrap();

    let error = backup_due_into(&src, &backups, noon).unwrap_err();

    assert!(
        error
            .to_string()
            .contains("occupied by an incomplete or foreign entry"),
        "unexpected error: {error:#}"
    );
    let _ = std::fs::remove_dir_all(root);
}

/// Pins which directory names count as application-owned snapshots: the bare stamp, `-manual`, and
/// `-manual-` with two digits, and nothing else.
#[test]
fn snapshot_stamp_accepts_only_scheduled_and_manual_names() {
    for name in [
        "20260101-120000",
        "20260101-120000-manual",
        "20260101-120000-manual-07",
    ] {
        assert_eq!(snapshot_stamp(name), Some("20260101-120000"), "{name}");
    }
    for name in [
        "",
        "20260101-12000",
        "20260101_120000",
        "2026010a-120000",
        "20260101-120000-",
        "20260101-120000-manua",
        "20260101-120000-manual-7",
        "20260101-120000-manual-0a",
        "20260101-120000-manual-007",
        "20260101-120000-backup",
        "20260101-120000-manualx01",
    ] {
        assert_eq!(snapshot_stamp(name), None, "{name}");
    }
}

/// Pins the completion check's rejections: a file instead of a directory, a missing database, a
/// database shorter than the SQLite header, a missing marker, and a marker with other contents.
#[test]
fn completed_snapshot_requires_a_directory_a_sqlite_file_and_the_exact_marker() {
    let root = temp_root("completion-shape");
    let plain_file = root.join("file");
    std::fs::write(&plain_file, b"x").unwrap();
    assert!(!is_completed_snapshot(&plain_file));
    assert!(!is_completed_snapshot(&root.join("absent")));

    let dir = root.join("snapshot");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join(COMPLETION_NAME), COMPLETION_CONTENT).unwrap();
    assert!(!is_completed_snapshot(&dir));
    std::fs::write(dir.join(DATABASE_NAME), b"SQLite format").unwrap();
    assert!(!is_completed_snapshot(&dir));
    std::fs::write(dir.join(DATABASE_NAME), b"SQLite format 3\0").unwrap();
    assert!(is_completed_snapshot(&dir));
    std::fs::remove_file(dir.join(COMPLETION_NAME)).unwrap();
    assert!(!is_completed_snapshot(&dir));
    std::fs::write(dir.join(COMPLETION_NAME), b"moonterminal-other-backup-v1\n").unwrap();
    assert!(!is_completed_snapshot(&dir));
    std::fs::write(dir.join(COMPLETION_NAME), COMPLETION_CONTENT).unwrap();
    assert!(is_completed_snapshot(&dir));
    let _ = std::fs::remove_dir_all(root);
}
