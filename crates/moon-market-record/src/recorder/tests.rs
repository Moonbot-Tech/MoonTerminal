//! Headless boundary tests with local stores and injected prices, bars and trade pages.

use std::cell::RefCell;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use super::*;
use crate::clock::freeze_clock;
use crate::venue::{Brand, MarketKind};
use moon_tape_model::tape::Side;

/// Serialize tests that need the process's sole recorder slot.
static SERIAL: Mutex<()> = Mutex::new(());
const NOW: i64 = 1_800_000_000_000;
const MINUTE: i64 = 60_000;

/// Use separate archive and database directories so accidental host paths cannot pass.
fn config(root: &Path) -> Config {
    Config {
        db_dir: root.join("db"),
        archive_root: root.join("archives"),
        symbols: vec![Symbol {
            name: "ALPHA".into(),
            exchange_key: "EX-XX".into(),
            market: "XALPHAUSD".into(),
            venue: Venue {
                brand: Brand::Binance,
                kind: MarketKind::Spot,
            },
            bar_minutes: 1,
        }],
        window: LiveWindow::new(10, 0, 0, 0, || {}),
        caps: Caps::default(),
    }
}

/// A fake which reports a single print and all the time it was asked for.
#[derive(Default)]
struct FakeTrades(RefCell<Vec<Span>>);

impl TradeSource for FakeTrades {
    /// Record the actual request and report one in-window point, plus one unconfirmed point.
    fn poll(&self, request: TradeRequest<'_>) -> Result<TradeBatch> {
        self.0.borrow_mut().push(request.span);
        Ok(TradeBatch {
            covered: Coverage::one(request.span),
            ticks: vec![
                Tick {
                    time_ms: (request.now_ms - 1) as f64,
                    price: 42.0,
                    qty: 2.0,
                    side: Side::Buy,
                },
                Tick {
                    time_ms: (request.now_ms + 1) as f64,
                    price: 90.0,
                    qty: 1.0,
                    side: Side::Sell,
                },
            ],
        })
    }
}

/// Running polls must observe a write to the original shared LiveWindow handle.
#[test]
fn running_update_changes_the_next_trade_request() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = tempfile::tempdir().unwrap();
    let config = config(root.path());
    let window = config.window.clone();
    let recorder = Recorder::start(config).unwrap();
    let source = FakeTrades::default();

    recorder.poll_trades_at("ALPHA", &source, NOW).unwrap();
    window.set_margin_s(75);
    recorder.poll_trades_at("ALPHA", &source, NOW).unwrap();

    assert_eq!(
        *source.0.borrow(),
        [(NOW - 10_000, NOW), (NOW - 75_000, NOW)]
    );
}

/// Opening a second recorder must fail even when the directories differ.
#[test]
fn start_twice_returns_already_running() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let _active = Recorder::start(config(first.path())).unwrap();

    assert!(matches!(
        Recorder::start(config(second.path())),
        Err(StartError::AlreadyRunning)
    ));
    assert!(!second.path().join("db").exists());
}

/// A failed quote open must leave an oversized trade file byte-for-byte intact.
#[test]
fn failed_start_does_not_prune_trades() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = tempfile::tempdir().unwrap();
    let mut recorder = Recorder::start(config(root.path())).unwrap();
    recorder
        .poll_trades_at("ALPHA", &FakeTrades::default(), NOW)
        .unwrap();
    recorder.shutdown().unwrap();
    let mut retry = config(root.path());
    let quotes = retry.db_dir.join(MARKET_PRICES_DB_FILE);
    std::fs::remove_file(&quotes).unwrap();
    std::fs::create_dir(&quotes).unwrap();
    retry.caps.trade_bytes = Some(0);
    let trades = retry.db_dir.join(TRADES_DB_FILE);
    let before = std::fs::read(&trades).unwrap();
    assert!(matches!(Recorder::start(retry), Err(StartError::Failed(_))));
    assert_eq!(std::fs::read(&trades).unwrap(), before);
}

/// Exhaust data reads through the public types both before and after the writer is gone.
#[test]
fn reads_typed_inputs_and_shutdown_flushes_to_a_fresh_recorder() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _clock = freeze_clock(Some(UNIX_EPOCH + Duration::from_millis(NOW as u64)));
    let root = tempfile::tempdir().unwrap();
    let mut recorder = Recorder::start(config(root.path())).unwrap();
    let source = FakeTrades::default();
    recorder.poll_trades("ALPHA", &source).unwrap();

    let quote = PriceSample {
        t_ms: NOW - 4,
        bid: 40.0,
        ask: 42.0,
        mark: 41.0,
        funding: None,
    };
    let second = PriceSample {
        t_ms: NOW - 2,
        bid: 41.0,
        ..quote
    };
    recorder.ingest_quotes(&[quote, second]).unwrap();
    let candle = ChartCandle {
        t_open_ms: (NOW - MINUTE) as f64,
        open: 40.0,
        high: 44.0,
        low: 38.0,
        close: 42.0,
        volume: 5.0,
        quote_volume: 200.0,
    };
    recorder
        .ingest_bars(&[
            candle,
            ChartCandle {
                t_open_ms: NOW as f64,
                ..candle
            },
        ])
        .unwrap();

    assert_reads(&recorder, quote, second);
    recorder.shutdown().unwrap();
    assert!(recorder.ticks("ALPHA", (NOW - 2, NOW)).is_err());

    let reopened = Recorder::start(config(root.path())).unwrap();
    assert_reads(&reopened, quote, second);
    drop(reopened);
    assert!(Recorder::start(config(root.path())).is_ok());
}

/// Ensure all three database readers preserve their data and their distinct evidence windows.
fn assert_reads(recorder: &Recorder, quote: PriceSample, second: PriceSample) {
    let ticks = recorder.ticks("ALPHA", (NOW - 2, NOW + 1)).unwrap();
    let [held] = ticks.as_slice() else {
        panic!("expected exactly one recorded stretch")
    };
    assert_eq!((held.from_ms, held.to_ms), (NOW - 2, NOW));
    let [tick] = held.ticks.as_slice() else {
        panic!("expected exactly one covered print")
    };
    assert_eq!(
        (tick.time_ms, tick.price, tick.qty, tick.side),
        ((NOW - 1) as f64, 42.0, 2.0, Side::Buy)
    );

    let prices = recorder.quotes("ALPHA", (NOW - 5, NOW)).unwrap();
    assert_eq!(
        prices,
        [
            PriceSpan {
                from_ms: quote.t_ms,
                to_ms: quote.t_ms,
                samples: vec![quote]
            },
            PriceSpan {
                from_ms: second.t_ms,
                to_ms: second.t_ms,
                samples: vec![second]
            },
        ]
    );
    let bars = recorder.bars("ALPHA", (NOW - MINUTE, NOW)).unwrap();
    let [bar] = bars.as_slice() else {
        panic!("expected only the sealed bar")
    };
    assert_eq!((bar.from_ms, bar.to_ms), (NOW - MINUTE, NOW));
    assert_eq!(
        (bar.open, bar.high, bar.low, bar.close),
        (40.0, 44.0, 38.0, 42.0)
    );
}
