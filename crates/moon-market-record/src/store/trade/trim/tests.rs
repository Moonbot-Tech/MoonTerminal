use super::super::{StoredSpan, init_schema, insert_span, read_spans};
use super::codec::{encode, encode_legacy};
use super::*;
use crate::store::tiles::TileSource;
use moon_tape_model::tape::{Side, Tick};

fn conn() -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().expect("in-memory db");
    init_schema(&conn).expect("schema");
    conn
}

fn tick(time_ms: i64) -> Tick {
    Tick {
        time_ms: time_ms as f64,
        price: 1.0,
        qty: 1.0,
        side: Side::Buy,
    }
}

/// Prints every `step` ms from `from` to `to`, both inclusive.
fn ticks(from: i64, to: i64, step: i64) -> Vec<Tick> {
    (from..=to).step_by(step as usize).map(tick).collect()
}

fn file(conn: &rusqlite::Connection, key: (&str, &str), from: i64, to: i64, prints: &[Tick]) {
    insert_span(conn, key.0, key.1, from, to, prints, TileSource::Core, 7).expect("insert");
}

/// A row as an older build filed it: the legacy table, fixed-width rows.
fn file_legacy(
    conn: &rusqlite::Connection,
    key: (&str, &str),
    from: i64,
    to: i64,
    prints: &[Tick],
) {
    conn.execute(
        "INSERT INTO spans(exchange, market, from_ms, to_ms, ticks, source, updated_ms)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, 7)",
        rusqlite::params![
            key.0,
            key.1,
            from,
            to,
            encode_legacy(prints),
            TileSource::Core.code()
        ],
    )
    .expect("legacy row");
}

fn rows_in(conn: &rusqlite::Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .expect("count")
}

/// One market of the map with the stretches to keep on it.
type KeepEntry<'a> = ((&'a str, &'a str), &'a [(i64, i64)]);

