use moon_market_record::cut::{Bounds, Shot};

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

/// A collection is seen through a period: a stretch that reaches into it counts, by its coin once, and
/// with all of its length, the part outside of the period too.
///
/// Mutation: count the stretches, and the number beside the set is above the coins there are; cut them
/// to the period, and the time told is not of the stretches told beside it.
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
    assert_eq!(held.held_ms, 11 + 16);
    let over_an_edge = held_on(&conn, (15, 31)).unwrap()[&1];
    assert_eq!((over_an_edge.stretches, over_an_edge.held_ms), (2, 11 + 16));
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

/// Shots from so many per cent.
fn shots(from: f64) -> Conditions {
    Conditions {
        shot: Shot {
            down: Bounds::at_least(from),
            ..Shot::default()
        },
        ..Conditions::default()
    }
}

/// The tables as the first version made them (v0.75.0).
const FIRST_TABLES: &str = "CREATE TABLE app_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
    INSERT INTO app_meta VALUES ('schema_version', '1');
    CREATE TABLE sets (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL,
        rule TEXT,
        deleted INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE stretches (
        set_id INTEGER NOT NULL REFERENCES sets ON DELETE CASCADE,
        exchange TEXT NOT NULL,
        market TEXT NOT NULL,
        from_ms INTEGER NOT NULL,
        to_ms INTEGER NOT NULL,
        PRIMARY KEY (set_id, exchange, market, from_ms)
    ) WITHOUT ROWID;
    INSERT INTO sets (name) VALUES ('cuts');
    INSERT INTO stretches VALUES (1, '2:00000000', 'ACE', 10, 20);";

/// A file goes from the first version to this one and back: what each wrote the other reads, and
/// what the first one deletes takes along what it does not know of.
///
/// Mutation: raise the version, change a table the first one writes, or read a new table where only
/// the old ones are.
#[test]
fn the_first_version_and_this_one_share_a_file() {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().join("sets.sqlite");
    let first = Connection::open(&path).unwrap();
    first.execute_batch(FIRST_TABLES).unwrap();
    let reader = reader_at(&path).unwrap().expect("a file with sets");
    assert_eq!(heads_on(&reader).unwrap().len(), 1);
    assert!(made_on(&reader).unwrap().is_empty());

    let mut conn = open_at(&path).unwrap();
    let made = Made {
        by: shots(3.0),
        from: Some(1),
    };
    let (id, _) = add_collection_on(&mut conn, "cut", &[at("ACE", 12, 14)], Some(&made)).unwrap();
    assert_eq!(made_on(&reader).unwrap(), HashMap::from([(id, made)]));

    // What the first version runs, on a connection as it opens one.
    first.pragma_update(None, "foreign_keys", true).unwrap();
    check_version(&first).expect("its version");
    assert_eq!(heads_on(&first).unwrap().len(), 2);
    first
        .execute("INSERT INTO sets (name, rule) VALUES ('rule', '{}')", [])
        .unwrap();
    first
        .execute(
            "INSERT INTO stretches VALUES (?1, '2:00000000', 'BTC', 1, 2)",
            [id],
        )
        .unwrap();
    let purge = |id: i64| {
        first
            .execute("UPDATE sets SET deleted = 1 WHERE id = ?1", [id])
            .unwrap();
        first.execute("DELETE FROM sets WHERE deleted", []).unwrap();
    };
    purge(1);
    assert_eq!(
        made_on(&conn).unwrap()[&id].from,
        None,
        "its source is gone"
    );
    purge(id);
    assert!(made_on(&conn).unwrap().is_empty());
    assert_eq!(heads_on(&conn).unwrap().len(), 1);
}

/// What a collection lets go of goes, and nothing else: neither a market that was not named nor a
/// stretch it was given meanwhile.
///
/// Mutation: write what stays in the place of what is there, and the stretch a download has just
/// added is gone, though its time counts as read.
#[test]
fn a_collection_lets_go_of_what_it_is_told_to() {
    let dir = tempfile::tempdir().expect("a directory");
    let (_, mut conn) = collection(&dir);
    put(
        &mut conn,
        &[at("ACE", 10, 50), at("BTC", 5, 6), at("ETH", 1, 9)],
    );
    let gone = BTreeMap::from([
        (
            at("ACE", 0, 0).at,
            Coverage::from_spans([(13, 19), (31, 47)]),
        ),
        (at("BTC", 0, 0).at, Coverage::one((1, 9))),
    ]);
    put(&mut conn, &[at("ACE", 70, 80)]);
    assert!(let_go_on(&mut conn, 1, &gone, &shots(3.0)).unwrap());
    let mut held = stretches_on(&conn, 1, (0, 1_000)).unwrap();
    held.sort_unstable();
    let rest = [
        at("ACE", 10, 12),
        at("ACE", 20, 30),
        at("ACE", 48, 50),
        at("ACE", 70, 80),
        at("ETH", 1, 9),
    ];
    assert_eq!(held, rest);
    // Conditions that ask for nothing chose nothing.
    assert!(let_go_on(&mut conn, 1, &BTreeMap::new(), &Conditions::default()).unwrap());
    assert_eq!(made_on(&conn).unwrap()[&1].by, shots(3.0));
    set_deleted_on(&mut conn, 1, true).unwrap();
    assert!(!let_go_on(&mut conn, 1, &gone, &shots(4.0)).unwrap());
}
