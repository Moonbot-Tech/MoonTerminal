//! The tape between the station and a terminal: the wire packing and the read-only reader.

use super::super::{init_schema, insert_span};
use super::*;
use moon_tape_model::tape::Side;

fn tick(time_ms: i64, price: f32, side: Side) -> Tick {
    Tick {
        time_ms: time_ms as f64,
        price,
        qty: 0.5,
        side,
    }
}

/// What crosses the wire comes back as filed: whole-millisecond stamps, prices, sides.
#[test]
fn prints_survive_the_wire() {
    let ticks = vec![
        tick(1_000, 1.25, Side::Buy),
        tick(1_000, 1.5, Side::Sell),
        tick(1_750, 1.0, Side::Buy),
    ];
    let back = decode_prints(&encode_prints(&ticks)).expect("decodes");
    assert_eq!(back.len(), 3);
    for (a, b) in ticks.iter().zip(&back) {
        assert_eq!(
            (a.time_ms, a.price, a.qty, a.side),
            (b.time_ms, b.price, b.qty, b.side)
        );
    }
    assert!(decode_prints("not base64!").is_none());
    assert_eq!(decode_prints(&encode_prints(&[])).map(|t| t.len()), Some(0));
}

/// Neither a station page nor a wire reply may turn a damaged stream into quiet coverage.
#[test]
fn a_zero_count_with_a_payload_is_not_a_quiet_station_span() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    init_schema(&conn).unwrap();
    let damaged = [0_u8, 1];
    conn.execute(
        "INSERT INTO packs VALUES ('x', 'M', 0, 9, ?1, 1, 0, 1)",
        [damaged.as_slice()],
    )
    .unwrap();
    let file = TapeFile { conn };
    assert!(file.bounded_spans("x", "M", 0, 9).is_err());
    assert!(file.spans("x", "M", 0, 9).unwrap().next().is_none());
    assert!(decode_prints(&STANDARD.encode(damaged)).is_none());
}

/// The station may advertise silence only for the writer's single-byte zero and matching
/// SQLite count. An overlong zero on the wire must not conceal a lost count either.
#[test]
fn only_a_confirmed_empty_pack_counts_as_quiet_coverage() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    init_schema(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO packs VALUES
            ('x', 'M', 0, 9, X'00', 1, 0, 1),
            ('x', 'M', 10, 19, X'8000', 0, 0, 1),
            ('x', 'M', 20, 29, X'00', 0, 0, 1);",
    )
    .unwrap();
    let file = TapeFile { conn };
    for (from, to) in [(0, 9), (10, 19)] {
        assert!(file.bounded_spans("x", "M", from, to).is_err());
    }
    let spans = file
        .spans("x", "M", 0, 29)
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    let [quiet] = spans.as_slice() else {
        panic!("only the valid quiet neighbour should be served");
    };
    assert_eq!((quiet.from_ms, quiet.to_ms), (20, 29));
    assert!(quiet.ticks.is_empty());
    assert_eq!(file.bounded_spans("x", "M", 20, 29).unwrap().len(), 1);
    assert!(decode_prints(&STANDARD.encode([0x80, 0])).is_none());
}

/// The station reads the recorder's file without owning it: spans and quiet stretches come back,
/// and a row that does not decode is skipped, not deleted.
#[test]
fn a_tape_file_reads_without_owning() {
    let path = std::env::temp_dir().join(format!(
        "moon-tape-file-{}-{}.sqlite",
        std::process::id(),
        crate::clock::now_unix_ms_i64()
    ));
    {
        let conn = rusqlite::Connection::open(&path).expect("file");
        init_schema(&conn).expect("schema");
        insert_span(
            &conn,
            "x",
            "M",
            0,
            99,
            &[tick(50, 2.0, Side::Buy)],
            TileSource::Core,
            1,
        )
        .expect("span");
        insert_span(&conn, "x", "M", 100, 199, &[], TileSource::Core, 1).expect("quiet");
        conn.execute(
            "INSERT INTO packs(exchange, market, from_ms, to_ms, ticks, prints, source, updated_ms)
             VALUES('x', 'M', 300, 399, x'FF', 1, 1, 1)",
            [],
        )
        .expect("broken row");
    }
    let file = TapeFile::open(&path).expect("read-only open");
    let spans = file
        .spans("x", "M", 0, 1_000)
        .expect("bounds")
        .collect::<rusqlite::Result<Vec<_>>>()
        .expect("read");
    assert_eq!(
        spans
            .iter()
            .map(|s| (s.from_ms, s.to_ms, s.ticks.len()))
            .collect::<Vec<_>>(),
        vec![(0, 99, 1), (100, 199, 0)]
    );
    drop(file);
    let rows: i64 = rusqlite::Connection::open(&path)
        .expect("file")
        .query_row("SELECT COUNT(*) FROM packs", [], |r| r.get(0))
        .expect("count");
    assert_eq!(
        rows, 3,
        "a reader that does not own the file deletes nothing"
    );
    let _ = std::fs::remove_file(&path);
}

