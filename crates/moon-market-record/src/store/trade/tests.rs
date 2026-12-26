use super::codec::encode_legacy;
use super::*;
use moon_tape_model::tape::Side;
use std::sync::atomic::Ordering;

mod parity;
mod queue;
mod scale;

/// A file no collection is made of, as every test here but `spare`'s own means it.
fn spare_nothing() -> Spared {
    Spared::new(no_collections)
}

/// [`super::serve`] over such a file.
fn serve(
    conn: &rusqlite::Connection,
    op: Op,
    held: &mut i64,
    ceiling: impl FnMut() -> Option<i64>,
) -> Served {
    super::serve(conn, op, held, &mut spare_nothing(), ceiling)
}

/// [`super::prune`] over such a file.
fn prune(conn: &rusqlite::Connection, ceiling: Option<i64>) -> rusqlite::Result<i64> {
    super::prune(conn, ceiling, &mut spare_nothing())
}

/// A queued write must inherit the fixture clock after it leaves the caller's thread.
#[test]
fn writer_inherits_frozen_clock() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tape.sqlite");
    let timestamp_ms = 1_798_000_000_123_i64;
    let timestamp = std::time::UNIX_EPOCH + Duration::from_millis(timestamp_ms.unsigned_abs());
    let cache = {
        let _clock = crate::clock::freeze_clock(Some(timestamp));
        TradeCache::open_with_ceiling(path.clone(), || None).unwrap()
    };

    cache.insert("XALPHA", "UNIT_01", 1, 1, vec![], TileSource::Venue);
    cache.sync(Duration::from_secs(10)).unwrap();

    let conn = rusqlite::Connection::open(path).unwrap();
    let updated_ms: i64 = conn
        .query_row("SELECT updated_ms FROM packs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(updated_ms, timestamp_ms);
}

/// A SQLite VACUUM on the cache worker must preserve inserts on both sides of the queue boundary.
#[test]
fn full_compaction_preserves_queued_inserts() {
    // The disk reserve has its own tests. The queue invariant only needs a real SQLite VACUUM.
    let conn = conn();
    let (tx, ops) = mpsc::sync_channel(OP_QUEUE);
    let cache = TradeCache { tx };
    cache.insert("x", "M", 1, 1, vec![], TileSource::Venue);
    let (reply, rx) = mpsc::channel();
    cache.tx.send(Op::CompactFull { reply }).unwrap();
    cache.insert("x", "M", 3, 3, vec![], TileSource::Venue);
    let worker =
        std::thread::spawn(move || run(conn, ops, 0, (|| None, spare_nothing()), None, &mut None));

    let wait = Duration::from_secs(10);
    assert_eq!(rx.recv_timeout(wait).unwrap(), Ok(()));
    cache.sync(wait).unwrap();
    let spans = cache.held_spans_start("x", "M", 0, 4);
    assert_eq!(spans.recv_timeout(wait).unwrap().unwrap(), [(1, 1), (3, 3)]);
    assert_eq!(cache.compact_full(), Ok(Ok(())));
    drop(cache);
    worker.join().unwrap();
}

