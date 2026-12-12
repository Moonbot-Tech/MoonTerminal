//! The entry-creation key on an in-memory replica.

use rusqlite::Connection;

use super::*;

/// Core 7's rows, with `buysetdatems` on the core's clock. Row 4 is the same instant on another
/// core, row 5 the same instant on the short side, row 6 one minute later, row 7 still open, and
/// row 8 carries the core's new record id.
fn replica() -> Connection {
    let conn = Connection::open_in_memory().expect("in-memory database");
    conn.execute_batch(
        "CREATE TABLE orders_rep(
            id INTEGER, newrecid INTEGER, core_uid INTEGER, coin TEXT, isshort INTEGER,
            buydate INTEGER, buydatems INTEGER, closedate INTEGER, buysetdatems INTEGER
         );
         INSERT INTO orders_rep VALUES
            (1, 0, 7, 'ACE', 0, 1000, 1000400, 1100, 1000000),
            (4, 0, 8, 'ACE', 0, 1000, 1000400, 1100, 1000000),
            (5, 0, 7, 'ACE', 1, 1000, 1000400, 1100, 1000000),
            (6, 0, 7, 'ACE', 0, 1061, 1061000, 1100, 1060000),
            (7, 0, 7, 'BEN', 0, 2000, 2000100, 0, 2000000),
            (8, 900, 7, 'CAT', 0, 3000, 3000100, 3100, 3000000);",
    )
    .expect("fixture");
    conn
}

fn ids(rows: Option<Vec<TracedEntryRow>>) -> Vec<i64> {
    rows.expect("columns present")
        .iter()
        .map(|row| row.record_id)
        .collect()
}

/// Core, side, coin and the instant within the tolerance name one row; a coin spelt in another
/// case is the same coin, and an instant past the tolerance is another trade.
#[test]
fn the_key_names_one_row() {
    let conn = replica();
    let read = |coin: &str, short, at| {
        ids(read_rows(&conn, 7, &[coin.to_owned()], short, at, 2).expect("read"))
    };
    assert_eq!(read("ace", false, 1_000_002), vec![1]);
    assert_eq!(read("ACE", true, 1_000_000), vec![5]);
    assert!(read("ACE", false, 1_000_003).is_empty());
}

/// An open row is found and says so; the id is the replica row id `reports_query` prints as
/// `record_id`, never the core's `newrecid`.
#[test]
fn open_rows_and_new_record_ids() {
    let conn = replica();
    let ben = read_rows(&conn, 7, &["BEN".to_owned()], false, 2_000_000, 2)
        .expect("read")
        .expect("columns present");
    assert_eq!(ben.len(), 1);
    assert!(!ben[0].closed);
    assert_eq!(ben[0].buy_ms, Some(2_000_100));
    let cat = read_rows(&conn, 7, &["CAT".to_owned()], false, 3_000_000, 2).expect("read");
    assert_eq!(ids(cat), vec![8]);
}

/// A replica that does not file entry creations cannot answer: `None`, never an empty list
/// that would read as "no such trade".
#[test]
fn a_replica_without_the_column_cannot_answer() {
    let conn = Connection::open_in_memory().expect("in-memory database");
    conn.execute_batch(
        "CREATE TABLE orders_rep(id INTEGER, core_uid INTEGER, coin TEXT, isshort INTEGER,
            buydate INTEGER, closedate INTEGER);",
    )
    .expect("fixture");
    assert_eq!(
        read_rows(&conn, 7, &["ACE".to_owned()], false, 1, 2).expect("read"),
        None
    );
}
