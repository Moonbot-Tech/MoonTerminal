/// Omitting either the temporary copy or WAL write-back would admit VACUUM below its budget.
#[test]
fn vacuum_room_counts_two_main_files_and_wal() {
    let fixture = tempfile::tempdir().expect("temporary directory");
    let db = fixture.path().join("sized.sqlite");
    std::fs::write(&db, [0; 100]).unwrap();
    std::fs::write(fixture.path().join("sized.sqlite-wal"), [0; 30]).unwrap();
    let total = 20 * 1024_u64.pow(3);
    let needed = 2 * 1024_u64.pow(3) + 230;
    assert!(!super::vacuum_has_room_with(&db, |_| Some((
        needed - 1,
        total
    ))));
    assert!(super::vacuum_has_room_with(&db, |_| Some((needed, total))));
}
