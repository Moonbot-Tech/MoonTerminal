//! Synthetic disk state pins retirement across restarts and upgrade seeding.

use super::raise_at;

/// Replacing the watermark with the current config maximum would recycle removed uid 7.
#[test]
fn retirement_and_upgrade_floor_survive_reopening_state() {
    let dir = std::env::temp_dir().join(format!("station-uid-history-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("counter.txt");
    let root = dir.join("damaged");
    let raise = |observed| raise_at(&path, observed, &root);
    assert_eq!(raise(3).unwrap(), 3);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "3\n");
    assert_eq!(raise(7).unwrap(), 7);
    assert_eq!(raise(3).unwrap(), 7);
    // An upgrade sees reports from uid 12 even though surviving config ends at uid 9.
    assert_eq!(raise(12).unwrap(), 12);
    assert_eq!(raise(9).unwrap(), 12);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "12\n");
    assert_eq!(raise(u64::MAX).unwrap(), u64::MAX);
    assert_eq!(raise(9).unwrap(), 12);
    std::fs::write(&path, u64::MAX.to_string()).unwrap();
    assert_eq!(raise(9).unwrap(), 9);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "9\n");
    std::fs::write(&path, "broken\n").unwrap();
    assert!(raise(9).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "broken\n");
    std::fs::remove_file(&path).unwrap();
    // The sole source of UID 10 was unreadable and has been replaced.
    assert_eq!(raise(u64::MAX).unwrap(), u64::MAX);
    let snapshot = root.join("reports-test");
    std::fs::create_dir_all(&snapshot).unwrap();
    let metadata = super::paths::report_recovery_metadata_path(&snapshot);
    std::fs::write(&metadata, "{}").unwrap();
    assert!(raise(9).is_err());
    std::fs::write(&path, u64::MAX.to_string()).unwrap();
    assert!(raise(9).is_err());
    // A config reload only knows the surviving IDs. Restore the independent history.
    std::fs::write(&path, "12\n").unwrap();
    assert_eq!(raise(9).unwrap(), 12);
    std::fs::remove_file(metadata).unwrap();
    std::fs::remove_dir(snapshot).unwrap();
    std::fs::remove_dir(root).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(&dir).unwrap();
}