fn keep(entries: &[KeepEntry<'_>]) -> KeepMap {
    entries
        .iter()
        .map(|((exchange, market), spans)| {
            (
                (exchange.to_string(), market.to_string()),
                Coverage::from_spans(spans.iter().copied()),
            )
        })
        .collect()
}

fn bounds(spans: &[StoredSpan]) -> Vec<(i64, i64, usize)> {
    spans
        .iter()
        .map(|s| (s.from_ms, s.to_ms, s.ticks.len()))
        .collect()
}

/// A span the map covers whole is neither counted nor touched.
#[test]
fn a_span_inside_the_map_stays() {
    let conn = conn();
    file(&conn, ("x", "M"), 100, 199, &ticks(100, 199, 10));
    let map = keep(&[(("x", "M"), &[(0, 1_000)])]);
    let report = trim_progress(&conn, &map, i64::MAX, None).expect("trim");
    assert!(report.is_empty(), "{report:?}");
    assert_eq!(report.spans_total, 1);
    assert_eq!(
        report.bytes_total,
        encode(&ticks(100, 199, 10)).len() as i64
    );
    assert_eq!(
        bounds(&read_spans(&conn, "x", "M", 0, 1_000).expect("read")),
        vec![(100, 199, 10)]
    );
}

/// A market the map does not name loses every span, prints and empty answers alike.
#[test]
fn a_market_off_the_map_goes_whole() {
    let conn = conn();
    file(&conn, ("x", "M"), 100, 199, &ticks(100, 199, 10));
    file(&conn, ("x", "M"), 500, 599, &[]);
    file(&conn, ("x", "N"), 100, 199, &ticks(100, 199, 50));
    let map = keep(&[(("x", "N"), &[(0, 1_000)])]);
    let report = trim_progress(&conn, &map, i64::MAX, None).expect("trim");
    assert_eq!(report.spans_dropped, 2);
    assert_eq!(report.spans_cut, 0);
    assert_eq!(report.prints_dropped, 10);
    assert_eq!(
        report.bytes_dropped,
        (encode(&ticks(100, 199, 10)).len() + encode(&[]).len()) as i64
    );
    assert!(
        read_spans(&conn, "x", "M", 0, 1_000)
            .expect("read")
            .is_empty()
    );
    assert_eq!(
        bounds(&read_spans(&conn, "x", "N", 0, 1_000).expect("read")),
        vec![(100, 199, 2)]
    );
}

/// A span that straddles the map's edge is cut to the piece inside, prints at the edges
/// included, and keeps its source and its write stamp.
#[test]
fn a_straddling_span_is_cut_to_the_piece_inside() {
    let conn = conn();
    file(&conn, ("x", "M"), 0, 999, &ticks(0, 999, 100));
    let map = keep(&[(("x", "M"), &[(300, 600)])]);
    let report = trim_progress(&conn, &map, i64::MAX, None).expect("trim");
    assert_eq!(report.spans_cut, 1);
    assert_eq!(report.spans_dropped, 0);
    // 0..999 by 100 is ten prints; 300, 400, 500 and 600 stay.
    assert_eq!(report.prints_dropped, 6);
    // Tiny inputs: a backend may pack the four kept prints into more bytes than all ten, and
    // the report never counts a negative drop.
    let whole = encode(&ticks(0, 999, 100)).len() as i64;
    let piece = encode(&ticks(300, 600, 100)).len() as i64;
    assert_eq!(report.bytes_dropped, (whole - piece).max(0));
    let spans = read_spans(&conn, "x", "M", 0, 1_000).expect("read");
    assert_eq!(bounds(&spans), vec![(300, 600, 4)]);
    assert_eq!(spans[0].source, TileSource::Core);
    assert_eq!(
        spans[0]
            .ticks
            .iter()
            .map(|t| t.time_ms as i64)
            .collect::<Vec<_>>(),
        vec![300, 400, 500, 600]
    );
    let updated: i64 = conn
        .query_row("SELECT updated_ms FROM packs", [], |r| r.get(0))
        .expect("stamp");
    assert_eq!(updated, 7, "the piece is not a fresh write");
}

/// A sparse span can legitimately have no prints inside its retained part. A damaged
/// neighbour must not acquire a valid quiet header just because it was clipped too.
#[test]
fn a_cut_preserves_sparse_coverage_only_when_the_parent_count_was_valid() {
    let conn = conn();
    file(&conn, ("x", "M"), 0, 99, &[tick(20)]);
    file(&conn, ("x", "M"), 100, 199, &[]);
    conn.execute("UPDATE packs SET prints = 1 WHERE from_ms = 100", [])
        .unwrap();
    let map = keep(&[(("x", "M"), &[(50, 150)])]);
    let report = trim_progress(&conn, &map, i64::MAX, None).unwrap();
    assert_eq!((report.spans_cut, report.spans_dropped), (1, 1));
    let spans = read_spans(&conn, "x", "M", 0, 199).unwrap();
    assert_eq!(bounds(&spans), [(50, 99, 0)]);
}

/// A hole in the map inside one span cuts it into two pieces, the hole gone.
#[test]
fn a_hole_in_the_map_splits_a_span() {
    let conn = conn();
    file(&conn, ("x", "M"), 0, 999, &ticks(0, 999, 100));
    let map = keep(&[(("x", "M"), &[(0, 250), (750, 2_000)])]);
    let report = trim_progress(&conn, &map, i64::MAX, None).expect("trim");
    assert_eq!((report.spans_cut, report.spans_dropped), (1, 0));
    // 0, 100, 200 and 800, 900 stay; 300..700 go.
    assert_eq!(report.prints_dropped, 5);
    assert_eq!(
        bounds(&read_spans(&conn, "x", "M", 0, 1_000).expect("read")),
        vec![(0, 250, 3), (750, 999, 2)]
    );
}

/// The union of two trades' stretches is one stretch when they overlap: the ground between
/// them is inside it and is never cut — only the outer edges go.
#[test]
fn the_ground_between_overlapping_trades_stays() {
    let conn = conn();
    file(&conn, ("x", "M"), 0, 9_999, &ticks(0, 9_999, 100));
    // Two trades whose stretches overlap at 4_000..5_000.
    let map = keep(&[(("x", "M"), &[(2_000, 5_000), (4_000, 8_000)])]);
    let report = trim_progress(&conn, &map, i64::MAX, None).expect("trim");
    assert_eq!(
        bounds(&read_spans(&conn, "x", "M", 0, 10_000).expect("read")),
        vec![(2_000, 8_000, 61)]
    );
    assert_eq!(report.prints_dropped, 100 - 61);
}

/// Applying a map cuts one market and removes an unclaimed peer with exact print counts.
#[test]
fn applying_a_map_counts_removed_prints() {
    let conn = conn();
    file(&conn, ("x", "M"), 0, 999, &ticks(0, 999, 100));
    file(&conn, ("y", "M"), 0, 999, &ticks(0, 999, 100));
    let map = keep(&[(("x", "M"), &[(300, 600)])]);
    let wet = trim_progress(&conn, &map, i64::MAX, None).expect("apply");
    assert_eq!(
        (wet.spans_dropped, wet.spans_cut, wet.prints_dropped),
        (1, 1, 16)
    );
}

/// The inventory names every market once and spans the whole file in time.
#[test]
fn the_inventory_lists_markets_and_the_range() {
    let conn = conn();
    assert_eq!(inventory(&conn).expect("empty"), Inventory::default());
    file(&conn, ("x", "M"), 500, 599, &[]);
    file(&conn, ("x", "M"), 100, 199, &ticks(100, 199, 10));
    file(&conn, ("y", "A"), 50, 60, &[]);
    let got = inventory(&conn).expect("inventory");
    assert_eq!(
        got.keys,
        vec![
            ("x".to_string(), "M".to_string()),
            ("y".to_string(), "A".to_string())
        ]
    );
    assert_eq!(got.range_ms, Some((50, 599)));
}

/// The pieces keep every print inside, the bounds taken inclusively.
#[test]
fn ticks_within_keeps_the_prints_inside_inclusive_bounds() {
    let all = ticks(0, 400, 100);
    let cut = ticks_within(&all, 100, 300);
    assert_eq!(
        cut.iter().map(|t| t.time_ms as i64).collect::<Vec<_>>(),
        vec![100, 200, 300]
    );
    assert!(ticks_within(&all, 401, 500).is_empty());
}

/// A file an older build wrote is cleaned the same way: a legacy row off the map goes whole with
/// its prints counted, a straddling one is cut and its piece lands packed, the rest stays put.
#[test]
fn legacy_rows_are_cleaned_like_packed_ones() {
    let conn = conn();
    file_legacy(&conn, ("x", "M"), 0, 999, &ticks(0, 999, 100));
    file_legacy(&conn, ("x", "N"), 0, 999, &ticks(0, 999, 100));
    file_legacy(&conn, ("x", "K"), 0, 999, &ticks(0, 999, 100));
    let map = keep(&[(("x", "M"), &[(300, 600)]), (("x", "K"), &[(0, 1_000)])]);
    let report = trim_progress(&conn, &map, i64::MAX, None).expect("trim");
    assert_eq!((report.spans_dropped, report.spans_cut), (1, 1));
    assert_eq!(report.prints_dropped, 10 + 6);
    assert_eq!(
        bounds(&read_spans(&conn, "x", "M", 0, 1_000).expect("read")),
        vec![(300, 600, 4)]
    );
    assert_eq!(
        bounds(&read_spans(&conn, "x", "K", 0, 1_000).expect("read")),
        vec![(0, 999, 10)]
    );
    assert_eq!(
        rows_in(&conn, "spans"),
        1,
        "the untouched row stays where it was"
    );
    assert_eq!(
        rows_in(&conn, "packs"),
        1,
        "the cut piece is written packed"
    );
}

/// The inventory reads both tables.
#[test]
fn the_inventory_counts_legacy_rows() {
    let conn = conn();
    file_legacy(&conn, ("y", "A"), 50, 60, &[]);
    file(&conn, ("x", "M"), 500, 599, &[]);
    let got = inventory(&conn).expect("inventory");
    assert_eq!(got.keys.len(), 2);
    assert_eq!(got.range_ms, Some((50, 599)));
}

/// A walk read a few rows at a time judges exactly the rows a whole-file read would: none skipped
/// at a chunk's edge, and no cut piece written during the pass judged again as a row of its own.
#[test]
fn a_chunked_walk_matches_one_whole_read() {
    let fill = |conn: &rusqlite::Connection| {
        for n in 0..7 {
            let from = n * 1_000;
            file(
                conn,
                ("x", "M"),
                from,
                from + 999,
                &ticks(from, from + 999, 100),
            );
        }
        file_legacy(conn, ("x", "N"), 0, 999, &ticks(0, 999, 100));
        file_legacy(conn, ("x", "N"), 5_000, 5_999, &ticks(5_000, 5_999, 100));
        file(conn, ("x", "Q"), 0, 999, &ticks(0, 999, 250));
    };
    // M: one row whole, one cut at each end of the kept stretch, the rest dropped; N: one legacy
    // row cut, one dropped; Q: off the map.
    let map = keep(&[
        (("x", "M"), &[(1_500, 3_499)]),
        (("x", "N"), &[(500, 2_000)]),
    ]);
    let whole = conn();
    fill(&whole);
    let expected = trim_in_chunks(&whole, &map, i64::MAX, None, usize::MAX).expect("whole read");
    let chunked = conn();
    fill(&chunked);
    let progress = TrimProgress::default();
    let report = trim_in_chunks(&chunked, &map, i64::MAX, Some(&progress), 2).expect("chunked");
    assert_eq!(report, expected);
    assert_eq!(report.spans_total, 10);
    assert_eq!(report.spans_cut, 3);
    assert_eq!(progress.total.load(Ordering::Relaxed), 10);
    assert_eq!(progress.done.load(Ordering::Relaxed), 10);
    for market in ["M", "N", "Q"] {
        assert_eq!(
            bounds(&read_spans(&chunked, "x", market, i64::MIN, i64::MAX).expect("read")),
            bounds(&read_spans(&whole, "x", market, i64::MIN, i64::MAX).expect("read")),
            "{market}"
        );
    }
}

/// Test-only measurement: how far one retention walk over a file of a million rows raises this
/// process's resident memory above where it stood before the walk (#1081). The map keeps every
/// row, so the walk deletes nothing and only its own bookkeeping shows.
#[test]
#[ignore = "memory report, run by hand"]
fn trim_walk_memory_over_a_million_rows() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    const ROWS: i64 = 1_000_000;
    const MARKETS: i64 = 2_000;
    let conn = conn();
    let empty = encode(&[]);
    let tx = conn.unchecked_transaction().expect("tx");
    for n in 0..ROWS {
        tx.prepare_cached(
            "INSERT INTO packs(exchange, market, from_ms, to_ms, ticks, prints, source, updated_ms)
             VALUES('binance:00000000', ?1, ?2, ?3, ?4, 0, 1, 7)",
        )
        .expect("prepare")
        .execute(rusqlite::params![
            format!("SYN{}USDT", n % MARKETS),
            n * 1_000,
            n * 1_000 + 999,
            empty
        ])
        .expect("row");
    }
    tx.commit().expect("commit");
    let map: KeepMap = (0..MARKETS)
        .map(|m| {
            (
                ("binance:00000000".to_string(), format!("SYN{m}USDT")),
                Coverage::one((i64::MIN, i64::MAX)),
            )
        })
        .collect();
    let rss = || {
        let pid = sysinfo::get_current_pid().expect("pid");
        let mut sys = sysinfo::System::new();
        sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        sys.process(pid).map_or(0, |p| p.memory())
    };
    let before = rss();
    let peak = Arc::new(AtomicU64::new(before));
    let stop = Arc::new(AtomicBool::new(false));
    let sampler = {
        let (peak, stop) = (peak.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                peak.fetch_max(rss(), Ordering::Relaxed);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        })
    };
    let started = std::time::Instant::now();
    let report = trim_progress(&conn, &map, i64::MAX, None).expect("trim");
    let elapsed = started.elapsed();
    stop.store(true, Ordering::Relaxed);
    sampler.join().expect("sampler");
    assert!(report.is_empty(), "{report:?}");
    assert_eq!(report.spans_total, ROWS as u64);
    let grown = peak.load(Ordering::Relaxed).saturating_sub(before);
    println!(
        "trim walk over {ROWS} rows: peak RSS +{} MiB ({} B a row) in {elapsed:?}",
        grown / (1024 * 1024),
        grown / ROWS as u64
    );
}

