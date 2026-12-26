use std::sync::Arc;
use std::time::Duration;

use super::super::{
    Compact, CompactFail, HELD_BYTES_SQL, KeepMap, TileSource, TradeCache, TrimProgress, cleanings,
    codec, let_go_since, trim,
};
use super::*;
use moon_tape_model::tape::{Side, Tick};

const WAIT: Duration = Duration::from_secs(60);

fn key(market: &str) -> (String, String) {
    ("x".into(), market.into())
}

/// Prints ten milliseconds apart that do not pack small.
fn prints(from_ms: i64, count: i64) -> Vec<Tick> {
    (0..count)
        .map(|i| Tick {
            time_ms: (from_ms + i * 10) as f64,
            price: 1.0 + (i * 7_919 % 10_007) as f32 / 3.0,
            qty: (i * 104_729 % 1_000_003) as f32 / 7.0,
            side: if i % 2 == 0 { Side::Buy } else { Side::Sell },
        })
        .collect()
}

/// `rows` rows of a market, 100 s of prints each and as much of silence after them.
fn fill(cache: &TradeCache, market: &str, rows: i64) {
    for row in 0..rows {
        let from_ms = row * 200_000;
        let ticks = prints(from_ms, 10_000);
        cache.insert(
            "x",
            market,
            from_ms,
            from_ms + 99_999,
            ticks,
            TileSource::Venue,
        );
    }
    cache.sync(WAIT).unwrap();
}

fn weight(file: &mut TapeFile, market: &str) -> i64 {
    let market = file.market_rows(&key(market)).unwrap();
    market.rows.iter().map(|row| row.bytes).sum()
}

/// What the file has of a market, prints and all.
fn content(file: &TapeFile, market: &str) -> Vec<(i64, i64, Vec<u8>)> {
    let spans = file.spans("x", market, i64::MIN, i64::MAX).unwrap();
    spans
        .map(|span| span.unwrap())
        .map(|span| (span.from_ms, span.to_ms, codec::encode(&span.ticks)))
        .collect()
}

/// The weights come off the index: a page of the table is a row and its blob, and a sum over a
/// large file read that way kept the store's own thread for a minute at every start.
///
/// Breakage: a read that asks for a column the index lacks.
#[test]
fn weights_read_no_row() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    super::super::init_schema(&conn).unwrap();
    let mut all = vec![HELD_BYTES_SQL.to_string()];
    all.extend(Table::ALL.map(rows_sql));
    all.extend(Table::ALL.map(counts_sql));
    all.extend(Table::ALL.map(trim::walk_sql));
    all.extend(Table::ALL.map(trim::ahead_sql));
    for sql in all {
        let mut plan = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let mut plan = plan.raw_query();
        let mut lines: Vec<String> = Vec::new();
        while let Some(row) = plan.next().unwrap() {
            lines.push(row.get(3).unwrap());
        }
        let plan = lines;
        let reads = plan.iter().filter(|line| line.contains("USING"));
        for read in reads.clone() {
            assert!(read.contains("COVERING INDEX"), "{sql}: {plan:?}");
        }
        assert!(reads.count() > 0, "{sql}: {plan:?}");
        assert!(
            !plan.iter().any(|line| line.contains("TEMP B-TREE")),
            "{plan:?}"
        );
    }
}

