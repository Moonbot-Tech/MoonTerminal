//! Measure one synthetic day of headless recording after all SQLite writers close.

use std::path::Path;

use anyhow::{Context, Result, ensure};
use moon_market_record::clock::now_unix_ms_i64;
use moon_market_record::kline::cache::FILE_NAME as KLINES_DB_FILE;
use moon_market_record::price::MARKET_PRICES_DB_FILE;
use moon_market_record::recorder::{
    Caps, ChartCandle, Config, PriceSample, Recorder, Symbol, TradeBatch,
};
use moon_market_record::settings::LiveWindow;
use moon_market_record::store::trade::TRADES_DB_FILE;
use moon_market_record::venue::{Brand, MarketKind, Venue};
use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::{Side, Tick};

const MINUTE_MS: i64 = 60_000;
const MINUTES_PER_DAY: i64 = 24 * 60;
const DAY_MS: i64 = MINUTES_PER_DAY * MINUTE_MS;
// Ten prints per second is an illustrative liquid spot load. Quote cadence follows the
// roughly two-second list interval documented in price/ring.rs. Bars use a one-minute bucket.
const TRADES_PER_SECOND: i64 = 10;
const QUOTE_INTERVAL_MS: i64 = 2_000;
const SYMBOL: &str = "XALPHA";

/// Record the most recent complete UTC day, then measure allocated database bytes.
fn main() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db_dir = dir.path().join("stores");
    let start = now_unix_ms_i64().div_euclid(DAY_MS) * DAY_MS - DAY_MS;
    let mut recorder = Recorder::start(Config {
        db_dir: db_dir.clone(),
        archive_root: dir.path().join("archives"),
        symbols: vec![Symbol {
            name: SYMBOL.into(),
            exchange_key: "EX-XX".into(),
            market: "XALPHAUSD".into(),
            venue: Venue {
                brand: Brand::Binance,
                kind: MarketKind::Spot,
            },
            bar_minutes: 1,
        }],
        window: LiveWindow::new(0, 0, 0, 0, || {}),
        caps: Caps::default(),
    })?;
    let mut bars = Vec::with_capacity(MINUTES_PER_DAY as usize);
    let mut quote_count = 0;
    for minute in 0..MINUTES_PER_DAY {
        let t = start + minute * MINUTE_MS;
        let base = 100.0 + (minute % 100) as f32 * 0.01;
        let (ticks, quotes, candle) = inputs(t, base);
        recorder.ingest_ticks(
            SYMBOL,
            TradeBatch {
                covered: Coverage::one((t, t + MINUTE_MS - 1)),
                ticks,
            },
        )?;
        recorder.ingest_quotes(&quotes)?;
        quote_count += recorder
            .quotes(SYMBOL, (t, t + MINUTE_MS - 1))?
            .iter()
            .map(|span| span.samples.len())
            .sum::<usize>();
        bars.push(candle);
    }
    recorder.ingest_bars(&bars)?;

    // Verify that the measurement includes the entire fixture before reporting a file size.
    let day = (start, start + DAY_MS - 1);
    let prints: usize = recorder
        .ticks(SYMBOL, day)?
        .iter()
        .map(|span| span.ticks.len())
        .sum();
    let bars = recorder.bars(SYMBOL, day)?.len();
    ensure!(
        prints == (TRADES_PER_SECOND * DAY_MS / 1_000) as usize,
        "fixture lost trade prints"
    );
    ensure!(
        quote_count == (DAY_MS / QUOTE_INTERVAL_MS) as usize,
        "fixture lost quotes"
    );
    ensure!(bars == MINUTES_PER_DAY as usize, "fixture lost sealed bars");

    recorder.shutdown()?;
    println!("prints={prints} quotes={quote_count} bars={bars}");
    let mut total = 0;
    for file in [TRADES_DB_FILE, MARKET_PRICES_DB_FILE, KLINES_DB_FILE] {
        let bytes = checkpoint_bytes(&db_dir.join(file))?;
        println!("{file}: {bytes} bytes per symbol-day");
        total += bytes;
    }
    println!("total: {total} bytes per symbol-day");
    Ok(())
}

/// Construct exact trade, quote and matching candle inputs for one fixture minute.
fn inputs(start: i64, base: f32) -> (Vec<Tick>, Vec<PriceSample>, ChartCandle) {
    let mut quotes = Vec::with_capacity((MINUTE_MS / QUOTE_INTERVAL_MS) as usize);
    let mut ticks = Vec::with_capacity((TRADES_PER_SECOND * MINUTE_MS / 1_000) as usize);
    let mut candle = ChartCandle {
        t_open_ms: start as f64,
        high: f32::NEG_INFINITY,
        low: f32::INFINITY,
        ..Default::default()
    };
    for offset in (0..MINUTE_MS).step_by(1_000) {
        let mid = f64::from(base) + (offset / 1_000) as f64 * 0.005;
        let quote = PriceSample {
            t_ms: start + offset,
            bid: mid - 0.01,
            ask: mid + 0.01,
            mark: mid,
            funding: None,
        };
        if offset % QUOTE_INTERVAL_MS == 0 {
            quotes.push(quote);
        }
        for print in 0..TRADES_PER_SECOND {
            let buy = print % 2 == 0;
            let price = if buy { quote.ask } else { quote.bid } as f32;
            let qty = 0.1 + (print % 5) as f32 * 0.01;
            ticks.push(Tick {
                time_ms: (quote.t_ms + print * (1_000 / TRADES_PER_SECOND)) as f64,
                price,
                qty,
                side: if buy { Side::Buy } else { Side::Sell },
            });
            candle.high = candle.high.max(price);
            candle.low = candle.low.min(price);
            candle.close = price;
            candle.volume += qty;
            candle.quote_volume += qty * price;
        }
    }
    candle.open = ticks[0].price;
    (ticks, quotes, candle)
}

/// Count the on-disk main file only after SQLite has flushed and truncated its write-ahead log.
fn checkpoint_bytes(path: &Path) -> Result<u64> {
    let conn = rusqlite::Connection::open(path)?;
    let (busy, remaining): (i64, i64) =
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
    ensure!(
        busy == 0 && remaining <= 0,
        "WAL checkpoint incomplete for {}",
        path.display()
    );
    conn.close().map_err(|(_, error)| error)?;
    Ok(path
        .metadata()
        .with_context(|| format!("stat {}", path.display()))?
        .len())
}
