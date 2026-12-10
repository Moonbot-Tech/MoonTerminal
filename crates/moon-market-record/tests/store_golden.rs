//! The extracted stores reproduce the frozen pre-extraction snapshot without the application crate.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context, ensure};
use moon_market_record::candles::ChartCandle;
use moon_market_record::clock::freeze_clock;
use moon_market_record::kline::cache::{KlineCache, MergeItem};
use moon_market_record::price::{MARKET_PRICES_DB_FILE, write_golden_fixture};
use moon_market_record::store::tiles::TileSource;
use moon_market_record::store::trade::{TRADES_DB_FILE, TradeCache};
use moon_tape_model::tape::{Side, Tick};
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use sha2::{Digest, Sha256};

const CLOCK_MS: i64 = 1_798_000_000_000;
const GOLDEN: &str = include_str!("data/market_store_golden.txt");
const EXCHANGE: &str = "4:00000000";
const MARKET: &str = "AAAUSDT";
const SECOND_MARKET: &str = "BBBUSDT";
const WAIT: Duration = Duration::from_secs(30);

/// Pin the paths, schema, versions, rows and raw codec bytes written by the real stores.
#[test]
fn market_store_matches_the_unmoved_base() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    write_fixture(dir.path(), CLOCK_MS)?;
    let mut dump = String::new();
    dump_dir(&mut dump, dir.path(), "")?;
    let digest = format!("{:x}", Sha256::digest(dump.as_bytes()));
    let snapshot = format!("{digest}\n{dump}");
    assert_eq!(GOLDEN.lines().next(), Some(digest.as_str()), "{dump}");
    assert_eq!(
        GOLDEN, snapshot,
        "checked-in dump disagrees with its digest"
    );
    Ok(())
}

/// Visit files in lexical name order, using stable slash separators even on Windows.
fn dump_dir(dump: &mut String, dir: &Path, prefix: &str) -> anyhow::Result<()> {
    // Enumerate writer output before any read-only connections create SQLite sidecars.
    let mut entries = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_str().context("non-UTF-8 fixture path")?;
        let relative = format!("{prefix}{name}");
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            dump_dir(dump, &path, &format!("{relative}/"))?;
        } else {
            ensure!(kind.is_file(), "unexpected fixture entry {relative}");
            let bytes = fs::read(&path)?;
            if bytes.starts_with(b"SQLite format 3\0") {
                writeln!(dump, "sqlite {relative:?}")?;
                dump_sqlite(dump, &path)?;
            } else {
                writeln!(dump, "file {relative:?} {}", hex(&bytes))?;
            }
        }
    }
    Ok(())
}

/// Read a closed database in read-only mode so SQLite reports its persisted journal mode.
fn dump_sqlite(dump: &mut String, path: &Path) -> anyhow::Result<()> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    writeln!(dump, "user_version {version}")?;
    let auto_vacuum: i64 = conn.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))?;
    writeln!(dump, "auto_vacuum {auto_vacuum}")?;
    let journal_mode: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
    writeln!(dump, "journal_mode {journal_mode}")?;
    let page_size: i64 = conn.query_row("PRAGMA page_size", [], |row| row.get(0))?;
    writeln!(dump, "page_size {page_size}")?;

    let mut schema =
        conn.prepare("SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY name")?;
    let mut rows = schema.query([])?;
    let mut tables = Vec::new();
    while let Some(row) = rows.next()? {
        let kind: String = row.get(0)?;
        let name: String = row.get(1)?;
        let table: String = row.get(2)?;
        let sql: Option<String> = row.get(3)?;
        writeln!(dump, "schema {kind} {name:?} {table:?} {sql:?}")?;
        if kind == "table" {
            tables.push(name);
        }
    }
    for table in tables {
        dump_table(dump, &conn, &table)?;
    }
    Ok(())
}