/// What a cleaning is said to take is what it takes, whole rows to the byte and cut ones to a
/// hundredth, while the rest of the file keeps every print; and the file gets shorter with no rewrite
/// of it.
///
/// Breakage: a deletion that leaves its pages in the file, or one that is told by what was promised
/// and not by what went.
#[test]
fn a_cleaning_takes_what_was_weighed_and_shortens_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trades.sqlite");
    let cache = TradeCache::open_with_ceiling(path.clone(), || None).unwrap();
    for market in ["GONE", "CUT", "KEPT"] {
        fill(&cache, market, 20);
    }
    let mut file = TapeFile::open(&path).unwrap();
    assert!(
        file.gives_pages_back().unwrap(),
        "a new file is made in the mode"
    );
    // Of CUT stays the middle of its first row, a piece of the second and all of the third.
    let cut = Coverage::from_spans([(30_000, 60_000), (250_000, 260_000), (399_000, 520_000)]);
    let all = Coverage::one((i64::MIN, i64::MAX));
    let keep = KeepMap::from([(key("CUT"), cut.clone()), (key("KEPT"), all)]);

    let rows = file.market_rows(&key("CUT")).unwrap();
    let kept: i64 = (rows.rows.iter())
        .map(|row| rows.kept_bytes(row, &[part_of(row, &cut)]).unwrap()[0])
        .sum();
    drop(rows);
    let whole = weight(&mut file, "GONE") + weight(&mut file, "CUT");
    let promised = whole - kept;
    let untouched = content(&file, "KEPT");
    let version = |file: &TapeFile| -> i64 {
        let read = file
            .conn
            .query_row("PRAGMA schema_version", [], |r| r.get(0));
        read.unwrap()
    };
    let before = version(&file);

    let progress = Arc::new(TrimProgress::default());
    let told = cleanings();
    let done = cache.trim_start(Arc::new(keep), Compact::Full, Some(progress.clone()));
    let outcome = done.recv_timeout(WAIT).unwrap().unwrap();
    let dropped = outcome.report.bytes_dropped;
    assert!((dropped - promised).abs() * 100 <= promised);
    assert_eq!(
        (outcome.report.spans_dropped, outcome.report.spans_cut),
        (37, 2)
    );
    assert_eq!(outcome.compacted, Ok(()));
    let shorter = outcome.bytes_before - outcome.bytes_after;
    assert!(shorter as i64 >= dropped * 9 / 10, "{shorter} of {dropped}");
    assert_eq!(
        version(&file),
        before,
        "a rewrite of the file moves its schema version"
    );
    let told_bytes = progress.bytes.load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(told_bytes as i64, dropped);

    assert_eq!(content(&file, "KEPT"), untouched);
    assert_eq!(weight(&mut file, "GONE"), 0);
    assert_eq!(weight(&mut file, "CUT"), whole - dropped);
    // Whoever listed the prints is told which went, and not that any may have.
    let gone = let_go_since(told).rows.expect("row by row");
    let of = |market: &str| gone.iter().filter(|gone| gone.market == market).count();
    assert_eq!((of("GONE"), of("KEPT")), (20, 0));
    assert!(
        gone.iter()
            .any(|gone| (gone.from_ms, gone.to_ms) == (0, 29_999))
    );
}

/// The prints of a market that is calm and then is not: the price holds for a while and jumps by its
/// step, a burst comes at one moment, and some sizes are round.
fn lively(from_ms: i64, count: i64) -> Vec<Tick> {
    let mut state = from_ms as u64 + 1;
    let mut random = move |below: u64| {
        state = (state.wrapping_mul(6_364_136_223_846_793_005)).wrapping_add(1_442_695_040_888_963);
        (state >> 33) % below
    };
    let (mut at, mut price) = (from_ms, 5_000i64);
    (0..count)
        .map(|i| {
            let is_wild = i / 1_000 % 2 == 1;
            at += random(if is_wild { 4 } else { 30 }) as i64;
            if random(if is_wild { 2 } else { 12 }) == 0 {
                price += random(5) as i64 - 2;
            }
            let qty = match random(3) {
                0 => 10.0,
                _ => random(1_000_000) as f32 / 1_000.0,
            };
            Tick {
                time_ms: at as f64,
                price: price as f32 / 100.0,
                qty,
                side: if random(2) == 0 {
                    Side::Buy
                } else {
                    Side::Sell
                },
            }
        })
        .collect()
}

/// A part of a row weighs what it does once a cleaning has cut it, wherever the cut is: to a tenth of
/// the row, and to three hundredths over rows cut at different places. Nothing is nothing, all of it
/// is all of it, and a part of a part is no more than the part.
///
/// Breakage: a weight by the share of time, for the prints of a market come in bursts.
#[test]
fn a_part_weighs_by_the_share_of_its_prints() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trades.sqlite");
    let cache = TradeCache::open_with_ceiling(path.clone(), || None).unwrap();
    const ROW_MS: i64 = 90_000;
    let mut cuts = Vec::new();
    for row in 0..30 {
        let from_ms = row * 2 * ROW_MS;
        let to_ms = from_ms + ROW_MS - 1;
        let ticks = lively(from_ms, 10_000);
        cuts.push(match row % 3 {
            // Its beginning, its end, or a piece out of the middle.
            0 => (from_ms, from_ms + (row + 1) * 2_500),
            1 => (from_ms + (row + 1) * 2_500, to_ms),
            _ => (from_ms + (row + 1) * 800, from_ms + (row + 1) * 2_500),
        });
        cache.insert("x", "M", from_ms, to_ms, ticks, TileSource::Venue);
    }
    cache.sync(WAIT).unwrap();
    let mut file = TapeFile::open(&path).unwrap();
    let rows = file.market_rows(&key("M")).unwrap();
    let mut told = Vec::new();
    for (row, &(from_ms, to_ms)) in rows.rows.iter().zip(&cuts) {
        let half = Coverage::one((from_ms, (from_ms + to_ms) / 2));
        let whole = Coverage::one((row.from_ms, row.to_ms));
        let parts = [
            Coverage::none(),
            whole,
            Coverage::one((from_ms, to_ms)),
            half,
        ];
        let kept = rows.kept_bytes(row, &parts).unwrap();
        assert_eq!((kept[0], kept[1]), (0, row.bytes));
        assert!(0 < kept[3] && kept[3] <= kept[2] && kept[2] < row.bytes);
        told.push((kept[2], row.bytes));
    }
    drop(rows);
    let keep = KeepMap::from([(key("M"), Coverage::from_spans(cuts))]);
    let done = cache.trim_start(Arc::new(keep), Compact::Full, None);
    done.recv_timeout(WAIT).unwrap().unwrap();
    let rows = file.market_rows(&key("M")).unwrap();
    assert_eq!(rows.rows.len(), told.len());
    let (mut said, mut left) = (0, 0);
    for (row, (kept, whole)) in rows.rows.iter().zip(told) {
        println!("{kept} told, {} left of {whole}", row.bytes);
        assert!((row.bytes - kept).abs() * 10 <= whole);
        said += kept;
        left += row.bytes;
    }
    println!("{said} told, {left} left");
    assert!((left - said).abs() * 100 <= 3 * left);
}