/// Every market's stretches, off both tables: spans that touch or overlap are one, a hole of a
/// millisecond parts two, and an empty span is held ground like any other.
#[test]
fn coverage_joins_what_touches_across_both_tables() {
    let conn = conn();
    let (a, b) = (("x", "XALPHA"), ("y", "XALPHA"));
    file(&conn, a, 0, 99, &ticks(0, 99, 10));
    file(&conn, a, 100, 199, &[]);
    file(&conn, a, 201, 300, &ticks(201, 300, 10));
    file(&conn, b, 50, 60, &[]);
    file_legacy(&conn, a, 301, 400, &ticks(301, 400, 10));
    file_legacy(&conn, a, 250, 350, &[]);
    file_legacy(&conn, ("a", "XBETA"), 7, 7, &[]);
    let key = |(exchange, market): (&str, &str)| (exchange.to_string(), market.to_string());
    let want = KeepMap::from([
        (key(a), Coverage::from_spans([(0, 199), (201, 400)])),
        (key(b), Coverage::one((50, 60))),
        (key(("a", "XBETA")), Coverage::one((7, 7))),
    ]);
    assert_eq!(coverage(&conn).expect("read"), want);
}

/// The bounds come off the indexes: a page of the table itself is a row and its blob.
#[test]
fn coverage_reads_no_row() {
    let conn = conn();
    for table in Table::ALL {
        for bound in ["from_ms", "to_ms"] {
            let sql = format!("EXPLAIN QUERY PLAN {}", bounds_sql(table, bound));
            let mut plan = conn.prepare(&sql).unwrap();
            let plan: String = plan.query_row([], |row| row.get(3)).unwrap();
            assert!(plan.contains("USING COVERING INDEX"), "{plan}");
        }
    }
}