/// A live worker's late reply must differ from a dead queue or a dropped reply sender.
#[test]
fn full_compaction_distinguishes_timeout_from_dead_worker() {
    let (tx, rx) = mpsc::sync_channel(256);
    let cache = TradeCache { tx };
    assert_eq!(
        cache.compact_full_with_timeout(Duration::ZERO),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    let Op::CompactFull { reply } = rx.recv().unwrap() else {
        panic!("expected compaction");
    };
    // The queued work still exists after the caller's deadline.
    assert!(reply.send(Ok(())).is_err());
    drop(rx);
    assert_eq!(
        cache.compact_full(),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );

    let (tx, rx) = mpsc::sync_channel(256);
    let worker = std::thread::spawn(move || drop(rx.recv().unwrap()));
    assert_eq!(
        TradeCache { tx }.compact_full(),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    worker.join().unwrap();
}

/// Drive the actual queue worker with equal-sized synthetic packs and a fake disk probe.
fn disk_limited_worker(probe: DiskProbe, cap: fn() -> Option<i64>, retained: usize) {
    let dir = BenchDir::new("trade-disk-reserve");
    let path = dir.0.join("synthetic.sqlite");
    let conn = rusqlite::Connection::open(&path).unwrap();
    init_schema(&conn).unwrap();
    // Identical empty packs give each victim exactly the incoming pack's size.
    for i in 0..4 {
        insert_span(&conn, "x", "M", i, i, &[], TileSource::Venue, i).unwrap();
    }
    let held = held_bytes(&conn).unwrap();
    assert!(held > 0);
    let mut disk = DiskCeiling::new(path, probe);
    disk.interval = Duration::MAX;
    let limit = disk.limit(held, cap());
    let held = prune(&conn, limit).unwrap();
    let (tx, rx) = mpsc::sync_channel(256);
    let worker = std::thread::spawn(move || {
        run(
            conn,
            rx,
            held,
            (cap, spare_nothing()),
            Some(disk),
            &mut None,
        )
    });
    let cache = TradeCache { tx };
    for i in 4..24 {
        cache.insert("x", "M", i, i, vec![], TileSource::Venue);
        cache.sync(Duration::from_secs(5)).unwrap();
        let spans = cache.held_spans("x", "M", 0, 30).unwrap();
        let count = retained.min(i as usize + 1);
        assert_eq!(spans.len(), count, "insert {i}");
        if count > 0 {
            assert_eq!(spans.last(), Some(&(i, i)));
            assert_eq!(
                spans.first(),
                Some(&(i + 1 - count as i64, i + 1 - count as i64))
            );
        }
    }
    drop(cache);
    worker.join().unwrap();
}

/// Re-crediting disk headroom after each insert would retain more than six packs.
#[test]
fn disk_probe_budget_is_constant_between_consecutive_inserts() {
    disk_limited_worker(
        |dir| {
            let (main, wal) = crate::disk::db_sizes(&dir.join("synthetic.sqlite"));
            Some((
                2 * 1024 * 1024 * 1024 + (main + wal) / 2,
                20 * 1024 * 1024 * 1024,
            ))
        },
        max_bytes,
        6,
    );
}

/// Subtracting the physical shortfall on each insert would empty a non-shrinkable tape.
#[test]
fn disk_below_reserve_replaces_oldest_without_cascade() {
    disk_limited_worker(|_| Some((0, 20 * 1024 * 1024 * 1024)), max_bytes, 4);
}

/// Carrying a roomy sample into the first low-disk probe would let queued inserts grow the tape.
#[test]
fn disk_drop_below_reserve_discards_previous_roomy_limit() {
    let dir = BenchDir::new("trade-disk-drop");
    let path = dir.0.join("synthetic.sqlite");
    let conn = rusqlite::Connection::open(&path).unwrap();
    init_schema(&conn).unwrap();
    for i in 0..4 {
        insert_span(&conn, "x", "M", i, i, &[], TileSource::Venue, i).unwrap();
    }
    let mut held = held_bytes(&conn).unwrap();
    let original = held;
    let mut disk = DiskCeiling::new(path, |_| Some((u64::MAX, u64::MAX)));
    disk.interval = Duration::ZERO;
    assert_eq!(disk.limit(held, max_bytes()), max_bytes());
    disk.probe = |_| Some((0, 20 * 1024_u64.pow(3)));
    let (tx, rx) = mpsc::sync_channel(256);
    let cache = TradeCache { tx };
    for i in 4..24 {
        cache.insert("x", "M", i, i, vec![], TileSource::Venue);
        let snapshot = held;
        serve(&conn, rx.recv().unwrap(), &mut held, || {
            disk.limit(snapshot, max_bytes())
        });
        assert_eq!(held, original, "insert {i} grew the low-disk tape");
        let spans = read_spans(&conn, "x", "M", 0, 30).unwrap();
        assert_eq!(spans.len(), 4);
        assert_eq!(spans.last().unwrap().from_ms, i);
    }
}

/// A failed disk probe must still enforce the custom packed cap, including zero.
#[test]
fn disk_probe_failure_preserves_cap() {
    disk_limited_worker(|_| None, || Some(0), 0);
}

/// Both archive layouts use the end-bound index for the production blob read.
#[test]
fn overlap_reads_use_market_to_indexes_without_changing_archive_version() {
    let conn = conn();
    // Reopening an existing v3 archive adds indexes without dropping its rows.
    conn.execute(
        "INSERT INTO spans VALUES ('VENUE_A', 'XALPHA', 0, 9, X'', 0, 0)",
        [],
    )
    .unwrap();
    conn.execute_batch("DROP INDEX spans_market_to; DROP INDEX packs_market_to;")
        .unwrap();
    init_schema(&conn).unwrap();
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM spans", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0))
            .unwrap(),
        3
    );
    for table in Table::ALL {
        let mut statement = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {}", table.read_sql()))
            .unwrap();
        let plan = statement
            .query_map(rusqlite::params!["VENUE_A", "XALPHA", 5, 8], |row| {
                row.get::<_, String>(3)
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
            .join(" ");
        assert!(
            plan.contains(&format!("{}_market_to", table.name())),
            "{plan}"
        );
    }
}

/// The span-bounds read searches both tables by key, never scans them.
#[test]
fn span_bounds_read_uses_market_to_indexes() {
    let conn = conn();
    let mut statement = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {READ_SPAN_BOUNDS_SQL}"))
        .unwrap();
    let plan = statement
        .query_map(rusqlite::params!["VENUE_A", "XALPHA", 5, 8], |row| {
            row.get::<_, String>(3)
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
        .join(" ");
    // Each arm is a keyed index search, never a scan of the table.
    assert!(!plan.contains("SCAN"), "{plan}");
    for table in Table::ALL {
        assert!(plan.contains(&format!("SEARCH {}", table.name())), "{plan}");
    }
}

/// The worker answers raw rows and the reader decodes them into exactly what the in-thread
/// read returns.
#[test]
fn raw_read_decodes_to_the_in_thread_read() {
    let conn = conn();
    let ticks = |times: &[i64]| -> Vec<Tick> {
        times
            .iter()
            .map(|&t| Tick {
                time_ms: t as f64,
                price: 1.5,
                qty: 2.0,
                side: Side::Sell,
            })
            .collect()
    };
    let now = 1;
    insert_span(
        &conn,
        "VENUE_A",
        "XALPHA",
        0,
        99,
        &ticks(&[3, 50]),
        TileSource::Venue,
        now,
    )
    .unwrap();
    insert_span(
        &conn,
        "VENUE_A",
        "XALPHA",
        100,
        199,
        &ticks(&[150]),
        TileSource::Core,
        now,
    )
    .unwrap();
    let (reply, rx) = mpsc::channel();
    serve(
        &conn,
        Op::Read {
            exchange: "VENUE_A".into(),
            market: "XALPHA".into(),
            from_ms: 0,
            to_ms: 199,
            reply,
        },
        &mut 0,
        || None,
    );
    let (decoded, broken) = decode_raw(rx.recv().unwrap().unwrap(), "VENUE_A", "XALPHA");
    assert!(broken.is_empty());
    assert_eq!(
        format!("{decoded:?}"),
        format!(
            "{:?}",
            read_spans(&conn, "VENUE_A", "XALPHA", 0, 199).unwrap()
        )
    );
    assert_eq!(decoded.len(), 2);
}

/// A broken row reported by two readers is deleted once and lowers the byte count once.
#[test]
fn a_broken_row_reported_twice_lowers_the_count_once() {
    let conn = conn();
    conn.execute(
        "INSERT INTO packs VALUES ('VENUE_A', 'XALPHA', 0, 9, X'05ffffff', 5, 0, 0)",
        [],
    )
    .unwrap();
    let (reply, rx) = mpsc::channel();
    serve(
        &conn,
        Op::Read {
            exchange: "VENUE_A".into(),
            market: "XALPHA".into(),
            from_ms: 0,
            to_ms: 9,
            reply,
        },
        &mut 0,
        || None,
    );
    let raw = rx.recv().unwrap().unwrap();
    let (spans, first) = decode_raw(clone_raw(&raw), "VENUE_A", "XALPHA");
    let (_, second) = decode_raw(raw, "VENUE_A", "XALPHA");
    assert!(spans.is_empty());
    assert_eq!(first.len(), 1);
    let mut held = 100;
    for row in first.into_iter().chain(second) {
        serve(&conn, Op::DropBroken { row }, &mut held, || None);
    }
    assert_eq!(held, 96, "four blob bytes off, once");
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM packs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

/// A lost count bit must not turn a print into confirmed silence. A second reader can report
/// the same damage after a fresh copy has already reused the original rowid and packed length.
#[test]
fn a_damaged_count_leaves_a_gap_and_a_late_report_spares_the_refill() {
    let conn = conn();
    let print = tick(5, Side::Sell);
    let mut damaged = codec::encode(&[print]);
    damaged[0] = 0;
    conn.execute(
        "INSERT INTO packs VALUES ('x', 'M', 0, 9, ?1, 1, 0, 1)",
        [damaged],
    )
    .unwrap();
    let original_bytes = held_bytes(&conn).unwrap();
    let mut held = original_bytes;
    let raw = read_raw(&conn, "x", "M", 0, 9).unwrap();
    let (spans, mut first) = decode_raw(clone_raw(&raw), "x", "M");
    let (_, mut late) = decode_raw(raw, "x", "M");
    assert!(spans.is_empty(), "a damaged pack must not claim coverage");

    let row = first.pop().expect("damage reported");
    serve(&conn, Op::DropBroken { row }, &mut held, || None);
    assert_eq!(held, 0);
    let refill = Op::Insert {
        exchange: "x".into(),
        market: "M".into(),
        from_ms: 0,
        to_ms: 9,
        ticks: vec![print],
        source: TileSource::Venue,
        station: false,
    };
    serve(&conn, refill, &mut held, || None);
    assert_eq!(held, original_bytes);

    let row = late.pop().expect("the other reader saw the same damage");
    let restored_raw = read_raw(&conn, "x", "M", 0, 9).unwrap();
    assert_eq!(
        restored_raw[0].rowid, row.rowid,
        "fixture must reuse the rowid"
    );
    assert_eq!(restored_raw[0].blob.len(), row.blob.len());
    assert_ne!(restored_raw[0].blob, row.blob);
    serve(&conn, Op::DropBroken { row }, &mut held, || None);
    let restored = read_spans(&conn, "x", "M", 0, 9).unwrap();
    assert_eq!(times(&restored), vec![(0, 9, vec![5])]);
    assert_eq!(held, original_bytes);
}

/// A count-only repair keeps the same key, rowid and bytes. A delayed cleanup must
/// neither remove the now-valid quiet interval nor debit its bytes from the ceiling.
#[test]
fn a_late_report_spares_a_repaired_print_count() {
    let conn = conn();
    conn.execute(
        "INSERT INTO packs VALUES ('x', 'M', 0, 9, X'00', 1, 0, 1)",
        [],
    )
    .unwrap();
    let mut held = held_bytes(&conn).unwrap();
    let raw = read_raw(&conn, "x", "M", 0, 9).unwrap();
    let (spans, mut broken) = decode_raw(raw, "x", "M");
    assert!(spans.is_empty(), "the two counts disagree");
    let row = broken.pop().expect("count damage must be reported");
    conn.execute("UPDATE packs SET prints = 0", []).unwrap();
    serve(&conn, Op::DropBroken { row }, &mut held, || None);
    assert_eq!(held, 1);
    let restored = read_spans(&conn, "x", "M", 0, 9).unwrap();
    assert_eq!(times(&restored), vec![(0, 9, vec![])]);
}

/// Two prints at one timestamp still count twice. A mismatched row must leave a hole
/// even if its compressed stream alone decodes successfully.
#[test]
fn a_wrong_nonzero_count_reopens_only_the_damaged_interval() {
    let conn = conn();
    let prints = [tick(5, Side::Sell), tick(5, Side::Buy)];
    insert_span(&conn, "x", "M", 0, 9, &prints, TileSource::Venue, 1).unwrap();
    insert_span(&conn, "x", "M", 10, 19, &[], TileSource::Venue, 1).unwrap();
    conn.execute("UPDATE packs SET prints = 1 WHERE from_ms = 0", [])
        .unwrap();
    let spans = read_spans(&conn, "x", "M", 0, 19).unwrap();
    assert_eq!(times(&spans), vec![(10, 19, vec![])]);
    assert_eq!(
        read_span_bounds(&conn, "x", "M", 0, 19).unwrap(),
        [(10, 19)]
    );
    insert_span(&conn, "x", "M", 0, 19, &prints, TileSource::Core, 2).unwrap();
    let spans = read_spans(&conn, "x", "M", 0, 19).unwrap();
    assert_eq!(times(&spans), vec![(0, 9, vec![5, 5]), (10, 19, vec![])]);
}

/// SQLite can store non-integer counts. Recovery of one malformed pack must not hide a
/// healthy neighbour or delete a pack another reader has already repaired.
#[test]
fn malformed_sqlite_counts_are_local_to_their_own_packs() {
    let conn = conn();
    conn.execute_batch(
        "INSERT INTO packs VALUES ('x', 'M', 0, 9, X'00', 'broken', 0, 1);
         INSERT INTO packs VALUES ('x', 'M', 10, 19, X'00', 0.25, 0, 1);
         INSERT INTO packs VALUES ('x', 'M', 20, 29, X'00', 0, 0, 1);",
    )
    .unwrap();
    let raw = read_raw(&conn, "x", "M", 0, 29).unwrap();
    let (spans, broken) = decode_raw(raw, "x", "M");
    assert_eq!(times(&spans), vec![(20, 29, vec![])]);
    assert_eq!(broken.len(), 2);
    conn.execute("UPDATE packs SET prints = 0 WHERE from_ms = 0", [])
        .unwrap();
    let mut held = held_bytes(&conn).unwrap();
    for row in broken {
        serve(&conn, Op::DropBroken { row }, &mut held, || None);
    }
    assert_eq!(held, 2);
    assert_eq!(
        read_span_bounds(&conn, "x", "M", 0, 29).unwrap(),
        [(0, 9), (20, 29)]
    );
}

/// Give a second reader the same snapshot, including the count seen before a repair.
fn clone_raw(raw: &[RawSpan]) -> Vec<RawSpan> {
    raw.iter()
        .map(|r| RawSpan {
            table: r.table,
            rowid: r.rowid,
            from_ms: r.from_ms,
            to_ms: r.to_ms,
            blob: r.blob.clone(),
            source: r.source,
            prints: r.prints,
        })
        .collect()
}

/// SQL failure is retryable rather than a successful empty archive read.
#[test]
fn worker_read_preserves_sql_failure() {
    let conn = conn();
    conn.execute_batch("DROP TABLE packs").unwrap();
    let (reply, rx) = mpsc::channel();
    serve(
        &conn,
        Op::Read {
            exchange: "VENUE_A".into(),
            market: "XALPHA".into(),
            from_ms: 0,
            to_ms: 9,
            reply,
        },
        &mut 0,
        || None,
    );
    assert!(rx.recv().unwrap().is_err());
}

/// Measure page overhead and encoded payload through the recorder's production span writer.
#[test]
#[ignore = "synthetic tail storage measurement"]
fn measure_tail_storage_per_1000_deals() {
    let dir = BenchDir::new("tail-storage");
    println!("TAIL STORAGE: 1000 non-overlapping deals, CORE_A/XALPHA, 30s flushes");
    println!("DB+WAL after TRUNCATE checkpoint; MB = 1000000 bytes; payload = packs.ticks");
    println!("prints/s tail_s db_wal_bytes payload_bytes");
    let mut measurements = Vec::new();
    for (rate_label, step_ms) in [("0.5", 2000_i64), ("5", 200), ("50", 20)] {
        let mut sizes = Vec::new();
        for tail_s in [30_i64, 60, 300] {
            let path = dir.0.join(format!("tail-{step_ms}-{tail_s}.sqlite"));
            let conn = rusqlite::Connection::open(&path).unwrap();
            init_schema(&conn).unwrap();
            evict::make_shrinkable(&conn).unwrap();
            for deal in 0..1000_i64 {
                let close = 1_700_000_000_000 + deal * 600_000;
                for flush in 0..tail_s / 30 {
                    let from = close + flush * 30_000;
                    let ticks = (0..30_000 / step_ms)
                        .map(|i| {
                            let index = (deal * 300_000 + flush * 30_000) / step_ms + i;
                            // Deterministic changing prices and sizes avoid measuring constant columns.
                            Tick {
                                time_ms: (from + i * step_ms) as f64,
                                price: 100.0 + ((index * 17) % 997) as f32 * 0.001,
                                qty: 0.01 + ((index * 13) % 101) as f32 * 0.01,
                                side: if index % 2 == 0 {
                                    Side::Buy
                                } else {
                                    Side::Sell
                                },
                            }
                        })
                        .collect::<Vec<_>>();
                    let tx = conn.unchecked_transaction().unwrap();
                    insert_span(
                        &tx,
                        "CORE_A",
                        "XALPHA",
                        from,
                        from + 29_999,
                        &ticks,
                        TileSource::Core,
                        from + 30_000,
                    )
                    .unwrap();
                    tx.commit().unwrap();
                }
            }
            let payload: i64 = conn
                .query_row(
                    "SELECT COALESCE(SUM(LENGTH(ticks)), 0) FROM packs",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            let count: i64 = conn
                .query_row("SELECT SUM(prints) FROM packs", [], |row| row.get(0))
                .unwrap();
            assert_eq!(count, 1000 * tail_s * 1000 / step_ms);
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
                .unwrap();
            let wal_path = std::path::PathBuf::from(format!("{}-wal", path.display()));
            let wal = std::fs::metadata(wal_path).map_or(0, |m| m.len());
            assert_eq!(wal, 0);
            let bytes = std::fs::metadata(&path).unwrap().len() + wal;
            println!("{rate_label:>8} {tail_s:>6} {bytes:>12} {payload:>13}");
            sizes.push((bytes, payload));
        }
        measurements.push((rate_label, sizes));
    }
    println!("prints/s extra_s bytes/deal MB/1000_deals payload_B/deal payload_MB/1000");
    for (rate, sizes) in measurements {
        for (index, extra_s) in [(1, 30), (2, 270)] {
            let bytes = sizes[index].0 - sizes[0].0;
            let payload = sizes[index].1 - sizes[0].1;
            println!(
                "{rate:>8} {extra_s:>7} {:>10.3} {:>13.6} {:>14.3} {:>15.6}",
                bytes as f64 / 1000.0,
                bytes as f64 / 1_000_000.0,
                payload as f64 / 1000.0,
                payload as f64 / 1_000_000.0
            );
        }
    }
}

/// Milliseconds in a day, for stamps the tests spread a year apart.
const DAY_MS: i64 = 86_400_000;

/// A successful delete must report a failed page release separately; busy readers defer it.
#[test]
fn trim_start_reports_compaction() {
    let conn = conn();
    insert_span(
        &conn,
        "synthetic",
        "SYNUSDT",
        0,
        100,
        &[],
        TileSource::Core,
        1,
    )
    .unwrap();
    let (tx, rx) = mpsc::sync_channel(256);
    let cache = TradeCache { tx };
    let progress = Arc::new(TrimProgress::default());
    let done = cache.trim_start(
        Arc::new(KeepMap::new()),
        Compact::Incremental,
        Some(progress.clone()),
    );
    let mut held = held_bytes(&conn).unwrap();
    serve(&conn, rx.recv().unwrap(), &mut held, || None);
    let result = done.recv().unwrap().unwrap();
    assert_eq!(result.report.spans_dropped, 1);
    assert_eq!(result.compacted, Err(CompactFail::NotShrinkable));
    assert_eq!(progress.done.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert_eq!(progress.total.load(std::sync::atomic::Ordering::Relaxed), 1);
    evict::make_shrinkable(&conn).unwrap();
    insert_span(
        &conn,
        "synthetic",
        "SYNUSDT",
        0,
        100,
        &[],
        TileSource::Core,
        1,
    )
    .unwrap();
    let done = cache.trim_start(Arc::new(KeepMap::new()), Compact::Incremental, None);
    serve(&conn, rx.recv().unwrap(), &mut held, || None);
    let outcome = done.recv().unwrap().unwrap();
    assert_eq!(outcome.report.spans_dropped, 1);
    assert_eq!(outcome.compacted, Ok(()));
    let dir = BenchDir::new("synthetic-compaction");
    let path = dir.0.join("fixture.sqlite");
    let writer = rusqlite::Connection::open(&path).unwrap();
    init_schema(&writer).unwrap();
    evict::make_shrinkable(&writer).unwrap();
    writer.busy_timeout(Duration::ZERO).unwrap();
    insert_span(
        &writer,
        "synthetic",
        "SYNUSDT",
        0,
        100,
        &[],
        TileSource::Core,
        1,
    )
    .unwrap();
    let reader = rusqlite::Connection::open(&path).unwrap();
    reader.execute_batch("BEGIN; SELECT * FROM packs;").unwrap();
    let (tx, rx) = mpsc::sync_channel(256);
    let cache = TradeCache { tx };
    let done = cache.trim_start(Arc::new(KeepMap::new()), Compact::Incremental, None);
    let mut held = held_bytes(&writer).unwrap();
    serve(&writer, rx.recv().unwrap(), &mut held, || None);
    let outcome = done.recv().unwrap().unwrap();
    assert_eq!(outcome.report.spans_dropped, 1);
    assert_eq!(outcome.compacted, Err(CompactFail::Deferred));
    reader.execute_batch("ROLLBACK").unwrap();
    assert_eq!(trim::compact(&writer, Compact::Incremental), Ok(()));
}

/// A queued reservation must survive preceding inserts and release only at the writer barrier.
#[test]
fn queued_reservation_releases_after_writer_barrier() {
    /// Keep the caller's bytes reserved while the cache owns this queue token.
    struct Reservation(Arc<std::sync::atomic::AtomicU64>);
    impl Drop for Reservation {
        /// The production queue must drop the token only after preceding writes finish.
        fn drop(&mut self) {
            self.0.fetch_sub(9, Ordering::AcqRel);
        }
    }
    let pending = Arc::new(std::sync::atomic::AtomicU64::new(9));
    let (tx, rx) = mpsc::sync_channel(256);
    let cache = TradeCache { tx };
    cache.insert("synthetic", "SYNUSDT", 1, 2, Vec::new(), TileSource::Venue);
    cache.release_after_writes(Reservation(pending.clone()));
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    init_schema(&conn).unwrap();
    let mut held = 0;
    assert_eq!(pending.load(Ordering::Acquire), 9);
    serve(&conn, rx.recv().unwrap(), &mut held, || None);
    assert_eq!(pending.load(Ordering::Acquire), 9);
    assert_eq!(
        read_spans(&conn, "synthetic", "SYNUSDT", 1, 2)
            .unwrap()
            .iter()
            .map(|span| (span.from_ms, span.to_ms))
            .collect::<Vec<_>>(),
        vec![(1, 2)]
    );
    serve(&conn, rx.recv().unwrap(), &mut held, || None);
    assert_eq!(pending.load(Ordering::Acquire), 0);
}

/// Keeps synthetic SQLite fixtures isolated and removes them after connections close.
struct BenchDir(std::path::PathBuf);

impl BenchDir {
    /// Creates a unique temporary directory for one ignored benchmark.
    fn new(name: &str) -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!("{name}-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&path).expect("fixture directory");
        Self(path)
    }
}

impl Drop for BenchDir {
    /// Retries transient file locks briefly, leaving leftovers rather than panicking in Drop.
    fn drop(&mut self) {
        for attempt in 0..50 {
            match std::fs::remove_dir_all(&self.0) {
                Ok(()) => return,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
                Err(_) if attempt < 49 => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(_) => return,
            }
        }
    }
}

/// Seeds 600k non-overlapping spans with one million ticks using the production writer.
fn bench_trade_fixture(dir: &BenchDir) -> std::path::PathBuf {
    let path = dir.0.join("synthetic.sqlite");
    let conn = rusqlite::Connection::open(&path).expect("fixture database");
    init_schema(&conn).expect("fixture schema");
    let setup = std::time::Instant::now();
    let tx = conn.unchecked_transaction().expect("fixture transaction");
    for market in 0..300 {
        let market = format!("SYN{market:04}-USDT");
        // Descending inserts leave no earlier rows for the writer's from_ms range scan.
        for span in (0..2_000).rev() {
            let from = span * 1_000;
            let ticks = if span % 3 == 0 {
                vec![tick(from + 100, Side::Buy)]
            } else {
                vec![tick(from + 100, Side::Buy), tick(from + 200, Side::Sell)]
            };
            insert_span(
                &tx,
                "synx",
                &market,
                from,
                from + 499,
                &ticks,
                TileSource::Core,
                from,
            )
            .expect("fixture span");
        }
    }
    tx.commit().expect("fixture commit");
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .expect("checkpoint");
    assert!(
        !read_spans(&conn, "synx", "SYN0000-USDT", 1_999_000, 1_999_499)
            .expect("fixture read")
            .is_empty()
    );
    println!(
        "[bench] trade_fixture markets=300 spans_per_market=2000 spans=600000 ticks=999900 setup_ms={:.3}",
        setup.elapsed().as_secs_f64() * 1e3
    );
    path
}

/// Measures standalone production prune with committed chunks against a fresh populated file.
#[test]
#[ignore = "synthetic performance baseline"]
fn bench_trade_trim_to_ceiling() {
    let dir = BenchDir::new("bench-trade-trim");
    let path = bench_trade_fixture(&dir);
    let mut total = Duration::ZERO;
    for repetition in 0..3 {
        let copy = dir.0.join(format!("trim-{repetition}.sqlite"));
        std::fs::copy(&path, &copy).expect("fresh populated copy");
        let conn = rusqlite::Connection::open(copy).expect("trim database");
        init_schema(&conn).expect("trim schema");
        let held = held_bytes(&conn).expect("held bytes");
        let started = std::time::Instant::now();
        let after = prune(&conn, Some(held / 2)).expect("ceiling trim");
        let elapsed = started.elapsed();
        total += elapsed;
        assert!(after > 0);
        println!(
            "[bench] bench_trade_trim_to_ceiling repetition={repetition} trim_ms={:.3} before_bytes={held} after_bytes={after}",
            elapsed.as_secs_f64() * 1e3
        );
    }
    println!(
        "[bench] bench_trade_trim_to_ceiling mean_ms={:.3}",
        total.as_secs_f64() * 1e3 / 3.0
    );
}

/// Measures gap slicing and persistence with 200 held islands and 200k incoming ticks.
#[test]
#[ignore = "synthetic performance baseline"]
fn bench_trade_persist_many_gaps() {
    let dir = BenchDir::new("bench-trade-gaps");
    let path = bench_trade_fixture(&dir);
    let ticks: Vec<_> = (0..200_000).map(|time| tick(time, Side::Buy)).collect();
    let mut total = Duration::ZERO;
    for repetition in 0..3 {
        let copy = dir.0.join(format!("gaps-{repetition}.sqlite"));
        std::fs::copy(&path, &copy).expect("fresh populated copy");
        let conn = rusqlite::Connection::open(copy).expect("gap database");
        init_schema(&conn).expect("gap schema");
        // A separate synthetic market has exactly 200 islands, leaving 201 uncovered gaps.
        let tx = conn.unchecked_transaction().expect("island transaction");
        for island in (0..200).rev() {
            let from = island * 1_000 + 250;
            insert_span(
                &tx,
                "synx",
                "SYN0300-USDT",
                from,
                from + 249,
                &[tick(from, Side::Buy)],
                TileSource::Core,
                1,
            )
            .expect("held island");
        }
        tx.commit().expect("island commit");
        let started = std::time::Instant::now();
        let written = insert_span(
            &conn,
            "synx",
            "SYN0300-USDT",
            0,
            199_999,
            &ticks,
            TileSource::Core,
            2,
        )
        .expect("persist gaps");
        let elapsed = started.elapsed();
        total += elapsed;
        assert!(written > 0);
        println!(
            "[bench] bench_trade_persist_many_gaps repetition={repetition} persist_ms={:.3} incoming_ticks=200000 held_islands=200 gaps=201 written_bytes={written}",
            elapsed.as_secs_f64() * 1e3
        );
    }
    println!(
        "[bench] bench_trade_persist_many_gaps mean_ms={:.3}",
        total.as_secs_f64() * 1e3 / 3.0
    );
}

/// Measures late-window overlap decoding after many earlier spans and prints both query plans.
#[test]
#[ignore = "synthetic performance baseline"]
fn bench_trade_overlap_read() {
    let dir = BenchDir::new("bench-trade-overlap");
    let path = bench_trade_fixture(&dir);
    let conn = rusqlite::Connection::open(&path).expect("read database");
    init_schema(&conn).expect("read schema");
    for table in Table::ALL {
        let sql = format!(
            "EXPLAIN QUERY PLAN SELECT rowid, from_ms, to_ms, ticks, source FROM {} WHERE exchange = ?1 AND market = ?2 AND to_ms >= ?3 AND from_ms <= ?4",
            table.name()
        );
        let mut stmt = conn.prepare(&sql).expect("explain overlap");
        let plans = stmt
            .query_map(
                rusqlite::params!["synx", "SYN0000-USDT", 1_990_000, 1_999_499],
                |row| row.get::<_, String>(3),
            )
            .expect("query plan");
        for plan in plans {
            println!(
                "[bench] bench_trade_overlap_read table={} query_plan={}",
                table.name(),
                plan.expect("plan row")
            );
        }
    }
    let mut total = Duration::ZERO;
    for repetition in 0..3 {
        let started = std::time::Instant::now();
        let mut count = 0;
        for _ in 0..1_000 {
            let spans = read_spans(&conn, "synx", "SYN0000-USDT", 1_990_000, 1_999_499)
                .expect("overlap read");
            count += spans.len();
            std::hint::black_box(spans);
        }
        let elapsed = started.elapsed();
        total += elapsed;
        assert!(count > 0);
        println!(
            "[bench] bench_trade_overlap_read repetition={repetition} reads=1000 total_ms={:.3} spans_read={count}",
            elapsed.as_secs_f64() * 1e3
        );
    }
    println!(
        "[bench] bench_trade_overlap_read mean_us_per_read={:.3} file_bytes={}",
        total.as_secs_f64() * 1e6 / 3_000.0,
        std::fs::metadata(&path).expect("fixture size").len()
    );
}

fn conn() -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().expect("in-memory db");
    init_schema(&conn).expect("schema");
    conn
}

/// Transactions must keep the oldest-first cut identical across legacy and packed rows.
#[test]
fn trade_trim_same_survivors() {
    let conn = conn();
    for (from, updated) in [(0, 10), (100, 50), (200, 30)] {
        file_legacy(
            &conn,
            "SYN0000-USDT",
            from,
            from + 49,
            &[tick(from + 5, Side::Buy)],
            updated,
        );
    }
    for (from, updated) in [(300, 40), (400, 20), (500, 60)] {
        insert_span(
            &conn,
            "x",
            "SYN0000-USDT",
            from,
            from + 49,
            &[tick(from + 5, Side::Sell)],
            TileSource::Core,
            updated,
        )
        .expect("packed row");
    }
    let held = held_bytes(&conn).expect("held");
    // Independent cut: ages 10, 20 and 30 remove legacy rowids 1/3 and packed rowid 2.
    let victim_bytes: i64 = conn
        .query_row(
            "SELECT (SELECT SUM(LENGTH(ticks)) FROM spans WHERE rowid IN (1,3))
              + (SELECT LENGTH(ticks) FROM packs WHERE rowid=2)",
            [],
            |r| r.get(0),
        )
        .expect("expected cut bytes");
    let ceiling = held - victim_bytes;
    let after = prune(&conn, Some(ceiling)).expect("standalone prune");
    let rowids = |table| -> Vec<i64> {
        conn.prepare(&format!("SELECT rowid FROM {table} ORDER BY rowid"))
            .expect("rowid query")
            .query_map([], |r| r.get(0))
            .expect("rowids")
            .collect::<Result<_, _>>()
            .expect("rowid rows")
    };
    assert_eq!(rowids("spans"), vec![2]);
    assert_eq!(rowids("packs"), vec![1, 3]);
    assert!(after <= ceiling);
    assert_eq!(after, held_bytes(&conn).expect("held after"));
    let mut carried = after;
    serve(
        &conn,
        Op::Insert {
            exchange: "x".into(),
            market: "SYN0000-USDT".into(),
            from_ms: 600,
            to_ms: 649,
            ticks: vec![tick(605, Side::Buy)],
            source: TileSource::Core,
            station: false,
        },
        &mut carried,
        || Some(0),
    );
    assert_eq!(
        carried, 0,
        "post-insert standalone trim must meet its ceiling"
    );
    assert_eq!(held_bytes(&conn).expect("post-insert bytes"), 0);
}

/// Chunking must stop at its victim limit and keep the same oldest-first survivors across commits.
#[test]
fn trade_trim_chunks_same_survivors() {
    let conn = conn();
    for index in 0..256_i64 {
        let from = index * 100;
        // Same-age legacy/packed pairs exercise the existing table-order tie break.
        let updated = index / 2;
        if index % 2 == 0 {
            file_legacy(
                &conn,
                "SYN0000-USDT",
                from,
                from + 49,
                &[tick(from + 5, Side::Buy)],
                updated,
            );
        } else {
            insert_span(
                &conn,
                "x",
                "SYN0000-USDT",
                from,
                from + 49,
                &[tick(from + 5, Side::Sell)],
                TileSource::Core,
                updated,
            )
            .expect("packed row");
        }
    }
    let held = held_bytes(&conn).expect("held");
    let victim_bytes: i64 = conn
        .query_row(
            "SELECT (SELECT SUM(LENGTH(ticks)) FROM spans WHERE updated_ms < 100)
              + (SELECT SUM(LENGTH(ticks)) FROM packs WHERE updated_ms < 100)",
            [],
            |r| r.get(0),
        )
        .expect("independent 200-victim cut");
    let ceiling = held - victim_bytes;
    {
        let tx = conn
            .unchecked_transaction()
            .expect("limit probe transaction");
        let kept = KeepMap::new();
        let after = trim_to_ceiling(&tx, held, Some(ceiling), Some(64), &kept, &mut Vec::new())
            .expect("one chunk");
        let count: i64 = tx
            .query_row(
                "SELECT (SELECT COUNT(*) FROM spans) + (SELECT COUNT(*) FROM packs)",
                [],
                |r| r.get(0),
            )
            .expect("remaining rows");
        assert_eq!(
            count, 192,
            "one chunk removes exactly 64 of the 200 victims"
        );
        assert!(after > ceiling);
        assert_eq!(after, held_bytes(&tx).expect("chunk held"));
        tx.rollback()
            .expect("restore all rows before production prune");
    }
    let after = prune(&conn, Some(ceiling)).expect("chunked standalone prune");
    for table in ["spans", "packs"] {
        let rowids: Vec<i64> = conn
            .prepare(&format!("SELECT rowid FROM {table} ORDER BY rowid"))
            .expect("rowid query")
            .query_map([], |r| r.get(0))
            .expect("rowids")
            .collect::<Result<_, _>>()
            .expect("rowid rows");
        assert_eq!(rowids, (101..=128).collect::<Vec<_>>(), "{table} survivors");
    }
    assert!(after <= ceiling);
    assert_eq!(after, held_bytes(&conn).expect("held after"));
}

/// The pre-optimization filter is an independent oracle for gap membership and encoded bytes.
fn old_filter_gap_blobs(ticks: &[Tick], gaps: &[(i64, i64)]) -> Vec<(i64, i64, Vec<u8>, i64)> {
    let mut sorted: Vec<_> = ticks
        .iter()
        .copied()
        .filter(|t| t.time_ms.is_finite())
        .collect();
    sorted.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
    gaps.iter()
        .map(|&(from, to)| {
            let inside: Vec<_> = sorted
                .iter()
                .copied()
                .filter(|t| {
                    let stamp = t.time_ms as i64;
                    stamp >= from && stamp <= to
                })
                .collect();
            (from, to, codec::encode(&inside), inside.len() as i64)
        })
        .collect()
}

/// Replacing integer-cast gap boundaries or dropping duplicate prints changes persistent bytes.
#[test]
fn trade_persist_blobs_identical() {
    let conn = conn();
    file_legacy(&conn, "SYN0000-USDT", 10, 19, &[tick(15, Side::Buy)], 1);
    insert_span(
        &conn,
        "x",
        "SYN0000-USDT",
        40,
        49,
        &[tick(45, Side::Sell)],
        TileSource::Core,
        1,
    )
    .expect("held packed island");
    let ticks: Vec<_> = [
        59.5,
        9.5,
        20.0,
        39.5,
        19.5,
        49.5,
        -0.5,
        9.5,
        9.0,
        10.0,
        40.0,
        50.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ]
    .into_iter()
    .enumerate()
    .map(|(index, time_ms)| Tick {
        time_ms,
        price: 1.0 + index as f32,
        qty: 2.0 + index as f32,
        side: if index % 2 == 0 {
            Side::Buy
        } else {
            Side::Sell
        },
    })
    .collect();
    // Explicit gap bounds are independent of both the old and optimized membership loops.
    let expected = old_filter_gap_blobs(&ticks, &[(0, 9), (20, 39), (50, 59)]);
    insert_span(
        &conn,
        "x",
        "SYN0000-USDT",
        0,
        59,
        &ticks,
        TileSource::Core,
        2,
    )
    .expect("persist incoming span");
    let actual: Vec<(i64, i64, Vec<u8>, i64)> = conn.prepare(
        "SELECT from_ms, to_ms, ticks, prints FROM packs WHERE exchange='x' AND market='SYN0000-USDT' AND updated_ms=2 ORDER BY from_ms"
    ).expect("written packs").query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .expect("pack rows").collect::<Result<_, _>>().expect("packed data");
    assert_eq!(actual, expected);
}

fn tick(time_ms: i64, side: Side) -> Tick {
    Tick {
        time_ms: time_ms as f64,
        price: 1.5,
        qty: 2.25,
        side,
    }
}

/// The source rides the row and comes back with it.
#[test]
fn a_span_keeps_its_source() {
    let conn = conn();
    insert_span(
        &conn,
        "x",
        "M",
        0,
        99,
        &[tick(50, Side::Buy)],
        TileSource::Core,
        1,
    )
    .expect("core");
    insert_span(&conn, "x", "M", 100, 199, &[], TileSource::Venue, 1).expect("venue");
    let spans = read_spans(&conn, "x", "M", 0, 1_000).expect("read");
    assert_eq!(
        spans.iter().map(|s| s.source).collect::<Vec<_>>(),
        vec![TileSource::Core, TileSource::Venue]
    );
}

/// A row as an older build filed it: the legacy table, fixed-width rows.
fn file_legacy(
    conn: &rusqlite::Connection,
    market: &str,
    from_ms: i64,
    to_ms: i64,
    ticks: &[Tick],
    updated_ms: i64,
) {
    conn.execute(
        "INSERT INTO spans(exchange, market, from_ms, to_ms, ticks, source, updated_ms)
         VALUES('x', ?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![
            market,
            from_ms,
            to_ms,
            encode_legacy(ticks),
            TileSource::Core.code(),
            updated_ms
        ],
    )
    .expect("legacy row");
}

fn rows_in(conn: &rusqlite::Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .expect("count")
}

fn times(spans: &[StoredSpan]) -> Vec<(i64, i64, Vec<i64>)> {
    spans
        .iter()
        .map(|s| {
            (
                s.from_ms,
                s.to_ms,
                s.ticks.iter().map(|t| t.time_ms as i64).collect(),
            )
        })
        .collect()
}

/// A span round-trips whole: bounds, every print with its stamp, price, size and side.
#[test]
fn a_span_round_trips_with_its_prints() {
    let conn = conn();
    let rows = vec![tick(1_700, Side::Sell), tick(1_100, Side::Buy)];
    insert_span(
        &conn,
        "3:00000000",
        "BTCUSDT",
        1_000,
        1_999,
        &rows,
        TileSource::Venue,
        10,
    )
    .expect("insert");
    let spans = read_spans(&conn, "3:00000000", "BTCUSDT", 0, 5_000).expect("read");
    assert_eq!(times(&spans), vec![(1_000, 1_999, vec![1_100, 1_700])]);
    let first = &spans[0].ticks[0];
    assert_eq!(first.price, 1.5);
    assert_eq!(first.qty, 2.25);
    assert_eq!(first.side, Side::Buy);
    assert_eq!(spans[0].ticks[1].side, Side::Sell);
}

/// A second span overlapping a stored one files only its gaps, never the held stretch again.
#[test]
fn overlapping_insert_files_only_the_gaps() {
    let conn = conn();
    insert_span(
        &conn,
        "x",
        "M",
        1_000,
        1_999,
        &[tick(1_500, Side::Buy)],
        TileSource::Venue,
        10,
    )
    .expect("first");
    insert_span(
        &conn,
        "x",
        "M",
        500,
        2_499,
        &[
            tick(700, Side::Buy),
            tick(1_500, Side::Buy),
            tick(2_300, Side::Buy),
        ],
        TileSource::Venue,
        11,
    )
    .expect("second");
    let spans = read_spans(&conn, "x", "M", 0, 5_000).expect("read");
    assert_eq!(
        times(&spans),
        vec![
            (500, 999, vec![700]),
            (1_000, 1_999, vec![1_500]),
            (2_000, 2_499, vec![2_300]),
        ]
    );
    // Covered whole: nothing more is written.
    insert_span(
        &conn,
        "x",
        "M",
        600,
        2_400,
        &[tick(800, Side::Buy)],
        TileSource::Venue,
        12,
    )
    .expect("third");
    assert_eq!(rows_in(&conn, "packs"), 3);
}

/// An empty span is stored and read back as an answer, and only spans touching the range come.
#[test]
fn empty_spans_persist_and_reads_are_ranged() {
    let conn = conn();
    insert_span(&conn, "x", "M", 1_000, 1_999, &[], TileSource::Venue, 10).expect("empty");
    insert_span(
        &conn,
        "x",
        "M",
        9_000,
        9_999,
        &[tick(9_500, Side::Buy)],
        TileSource::Venue,
        10,
    )
    .expect("far");
    insert_span(
        &conn,
        "y",
        "M",
        1_000,
        1_999,
        &[tick(1_500, Side::Buy)],
        TileSource::Venue,
        10,
    )
    .expect("other key");
    let spans = read_spans(&conn, "x", "M", 1_500, 2_500).expect("read");
    assert_eq!(times(&spans), vec![(1_000, 1_999, vec![])]);
}

/// A recognized v2 layout is reset and then preserves current-format rows on reopen.
#[test]
fn the_known_v2_layout_is_reset_at_open() {
    let conn = rusqlite::Connection::open_in_memory().expect("in-memory db");
    conn.execute_batch(
        "CREATE TABLE spans(exchange TEXT, market TEXT, from_ms INTEGER, to_ms INTEGER,
                            ticks BLOB NOT NULL, updated_ms INTEGER, PRIMARY KEY(exchange, market, from_ms));
         INSERT INTO spans VALUES('x', 'M', 0, 99, X'0102030405060708090a0b0c0d0e0f10', 1);
         PRAGMA user_version = 2;",
    )
    .expect("old layout");
    init_schema(&conn).expect("schema");
    assert!(
        read_spans(&conn, "x", "M", 0, 1_000)
            .expect("read")
            .is_empty()
    );
    let version: i32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION);
    // Same layout: reopening keeps what is there.
    insert_span(
        &conn,
        "x",
        "M",
        0,
        99,
        &[tick(50, Side::Buy)],
        TileSource::Venue,
        1,
    )
    .expect("insert");
    init_schema(&conn).expect("schema again");
    assert_eq!(
        times(&read_spans(&conn, "x", "M", 0, 1_000).expect("read")),
        vec![(0, 99, vec![50])]
    );
}

/// Version stamps alone must never authorize resetting a foreign database.
#[test]
fn foreign_trade_files_are_rejected_without_dropping_tables() {
    for version in [0, 2, SCHEMA_VERSION, 99] {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE spans(marker TEXT); INSERT INTO spans VALUES('UNIT_01');")
            .unwrap();
        conn.pragma_update(None, "user_version", version).unwrap();
        assert!(init_schema(&conn).is_err());
        assert_eq!(
            conn.query_row("SELECT marker FROM spans", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            "UNIT_01"
        );
        assert_eq!(
            conn.query_row("PRAGMA user_version", [], |row| row.get::<_, i32>(0))
                .unwrap(),
            version
        );
    }

    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE unrelated(marker TEXT); INSERT INTO unrelated VALUES('UNIT_01');",
    )
    .unwrap();
    assert!(init_schema(&conn).is_err());
    assert_eq!(
        conn.query_row("SELECT marker FROM unrelated", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        "UNIT_01"
    );
}

/// A pre-version crash or a historical stamp can leave tables the store can safely reset.
#[test]
fn resets_recognized_trade_tables_with_unstamped_or_older_layouts() {
    for version in [0, 1, 2] {
        let conn = conn();
        insert_span(
            &conn,
            "CORE_A",
            "XALPHA",
            1000,
            2000,
            &[tick(1500, Side::Buy)],
            TileSource::Core,
            1,
        )
        .unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM packs", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            1
        );
        conn.pragma_update(None, "user_version", version).unwrap();
        init_schema(&conn).unwrap();
        assert_eq!(
            conn.query_row("PRAGMA user_version", [], |row| row.get::<_, i32>(0))
                .unwrap(),
            SCHEMA_VERSION
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM packs", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}

/// An unsupported stamp must protect rows even when both tables match the current layout.
#[test]
fn unsupported_versions_leave_recognized_tape_intact() {
    for version in [-1, 4, 99] {
        let conn = conn();
        insert_span(
            &conn,
            "CORE_A",
            "XALPHA",
            1000,
            2000,
            &[tick(1500, Side::Buy)],
            TileSource::Core,
            1,
        )
        .unwrap();
        file_legacy(&conn, "XALPHA", 100, 200, &[tick(150, Side::Sell)], 1);
        conn.pragma_update(None, "user_version", version).unwrap();
        assert!(init_schema(&conn).is_err(), "accepted version {version}");
        for table in ["spans", "packs"] {
            let count = conn
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap();
            assert_eq!(count, 1, "{table} lost a row for version {version}");
        }
        assert_eq!(
            conn.query_row("PRAGMA user_version", [], |row| row.get::<_, i32>(0))
                .unwrap(),
            version
        );
    }
}

/// The offset-walk repair drops Gate futures VENUE spans once: the core's own spans of the same
/// market stay, other venues' spans stay, and a second open drops nothing more.
#[test]
fn the_gate_futures_repair_drops_only_venue_spans_of_that_platform_once() {
    let conn = conn();
    // 9 = Gate futures, 8 = Gate spot, 4 = Binance futures (`venue::venue`).
    // Distinct stretches per row: the store files only what is not yet held.
    for (key, source, from_ms) in [
        ("9:00000000", TileSource::Venue, 0),
        ("9:00000000", TileSource::Core, 100),
        ("8:00000000", TileSource::Venue, 0),
        ("4:00000000", TileSource::Venue, 0),
    ] {
        insert_span(
            &conn,
            key,
            "M",
            from_ms,
            from_ms + 99,
            &[tick(from_ms + 50, Side::Buy)],
            source,
            1,
        )
        .expect("insert");
    }
    conn.execute("DELETE FROM repairs", [])
        .expect("forget the repair");
    repair_gate_futures_offset_walks(&conn).expect("repair");
    let sources = |key: &str| -> Vec<i64> {
        conn.prepare("SELECT source FROM packs WHERE exchange = ?1 ORDER BY source")
            .expect("prepare")
            .query_map([key], |r| r.get(0))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows")
    };
    assert_eq!(
        sources("9:00000000"),
        vec![1],
        "the venue span went, the core's stayed"
    );
    assert_eq!(sources("8:00000000"), vec![0]);
    assert_eq!(sources("4:00000000"), vec![0]);
    // Recorded: a venue span filed after the repair survives the next open.
    insert_span(
        &conn,
        "9:00000000",
        "M",
        200,
        299,
        &[tick(250, Side::Buy)],
        TileSource::Venue,
        2,
    )
    .expect("insert");
    init_schema(&conn).expect("schema again");
    assert_eq!(sources("9:00000000"), vec![0, 1]);
    assert!(
        !exchange_key_is_gate_futures("x:1"),
        "an unknown ordinal is left alone"
    );
}

/// Age alone drops nothing — a span untouched for a year is kept whole — and the byte ceiling
/// drops the spans written longest ago first.
#[test]
fn prune_applies_only_the_byte_ceiling_never_an_age_limit() {
    let conn = conn();
    let now = 400 * DAY_MS;
    insert_span(
        &conn,
        "x",
        "M",
        0,
        99,
        &[tick(50, Side::Buy)],
        TileSource::Venue,
        now - 365 * DAY_MS,
    )
    .expect("old");
    insert_span(
        &conn,
        "x",
        "M",
        100,
        199,
        &[tick(150, Side::Buy)],
        TileSource::Venue,
        now - DAY_MS,
    )
    .expect("fresh");
    // A ceiling of this test's own, so nothing here reads a `storage.toml`.
    let ceiling: i64 = 4 * 1024;
    let held = prune(&conn, Some(ceiling)).expect("prune");
    assert_eq!(
        held,
        held_bytes(&conn).expect("bytes"),
        "both prints kept: age is not a rule"
    );
    assert!(held < ceiling);
    let spans = read_spans(&conn, "x", "M", 0, 1_000).expect("read");
    assert_eq!(
        times(&spans),
        vec![(0, 99, vec![50]), (100, 199, vec![150])]
    );
    // Well past the ceiling: fake it by filing one huge span written more recently than the
    // year-old one — the year-old span goes first, then the huge one, and the fresh one stays.
    // Filed in the legacy layout, which does not compress, so the ceiling is crossed for sure
    // and the eviction is seen to pick across both tables.
    let huge: Vec<Tick> = (0..(ceiling / codec::LEGACY_ROW_BYTES as i64 + 10))
        .map(|i| tick(1_000 + i, Side::Buy))
        .collect();
    file_legacy(&conn, "H", 1_000, 1_000_000_000, &huge, now - 2 * DAY_MS);
    let held = prune(&conn, Some(ceiling)).expect("prune again");
    assert!(held <= ceiling);
    assert!(
        read_spans(&conn, "x", "H", 0, i64::MAX)
            .expect("read huge")
            .is_empty(),
        "the spans written longest ago paid for the ceiling"
    );
    assert_eq!(
        times(&read_spans(&conn, "x", "M", 0, 1_000).expect("read")),
        vec![(100, 199, vec![150])]
    );
}

/// With no ceiling everything is kept, however old: a span last touched at the epoch survives
/// an open a year later.
#[test]
fn no_ceiling_keeps_everything() {
    let conn = conn();
    let rows: Vec<Tick> = (0..500).map(|i| tick(1_000 + i, Side::Buy)).collect();
    insert_span(&conn, "x", "M", 1_000, 1_999, &rows, TileSource::Venue, 10).expect("insert");
    let held = prune(&conn, None).expect("prune");
    assert_eq!(held, held_bytes(&conn).expect("bytes"));
    assert_eq!(
        read_spans(&conn, "x", "M", 0, 5_000).expect("read")[0]
            .ticks
            .len(),
        500
    );
}

/// Whoever listed the held prints learns that some were let go, by a cleaning and by the ceiling
/// alike. The counter is the process's, so a neighbour's cleaning can only move it further.
///
/// Mutation: drop either note, and a page goes on offering tapes the file has let go.
#[test]
fn prints_let_go_are_told() {
    let dir = tempfile::tempdir().unwrap();
    let cache =
        TradeCache::open_with_ceiling(dir.path().join("tape.sqlite"), || None).expect("open");
    let rows: Vec<Tick> = (0..500).map(|i| tick(1_000 + i, Side::Buy)).collect();
    cache.insert("x", "M", 1_000, 1_999, rows.clone(), TileSource::Venue);
    let before = cleanings();
    let report = cache.trim(Arc::new(KeepMap::new())).unwrap().unwrap();
    assert!(!report.is_empty() && cleanings() > before);

    let conn = conn();
    insert_span(&conn, "x", "M", 1_000, 1_999, &rows, TileSource::Venue, 10).expect("insert");
    let before = cleanings();
    assert_eq!(prune(&conn, Some(0)).expect("prune"), 0);
    assert!(cleanings() > before);
}

/// The bounds read answers what is held over a stretch — every span that touches it, in order,
/// the empty ones included — without the prints.
#[test]
fn span_bounds_answer_what_is_held_without_the_prints() {
    let conn = conn();
    for (from, to) in [(3_000, 3_999), (1_000, 1_999), (9_000, 9_999)] {
        insert_span(&conn, "x", "M", from, to, &[], TileSource::Venue, 1).expect("insert");
    }
    insert_span(&conn, "x", "OTHER", 1_000, 1_999, &[], TileSource::Venue, 1).expect("insert");
    let held = read_span_bounds(&conn, "x", "M", 1_500, 3_500).expect("read");
    assert_eq!(held, vec![(1_000, 1_999), (3_000, 3_999)]);
    assert!(
        read_span_bounds(&conn, "x", "M", 5_000, 6_000)
            .expect("read")
            .is_empty()
    );
}

/// A file an older build wrote is served as it is: legacy rows and packed rows come back
/// together, in order, and a new answer files only around what the legacy rows hold.
#[test]
fn legacy_rows_are_read_and_respected_before_they_are_moved() {
    let conn = conn();
    file_legacy(&conn, "M", 1_000, 1_999, &[tick(1_500, Side::Sell)], 5);
    insert_span(
        &conn,
        "x",
        "M",
        500,
        2_499,
        &[
            tick(700, Side::Buy),
            tick(1_500, Side::Buy),
            tick(2_300, Side::Buy),
        ],
        TileSource::Venue,
        11,
    )
    .expect("insert");
    let spans = read_spans(&conn, "x", "M", 0, 5_000).expect("read");
    assert_eq!(
        times(&spans),
        vec![
            (500, 999, vec![700]),
            (1_000, 1_999, vec![1_500]),
            (2_000, 2_499, vec![2_300]),
        ]
    );
    assert_eq!(
        spans[1].source,
        TileSource::Core,
        "the legacy row, untouched"
    );
    assert_eq!(spans[1].ticks[0].side, Side::Sell);
    assert_eq!(
        read_span_bounds(&conn, "x", "M", 0, 5_000).expect("bounds"),
        vec![(500, 999), (1_000, 1_999), (2_000, 2_499)]
    );
}

/// The move takes every legacy row into the packed table in batches, each print, bound, source
/// and write stamp intact, and leaves nothing behind or doubled.
#[test]
fn a_repack_moves_every_legacy_row_intact() {
    let conn = conn();
    for i in 0..6i64 {
        let from = i * 10_000;
        let prints: Vec<Tick> = (0..300)
            .map(|k| Tick {
                time_ms: (from + k * 7) as f64,
                price: 10.0 + k as f32 * 0.25,
                qty: 0.5 + k as f32,
                side: if k % 3 == 0 { Side::Sell } else { Side::Buy },
            })
            .collect();
        file_legacy(&conn, "M", from, from + 9_999, &prints, 100 + i);
    }
    // An empty answer is a span too.
    file_legacy(&conn, "M", 90_000, 90_999, &[], 1);
    let before = read_spans(&conn, "x", "M", 0, i64::MAX).expect("before");
    let legacy_bytes = held_bytes(&conn).expect("bytes");
    let mut held = legacy_bytes;
    // A budget of about one row: several batches, the last one reporting nothing left.
    let mut batches = 0;
    loop {
        let batch = repack_batch(&conn, 300 * codec::LEGACY_ROW_BYTES as i64).expect("batch");
        held += batch.packed_bytes - batch.legacy_bytes;
        batches += 1;
        if !batch.more {
            break;
        }
    }
    assert!(batches > 1, "the budget split the move");
    assert_eq!(rows_in(&conn, "spans"), 0);
    assert_eq!(rows_in(&conn, "packs"), 7);
    assert_eq!(
        held,
        held_bytes(&conn).expect("bytes"),
        "the carried count is the file's"
    );
    assert!(
        held * 2 < legacy_bytes,
        "{held} packed against {legacy_bytes} legacy"
    );
    let after = read_spans(&conn, "x", "M", 0, i64::MAX).expect("after");
    assert_eq!(times(&after), times(&before));
    for (a, b) in after.iter().zip(&before) {
        assert_eq!(a.source, b.source);
        for (x, y) in a.ticks.iter().zip(&b.ticks) {
            assert_eq!(
                (x.price.to_bits(), x.qty.to_bits(), x.side),
                (y.price.to_bits(), y.qty.to_bits(), y.side)
            );
        }
    }
    let stamps: Vec<i64> = conn
        .prepare("SELECT updated_ms FROM packs ORDER BY from_ms")
        .expect("prepare")
        .query_map([], |r| r.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    assert_eq!(stamps, vec![100, 101, 102, 103, 104, 105, 1]);
    assert!(!legacy_rows_left(&conn).expect("left"));
}

/// The worker's side of the move: it steps until the legacy table is empty, then compacts and
/// stops, the carried byte count matching the file.
#[test]
fn the_repack_tally_steps_to_the_end_and_compacts() {
    let conn = conn();
    for i in 0..3i64 {
        file_legacy(
            &conn,
            "M",
            i * 1_000,
            i * 1_000 + 999,
            &[tick(i * 1_000 + 5, Side::Buy)],
            i,
        );
    }
    let mut held = held_bytes(&conn).expect("bytes");
    let mut tally = RepackTally::start();
    let mut steps = 0;
    while tally.step(&conn, &mut held) {
        steps += 1;
        assert!(steps < 100, "the move ends");
    }
    assert_eq!(tally.spans, 3);
    assert_eq!(rows_in(&conn, "spans"), 0);
    assert_eq!(held, held_bytes(&conn).expect("bytes"));
}

/// A packed row that does not decode is dropped on read — never served as a quiet span, never
/// left to claim its stretch as held.
#[test]
fn a_packed_row_that_does_not_decode_is_dropped_on_read() {
    let conn = conn();
    insert_span(
        &conn,
        "x",
        "M",
        0,
        99,
        &[tick(50, Side::Buy)],
        TileSource::Venue,
        1,
    )
    .expect("good");
    conn.execute(
        "INSERT INTO packs(exchange, market, from_ms, to_ms, ticks, prints, source, updated_ms)
         VALUES('x', 'M', 100, 199, X'05ffffff', 5, 0, 1)",
        [],
    )
    .expect("damaged row");
    let mut dropped = 0;
    let spans = read_spans_dropping(&conn, "x", "M", 0, 1_000, Some(&mut dropped)).expect("read");
    assert_eq!(times(&spans), vec![(0, 99, vec![50])]);
    assert_eq!(
        dropped, 4,
        "the deleted blob's bytes, for the worker's count"
    );
    assert_eq!(
        read_span_bounds(&conn, "x", "M", 0, 1_000).expect("bounds"),
        vec![(0, 99)],
        "its stretch is no longer held"
    );
}

/// The ceiling picks the row written longest ago whichever table it sits in.
#[test]
fn the_ceiling_evicts_across_both_tables_by_write_age() {
    let conn = conn();
    insert_span(
        &conn,
        "x",
        "M",
        0,
        99,
        &[tick(50, Side::Buy)],
        TileSource::Venue,
        30,
    )
    .expect("packed, newest");
    file_legacy(&conn, "M", 100, 199, &[tick(150, Side::Buy)], 10);
    insert_span(
        &conn,
        "x",
        "M",
        200,
        299,
        &[tick(250, Side::Buy)],
        TileSource::Venue,
        20,
    )
    .expect("packed, middle");
    let held = held_bytes(&conn).expect("bytes");
    let legacy = codec::LEGACY_ROW_BYTES as i64;
    let (kept, mut gone) = (KeepMap::new(), Vec::new());
    let after =
        trim_to_ceiling(&conn, held, Some(held - legacy), None, &kept, &mut gone).expect("trim");
    assert_eq!(after, held - legacy);
    assert_eq!(
        read_span_bounds(&conn, "x", "M", 0, 1_000).expect("bounds"),
        vec![(0, 99), (200, 299)],
        "the legacy row was the oldest"
    );
    let after =
        trim_to_ceiling(&conn, after, Some(after - 1), None, &kept, &mut gone).expect("trim again");
    let bounds: Vec<_> = gone.iter().map(|gone| (gone.from_ms, gone.to_ms)).collect();
    assert_eq!(bounds, [(100, 199), (200, 299)], "each is told");
    assert!(after < held - legacy);
    assert_eq!(
        read_span_bounds(&conn, "x", "M", 0, 1_000).expect("bounds"),
        vec![(0, 99)],
        "then the older packed row"
    );
}

/// Measurement on a real file, not a test: what the move from `spans` to `packs` costs and what
/// it buys — file size, read latency before and after, the longest batch a queued op could wait
/// behind, the compaction, an insert, and a cleanup that cuts every span.
///
/// Destructive: it rewrites the file it is given. Point it at a copy:
///
/// ```text
/// MOON_TRADES_BENCH_DB=<copy of trades.sqlite> cargo test -p moon-market-record --lib \
///     measure_the_repack_on_a_real_file -- --ignored --nocapture
/// ```
#[test]
#[ignore = "measurement: needs MOON_TRADES_BENCH_DB, a copy of a real trades.sqlite"]
fn measure_the_repack_on_a_real_file() {
    use std::time::Instant;

    let Ok(path) = std::env::var("MOON_TRADES_BENCH_DB") else {
        eprintln!("MOON_TRADES_BENCH_DB not set; nothing measured");
        return;
    };
    let path = std::path::PathBuf::from(path);
    let file_mb =
        |p: &std::path::Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0) as f64 / 1e6;
    let wal_path = std::path::PathBuf::from(format!("{}-wal", path.display()));
    let conn = rusqlite::Connection::open(&path).expect("open");
    let t = Instant::now();
    init_schema(&conn).expect("schema");
    println!("open + schema: {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
    let count = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).expect(sql) };
    let legacy_prints = count("SELECT COALESCE(SUM(LENGTH(ticks) / 20), 0) FROM spans");
    println!(
        "before: file {:.1} MB, wal {:.1} MB, {} legacy span(s), {} packed, {} print(s), {:.1} MB of blobs",
        file_mb(&path),
        file_mb(&wal_path),
        count("SELECT COUNT(*) FROM spans"),
        count("SELECT COUNT(*) FROM packs"),
        legacy_prints,
        held_bytes(&conn).expect("bytes") as f64 / 1e6
    );

    // A fixed sample of spans to read before and after: every 25th row, big and small alike.
    let sample: Vec<(String, String, i64, i64)> = conn
        .prepare("SELECT exchange, market, from_ms, to_ms FROM spans WHERE rowid % 25 = 0")
        .expect("prepare")
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    let read_all = |label: &str| -> (u64, Vec<usize>) {
        let mut times_us: Vec<u128> = Vec::with_capacity(sample.len());
        let mut prints = 0u64;
        let mut per_span = Vec::with_capacity(sample.len());
        for (exchange, market, from_ms, to_ms) in &sample {
            let t = Instant::now();
            let spans = read_spans(&conn, exchange, market, *from_ms, *to_ms).expect("read");
            times_us.push(t.elapsed().as_micros());
            let n: usize = spans.iter().map(|s| s.ticks.len()).sum();
            prints += n as u64;
            per_span.push(n);
        }
        times_us.sort_unstable();
        let pct = |p: f64| times_us[((times_us.len() - 1) as f64 * p) as usize];
        println!(
            "read {label}: {} window(s), {prints} print(s), p50 {} us, p90 {} us, p99 {} us, max {} us, total {:.0} ms",
            sample.len(),
            pct(0.5),
            pct(0.9),
            pct(0.99),
            times_us.last().copied().unwrap_or(0),
            times_us.iter().sum::<u128>() as f64 / 1e3
        );
        (prints, per_span)
    };
    let bounds_all = |label: &str| {
        let t = Instant::now();
        for (exchange, market, from_ms, to_ms) in &sample {
            read_span_bounds(&conn, exchange, market, *from_ms, *to_ms).expect("bounds");
        }
        println!(
            "bounds {label}: {} window(s) in {:.1} ms",
            sample.len(),
            t.elapsed().as_secs_f64() * 1e3
        );
    };
    let (before_prints, before_each) = read_all("legacy");
    bounds_all("legacy");

    let mut held = held_bytes(&conn).expect("bytes");
    let mut tally = RepackTally::start();
    while tally.step(&conn, &mut held) {}
    println!(
        "repack: {} span(s) in {} batch(es), busy {:.2} s, longest batch {} ms, wall {:.2} s (compaction included)",
        tally.spans,
        tally.batches,
        tally.busy.as_secs_f64(),
        tally.longest.as_millis(),
        tally.started.elapsed().as_secs_f64()
    );
    let packed_prints = count("SELECT COALESCE(SUM(prints), 0) FROM packs");
    println!(
        "after: file {:.1} MB, wal {:.1} MB, {} legacy span(s), {} packed, {} print(s), {:.1} MB of blobs ({:.2} bytes a print)",
        file_mb(&path),
        file_mb(&wal_path),
        count("SELECT COUNT(*) FROM spans"),
        count("SELECT COUNT(*) FROM packs"),
        packed_prints,
        held as f64 / 1e6,
        held as f64 / packed_prints.max(1) as f64
    );
    assert_eq!(packed_prints, legacy_prints, "every print moved");
    let (after_prints, after_each) = read_all("packed");
    bounds_all("packed");
    assert_eq!(after_prints, before_prints);
    assert_eq!(
        after_each, before_each,
        "every window reads the same prints"
    );

    // An insert of a big harvest under a key of its own: the encode is the whole cost.
    let (exchange, market, from_ms, to_ms) = sample
        .iter()
        .zip(&before_each)
        .max_by_key(|(_, n)| **n)
        .map(|(s, _)| s.clone())
        .expect("a sample");
    let big = read_spans(&conn, &exchange, &market, from_ms, to_ms).expect("read");
    let ticks: Vec<Tick> = big.iter().flat_map(|s| s.ticks.iter().copied()).collect();
    let t = Instant::now();
    let tx = conn.unchecked_transaction().expect("tx");
    let wrote = insert_span(
        &tx,
        &exchange,
        "BENCH",
        from_ms,
        to_ms,
        &ticks,
        TileSource::Venue,
        1,
    )
    .expect("insert");
    tx.commit().expect("commit");
    println!(
        "insert: {} print(s) → {} bytes in {:.1} ms",
        ticks.len(),
        wrote,
        t.elapsed().as_secs_f64() * 1e3
    );

    // A cleanup that cuts every span in two: every blob decoded and its pieces re-encoded.
    let inv = trim::inventory(&conn).expect("inventory");
    let mut keep = KeepMap::new();
    for (exchange, market) in &inv.keys {
        let spans: Vec<(i64, i64)> = read_span_bounds(&conn, exchange, market, i64::MIN, i64::MAX)
            .expect("bounds")
            .into_iter()
            .map(|(from, to)| (from, from + (to - from) / 2))
            .collect();
        keep.insert(
            (exchange.clone(), market.clone()),
            moon_tape_model::coverage::Coverage::from_spans(spans),
        );
    }
    let t = Instant::now();
    let report = trim::trim_progress(&conn, &keep, i64::MAX, None).expect("apply");
    let applied = t.elapsed();
    let t = Instant::now();
    crate::sqlite::wal::vacuum(&conn).expect("vacuum");
    println!(
        "cleanup applied: {:.2} s, vacuum {:.2} s, {} cut; file {:.1} MB, wal {:.1} MB",
        applied.as_secs_f64(),
        t.elapsed().as_secs_f64(),
        report.spans_cut,
        file_mb(&path),
        file_mb(&wal_path)
    );
}

/// Measurement on a real file through the real worker: open it the way the terminal does and
/// read windows back-to-back while the worker moves `spans` into `packs` between them — how long
/// a read waits, and how many give up at [`READ_TIMEOUT`] and would cost a refetch.
///
/// Destructive like [`measure_the_repack_on_a_real_file`]; point it at a copy that still holds
/// legacy rows:
///
/// ```text
/// MOON_TRADES_BENCH_DB=<copy of trades.sqlite> cargo test -p moon-market-record --lib \
///     measure_reads_while_the_worker_repacks -- --ignored --nocapture
/// ```
#[test]
#[ignore = "measurement: needs MOON_TRADES_BENCH_DB, a copy of a real trades.sqlite"]
fn measure_reads_while_the_worker_repacks() {
    use std::time::Instant;

    let Ok(path) = std::env::var("MOON_TRADES_BENCH_DB") else {
        eprintln!("MOON_TRADES_BENCH_DB not set; nothing measured");
        return;
    };
    let path = std::path::PathBuf::from(path);
    let sample: Vec<(String, String, i64, i64)> = {
        let conn = rusqlite::Connection::open(&path).expect("open");
        let sample = conn
            .prepare("SELECT exchange, market, from_ms, to_ms FROM spans WHERE rowid % 25 = 0")
            .expect("prepare")
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows");
        sample
    };
    assert!(!sample.is_empty(), "the copy holds no legacy rows to move");
    let legacy_left = |conn: &rusqlite::Connection| -> i64 {
        conn.query_row("SELECT COUNT(*) FROM spans", [], |r| r.get(0))
            .unwrap_or(-1)
    };
    let watcher = rusqlite::Connection::open(&path).expect("watcher");
    let cache = TradeCache::open(path.clone()).expect("worker");
    let started = Instant::now();
    let mut waits_us: Vec<u128> = Vec::new();
    let mut timeouts = 0u32;
    let mut prints = 0u64;
    let mut done_at = None;
    let mut i = 0usize;
    while started.elapsed() < Duration::from_secs(60) {
        let (exchange, market, from_ms, to_ms) = &sample[i % sample.len()];
        i += 1;
        let t = Instant::now();
        match cache.read(exchange, market, *from_ms, *to_ms) {
            Some(spans) => {
                waits_us.push(t.elapsed().as_micros());
                prints += spans.iter().map(|s| s.ticks.len() as u64).sum::<u64>();
            }
            None => timeouts += 1,
        }
        if done_at.is_none() && i.is_multiple_of(20) && legacy_left(&watcher) == 0 {
            done_at = Some(started.elapsed());
        }
        // Keep reading a while past the end: the compaction runs after the last batch.
        if done_at.is_some_and(|done| started.elapsed() > done + Duration::from_secs(2)) {
            break;
        }
    }
    waits_us.sort_unstable();
    let pct = |p: f64| waits_us[((waits_us.len() - 1) as f64 * p) as usize];
    println!(
        "live worker: {} read(s) answered, {timeouts} timed out at {} ms, {prints} print(s); \
         wait p50 {} us, p90 {} us, p99 {} us, max {} us; legacy table empty after {:?}",
        waits_us.len(),
        READ_TIMEOUT.as_millis(),
        pct(0.5),
        pct(0.9),
        pct(0.99),
        waits_us.last().copied().unwrap_or(0),
        done_at
    );
    assert_eq!(legacy_left(&watcher), 0, "the worker moved everything");
}

/// A forced re-probe after an oversized victim must not ratchet the below-reserve budget down.
#[test]
fn disk_resampling_with_unequal_packs_preserves_budget() {
    let dir = BenchDir::new("trade-resample");
    let path = dir.0.join("synthetic.sqlite");
    let conn = rusqlite::Connection::open(&path).unwrap();
    init_schema(&conn).unwrap();
    for (i, ticks) in [(0, vec![tick(0, Side::Buy); 20]), (1, vec![]), (2, vec![])] {
        insert_span(&conn, "x", "M", i, i, &ticks, TileSource::Venue, i).unwrap();
    }
    let mut held = held_bytes(&conn).unwrap();
    let mut disk = DiskCeiling::new(path, |_| Some((0, 20 * 1024 * 1024 * 1024)));
    disk.interval = Duration::ZERO;
    let original = disk.limit(held, max_bytes());
    let (tx, rx) = mpsc::sync_channel(256);
    let cache = TradeCache { tx };
    cache.insert("x", "M", 3, 3, vec![], TileSource::Venue);
    let snapshot = held;
    serve(&conn, rx.recv().unwrap(), &mut held, || {
        disk.limit(snapshot, max_bytes())
    });
    assert!(
        held < snapshot,
        "unequal victim must leave unused packed budget"
    );
    assert_eq!(disk.limit(held, max_bytes()), original);
    cache.insert("x", "M", 4, 4, vec![], TileSource::Venue);
    let snapshot = held;
    serve(&conn, rx.recv().unwrap(), &mut held, || {
        disk.limit(snapshot, max_bytes())
    });
    assert!(
        held > snapshot,
        "re-probe must preserve room for replacement packs"
    );
    assert!(held <= original.unwrap());
}

/// An empty retention pass must not rewrite SQLite or increment its schema generation.
#[test]
fn empty_cleanup_skips_full_vacuum() {
    let conn = conn();
    let before: i64 = conn
        .query_row("PRAGMA schema_version", [], |r| r.get(0))
        .unwrap();
    let mut held = 0;
    let (tx, rx) = mpsc::sync_channel(256);
    let cache = TradeCache { tx };
    let result = cache.trim_start(Arc::new(KeepMap::new()), Compact::Full, None);
    serve(&conn, rx.recv().unwrap(), &mut held, || None);
    let outcome = result.recv().unwrap().unwrap();
    assert!(outcome.report.is_empty());
    assert_eq!(outcome.compacted, Ok(()));
    let after: i64 = conn
        .query_row("PRAGMA schema_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        after, before,
        "VACUUM increments schema_version even on an empty file"
    );
}
/// A second replay worker would count only its own writes and leave the shared file over budget.
#[test]
fn replay_writers_enforce_the_ceiling_across_opens() {
    /// Leave room for one of the test's two identical packed blobs.
    fn one_blob() -> Option<i64> {
        Some(codec::encode(&[tick(1500, Side::Buy)]).len() as i64)
    }

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("trades.sqlite");
    let first = TradeCache::open_with_ceiling(path.clone(), one_blob).unwrap();
    first.sync(Duration::from_secs(10)).unwrap();
    let second = match TradeCache::open_with_ceiling(path.clone(), one_blob) {
        Ok(cache) => {
            cache.sync(Duration::from_secs(10)).unwrap();
            Some(cache)
        }
        Err(error) => {
            assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
            None
        }
    };

    first.insert(
        "CORE_A",
        "XALPHA",
        1000,
        2000,
        vec![tick(1500, Side::Buy)],
        TileSource::Core,
    );
    first.sync(Duration::from_secs(10)).unwrap();
    if let Some(second) = second {
        second.insert(
            "CORE_A",
            "XBETA",
            1000,
            2000,
            vec![tick(1500, Side::Buy)],
            TileSource::Core,
        );
        second.sync(Duration::from_secs(10)).unwrap();
    }
    let conn = rusqlite::Connection::open(path).unwrap();
    let actual = held_bytes(&conn).unwrap();
    let limit = one_blob().unwrap();
    assert_eq!(actual, limit, "replay writers exceeded the shared ceiling");
}

/// Canonical aliases share one writer through the last clone and SQLite shutdown.
#[test]
fn duplicate_trade_open_is_rejected_until_the_worker_drops() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("store.sqlite");
    let alias_dir = temp.path().join("alias");
    std::fs::create_dir(&alias_dir).unwrap();
    let alias = alias_dir.join("..").join("store.sqlite");

    let first = TradeCache::open(path.clone()).unwrap();
    let last = first.clone();
    drop(first);
    last.sync(Duration::from_secs(10)).unwrap();
    assert_eq!(
        TradeCache::open_evictable(alias.clone())
            .err()
            .unwrap()
            .kind(),
        std::io::ErrorKind::AlreadyExists
    );
    drop(last);

    let deadline = Instant::now() + Duration::from_secs(10);
    let reopened = loop {
        match TradeCache::open(alias.clone()) {
            Ok(cache) => break cache,
            Err(error)
                if error.kind() == std::io::ErrorKind::AlreadyExists
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("worker did not release its path: {error}"),
        }
    };
    reopened.sync(Duration::from_secs(10)).unwrap();
}
/// The adjustable ceiling is a fixture seam and must stay out of default builds and public docs.
#[test]
fn custom_trade_ceiling_is_gated_to_test_support() {
    let source = include_str!("mod.rs");
    let before = source.split_once("pub fn open_with_ceiling(").unwrap().0;
    assert!(
        before
            .trim_end()
            .ends_with("#[cfg(any(test, feature = \"test-support\"))]\n    #[doc(hidden)]")
    );
}

/// Child modules inherit the filter prefix and keep their historical suffixes.
#[test]
fn legacy_log_targets_share_the_parent_prefix() {
    assert_eq!(LOG_TARGET, "moon_core::market::trade_replay::trade_cache");
    assert_eq!(
        legacy_log_target!("trim"),
        "moon_core::market::trade_replay::trade_cache::trim"
    );
    assert!(!include_str!("trim.rs").contains("moon_core::market::trade_replay::trade_cache::"));
    assert_eq!(
        legacy_log_target!("remote"),
        "moon_core::market::trade_replay::trade_cache::remote"
    );
    assert!(!include_str!("remote.rs").contains("moon_core::market::trade_replay::trade_cache::"));
}
