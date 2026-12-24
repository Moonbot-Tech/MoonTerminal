use super::*;

fn at(market: &str, from_ms: i64, to_ms: i64) -> Stretch {
    Stretch {
        at: SetMarket {
            exchange: "2:00000000".into(),
            market: market.into(),
        },
        from_ms,
        to_ms,
    }
}

/// A database with one empty collection in it.
fn collection(dir: &tempfile::TempDir) -> (std::path::PathBuf, Connection) {
    let path = dir.path().join("sets.sqlite");
    let conn = open_at(&path).expect("a database");
    conn.execute("INSERT INTO sets (id, name) VALUES (1, 'cuts')", [])
        .expect("a set");
    (path, conn)
}

fn put(conn: &mut Connection, of: &[Stretch]) -> Added {
    let tx = conn.transaction().unwrap();
    let added = unite(&tx, 1, of).expect("united");
    tx.commit().unwrap();
    added
}

/// A stretch the collection holds is not added again, and one that reaches over its end makes it
/// longer.
///
/// Mutation: insert what is added, and the trades of the common part are played and summed twice.
#[test]
fn adding_to_a_collection_is_a_union() {
    let dir = tempfile::tempdir().expect("a directory");
    let (_, mut conn) = collection(&dir);
    let first = put(
        &mut conn,
        &[at("ACE", 10, 20), at("ACE", 30, 45), at("BTC", 5, 6)],
    );
    assert_eq!((first.coins, first.stretches), (2, 3));
    assert_eq!(
        put(&mut conn, &[at("ACE", 12, 18), at("BTC", 5, 6)]),
        Added::default()
    );
    let more = put(&mut conn, &[at("ACE", 40, 60), at("ETH", 1, 2)]);
    assert_eq!((more.coins, more.stretches), (1, 2));
    let mut held = stretches_on(&conn, 1, (0, 1_000)).unwrap();
    held.sort_unstable();
    let whole = [
        at("ACE", 10, 20),
        at("ACE", 30, 60),
        at("BTC", 5, 6),
        at("ETH", 1, 2),
    ];
    assert_eq!(held, whole);
}

/// A collection is seen through a period: a stretch that reaches into it counts, by its coin once.
///
/// Mutation: count the stretches, and the number beside the set is above the coins there are.
#[test]
fn a_period_counts_the_coins_that_reach_into_it() {
    let dir = tempfile::tempdir().expect("a directory");
    let (_, mut conn) = collection(&dir);
    put(
        &mut conn,
        &[at("ACE", 10, 20), at("ACE", 30, 45), at("BTC", 80, 90)],
    );
    let held = held_on(&conn, (20, 80)).unwrap()[&1];
    assert_eq!((held.coins, held.stretches, held.reach), (1, 2, (10, 45)));
    assert!(held_on(&conn, (46, 80)).unwrap().is_empty());
}

/// What cleans the stores is told what the collections hold, each stretch with its run-up; a deleted
/// one holds nothing. Sets that cannot be read are an error, never "nothing is held".
///
/// Mutation: answer an unreadable file with an empty map, and the cleaning eats every collection.
#[test]
fn the_cleaning_is_told_what_is_held_or_that_nobody_knows() {
    let dir = tempfile::tempdir().expect("a directory");
    let none = dir.path().join("none.sqlite");
    assert!(protected_at(&none).expect("no file is no sets").is_empty());
    let (path, mut conn) = collection(&dir);
    put(
        &mut conn,
        &[
            at("ACE", 2_000_000, 2_100_000),
            at("ACE", 2_500_000, 2_600_000),
        ],
    );
    let held = protected_at(&path).unwrap();
    let of = &held[&("2:00000000".to_string(), "ACE".to_string())];
    assert_eq!(of.spans(), [(1_400_000, 2_600_000)]);
    conn.execute("UPDATE sets SET deleted = 1", []).unwrap();
    assert!(protected_at(&path).unwrap().is_empty());
    conn.execute("UPDATE app_meta SET value = '2'", []).unwrap();
    assert!(protected_at(&path).is_err(), "a newer build's file");
    let broken = dir.path().join("broken.sqlite");
    std::fs::write(&broken, b"no database at all, and longer than a header").unwrap();
    assert!(protected_at(&broken).is_err());
}

/// A rule as the first version writes it: a later build must go on reading it.
///
/// Mutation: rename a field, and a saved condition silently lists everything.
#[test]
fn a_rule_of_the_first_version_is_read() {
    let text = r#"{"exchanges":["2:00000000"],"kinds":[3],"coin":"ac","whole":true,
        "off":[{"exchange":"2:00000000","market":"ACEUSDT"}]}"#;
    let rule: SetRule = serde_json::from_str(text).expect("the rule");
    assert_eq!(
        (rule.kinds.as_slice(), rule.coin.as_str(), rule.whole),
        (&[3][..], "ac", true)
    );
    assert_eq!((rule.exchanges.len(), rule.off.len()), (1, 1));
    assert_eq!(
        serde_json::from_str::<SetRule>("{}").unwrap(),
        SetRule::default()
    );
}

/// Until its first save is whole the file says that there are no sets, and not that it is broken:
/// the page reads it whenever its list moves. What cleans the stores is told nothing by it.
///
/// Mutation: check the version alone, and the page that looks at that moment shows an SQL error; or
/// let the cleaning read it so too, and a file that lost its tables protects nothing.
#[test]
fn a_file_without_its_tables_holds_no_sets_and_answers_no_cleaning() {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().join("sets.sqlite");
    let is_none = |path: &Path| reader_at(path).expect("no error").is_none();
    assert!(is_none(&path));
    assert!(protected_at(&path).expect("no file").is_empty());
    std::fs::write(&path, "").expect("an empty file");
    assert!(is_none(&path));
    assert!(protected_at(&path).is_err());
    let mut first = Connection::open(&path).expect("a writer");
    super::super::wal::enable(&first).expect("a journal");
    let tx = first.transaction().expect("the first save");
    tx.execute_batch("CREATE TABLE app_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);")
        .expect("a table");
    assert!(is_none(&path), "not saved yet");
    drop(tx);
    drop(first);
    drop(open_at(&path).expect("saved"));
    assert!(!is_none(&path));
    assert!(protected_at(&path).expect("read").is_empty());
}

/// A collection that was deleted is told apart from a file that failed: only the first is made anew
/// under its old name.
///
/// Mutation: report the missing collection as an error, and any failure of the file reads as one.
#[test]
fn adding_to_a_deleted_collection_is_no_failure() {
    let dir = tempfile::tempdir().expect("a directory");
    let (_, mut conn) = collection(&dir);
    let of = [at("ACE", 10, 20)];
    assert_eq!(add_on(&mut conn, 1, &of).unwrap().unwrap().stretches, 1);
    conn.execute("UPDATE sets SET deleted = 1", []).unwrap();
    assert_eq!(add_on(&mut conn, 1, &of).unwrap(), None);
    assert_eq!(add_on(&mut conn, 2, &of).unwrap(), None);
    conn.execute("DROP TABLE sets", []).unwrap();
    assert!(add_on(&mut conn, 1, &of).is_err());
}