/// Dump rowid tables in insertion order and WITHOUT ROWID tables in primary-key order.
fn dump_table(dump: &mut String, conn: &Connection, table: &str) -> anyhow::Result<()> {
    let without_rowid: bool = conn.query_row(
        "SELECT wr FROM pragma_table_list WHERE schema = 'main' AND name = ?1",
        [table],
        |row| row.get(0),
    )?;
    let order = if without_rowid {
        conn.prepare("SELECT name FROM pragma_table_info(?1) WHERE pk > 0 ORDER BY pk")?
            .query_map([table], |row| row.get::<_, String>(0))?
            .map(|column| column.map(|name| ident(&name)))
            .collect::<rusqlite::Result<Vec<_>>>()?
            .join(", ")
    } else {
        "rowid".into()
    };
    writeln!(dump, "table {table:?}")?;
    // Schema-provided identifiers are quoted individually. All predicate values are bound.
    let mut stmt = conn.prepare(&format!("SELECT * FROM {} ORDER BY {order}", ident(table)))?;
    let columns = stmt.column_count();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        for column in 0..columns {
            match row.get_ref(column)? {
                ValueRef::Null => write!(dump, " null")?,
                ValueRef::Integer(n) => write!(dump, " int:{n}")?,
                ValueRef::Real(n) => write!(dump, " real:{:016x}", n.to_bits())?,
                ValueRef::Text(s) => write!(dump, " text:{:?}", std::str::from_utf8(s)?)?,
                ValueRef::Blob(b) => write!(dump, " blob:{}", hex(b))?,
            }
        }
        writeln!(dump)?;
    }
    Ok(())
}

/// Quote identifiers returned by SQLite, including embedded double quotes.
fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Render bytes without decoding or modifying any codec fields.
fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut out, "{byte:02x}").expect("write to String");
    }
    out
}

/// Write deterministic trade, price, candle and station tape snapshots into an isolated directory.
fn write_fixture(dir: &Path, clock_ms: i64) -> anyhow::Result<()> {
    let _clock = freeze_clock(Some(UNIX_EPOCH + Duration::from_millis(clock_ms as u64)));
    std::fs::create_dir_all(dir)?;
    let minute = clock_ms.div_euclid(60_000) * 60_000 - 600_000;
    let cache =
        TradeCache::open_fixture(dir.join(TRADES_DB_FILE)).context("start trade fixture writer")?;
    write_trades(cache, minute, TileSource::Core)?;

    write_golden_fixture(&dir.join(MARKET_PRICES_DB_FILE), EXCHANGE, MARKET, minute)?;
    write_klines(dir, minute)?;

    // The station recorder owns a second TradeCache, using the evictable opening mode.
    let tape = TradeCache::open_evictable(dir.join("tape_recorder.sqlite"))
        .context("start station tape fixture writer")?;
    write_trades(tape, minute, TileSource::Station)
}

/// File both trade prints and an empty but known span, including two sides in one pack.
fn write_trades(cache: TradeCache, start: i64, source: TileSource) -> anyhow::Result<()> {
    cache.insert(
        EXCHANGE,
        MARKET,
        start,
        start + 999,
        vec![
            Tick {
                time_ms: start as f64 + 25.0,
                price: 10.25,
                qty: 2.0,
                side: Side::Buy,
            },
            Tick {
                time_ms: start as f64 + 250.0,
                price: 10.5,
                qty: 1.5,
                side: Side::Sell,
            },
        ],
        source,
    );
    cache.insert(
        EXCHANGE,
        SECOND_MARKET,
        start,
        start + 999,
        Vec::new(),
        source,
    );
    ensure!(cache.sync(WAIT), "trade fixture writes did not settle");
    cache.close_fixture(WAIT)
}

/// Commit bars via both recorder batch entry points before closing the writer.
fn write_klines(dir: &Path, start: i64) -> anyhow::Result<()> {
    let cache =
        KlineCache::open(dir.join("klines.sqlite")).context("start kline fixture writer")?;
    let candle = ChartCandle {
        t_open_ms: start as f64,
        open: 10.0,
        high: 12.0,
        low: 9.0,
        close: 11.0,
        volume: 4.0,
        quote_volume: 41.5,
    };
    ensure!(
        cache.merge_batch_confirmed(vec![MergeItem {
            exchange: EXCHANGE.into(),
            market: MARKET.into(),
            kind_min: 1,
            rows: vec![
                candle,
                ChartCandle {
                    t_open_ms: (start + 60_000) as f64,
                    ..candle
                }
            ],
        }]) == [true],
        "kline fixture was not confirmed"
    );
    cache.merge_batch_blocking(vec![MergeItem {
        exchange: EXCHANGE.into(),
        market: SECOND_MARKET.into(),
        kind_min: 5,
        rows: vec![ChartCandle {
            t_open_ms: (start.div_euclid(300_000) * 300_000) as f64,
            ..candle
        }],
    }]);
    cache.close_fixture(WAIT)
}
