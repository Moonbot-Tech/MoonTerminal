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

/// A compatible host segment can cross both edges and still carry its latest known quote.
#[test]
fn quotes_clip_compatible_segments_and_carry_the_lower_edge() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    std::fs::create_dir(&cfg.db_dir).unwrap();
    crate::price::write_golden_fixture(
        &cfg.db_dir.join(MARKET_PRICES_DB_FILE),
        "EX-XX",
        "XALPHAUSD",
        NOW,
    )
    .unwrap();
    let recorder = Recorder::start(cfg).unwrap();
    let from = NOW + 1000;
    let to = NOW + 2000;
    let spans = recorder.quotes("ALPHA", (from, to)).unwrap();
    let [span] = spans.as_slice() else {
        panic!("expected one clipped span")
    };
    assert_eq!((span.from_ms, span.to_ms), (from, to));
    assert_eq!(
        span.samples
            .iter()
            .map(|sample| (sample.t_ms, sample.mark))
            .collect::<Vec<_>>(),
        [(from, 10.25), (to, 11.25)]
    );
}

/// One market cannot be named twice in the quote store's coarse exchange family.
#[test]
fn rejects_aliases_that_would_deduplicate_each_others_quotes() {
    let root = tempfile::tempdir().unwrap();
    for (first, second) in [("EX-XX", "EX-XX|USD"), ("EX-XX|USD", "EX-XX|USDT")] {
        let mut cfg = config(root.path());
        cfg.symbols[0].exchange_key = first.into();
        let mut alias = cfg.symbols[0].clone();
        alias.name = "OTHER".into();
        alias.exchange_key = second.into();
        cfg.symbols.push(alias);
        assert!(
            validate(&cfg)
                .unwrap_err()
                .to_string()
                .contains("share a quote storage key")
        );
    }
}

/// Flattening a permanent refusal into a log message leaves callers polling a removed market.
#[test]
fn removed_market_survives_the_trade_paginator() {
    use crate::fetch::rest::FetchError;
    let root = tempfile::tempdir().unwrap();
    let mut cfg = config(root.path());
    cfg.symbols[0].venue.brand = Brand::BitGet;
    for error in [
        FetchError::UnknownSymbol,
        FetchError::RequestFault("bad bounds".into()),
    ] {
        let result = RestTradePoll::poll_with(
            TradeRequest {
                symbol: &cfg.symbols[0],
                span: (NOW - 5000, NOW),
                now_ms: NOW,
                max_ticks: 1,
            },
            &gate::ReplayGate::new(),
            |_, _, _, _, _| Err(error.clone()),
        );
        let failure = result.err().expect("unanswered poll");
        assert_eq!(
            failure.downcast_ref::<FetchError>() == Some(&FetchError::UnknownSymbol),
            error == FetchError::UnknownSymbol
        );
    }
}

/// A caller can retire a missing market without losing rows from an earlier candle page.
#[test]
fn removed_market_survives_an_unanswered_bar_poll() {
    use crate::fetch::kline_walk::{KlineWalk, WalkEnd};
    use crate::fetch::rest::FetchError;
    let empty = |end| {
        RestKlinePoll::finish(KlineWalk {
            rows: vec![],
            answered: 0,
            sent: true,
            end,
        })
        .unwrap_err()
    };
    let error = empty(WalkEnd::UnknownSymbol);
    assert_eq!(
        error.downcast_ref::<FetchError>(),
        Some(&FetchError::UnknownSymbol)
    );
    let failed = empty(WalkEnd::Failed("unknown symbol".into()));
    assert_ne!(
        failed.downcast_ref::<FetchError>(),
        Some(&FetchError::UnknownSymbol)
    );
    let partial = RestKlinePoll::finish(KlineWalk {
        rows: vec![ChartCandle::default()],
        answered: 1,
        sent: true,
        end: WalkEnd::UnknownSymbol,
    });
    assert_eq!(partial.unwrap().len(), 1);
}

/// A paid focus page can exceed the remaining cap without invalidating the confirmed prefix.
#[test]
fn rest_poll_keeps_covered_ticks_and_stops_before_another_page() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    for next in [None, Some(crate::fetch::rest::TradeCursor::FromId(42))] {
        let mut calls = 0;
        let batch = RestTradePoll::poll_with(
            TradeRequest {
                symbol: &cfg.symbols[0],
                span: (NOW - 5000, NOW),
                now_ms: NOW,
                max_ticks: 1,
            },
            &gate::ReplayGate::new(),
            |_, _, _, _, _| {
                calls += 1;
                Ok(crate::fetch::rest::TradePage {
                    ticks: vec![
                        Tick {
                            time_ms: (NOW - 3000) as f64,
                            price: 42.0,
                            qty: 1.0,
                            side: Side::Buy,
                        },
                        Tick {
                            time_ms: (NOW - 2000) as f64,
                            price: 43.0,
                            qty: 1.0,
                            side: Side::Sell,
                        },
                    ],
                    next,
                })
            },
        )
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(batch.covered.spans(), &[(NOW - 5000, NOW - 2001)]);
        assert_eq!(batch.ticks.len(), 1);
        assert_eq!(batch.ticks[0].price, 42.0);
    }
}

