//! Archive regressions using isolated databases and the production write messages.

use super::*;

const KEY: OrderKey = OrderKey {
    core_uid: 7,
    order_uid: 11,
    opened_ms: 100,
};

const LEG: LegState = LegState {
    id: 8,
    remaining: 0.0,
    value: 51.0,
};

/// Match the persisted opening within the relative entry tolerance.
fn identity() -> Identity {
    Identity {
        coin: "XALPHA".into(),
        is_short: true,
        entry_price: 10.0,
        entry_qty: 5.0,
    }
}

/// Run both resume checks on isolated fixtures.
fn lookup_on(conn: &Connection) -> ReadResult<Option<Resume>> {
    let candidate = candidate_on(
        conn,
        7,
        11,
        &Identity {
            entry_price: 10.000001,
            ..identity()
        },
    )
    .unwrap();
    confirm_open(candidate, |core, uid| report_open(conn, core, uid))
}

/// File two out-of-order arrivals to distinguish sequence from insertion order.
fn file(conn: &Connection, key: OrderKey, report_uid: Option<i64>) {
    apply(
        conn,
        &FillEvent::OrderOpened {
            key,
            identity: identity(),
        },
    )
    .unwrap();
    for (seq, t_ms, qty, price) in [(1, 200, 3.0, 11.0), (0, 150, 2.0, 9.0)] {
        apply(
            conn,
            &FillEvent::Fill {
                leg: LEG,
                identity: identity(),
                report_uid,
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
        apply(
            conn,
            &FillEvent::Link {
                key,
                report_uid,
                committed: Arc::default(),
            },
        )
        .unwrap();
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
    let writer = start_writer(&path, &DIRTY).unwrap();
    let (done, rx) = sync_channel(1);
    writer.sink.send(FillEvent::ForgetCore {
        core_uid: KEY.core_uid,
        done,
    });
    assert!(rx.recv().unwrap());
    assert!(writer.shutdown(Duration::from_secs(2)));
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

/// Never cross core or order boundaries, or fall back behind a newer, closed incarnation.
#[test]
fn resume_only_latest_incarnation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archive.sqlite");
    assert_eq!(
        read_archive(&path, |conn| candidate_on(conn, 7, 11, &identity())).unwrap(),
        None
    );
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
    assert_eq!(
        lookup_on(&conn).unwrap(),
        Some(Resume {
            key: KEY,
            leg: Some(LEG),
            next_seq: 2,
            report_uid: None
        })
    );
    file(
        &conn,
        OrderKey {
            opened_ms: 200,
            ..KEY
        },
        Some(77),
    );
    assert!(matches!(lookup_on(&conn), Err(ReadFail::NotReady)));
    conn.execute_batch(
        "CREATE TABLE orders_rep(core_uid INTEGER, reportuid INTEGER, closedate INTEGER);
        INSERT INTO orders_rep VALUES (7,77,800)",
    )
    .unwrap();
    assert_eq!(lookup_on(&conn).unwrap(), None);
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

/// The same UID cannot resume an older coin, side or entry.
#[test]
fn unrelated_incarnation_is_not_resumed() {
    let conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    file(&conn, KEY, None);
    for change in [
        "coin='XBETA'",
        "is_short=0",
        "entry_price=10.001",
        "entry_qty=4",
    ] {
        conn.execute_batch(&format!(
            "UPDATE exit_fill_orders SET coin='XALPHA',is_short=1,entry_price=10,entry_qty=5;
             UPDATE exit_fill_orders SET {change}"
        ))
        .unwrap();
        assert!(lookup_on(&conn).unwrap().is_none(), "{change}");
    }
}

/// A linked position already has a unique report slot. Restart must append to it.
#[test]
fn linked_open_order_keeps_sequence() {
    let conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    file(&conn, KEY, Some(-9));
    conn.execute_batch("CREATE TABLE orders_rep(core_uid INTEGER, reportuid INTEGER, closedate INTEGER, deleted INTEGER);
         INSERT INTO orders_rep VALUES (7,-9,0,0)").unwrap();
    assert_eq!(
        lookup_on(&conn).unwrap(),
        Some(Resume {
            key: KEY,
            leg: Some(LEG),
            next_seq: 2,
            report_uid: Some(-9)
        })
    );
    conn.execute_batch("UPDATE orders_rep SET closedate=800")
        .unwrap();
    assert!(lookup_on(&conn).unwrap().is_none());
}

/// A rejected final insert must not turn a partial history into a synthetic close.
#[test]
fn rejected_fill_hides_the_whole_series() {
    let conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    file(&conn, KEY, Some(99));
    conn.execute_batch(
        "CREATE TRIGGER reject BEFORE INSERT ON exit_fills
        WHEN NEW.seq=2 BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
    let gaps = Mutex::default();
    let insert = |seq| {
        write_event(
            &conn,
            &FillEvent::Fill {
                leg: LEG,
                key: KEY,
                identity: identity(),
                report_uid: Some(99),
                fill: StoredFill {
                    seq,
                    t_ms: 300,
                    qty: 1.0,
                    price: 4.0,
                },
            },
            &gaps,
        )
    };
    assert!(insert(2).is_err());
    assert!(read_many_on(&conn, 7, &[99]).unwrap().is_empty());
    insert(3).unwrap();
    assert!(read_many_on(&conn, 7, &[99]).unwrap().is_empty());
}

/// A connected order still records after the user cleared that core's archive.
#[test]
fn fill_recreates_deleted_parent() {
    let conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    file(&conn, KEY, Some(99));
    apply(
        &conn,
        &FillEvent::ForgetCore {
            core_uid: 7,
            done: sync_channel(1).0,
        },
    )
    .unwrap();
    apply(
        &conn,
        &FillEvent::Fill {
            leg: LEG,
            key: KEY,
            identity: identity(),
            report_uid: Some(99),
            fill: StoredFill {
                seq: 2,
                t_ms: 305,
                qty: 1.0,
                price: 12.0,
            },
        },
    )
    .unwrap();
    let stamps: Vec<i64> = read_many_on(&conn, 7, &[99]).unwrap()[&99]
        .iter()
        .map(|f| f.t_ms)
        .collect();
    assert_eq!(stamps, [305]);
}

/// Only stale orphans expire. Linked history survives even when it predates the cutoff.
#[test]
fn startup_prunes_only_old_orphans() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archive.sqlite");
    let conn = Connection::open(&path).unwrap();
    init(&conn).unwrap();
    file(&conn, KEY, None);
    file(
        &conn,
        OrderKey {
            opened_ms: 200,
            ..KEY
        },
        Some(88),
    );
    file(
        &conn,
        OrderKey {
            opened_ms: crate::util::now_unix_ms_i64(),
            ..KEY
        },
        None,
    );
    let writer = start_writer(&path, &DIRTY).unwrap();
    assert!(writer.shutdown(Duration::from_secs(2)));
    let counts: (i64, i64) = conn
        .query_row(
            "SELECT count(*), count(report_uid) FROM exit_fill_orders",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(counts, (2, 1));
    assert_eq!(
        conn.query_row("SELECT count(*) FROM exit_fills", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        4
    );
}

/// No writer can certify a successful deletion of an existing, unreadable file.
#[test]
fn failed_writer_cannot_acknowledge_delete() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archive.sqlite");
    assert!(forget_at(&path, 7, || panic!("absent archive")));
    std::fs::write(&path, b"broken").unwrap();
    assert!(!forget_at(&path, 7, || start_writer(&path, &DIRTY)
        .ok()
        .map(|w| w.sink)));
}

/// A stale feed clone cannot keep quit open, and an acknowledged link is already readable.
#[test]
fn quit_drains_and_publishes_last_link() {
    static EDGE: AtomicBool = AtomicBool::new(false);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archive.sqlite");
    let writer = start_writer(&path, &EDGE).unwrap();
    let sink = writer.sink.clone();
    let committed = Arc::<AtomicBool>::default();
    sink.send(FillEvent::OrderOpened {
        key: KEY,
        identity: identity(),
    });
    sink.send(FillEvent::Link {
        key: KEY,
        report_uid: -42,
        committed: committed.clone(),
    });
    assert!(writer.shutdown(Duration::from_secs(2)));
    assert!(EDGE.load(Ordering::Acquire));
    assert!(committed.load(Ordering::Acquire));
    let conn = Connection::open(&path).unwrap();
    assert_eq!(
        conn.query_row("SELECT report_uid FROM exit_fill_orders", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        -42
    );
    drop(sink);
}

/// Retry missing parents, replace empty links and never replay prior cumulative sales.
#[test]
fn a_restarted_position_only_replaces_an_empty_link() {
    for sold in [false, true] {
        let conn = Connection::open_in_memory().unwrap();
        init(&conn).unwrap();
        let committed = Arc::<AtomicBool>::default();
        let link = FillEvent::Link {
            key: KEY,
            report_uid: -9,
            committed: committed.clone(),
        };
        assert!(apply(&conn, &link).is_err());
        assert!(!committed.load(Ordering::Acquire));
        let old = OrderKey {
            order_uid: 12,
            ..KEY
        };
        save_order(&conn, old, &identity(), Some(-9), 0).unwrap();
        if sold {
            insert_fill(
                &conn,
                old,
                &identity(),
                Some(-9),
                LEG,
                StoredFill {
                    seq: 0,
                    t_ms: 110,
                    qty: 2.0,
                    price: 9.0,
                },
            )
            .unwrap();
        }
        file(&conn, KEY, None);
        apply(&conn, &link).unwrap();
        apply(&conn, &link).unwrap();
        assert!(committed.load(Ordering::Acquire));
        let rows = read_many_on(&conn, 7, &[-9]).unwrap();
        let fills = &rows[&-9];
        assert_eq!(fills.len(), if sold { 1 } else { 2 });
        assert_eq!(fills[0].t_ms, if sold { 110 } else { 150 });
        assert_eq!(
            fills.iter().map(|f| f.qty).sum::<f64>(),
            if sold { 2.0 } else { 5.0 }
        );
    }
}

/// A UID lookup against the entire closed history would stall reconnects on large cores.
#[test]
fn report_resume_seeks_open_index() {
    let dir = tempfile::tempdir().unwrap();
    let conn = crate::db::test_support::build_replica(&dir.path().join("rep.sqlite"), &[]);
    conn.execute_batch("ALTER TABLE orders_rep ADD COLUMN reportuid INTEGER")
        .unwrap();
    let cols = crate::db::rep::table_cols_res(&conn).unwrap();
    let open = crate::db::report_read::open_row_predicate(&cols).unwrap();
    let sql = format!("EXPLAIN QUERY PLAN {}", open_sql(&cols, &open));
    let mut plan = conn.prepare(&sql).unwrap();
    let steps = plan
        .query_map([7, 42], |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(
        steps.iter().any(|s| s.contains("idx_rep_open")),
        "{steps:?}"
    );
}

/// Old UID incarnations and expired orphans must not turn one restart into a full archive scan.
#[test]
fn archive_seeks_order_and_prune_indexes() {
    let conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    let mut plan = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {RESUME_SQL}"))
        .unwrap();
    let steps = plan
        .query_map([7, 42], |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    for alias in ["SEARCH o ", "SEARCH f "] {
        assert!(steps.iter().any(|s| s.contains(alias)), "{steps:?}");
    }
    let step = conn
        .query_row(
            "EXPLAIN QUERY PLAN SELECT opened_ms FROM exit_fill_orders
        WHERE report_uid IS NULL AND opened_ms < ?1",
            [100],
            |r| r.get::<_, String>(3),
        )
        .unwrap();
    assert!(step.contains("exit_fill_orphans"), "{step}");
}

/// An unlinked order may be the last durable evidence of a removed core UID.
#[test]
fn unlinked_order_raises_core_uid_floor() {
    let conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    assert_eq!(max_core_uid_on(&conn).unwrap(), None);
    file(&conn, KEY, Some(99));
    file(
        &conn,
        OrderKey {
            core_uid: 16,
            ..KEY
        },
        None,
    );
    assert_eq!(max_core_uid_on(&conn).unwrap(), Some(16));
}

/// If even the gap update failed, a restart cannot authorize a residual from a stale prefix.
#[test]
fn refused_final_insert_and_marker_stay_hidden_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archive.sqlite");
    let conn = Connection::open(&path).unwrap();
    init(&conn).unwrap();
    let piece = |seq, remaining| FillEvent::Fill {
        key: KEY,
        identity: identity(),
        report_uid: Some(-9),
        leg: LegState { remaining, ..LEG },
        fill: StoredFill {
            seq,
            t_ms: 120,
            qty: 2.5,
            price: 11.0,
        },
    };
    apply(&conn, &piece(0, 2.5)).unwrap();
    conn.execute_batch("CREATE TRIGGER reject BEFORE INSERT ON exit_fills BEGIN SELECT RAISE(ABORT,'full'); END;
        CREATE TRIGGER reject_gap BEFORE UPDATE OF gapped ON exit_fill_orders BEGIN SELECT RAISE(ABORT,'full'); END;").unwrap();
    let gaps = Mutex::default();
    assert!(write_event(&conn, &piece(1, 0.0), &gaps).is_err());
    assert!(gaps.into_inner().unwrap().contains(&KEY));
    apply(
        &conn,
        &FillEvent::End {
            key: KEY,
            last_seq: 1,
        },
    )
    .unwrap();
    drop(conn);
    assert!(read_at(&path, 7, &[-9]).unwrap().is_empty());
}

/// An observed removal with no further execution still allows the normal residual calculation.
#[test]
fn clean_end_releases_only_the_confirmed_prefix() {
    let conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    apply(
        &conn,
        &FillEvent::Fill {
            key: KEY,
            identity: identity(),
            report_uid: Some(-9),
            leg: LegState {
                remaining: 2.0,
                ..LEG
            },
            fill: StoredFill {
                seq: 0,
                t_ms: 120,
                qty: 3.0,
                price: 11.0,
            },
        },
    )
    .unwrap();
    apply(
        &conn,
        &FillEvent::End {
            key: KEY,
            last_seq: 0,
        },
    )
    .unwrap();
    assert_eq!(read_many_on(&conn, 7, &[-9]).unwrap()[&-9][0].qty, 3.0);
}
