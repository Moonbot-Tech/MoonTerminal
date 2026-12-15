//! Archive regressions using isolated databases and the production write messages.

use super::*;

const KEY: OrderKey = OrderKey {
    core_uid: 7,
    order_uid: 11,
    opened_ms: 100,
};

/// File two out-of-order arrivals to distinguish sequence from insertion order.
fn file(conn: &Connection, key: OrderKey, report_uid: Option<i64>) {
    apply(
        conn,
        &FillEvent::OrderOpened {
            key,
            coin: "XALPHA".into(),
            is_short: true,
            entry_price: 10.0,
            entry_qty: 5.0,
        },
    )
    .unwrap();
    for (seq, t_ms, qty, price) in [(1, 200, 3.0, 11.0), (0, 150, 2.0, 9.0)] {
        apply(
            conn,
            &FillEvent::Fill {
                key,
                fill: StoredFill {
                    seq,
                    t_ms,
                    qty,
                    price,
                },
            },
        )
        .unwrap();
    }
    if let Some(report_uid) = report_uid {
        apply(conn, &FillEvent::Link { key, report_uid }).unwrap();
    }
}

/// A missing join key would mix reused order IDs, and duplicate requests must not repeat fills.
#[test]
fn rows_round_trip() {
    let conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    file(&conn, KEY, Some(-9));
    file(
        &conn,
        OrderKey {
            opened_ms: 300,
            ..KEY
        },
        Some(300),
    );
    let mut ids: Vec<_> = (-9..=300).collect();
    ids.push(-9);
    let rows = read_many_on(&conn, KEY.core_uid, &ids).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[&300].len(), 2);
    assert_eq!(
        rows[&-9],
        [
            StoredFill {
                seq: 0,
                t_ms: 150,
                qty: 2.0,
                price: 9.0,
            },
            StoredFill {
                seq: 1,
                t_ms: 200,
                qty: 3.0,
                price: 11.0,
            },
        ]
    );
}

/// Opening a later schema must fail without rewriting its version.
#[test]
fn unknown_version_refused() {
    let conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    conn.execute(
        "UPDATE app_meta SET value='2' WHERE key='schema_version'",
        [],
    )
    .unwrap();
    assert!(matches!(
        init(&conn),
        Err(rusqlite::Error::SqliteFailure(e, _)) if e.extended_code == rusqlite::ffi::SQLITE_MISMATCH
    ));
    assert!(check_version(&conn).is_err());
}

/// A core purge must delete even unlinked children while retaining another core's same UID.
#[test]
fn forget_core_drops_fills() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archive.sqlite");
    let conn = Connection::open(&path).unwrap();
    init(&conn).unwrap();
    file(&conn, KEY, Some(99));
    file(
        &conn,
        OrderKey {
            opened_ms: 500,
            ..KEY
        },
        None,
    );
    file(&conn, OrderKey { core_uid: 8, ..KEY }, Some(99));
    let (writer, handle) = start_writer(&path).unwrap();
    let (done, rx) = sync_channel(1);
    writer.send(FillEvent::ForgetCore {
        core_uid: KEY.core_uid,
        done,
    });
    assert!(rx.recv().unwrap());
    drop(writer);
    handle.join().unwrap();
    for table in ["exit_fill_orders", "exit_fills"] {
        let sql = format!("SELECT count(*) FROM {table} WHERE core_uid=?1");
        let count: i64 = conn
            .query_row(&sql, [KEY.core_uid as i64], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
    assert_eq!(read_at(&path, 8, &[99]).unwrap()[&99].len(), 2);
}

/// The order UID must never stand in for a missing report identity.
#[test]
fn read_many_unlinked_is_absent() {
    let conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    file(&conn, KEY, None);
    assert!(
        read_many_on(&conn, KEY.core_uid, &[0, 11])
            .unwrap()
            .is_empty()
    );
}

/// A restart must skip linked trades and resume an unlinked one after its highest sequence.
#[test]
fn unlinked_key_lookup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archive.sqlite");
    let lookup = || read_archive(&path, |conn| unlinked_key_on(conn, 7, 11)).unwrap();
    assert_eq!(lookup(), None);
    {
        let conn = Connection::open(&path).unwrap();
        init(&conn).unwrap();
        file(&conn, KEY, None);
        file(&conn, OrderKey { core_uid: 8, ..KEY }, None);
        file(
            &conn,
            OrderKey {
                order_uid: 12,
                ..KEY
            },
            None,
        );
        file(
            &conn,
            OrderKey {
                opened_ms: 200,
                ..KEY
            },
            Some(77),
        );
    }
    assert_eq!(lookup(), Some((KEY, 2)));
    let conn = Connection::open(&path).unwrap();
    apply(
        &conn,
        &FillEvent::Link {
            key: KEY,
            report_uid: 88,
        },
    )
    .unwrap();
    assert_eq!(lookup(), None);
}

/// A read-only reopen after the last writer exits must still recover the complete trade.
#[test]
fn reopen_keeps_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archive.sqlite");
    assert!(read_at(&path, KEY.core_uid, &[42]).unwrap().is_empty());
    assert!(!path.exists());
    {
        let conn = Connection::open(&path).unwrap();
        init(&conn).unwrap();
        file(&conn, KEY, Some(42));
    }
    let rows = read_at(&path, KEY.core_uid, &[42]).unwrap();
    assert_eq!(rows[&42].len(), 2);
    assert_eq!(rows[&42][1].price, 11.0);
}