/// A cleaning in parts lets live work in between them, and judges nothing that was filed there: not
/// even a row SQLite gave the number of one that just went. Nor does it judge its own pieces.
///
/// Breakage: the tape of a trade that closed during a cleaning taken by it, as nobody's.
#[test]
fn a_walk_in_parts_judges_no_row_filed_between_them() {
    let conn = conn();
    let put = |market: &str, updated_ms: i64| {
        let prints = ticks(0, 999, 100);
        insert_span(
            &conn,
            "x",
            market,
            0,
            999,
            &prints,
            TileSource::Venue,
            updated_ms,
        )
        .unwrap();
    };
    put("A", 1);
    put("Z", 2);
    let newest = |conn: &rusqlite::Connection| -> i64 {
        let read = conn.query_row("SELECT MAX(rowid) FROM packs", [], |r| r.get(0));
        read.unwrap()
    };
    let given = newest(&conn);
    let map = keep(&[(("x", "A"), &[(200, 399), (600, 799)])]);
    let mut walk = Walk::begin(&conn, i64::MAX, None).unwrap();
    walk.chunk = 1;
    walk.clip(&conn, &map, 1, None).unwrap();
    assert!(!walk.is_over() && walk.report.spans_dropped == 1);
    put("M", 3);
    assert_eq!(newest(&conn), given, "the number of the row that went");
    while !walk.is_over() {
        walk.clip(&conn, &map, 1, None).unwrap();
    }
    assert_eq!((walk.report.spans_total, walk.report.spans_cut), (2, 1));
    let held = |market: &str| bounds(&read_spans(&conn, "x", market, 0, 999).unwrap());
    assert_eq!(held("M"), [(0, 999, 10)]);
    assert_eq!(held("A"), [(200, 399, 2), (600, 799, 2)]);
}