/// A live horizon update clips archive requests and new writes and removes old tiles on disk.
#[test]
fn retention_clips_archive_ingest_and_reads_and_prunes_old_tape() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _clock = freeze_clock(Some(UNIX_EPOCH + Duration::from_millis(NOW as u64)));
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let trade_path = cfg.db_dir.join(TRADES_DB_FILE);
    let window = cfg.window.clone();
    let mut recorder = Recorder::start(cfg).unwrap();
    let edge = NOW - 86_400_000;
    let batch = |from, to| TradeBatch {
        covered: Coverage::one((from, to)),
        ticks: vec![],
    };
    recorder
        .ingest_ticks("ALPHA", batch(edge - 200, edge - 100))
        .unwrap();
    recorder
        .ingest_ticks("ALPHA", batch(edge - 30, edge + 30))
        .unwrap();
    window.swap_max_age_days(1);
    assert!(
        recorder
            .ticks("ALPHA", (edge - 200, edge - 1))
            .unwrap()
            .is_empty()
    );
    recorder
        .ingest_ticks("ALPHA", batch(edge - 400, edge - 300))
        .unwrap();
    recorder
        .poll_archive_with("ALPHA", (edge - 100, edge + 100), |_, _, missing, _| {
            assert_eq!(missing.spans(), &[(edge, edge + 100)]);
            Ok(archive::ArchiveFill {
                covered: Coverage::none(),
                ticks: vec![],
                deferred: None,
            })
        })
        .unwrap();
    recorder
        .poll_archive_with("ALPHA", (edge - 100, edge - 1), |_, _, _, _| {
            panic!("expired archive fetched")
        })
        .unwrap();
    let held = recorder.ticks("ALPHA", (edge - 500, edge + 500)).unwrap();
    assert_eq!(
        held.iter()
            .map(|s| (s.from_ms, s.to_ms))
            .collect::<Vec<_>>(),
        [(edge, edge + 30)]
    );
    recorder.shutdown().unwrap();
    let conn = rusqlite::Connection::open(trade_path).unwrap();
    let stamps = conn
        .query_row("SELECT min(from_ms), count(*) FROM packs", [], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })
        .unwrap();
    assert_eq!(stamps, (edge, 1));
}

/// A sealed row dropped by the SQLite filter cannot be acknowledged as written.
#[test]
fn rejected_sealed_candle_is_not_confirmed() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _clock = freeze_clock(Some(UNIX_EPOCH + Duration::from_millis(NOW as u64)));
    let root = tempfile::tempdir().unwrap();
    let recorder = Recorder::start(config(root.path())).unwrap();
    let candle = ChartCandle {
        t_open_ms: (NOW - MINUTE) as f64,
        open: 40.0,
        close: 42.0,
        high: 0.0,
        low: 38.0,
        ..Default::default()
    };
    assert!(recorder.ingest_bars(&[candle]).is_err());
    let good = ChartCandle {
        t_open_ms: (NOW - 2 * MINUTE) as f64,
        high: 44.0,
        ..candle
    };
    assert!(recorder.ingest_bars(&[good, candle]).is_err());
    assert!(
        recorder
            .bars("ALPHA", (NOW - 2 * MINUTE, NOW))
            .unwrap()
            .is_empty()
    );
    recorder.ingest_bars(&[good]).unwrap();
    assert!(recorder.ingest_bars(&[good]).is_err());
}

/// A same-host Retry-After installed while waiting for the paced slot prevents a send.
#[test]
fn book_poll_rechecks_retry_after_following_pacing() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let gate = gate::ReplayGate::new();
    let error = RestQuotePoll::poll_with(
        &cfg.symbols[0],
        &gate,
        |host| gate.honour_retry_after(host, Instant::now(), 60),
        || panic!("sent request while Retry-After was active"),
    )
    .unwrap_err();
    assert!(error.to_string().contains("blocked"));
}

