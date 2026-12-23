//! The entry-creation key on an in-memory replica with a core's own columns.

use rusqlite::Connection;
use rusqlite::types::Value;

use super::*;
use crate::db::test_support::core_replica;

/// One trade on `coin`: its entry was created at `created_ms` and filled 400 ms later, both on the
/// core's clock; `close_s` is 0 while the trade is open.
fn put(
    conn: &Connection,
    core: u64,
    rec: i64,
    coin: &str,
    short: bool,
    created_ms: i64,
    close_s: i64,
) {
    core_replica::put(
        conn,
        core,
        rec,
        &[
            ("coin", Value::Text(coin.into())),
            ("isshort", Value::Integer(i64::from(short))),
            ("buysetdatems", Value::Integer(created_ms)),
            (
                "buydate",
                Value::Integer((created_ms + 400).div_euclid(1000)),
            ),
            ("buydatems", Value::Integer(created_ms + 400)),
            ("closedate", Value::Integer(close_s)),
            ("boughtq", Value::Real(129.0)),
            ("reportuid", Value::Integer(-9_000 - rec)),
        ],
    );
}

/// Core 7's rows. Row 4 is the same instant on another core, row 5 the same instant on the short
/// side, row 6 one minute later and row 7 still open.
fn replica() -> Connection {
    let conn = Connection::open_in_memory().expect("in-memory database");
    core_replica::build(&conn);
    put(&conn, 7, 1, "ACE", false, 1_000_000, 1100);
    put(&conn, 8, 4, "ACE", false, 1_000_000, 1100);
    put(&conn, 7, 5, "ACE", true, 1_000_000, 1100);
    put(&conn, 7, 6, "ACE", false, 1_060_000, 1100);
    put(&conn, 7, 7, "BEN", false, 2_000_000, 0);
    conn
}

fn ids(rows: Option<Vec<TracedEntryRow>>) -> Vec<i64> {
    rows.expect("columns present")
        .iter()
        .map(|row| row.new_rec_id)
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

/// An open row is found and says so, with the quantity bought and the identities the core gave it.
#[test]
fn an_open_row_carries_its_bought_quantity_and_identities() {
    let ben = read_rows(&replica(), 7, &["BEN".to_owned()], false, 2_000_000, 2)
        .expect("read")
        .expect("columns present");
    assert_eq!(
        ben,
        vec![TracedEntryRow {
            new_rec_id: 7,
            report_uid: Some(-9_007),
            bought_quantity: Some(129.0),
            buy_s: 2000,
            buy_ms: Some(2_000_400),
            closed: false,
        }]
    );
}

/// A replica that does not file entry creations cannot answer: `None`, never an empty list
/// that would read as "no such trade".
#[test]
fn a_replica_without_the_column_cannot_answer() {
    let conn = Connection::open_in_memory().expect("in-memory database");
    conn.execute_batch(
        "CREATE TABLE orders_rep(core_uid INTEGER, newrecid INTEGER, coin TEXT, isshort INTEGER,
            buydate INTEGER, closedate INTEGER);",
    )
    .expect("fixture");
    assert_eq!(
        read_rows(&conn, 7, &["ACE".to_owned()], false, 1, 2).expect("read"),
        None
    );
}
