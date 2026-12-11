//! Compatibility checks for files produced before the market store extraction.

use std::fs;
use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use moon_core::feed::Side;
use moon_core::market::golden::{open_kline_fixture, read_price_fixture};
use moon_core::market::kline_cache::RING_5M_KIND;
use moon_core::market::trade_replay::{TileSource, trade_cache::TradeCache};
use rusqlite::{Connection, params};

const WAIT: Duration = Duration::from_secs(30);
const EXCHANGE: &str = "4:00000000";
const MARKET: &str = "AAAUSDT";

/// Reset historical replay payloads even when an unrelated table shares the file.
#[test]
fn replay_host_resets_old_payloads_beside_unrelated_tables() -> anyhow::Result<()> {
    for schema_version in [0, 2, -1] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("trades.sqlite");
        create_trade_fixture(&path, schema_version)?;
        let conn = Connection::open(&path)?;
        conn.execute_batch(
            "CREATE TABLE unrelated(note TEXT); INSERT INTO unrelated VALUES('UNIT_01');",
        )?;
        let store = TradeCache::open_fixture(path)?;
        store
            .sync(WAIT)
            .with_context(|| format!("replay did not open version {schema_version}"))?;
        store.close_fixture(WAIT)?;
        assert_eq!(version(&conn)?, 3);
        for table in ["spans", "packs"] {
            let count: i64 =
                conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                    row.get(0)
                })?;
            assert_eq!(count, 0, "version {schema_version} left old {table}");
        }
        let note: String = conn.query_row("SELECT note FROM unrelated", [], |row| row.get(0))?;
        assert_eq!(note, "UNIT_01");
    }
    Ok(())
}

/// The legacy reset does not depend on the columns in a v2 payload table.
#[test]
fn replay_host_resets_an_unrecognized_v2_payload_shape() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("trades.sqlite");
    let conn = Connection::open(&path)?;
    conn.execute_batch("CREATE TABLE spans(marker TEXT); INSERT INTO spans VALUES('UNIT_01'); PRAGMA user_version=2;")?;
    let store = TradeCache::open_fixture(path)?;
    store
        .sync(WAIT)
        .context("replay refused a resettable v2 payload")?;
    store.close_fixture(WAIT)?;
    assert_eq!(version(&conn)?, 3);
    assert_eq!(
        conn.query_row("SELECT count(exchange) FROM spans", [], |row| row
            .get::<_, i64>(0))?,
        0
    );
    Ok(())
}

/// Capture warning lines on the asynchronous replay writer without changing its logger.
struct ReplayWarnings(std::sync::Mutex<Vec<String>>);

impl log::Log for ReplayWarnings {
    /// Record only warnings for the replay store.
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() == log::Level::Warn && metadata.target().ends_with("::trade_cache")
    }

    /// Collect the worker's warning so the test can check context and severity.
    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            self.0.lock().unwrap().push(record.args().to_string());
        }
    }

    /// Recording is synchronous and needs no flush.
    fn flush(&self) {}
}

/// Refusing a future archive preserves its rows and identifies the path and version in a warning.
#[test]
fn replay_host_refuses_a_future_trade_file_with_a_warning() -> anyhow::Result<()> {
    static WARNINGS: ReplayWarnings = ReplayWarnings(std::sync::Mutex::new(Vec::new()));
    log::set_logger(&WARNINGS).expect("install fixture logger");
    log::set_max_level(log::LevelFilter::Warn);
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("trades.sqlite");
    let conn = Connection::open(&path)?;
    conn.execute_batch("CREATE TABLE spans(marker TEXT); INSERT INTO spans VALUES('UNIT_01'); PRAGMA user_version=4;")?;
    let store = TradeCache::open_fixture(path.clone())?;
    assert!(matches!(
        store.sync(WAIT),
        Err(moon_market_record::store::trade::TradeSyncError::Disconnected)
    ));
    assert_eq!(version(&conn)?, 4);
    let marker: String = conn.query_row("SELECT marker FROM spans", [], |row| row.get(0))?;
    assert_eq!(marker, "UNIT_01");
    let warnings = WARNINGS.0.lock().unwrap().clone();
    assert!(
        warnings.iter().any(|message| message.contains("refused")
            && message.contains(&*path.to_string_lossy())
            && message.contains("version 4")),
        "warnings: {warnings:?}"
    );
    Ok(())
}