/// Any HTTP answer clears expired curve history; only real service failures establish a new wait.
#[test]
fn quote_poll_sets_backoff_only_for_real_refusals() {
    use crate::fetch::rest::{ExchangeNotice, FetchError};
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = tempfile::tempdir().unwrap();
    let recorder = Recorder::start(config(root.path())).unwrap();
    let host = venue_caps::KlineRoute::BinanceSpot.host();
    let gate = gate::ReplayGate::new();
    gate.refuse(host, Instant::now() - Duration::from_secs(31));
    recorder
        .poll_quote_with("ALPHA", |symbol| {
            RestQuotePoll::poll_with(
                symbol,
                &gate,
                |_| {},
                || {
                    (
                        Ok(None),
                        ExchangeNotice {
                            status: 200,
                            ..Default::default()
                        },
                    )
                },
            )
        })
        .unwrap();
    assert!(
        recorder
            .quotes("ALPHA", (NOW - 20, NOW))
            .unwrap()
            .is_empty()
    );
    recorder
        .poll_quote_with("ALPHA", |symbol| {
            RestQuotePoll::poll_with(
                symbol,
                &gate,
                |_| {},
                || {
                    (
                        Err(FetchError::Transient("offline".into())),
                        ExchangeNotice::default(),
                    )
                },
            )
        })
        .unwrap_err();
    assert_eq!(gate.refused_for(host, Instant::now()), Some(30));

    for (status, error, wait) in [
        (
            429,
            FetchError::Throttled {
                retry_after_s: Some(90),
                diagnostic: "rate limited".into(),
            },
            Some(90),
        ),
        (
            418,
            FetchError::Throttled {
                retry_after_s: Some(90),
                diagnostic: "ip banned".into(),
            },
            Some(90),
        ),
        (400, FetchError::RequestFault("bad request".into()), None),
        (503, FetchError::Transient("unavailable".into()), Some(30)),
    ] {
        let isolated = super::gate::ReplayGate::new();
        recorder
            .poll_quote_with("ALPHA", |symbol| {
                RestQuotePoll::poll_with(
                    symbol,
                    &isolated,
                    |_| {},
                    || {
                        (
                            Err(error),
                            ExchangeNotice {
                                status,
                                retry_after_s: (status == 429 || status == 418).then_some(90),
                                ..Default::default()
                            },
                        )
                    },
                )
            })
            .unwrap_err();
        assert_eq!(isolated.refused_for(host, Instant::now()), wait);
    }
}

/// Polling fills a genuine candle hole without overwriting an authoritative bar.
#[test]
fn bar_poll_keeps_the_ingested_bar_and_fills_the_hole() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _clock = freeze_clock(Some(UNIX_EPOCH + Duration::from_millis(NOW as u64)));
    let root = tempfile::tempdir().unwrap();
    let recorder = Recorder::start(config(root.path())).unwrap();
    let original = ChartCandle {
        t_open_ms: (NOW - 2 * MINUTE) as f64,
        open: 40.0,
        close: 42.0,
        high: 44.0,
        low: 38.0,
        ..Default::default()
    };
    recorder.ingest_bars(&[original]).unwrap();
    let span = (NOW - 2 * MINUTE, NOW - MINUTE);
    recorder
        .poll_bars_with("ALPHA", span, |_, requested, pages| {
            assert_eq!((requested, pages), (span, 1));
            Ok(vec![
                ChartCandle {
                    close: 39.0,
                    ..original
                },
                ChartCandle {
                    t_open_ms: (NOW - MINUTE) as f64,
                    close: 43.0,
                    ..original
                },
            ])
        })
        .unwrap();
    let values = recorder
        .bars("ALPHA", span)
        .unwrap()
        .into_iter()
        .map(|bar| (bar.from_ms, bar.close))
        .collect::<Vec<_>>();
    assert_eq!(values, [(span.0, 42.0), (span.1, 43.0)]);
}

/// A bar poll whose every sealed bar is already stored has nothing to fill: it succeeds and
/// leaves the stored bar as it was (issue #1709).
#[test]
fn bar_poll_with_nothing_new_succeeds() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _clock = freeze_clock(Some(UNIX_EPOCH + Duration::from_millis(NOW as u64)));
    let root = tempfile::tempdir().unwrap();
    let recorder = Recorder::start(config(root.path())).unwrap();
    let original = ChartCandle {
        t_open_ms: (NOW - MINUTE) as f64,
        open: 40.0,
        close: 42.0,
        high: 44.0,
        low: 38.0,
        ..Default::default()
    };
    recorder.ingest_bars(&[original]).unwrap();
    let span = (NOW - MINUTE, NOW - MINUTE);
    recorder
        .poll_bars_with("ALPHA", span, |_, _, _| {
            Ok(vec![ChartCandle {
                close: 39.0,
                ..original
            }])
        })
        .unwrap();
    let values = recorder
        .bars("ALPHA", span)
        .unwrap()
        .into_iter()
        .map(|bar| (bar.from_ms, bar.close))
        .collect::<Vec<_>>();
    assert_eq!(values, [(span.0, 42.0)]);
}