/// Eagerly reading all blobs makes this fail before the first span: a page that stops there
/// must not touch a later unreadable value. Legacy and packed spans still arrive in time order.
#[test]
fn tape_blobs_are_read_only_as_the_iterator_advances() {
    let conn = rusqlite::Connection::open_in_memory().expect("file");
    init_schema(&conn).expect("schema");
    insert_span(
        &conn,
        "x",
        "M",
        100,
        199,
        &[tick(150, 2.0, Side::Buy)],
        TileSource::Core,
        1,
    )
    .expect("packed span");
    let legacy = codec::encode_legacy(&[tick(50, 1.0, Side::Sell)]);
    conn.execute(
        "INSERT INTO spans VALUES('x', 'M', 0, 99, ?1, 1, 1)",
        [legacy],
    )
    .expect("legacy span");
    conn.execute(
        "INSERT INTO packs VALUES('x', 'M', 200, 299, 'not a blob', 1, 1, 1)",
        [],
    )
    .expect("unreadable later span");
    let file = TapeFile { conn };
    let mut spans = file.spans("x", "M", 0, 299).expect("only bounds read");
    assert_eq!(spans.next().unwrap().unwrap().ticks[0].time_ms, 50.0);
    assert_eq!(spans.next().unwrap().unwrap().ticks[0].time_ms, 150.0);
    assert!(spans.next().unwrap().is_err());
    assert!(spans.next().is_none());
    drop(spans);
    // A page resumed beyond earlier spans never reads their blobs.
    file.conn
        .execute("UPDATE spans SET ticks = 'not a blob'", [])
        .unwrap();
    let resumed = file
        .spans("x", "M", 100, 199)
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0].ticks[0].time_ms, 150.0);
}

/// Only this exact archive key and page count toward admission. Bad lengths and excessive
/// expansion must never be reported as a successful quiet span.
#[test]
fn bounded_archive_tape_refuses_oversize_and_malformed_rows_in_scope() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    init_schema(&conn).unwrap();
    insert_span(&conn, "venue", "M", 0, 9, &[], TileSource::Core, 1).unwrap();
    conn.execute(
        "INSERT INTO packs VALUES('venue', 'M', 10, 19, x'90a10f', 250000, 1, 1)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO spans VALUES('other_venue', 'M', 0, 9, x'ff', 1, 1)",
        [],
    )
    .unwrap();
    let file = TapeFile { conn };
    assert_eq!(file.bounded_spans("venue", "M", 0, 9).unwrap().len(), 1);
    // 0x90 0xa1 0x0f encodes 250000, exactly the budget; missing deflate data is a decode gap.
    assert!(file.bounded_spans("venue", "M", 10, 19).unwrap().is_empty());
    file.conn
        .execute("UPDATE packs SET ticks=x'91a10f' WHERE from_ms=10", [])
        .unwrap();
    assert!(file.bounded_spans("venue", "M", 10, 19).is_err());
    assert!(file.bounded_spans("other_venue", "M", 0, 9).is_err());
}

#[test]
fn bounded_archive_tape_preserves_quantity_side_and_source_in_both_layouts() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    init_schema(&conn).unwrap();
    let mut legacy = tick(50, 1.25, Side::Sell);
    legacy.qty = 0.125;
    conn.execute(
        "INSERT INTO spans VALUES('v', 'M', 0, 99, ?1, 0, 1)",
        [codec::encode_legacy(&[legacy])],
    )
    .unwrap();
    let mut packed = tick(150, 2.5, Side::Buy);
    packed.qty = -2.0;
    insert_span(
        &conn,
        "v",
        "M",
        100,
        199,
        &[packed, tick(150, 4.0, Side::Sell)],
        TileSource::Core,
        1,
    )
    .unwrap();
    let file = TapeFile { conn };
    let spans = file.bounded_spans("v", "M", 50, 150).unwrap();
    assert_eq!(spans.len(), 2);
    for (span, expected, source) in [
        (&spans[0], legacy, TileSource::Venue),
        (&spans[1], packed, TileSource::Core),
    ] {
        let row = span.ticks[0];
        assert_eq!(span.source, source);
        assert_eq!(
            (row.time_ms, row.price, row.qty, row.side),
            (
                expected.time_ms,
                expected.price,
                expected.qty,
                expected.side
            )
        );
    }
    assert_eq!(spans[1].ticks[1].time_ms, 150.0);
    assert_eq!(spans[1].ticks[1].side, Side::Sell);
}

/// The source a station names is what the row keeps, since it says what the quantities count; a
/// station that names none leaves its own mark. Either way readers waiting for a station wake.
#[test]
fn a_station_piece_keeps_the_source_it_was_named_with() {
    let dir = tempfile::tempdir().unwrap();
    // The terminal's own ceiling follows the free disk, and on a full one keeps nothing.
    let cache = TradeCache::open_with_ceiling(dir.path().join("trades.sqlite"), || None).unwrap();
    let exchange = "test-ex:named";
    let before = super::super::station_filing_revision();
    for (from, source) in [
        (0, None),
        (10, Some(TileSource::Venue)),
        (20, Some(TileSource::Core)),
    ] {
        cache.insert_from_station(
            exchange,
            "XALPHA",
            from,
            from + 9,
            vec![tick(from, 1.0, Side::Buy)],
            source,
        );
    }
    cache.sync(std::time::Duration::from_secs(5)).unwrap();
    let held = cache.read(exchange, "XALPHA", 0, 29).unwrap();
    assert_eq!(
        held.iter().map(|span| span.source).collect::<Vec<_>>(),
        [TileSource::Station, TileSource::Venue, TileSource::Core]
    );
    assert!(super::super::station_filing_revision() >= before + 3);
}
