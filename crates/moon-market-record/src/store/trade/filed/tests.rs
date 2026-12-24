use super::*;

/// A later local fill can advance the same market again before a card has consumed the import.
#[test]
fn station_coverage_survives_local_writes_only_until_the_reader_advances() {
    use super::super::{TileSource, TradeCache};
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let cache = TradeCache::open_with_ceiling(dir.path().join("filings.sqlite"), || None).unwrap();
    let station = ("test-ex:source".to_string(), "XALPHA".to_string());
    let other = ("test-ex:other".to_string(), station.1.clone());
    let start = filed_since(u64::MAX).0;
    cache.insert_from_station(&station.0, &station.1, 0, 9, vec![], None);
    cache.sync(Duration::from_secs(5)).unwrap();
    assert!(station_filing_revision() > start);
    assert!(station_filing_revision() >= market_revision(&station));
    cache.insert(&station.0, &station.1, 10, 19, vec![], TileSource::Core);
    cache.insert(&other.0, &other.1, 10, 19, vec![], TileSource::Venue);
    cache.sync(Duration::from_secs(5)).unwrap();
    note(&station.0, &station.1);
    let changes = filing_changes_since(start);
    assert!(changes.markets.contains(&station) && changes.markets.contains(&other));
    assert!(changes.station.contains(&station));
    assert!(!changes.station.contains(&other));

    // Both spans are already complete, so this import commits no new coverage.
    cache.insert_from_station(&station.0, &station.1, 0, 19, vec![], None);
    cache.sync(Duration::from_secs(5)).unwrap();
    let unchanged = filing_changes_since(changes.revision);
    assert!(!unchanged.markets.contains(&station));
    assert!(!unchanged.station.contains(&station));
    note(&station.0, &station.1);
    let local = filing_changes_since(changes.revision);
    assert!(local.markets.contains(&station));
    assert!(!local.station.contains(&station));
}

/// A batch rollback publishes only the successfully retried neighbors, with their original source.
#[test]
fn station_batch_reports_only_committed_markets() {
    use super::super::{Op, Served, Spared, TileSource, no_collections, serve};
    let mut spared = Spared::new(no_collections);
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    super::super::init_schema(&conn).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER reject_span BEFORE INSERT ON packs WHEN NEW.market = 'XBAD'
         BEGIN SELECT RAISE(ABORT, 'fixture rejected pack'); END;",
    )
    .unwrap();
    let exchange = "test-ex:batch";
    let insert = |market: &str| Op::Insert {
        exchange: exchange.into(),
        market: market.into(),
        from_ms: 0,
        to_ms: 9,
        ticks: vec![],
        source: TileSource::Station,
        station: true,
    };
    let start = filed_since(u64::MAX).0;
    let mut held = 0;
    let batch = Op::InsertBatch(vec![insert("XFIRST"), insert("XSECOND")]);
    assert!(matches!(
        serve(&conn, batch, &mut held, &mut spared, || None),
        Served::Done
    ));
    let failed = Op::InsertBatch(vec![insert("XBAD"), insert("XRETRY")]);
    assert!(matches!(
        serve(&conn, failed, &mut held, &mut spared, || None),
        Served::InsertFailed(_)
    ));
    let changes = filing_changes_since(start);
    for market in ["XFIRST", "XSECOND", "XRETRY"] {
        let key = (exchange.to_string(), market.to_string());
        assert!(changes.station.contains(&key) && changes.markets.contains(&key));
    }
    let rejected = (exchange.to_string(), "XBAD".to_string());
    assert!(!changes.station.contains(&rejected) && !changes.markets.contains(&rejected));
}

/// The log is process-wide and other tests file into the cache too, so this one works off the
/// revision it starts from and its own market names.
#[test]
fn a_market_filed_after_a_revision_is_reported_and_one_before_it_is_not() {
    let (start, _) = filed_since(u64::MAX);
    note("test-ex:filed", "OLDUSDT");
    let (mid, _) = filed_since(u64::MAX);
    note("test-ex:filed", "NEWUSDT");
    let (now, fresh) = filed_since(mid);
    assert!(mid > start && now > mid);
    assert!(fresh.contains(&("test-ex:filed".to_string(), "NEWUSDT".to_string())));
    assert!(!fresh.contains(&("test-ex:filed".to_string(), "OLDUSDT".to_string())));
    // A market written again moves to the later revision.
    note("test-ex:filed", "OLDUSDT");
    let (_, again) = filed_since(now);
    assert!(again.contains(&("test-ex:filed".to_string(), "OLDUSDT".to_string())));
}