/// A row without a print frees nothing by being cut, and one nobody can read is lost with its cut.
#[test]
fn silence_is_nobodys_loss() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trades.sqlite");
    let cache = TradeCache::open_with_ceiling(path.clone(), || None).unwrap();
    cache.insert("x", "M", 0, 99_999, Vec::new(), TileSource::Venue);
    fill(&cache, "TORN", 1);
    let mut file = TapeFile::open(&path).unwrap();
    let half = [Coverage::one((0, 50_000))];
    let rows = file.market_rows(&key("M")).unwrap();
    assert_eq!(
        rows.kept_bytes(&rows.rows[0], &half).unwrap(),
        [rows.rows[0].bytes]
    );
    drop(rows);
    let torn = "UPDATE packs SET prints = 7 WHERE market = 'TORN'";
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(torn, [])
        .unwrap();
    let rows = file.market_rows(&key("TORN")).unwrap();
    assert_eq!(rows.kept_bytes(&rows.rows[0], &half).unwrap(), [0]);
}

/// A file made before the mode is turned by the one rewrite the daily compaction runs anyway, and
/// gives its pages back from then on without another. Until then a caller can tell.
///
/// Breakage: the daily rewrite leaving the file as it was, so that a cleaning frees nothing.
#[test]
fn the_daily_rewrite_turns_an_older_file() {
    // In memory: the disk of whoever runs this may have no room for a rewrite.
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    super::super::init_schema(&conn).unwrap();
    let put = |market: &str| {
        let ticks = prints(0, 10_000);
        let (from, to) = (0, 99_999);
        super::super::insert_span(&conn, "x", market, from, to, &ticks, TileSource::Venue, 1)
            .unwrap();
    };
    let read = |pragma: &str| -> i64 {
        let read = conn.query_row(&format!("PRAGMA {pragma}"), [], |r| r.get(0));
        read.unwrap()
    };
    let nothing = KeepMap::new();
    super::super::evict::ask_shrinkable(&conn).unwrap();
    assert!(!super::super::evict::gives_pages_back(&conn).unwrap());
    put("M");
    trim::trim_progress(&conn, &nothing, i64::MAX, None).unwrap();
    let step = trim::compact_step(&conn);
    assert_eq!(step, Err(CompactFail::NotShrinkable));

    assert_eq!(trim::compact(&conn, Compact::Full), Ok(()));
    assert!(super::super::evict::gives_pages_back(&conn).unwrap());
    let (empty, turned) = (read("page_count"), read("schema_version"));
    put("M");
    assert!(read("page_count") > empty + 10);
    trim::trim_progress(&conn, &nothing, i64::MAX, None).unwrap();
    assert_eq!(trim::compact_step(&conn), Ok(0));
    assert_eq!(
        (read("page_count"), read("schema_version")),
        (empty, turned)
    );
}

/// Only what was filed by the moment the caller names is judged: a tape that landed after its
/// figures were counted may be of a trade the report has yet to learn of.
#[test]
fn what_is_filed_after_the_figures_stays() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trades.sqlite");
    let cache = TradeCache::open_with_ceiling(path.clone(), || None).unwrap();
    fill(&cache, "OLD", 1);
    std::thread::sleep(Duration::from_millis(5));
    let counted = crate::clock::now_unix_ms_i64();
    std::thread::sleep(Duration::from_millis(5));
    fill(&cache, "NEW", 1);
    let done = cache.clean_start(Arc::default(), counted, Compact::Full, None);
    let done = done.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!((done.report.spans_total, done.report.spans_dropped), (1, 1));
    let mut file = TapeFile::open(&path).unwrap();
    assert_eq!(
        (weight(&mut file, "OLD"), weight(&mut file, "NEW") > 0),
        (0, true)
    );
}
