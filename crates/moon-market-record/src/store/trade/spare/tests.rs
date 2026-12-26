use std::time::Duration;

use super::super::{
    Op, Table, TileSource, TradeCache, held_bytes, init_schema, insert_span, prune, serve,
};
use super::*;
use moon_tape_model::coverage::Coverage;

const WAIT: Duration = Duration::from_secs(10);

/// The collection of these tests: the middle of the market's oldest span.
fn collection() -> anyhow::Result<KeepMap> {
    let key = ("x".to_string(), "M".to_string());
    Ok(KeepMap::from([(key, Coverage::one((30, 60)))]))
}

fn unreadable() -> anyhow::Result<KeepMap> {
    anyhow::bail!("fixture: the list is broken")
}

/// Six spans of one market, `(0, 99)` written first, in both layouts of the file.
fn six_spans() -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    init_schema(&conn).unwrap();
    for i in 0..6 {
        insert_span(
            &conn,
            "x",
            "M",
            i * 100,
            i * 100 + 99,
            &[],
            TileSource::Venue,
            i,
        )
        .unwrap();
    }
    for legacy in [0, 300] {
        conn.execute(
            "INSERT INTO spans SELECT exchange, market, from_ms, to_ms, zeroblob(20), source, updated_ms
             FROM packs WHERE from_ms = ?1",
            [legacy],
        )
        .unwrap();
        conn.execute("DELETE FROM packs WHERE from_ms = ?1", [legacy])
            .unwrap();
    }
    conn
}

/// The starts of the spans held, ascending.
fn starts(conn: &rusqlite::Connection) -> Vec<i64> {
    let mut out: Vec<i64> = Vec::new();
    for table in Table::ALL {
        let mut rows = conn
            .prepare(&format!("SELECT from_ms FROM {}", table.name()))
            .unwrap();
        out.extend(
            rows.query_map([], |r| r.get::<_, i64>(0))
                .unwrap()
                .flatten(),
        );
    }
    out.sort();
    out
}