/// Whoever files into a stretch between two parts, or reads it, finds it as the trim will leave it:
/// a trade that closed meanwhile gets its whole tape, over rows that were about to go, and keeps it.
///
/// Breakage: the insert filing only what lies around such rows, which then go.
#[test]
fn a_stretch_asked_for_between_two_parts_is_judged_first() {
    let conn = conn();
    let put = |market: &str, (from, to): (i64, i64), updated_ms: i64| {
        let prints = ticks(from, to, 100);
        insert_span(
            &conn,
            "x",
            market,
            from,
            to,
            &prints,
            TileSource::Venue,
            updated_ms,
        )
        .unwrap();
    };
    put("Z", (0, 999), 1);
    put("A", (300, 599), 1);
    put("A", (5_000, 5_999), 1);
    let nothing = KeepMap::new();
    let mut walk = Walk::begin(&conn, i64::MAX, None).unwrap();
    walk.chunk = 1;
    walk.clip(&conn, &nothing, 1, None).unwrap();
    let rows = walk
        .condemned(&conn, &nothing, ("x", "A"), (0, 999))
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(walk.clip_ahead(&conn, &nothing, rows, None).unwrap() > 0);
    put("A", (0, 999), 9);
    while !walk.is_over() {
        walk.clip(&conn, &nothing, 1, None).unwrap();
    }
    let held = bounds(&read_spans(&conn, "x", "A", 0, 9_999).unwrap());
    assert_eq!(held, [(0, 999, 10)]);
    assert_eq!((walk.report.spans_total, walk.report.spans_dropped), (3, 3));
}