/// A v2 mismatch discards both payload tables, but leaves unrelated data and repairs in place.
#[test]
fn v2_trade_layout_discards_payloads_on_open() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("trades.sqlite");
    create_trade_fixture(&path, 2)?;
    let cache = TradeCache::open_fixture(path.clone()).context("start legacy trade cache")?;
    cache
        .sync(WAIT)
        .context("legacy trade cache startup did not settle")?;
    let spans = cache
        .read_fixture(EXCHANGE, MARKET, 0, i64::MAX, WAIT)
        .context("read migrated cache")?;
    assert!(spans.is_empty());
    cache.close_fixture(WAIT)?;

    let conn = Connection::open(path)?;
    assert_eq!(version(&conn)?, 3);
    for sql in ["SELECT count(*) FROM spans", "SELECT count(*) FROM packs"] {
        assert_eq!(conn.query_row(sql, [], |row| row.get::<_, i64>(0))?, 0);
    }
    let previous_repair: i64 = conn.query_row(
        "SELECT spans_dropped FROM repairs WHERE name = ?1",
        ["fixture-repair"],
        |row| row.get(0),
    )?;
    assert_eq!(previous_repair, 7);
    Ok(())
}

/// Version 3 still reads legacy fixed-width prints and packed quiet spans with their provenance.
#[test]
fn v3_trade_layout_keeps_both_span_formats() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("trades.sqlite");
    create_trade_fixture(&path, 3)?;
    let cache = TradeCache::open_fixture(path).context("start compatible trade cache")?;
    cache
        .sync(WAIT)
        .context("compatible trade cache startup did not settle")?;
    let spans = cache
        .read_fixture(EXCHANGE, MARKET, 0, i64::MAX, WAIT)
        .context("read compatible cache")?;
    cache.close_fixture(WAIT)?;
    let [printed, quiet] = spans.as_slice() else {
        anyhow::bail!("expected both legacy spans, got {spans:?}");
    };
    assert_eq!(
        (printed.from_ms, printed.to_ms, printed.source),
        (1_000, 1_999, TileSource::Core)
    );
    let [tick] = printed.ticks.as_slice() else {
        anyhow::bail!("expected one legacy print, got {:?}", printed.ticks);
    };
    assert_eq!(
        (tick.time_ms, tick.price, tick.qty, tick.side),
        (1_100.0, 10.25, 2.5, Side::Sell)
    );
    assert_eq!(
        (quiet.from_ms, quiet.to_ms, quiet.source),
        (3_000, 3_999, TileSource::Venue)
    );
    assert!(quiet.ticks.is_empty());
    Ok(())
}

/// Open the real repair slice as a v1 file, checking that legacy candles survive the startup repair.
#[test]
fn kline_open_keeps_v1_rows_and_repairs_v2_rows() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("klines.sqlite");
    fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../moon-market-record/tests/data/kline-repair/klines.sqlite"
        ),
        &path,
    )?;
    let (legacy_market, ring_market) = {
        let conn = Connection::open(&path)?;
        conn.pragma_update(None, "user_version", 1)?;
        let legacy = conn.query_row(
            "SELECT market FROM chunks WHERE exchange = ?1 AND day = ?2 ORDER BY market LIMIT 1",
            params!["2:00000000", 20_649],
            |row| row.get::<_, String>(0),
        )?;
        let ring = conn.query_row(
            "SELECT market FROM chunks_v2 WHERE exchange = ?1 AND kind = ?2",
            params!["2:00000000", RING_5M_KIND],
            |row| row.get::<_, String>(0),
        )?;
        (legacy, ring)
    };

    const DAY_MS: i64 = 86_400_000;
    let cache = open_kline_fixture(&path, 20_783 * DAY_MS)?;
    let t = 20_649 * DAY_MS;
    let legacy = cache
        .read_range("2:00000000", &legacy_market, 1440, t, t)
        .context("read v1 day")?;
    let [candle] = legacy.as_slice() else {
        anyhow::bail!("expected the retained v1 candle, got {legacy:?}");
    };
    assert_eq!(candle.close.to_bits(), 0x3cea_4a8c);
    assert_eq!(candle.quote_volume.to_bits(), 0x497e_215e);

    for kind in [1, 5] {
        let bars = cache
            .read_range("2:00000000", &ring_market, kind, 0, i64::MAX)
            .context("read repaired kline cache")?;
        assert!(
            bars.is_empty(),
            "ambiguous v2 kind {kind} should be deleted"
        );
    }
    let t = 20_782 * DAY_MS;
    let ring = cache
        .read_range("2:00000000", &ring_market, RING_5M_KIND, t, t)
        .context("read repaired ring")?;
    let [candle] = ring.as_slice() else {
        anyhow::bail!("expected the repaired ring candle, got {ring:?}");
    };
    assert_eq!(candle.quote_volume.to_bits(), 0x4a90_dcb2);
    cache.close_fixture(WAIT)?;
    assert_eq!(version(&Connection::open(path)?)?, 2);
    Ok(())
}