/// The ceiling takes the oldest spans around a collection's own, and stops at it when nothing else
/// is left: at a start, after one insert and after a batch.
///
/// Breakage: a path of the ceiling that does not ask, or one that stops at the first spared row
/// instead of walking past it (the file would grow beside one old collection).
#[test]
fn the_ceiling_walks_past_a_collection() {
    let insert = |from_ms: i64| Op::Insert {
        exchange: "x".into(),
        market: "N".into(),
        from_ms,
        to_ms: from_ms + 9,
        ticks: Vec::new(),
        source: TileSource::Venue,
        station: false,
    };
    type Clean = fn(&rusqlite::Connection, &mut Spared, i64, Vec<Op>) -> i64;
    let at_start: Clean = |conn, spared, limit, _| prune(conn, Some(limit), spared).unwrap();
    let by_op: Clean = |conn, spared, limit, ops| {
        let mut held = held_bytes(conn).unwrap();
        for op in ops {
            serve(conn, op, &mut held, spared, || Some(limit));
        }
        held
    };
    for (clean, ops) in [
        (at_start, vec![]),
        (by_op, vec![insert(0)]),
        (by_op, vec![Op::InsertBatch(vec![insert(0), insert(50)])]),
    ] {
        let conn = six_spans();
        let mut spared = Spared::new(collection);
        let held = clean(&conn, &mut spared, 0, ops);
        assert_eq!(starts(&conn), [0]);
        assert_eq!(held, held_bytes(&conn).unwrap());
        assert!(spared.told_over, "the log says why the ceiling is not met");
    }
    // Only the excess goes: the two oldest that are not the collection's.
    let conn = six_spans();
    let bytes: i64 = conn
        .query_row(
            "SELECT SUM(LENGTH(ticks)) FROM packs WHERE from_ms IN (100, 200)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let limit = held_bytes(&conn).unwrap() - bytes;
    let mut spared = Spared::new(collection);
    assert_eq!(prune(&conn, Some(limit), &mut spared).unwrap(), limit);
    assert_eq!(starts(&conn), [0, 300, 400, 500]);
    assert!(!spared.told_over);
}

/// A list that cannot be read and an insertion under way both stop the ceiling; it works again
/// once the insertion is over.
///
/// Breakage: an error or a hold read as "no collections", which deletes them.
#[test]
fn the_ceiling_deletes_nothing_it_cannot_account_for() {
    let conn = six_spans();
    let mut spared = Spared::new(unreadable);
    prune(&conn, Some(0), &mut spared).unwrap();
    assert_eq!(starts(&conn).len(), 6);

    let mut spared = Spared::new(no_collections);
    let (hold, seen) = CleaningHold::new();
    spared.hold(seen);
    prune(&conn, Some(0), &mut spared).unwrap();
    assert_eq!(starts(&conn).len(), 6);
    drop(hold);
    prune(&conn, Some(0), &mut spared).unwrap();
    assert!(starts(&conn).is_empty());
}

/// A cache with one span held, `(0, 99)` of `M`.
fn cache(dir: &tempfile::TempDir, saved: SavedStretches) -> TradeCache {
    let path = dir.path().join("trades.sqlite");
    let cache = TradeCache::open_with_ceiling_sparing(path, || None, saved).unwrap();
    cache.insert("x", "M", 0, 99, Vec::new(), TileSource::Venue);
    cache
}

fn held(cache: &TradeCache) -> Vec<(i64, i64)> {
    let spans = cache.held_spans_start("x", "M", 0, 1_000);
    spans.recv_timeout(WAIT).unwrap().unwrap()
}

/// A retention pass that claims nothing still leaves the collection its stretch, and one that
/// cannot learn of collections is refused whole.
///
/// Breakage: the start's cleaning, which knows report trades only, taking a collection's prints.
#[test]
fn retention_leaves_a_collection_its_stretch() {
    let dir = tempfile::tempdir().unwrap();
    let kept = cache(&dir, collection);
    let report = kept.trim(Arc::default()).unwrap().unwrap();
    assert_eq!((report.spans_cut, report.spans_dropped), (1, 0));
    assert_eq!(held(&kept), [(30, 60)]);

    let dir = tempfile::tempdir().unwrap();
    let unknown = cache(&dir, unreadable);
    assert!(unknown.trim(Arc::default()).unwrap().is_err());
    assert_eq!(held(&unknown), [(0, 99)]);
}

/// Prints filed for a collection that is saved only after them survive a retention pass asked for
/// in between, and go once the insertion is over without one.
///
/// Breakage: a hold that ends early or never takes effect (a pasted tape vanishes), or one that
/// outlives its owner (nothing is cleaned until a restart).
#[test]
fn no_retention_pass_runs_during_an_insertion() {
    let dir = tempfile::tempdir().unwrap();
    let cache = cache(&dir, no_collections);
    let hold = cache.hold_cleaning();
    cache.insert("x", "M", 200, 299, Vec::new(), TileSource::Venue);
    assert!(cache.trim(Arc::default()).unwrap().is_err());
    assert_eq!(held(&cache), [(0, 99), (200, 299)]);
    drop(hold);
    assert_eq!(
        cache.trim(Arc::default()).unwrap().unwrap().spans_dropped,
        2
    );
    assert!(held(&cache).is_empty());
}

/// Between the parts of a cleaning a collection saved meanwhile is spared by whatever deletes next,
/// also by the look at a stretch somebody reads; and an insertion that begins ends the cleaning,
/// however soon it is over.
///
/// Breakage: a tape the user has just put into a collection taken by the read that plays it.
#[test]
fn a_collection_saved_during_a_cleaning_is_spared() {
    use super::super::trim::Walk;
    use super::super::{PendingCompact, TrimJob};
    static SAVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let saved: SavedStretches = || {
        if SAVED.load(std::sync::atomic::Ordering::Relaxed) {
            collection()
        } else {
            Ok(KeepMap::new())
        }
    };
    let conn = six_spans();
    let (reply, told) = std::sync::mpsc::channel();
    let job = |walk| TrimJob {
        walk,
        keep: Arc::default(),
        spared: Arc::default(),
        progress: None,
        started: std::time::Instant::now(),
        before: 0,
        reply: reply.clone(),
    };
    let mut spared = Spared::new(saved);
    let mut held = held_bytes(&conn).unwrap();
    let pending = PendingCompact::Trim(job(Walk::begin(&conn, i64::MAX, None).unwrap()));

    SAVED.store(true, std::sync::atomic::Ordering::Relaxed);
    let (answer, _) = std::sync::mpsc::channel();
    let read = |from_ms, to_ms| Op::Spans {
        exchange: "x".into(),
        market: "M".into(),
        from_ms,
        to_ms,
        reply: answer.clone(),
    };
    let pending = pending.make_way(&conn, &read(0, 199), &mut held, &mut spared);
    assert_eq!(
        starts(&conn),
        [30, 200, 300, 400, 500],
        "its stretch is left of (0, 99)"
    );
    assert_eq!(held, held_bytes(&conn).unwrap());
    // A listing of the market is answered as the file stands.
    let all = read(0, i64::MAX);
    let pending = pending
        .unwrap()
        .make_way(&conn, &all, &mut held, &mut spared);
    assert_eq!(starts(&conn).len(), 5);

    let (hold, seen) = CleaningHold::new();
    drop(hold);
    let begun = Op::HoldCleaning(seen);
    let pending = pending
        .unwrap()
        .make_way(&conn, &begun, &mut held, &mut spared);
    assert!(pending.is_none());
    let error = told.try_recv().unwrap().unwrap_err().to_string();
    assert!(error.contains(HELD_OFF), "{error}");
}
