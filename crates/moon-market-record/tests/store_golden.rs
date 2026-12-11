//! The extracted stores reproduce the frozen pre-extraction snapshot without the application crate.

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
use sha2::{Digest, Sha256};

#[path = "support/store_dump.rs"]
mod store_dump;
use store_dump::dump_dir;

const CLOCK_MS: i64 = 1_798_000_000_000;
const GOLDEN: &str = include_str!("data/market_store_golden.txt");
const EXCHANGE: &str = "4:00000000";
const MARKET: &str = "AAAUSDT";
const SECOND_MARKET: &str = "BBBUSDT";
const WAIT: Duration = Duration::from_secs(30);

/// Pin the paths, schema, versions, rows and uncompressed store payloads.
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
    cache
        .sync(WAIT)
        .context("trade fixture writes did not settle")?;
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