/// Decode the v1 price segment captured from the base writer, including bid/ask and funding.
///
/// The fixture packages the schema and raw row captured in P1.B1 (27d4e7292), using the
/// unchanged 329425211 writer. This checkout's price writer is never used to open it.
#[test]
fn price_file_written_by_the_base_is_readable() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    fs::write(
        dir.path().join("market_prices.sqlite"),
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../moon-market-record/tests/data/market_prices_v1.sqlite"
        )),
    )?;
    let start = 1_797_999_360_000;
    let spans = read_price_fixture(dir.path(), start, start + 4_000)?;
    let [span] = spans.as_slice() else {
        anyhow::bail!("expected one price span, got {spans:?}");
    };
    assert_eq!((span.from_ms, span.to_ms), (start, start + 4_000));
    let [first, second] = span.samples.as_slice() else {
        anyhow::bail!("expected two price samples, got {:?}", span.samples);
    };
    assert_eq!(
        (first.t_ms, first.bid, first.ask, first.mark),
        (start, 10.0, 10.5, 10.25)
    );
    assert_eq!(first.funding, None);
    assert_eq!(
        (second.t_ms, second.bid, second.ask, second.mark),
        (start + 2_000, 11.0, 11.5, 11.25)
    );
    let funding = second.funding.context("funding at second price sample")?;
    assert_eq!(
        (funding.rate, funding.next_ms),
        (-0.00025, start + 28_800_000)
    );
    Ok(())
}

/// Construct the historical layout and a packed-era sibling without using the current writer.
fn create_trade_fixture(path: &Path, schema_version: i32) -> rusqlite::Result<()> {
    let conn = Connection::open(path)?;
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "CREATE TABLE spans (
            exchange TEXT NOT NULL, market TEXT NOT NULL, from_ms INTEGER NOT NULL,
            to_ms INTEGER NOT NULL, ticks BLOB NOT NULL, source INTEGER NOT NULL,
            updated_ms INTEGER NOT NULL, PRIMARY KEY(exchange, market, from_ms)
        );
        CREATE TABLE packs (
            exchange TEXT NOT NULL, market TEXT NOT NULL, from_ms INTEGER NOT NULL,
            to_ms INTEGER NOT NULL, ticks BLOB NOT NULL, prints INTEGER NOT NULL,
            source INTEGER NOT NULL, updated_ms INTEGER NOT NULL,
            PRIMARY KEY(exchange, market, from_ms)
        );
        CREATE TABLE repairs (name TEXT PRIMARY KEY, spans_dropped INTEGER NOT NULL);",
    )?;
    // Historical 20-byte little-endian layout: millisecond, price, quantity, side.
    let tick = [
        1_100_i64.to_le_bytes().as_slice(),
        &10.25_f32.to_le_bytes(),
        &2.5_f32.to_le_bytes(),
        &1_u32.to_le_bytes(),
    ]
    .concat();
    tx.execute(
        "INSERT INTO spans VALUES (?1, ?2, 1000, 1999, ?3, 1, 2000)",
        params![EXCHANGE, MARKET, tick],
    )?;
    tx.execute(
        "INSERT INTO packs VALUES (?1, ?2, 3000, 3999, X'00', 0, 0, 4000)",
        params![EXCHANGE, MARKET],
    )?;
    tx.execute("INSERT INTO repairs VALUES (?1, 7)", ["fixture-repair"])?;
    tx.pragma_update(None, "user_version", schema_version)?;
    tx.commit()
}

/// Read the schema generation stamped by the opener.
fn version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
}
