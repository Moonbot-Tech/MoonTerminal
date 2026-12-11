//! Isolated fixtures for pinning the market stores' schemas and wire bytes.

use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context, ensure};
use moon_market_record::price::MARKET_PRICES_DB_FILE;
use moon_market_record::store::trade::TRADES_DB_FILE;

use super::candles::ChartCandle;
use super::kline_cache::{KlineCache, MergeItem};
use super::price_recorder::{self, PriceSpan};
use super::trade_replay::{TileSource, trade_cache::TradeCache};
use crate::feed::{Side, Tick};
use crate::util::time::{FrozenClock, freeze_clock};

const EXCHANGE: &str = "4:00000000";
const MARKET: &str = "AAAUSDT";
const SECOND_MARKET: &str = "BBBUSDT";
const WAIT: Duration = Duration::from_secs(30);

/// Write deterministic trade, price, candle and station tape snapshots into an isolated directory.
#[doc(hidden)]
pub fn write_fixture(dir: &Path, clock_ms: i64) -> anyhow::Result<()> {
    let _clock = fixture_clock(clock_ms)?;
    std::fs::create_dir_all(dir)?;
    let minute = clock_ms.div_euclid(60_000) * 60_000 - 600_000;
    let cache =
        TradeCache::open_fixture(dir.join(TRADES_DB_FILE)).context("start trade fixture writer")?;
    write_trades(cache, minute, TileSource::Core)?;

    price_recorder::write_golden_fixture(
        &dir.join(MARKET_PRICES_DB_FILE),
        EXCHANGE,
        MARKET,
        minute,
    )?;
    write_klines(dir, minute)?;

    // The station recorder owns a second TradeCache, using the evictable opening mode.
    let tape = TradeCache::open_evictable(dir.join("tape_recorder.sqlite"))
        .context("start station tape fixture writer")?;
    write_trades(tape, minute, TileSource::Station)
}

/// Start the production kline reader and upgrade worker with the fixture's wall clock.
#[doc(hidden)]
pub fn open_kline_fixture(path: &Path, clock_ms: i64) -> anyhow::Result<KlineCache> {
    let _clock = fixture_clock(clock_ms)?;
    KlineCache::open(path.into()).context("start kline fixture worker")
}

/// Reopen the generated price fixture with the production decoder and an explicit path.
#[doc(hidden)]
pub fn read_price_fixture(
    dir: &Path,
    from_ms: i64,
    to_ms: i64,
) -> rusqlite::Result<Vec<PriceSpan>> {
    price_recorder::read_golden_fixture(
        &dir.join(MARKET_PRICES_DB_FILE),
        EXCHANGE,
        MARKET,
        from_ms,
        to_ms,
    )
}

/// Convert an epoch timestamp to a scoped wall-clock reading.
fn fixture_clock(clock_ms: i64) -> anyhow::Result<FrozenClock> {
    ensure!(clock_ms >= 600_000, "fixture needs ten minutes of history");
    let clock = UNIX_EPOCH
        .checked_add(Duration::from_millis(clock_ms as u64))
        .context("market fixture clock out of range")?;
    Ok(freeze_clock(Some(clock)))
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