/// A deferred archive with no coverage reports the refusal, while completed days survive.
#[test]
fn archive_poll_reports_empty_deferred_answers_and_keeps_confirmed_days() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = tempfile::tempdir().unwrap();
    let recorder = Recorder::start(config(root.path())).unwrap();
    let span = (NOW - 100, NOW);
    let error = recorder
        .poll_archive_with("ALPHA", span, |_, _, _, _| {
            Ok(archive::ArchiveFill {
                covered: Coverage::none(),
                ticks: vec![],
                deferred: Some(archive::ArchiveError::BudgetDeferred),
            })
        })
        .unwrap_err();
    assert!(error.to_string().contains("BudgetDeferred"));
    let completed = (span.0, span.0 + 1);
    recorder
        .poll_archive_with("ALPHA", span, |_, _, _, _| {
            Ok(archive::ArchiveFill {
                covered: Coverage::one(completed),
                ticks: vec![],
                deferred: Some(archive::ArchiveError::NotPublished),
            })
        })
        .unwrap();
    let spans = recorder.ticks("ALPHA", span).unwrap();
    assert_eq!(
        spans
            .iter()
            .map(|s| (s.from_ms, s.to_ms))
            .collect::<Vec<_>>(),
        [completed]
    );
}

/// Invalid batch members cannot leave the valid quote before them partially committed.
#[test]
fn quote_ingest_rejects_nonfinite_values_atomically() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = tempfile::tempdir().unwrap();
    let recorder = Recorder::start(config(root.path())).unwrap();
    let good = PriceSample {
        t_ms: NOW - 1,
        bid: 40.0,
        ask: 42.0,
        mark: 41.0,
        funding: None,
    };
    let bad = PriceSample {
        t_ms: NOW,
        ask: f64::NAN,
        ..good
    };
    assert!(recorder.ingest_quotes(&[good, bad]).is_err());
    assert!(recorder.quotes("ALPHA", (NOW - 1, NOW)).unwrap().is_empty());
}

/// Any live host writer prevents the facade from opening the other files in its directory.
#[test]
fn host_price_and_kline_writers_exclude_the_facade_before_mutation() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    std::fs::create_dir(&cfg.db_dir).unwrap();
    // Keep the path stable while the writer opens SQLite on its worker thread.
    let quotes = cfg.db_dir.join(MARKET_PRICES_DB_FILE);
    std::fs::File::create_new(&quotes).unwrap();
    static QUOTES: OnceLock<PathBuf> = OnceLock::new();
    QUOTES.set(quotes).unwrap();
    let policy = crate::price::RuntimeConfig {
        database_path: || QUOTES.get().unwrap().clone(),
        window: || crate::price::Window {
            margin_ms: 10,
            long_ms: 20,
            tail_ms: 30,
        },
        retention_edge_ms: |_| None,
        tapes: || Ok(crate::ids::KeepMap::new()),
    };
    let price = crate::price::Writer::default();
    let _runtime = price.start(policy).unwrap();
    let second = crate::price::Writer::default();
    assert_eq!(
        second.start(policy).err().unwrap().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    let bars = cfg.db_dir.join(crate::kline::cache::FILE_NAME);
    let trades = cfg.db_dir.join(TRADES_DB_FILE);
    assert!(Recorder::start(cfg).is_err());
    assert!(!bars.exists() && !trades.exists());
    price.shutdown(Duration::from_secs(5)).unwrap();
    let host_bars = KlineCache::open(bars.clone()).unwrap();
    assert!(KlineCache::open(bars.clone()).is_none());
    assert!(Recorder::start(config(root.path())).is_err());
    assert!(!trades.exists());
    host_bars.close().unwrap();
    let mut recorder = Recorder::start(config(root.path())).unwrap();
    assert!(KlineCache::open(bars).is_none());
    assert!(crate::price::Writer::default().start(policy).is_err());
    recorder.shutdown().unwrap();
}

/// One panicking work item answers the caller and the recorder can still drain its stores.
#[test]
fn worker_reports_panic_and_still_closes() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = tempfile::tempdir().unwrap();
    let mut recorder = Recorder::start(config(root.path())).unwrap();
    let error = recorder
        .work::<()>(|_| panic!("fixture work failure"))
        .unwrap_err();
    assert!(error.to_string().contains("fixture work failure"));
    recorder.ingest_bars(&[]).unwrap();
    recorder.shutdown().unwrap();
    assert!(Recorder::start(config(root.path())).is_ok());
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
