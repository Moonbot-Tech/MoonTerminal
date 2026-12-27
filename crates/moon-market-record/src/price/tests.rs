use super::store::read_conn;
use super::*;

const EX: &str = "ex:00000000";

const W: Window = Window {
    margin_ms: 60_000,
    long_ms: 600_000,
    tail_ms: 70_000,
};

fn list(t_ms: i64, bid: f64) -> Batch {
    Batch {
        exchange: Arc::from(EX),
        t_ms,
        rows: vec![Row {
            market: "XUSDT".to_owned(),
            bid,
            ask: bid + 1.0,
            mark: bid + 0.5,
            funding: None,
        }],
        broken: false,
    }
}

/// Drive a recorder the way its thread does: a list every two seconds, a flush every thirty,
/// trade events at their moments. `silent` is a stretch with no lists at all.
fn drive(
    rec: &mut Recorder,
    until_ms: i64,
    silent: Option<(i64, i64)>,
    mut events: impl FnMut(&mut Recorder, i64),
) {
    let mut t = 0;
    while t <= until_ms {
        if !silent.is_some_and(|(a, b)| (a..=b).contains(&t)) {
            rec.list(list(t, t as f64));
        }
        events(rec, t);
        if t % 30_000 == 0 {
            let _ = rec.flush(t, t - SETTLE_MS, W);
        }
        t += 2_000;
    }
}

fn trade(rec_id: i64) -> TradeId {
    TradeId { core: 7, rec_id }
}

fn key(market: &str) -> Key {
    (EX.to_owned(), market.to_owned())
}

/// A producer's loss must cut filed coverage even when lists arrive within the silence limit.
#[test]
fn producer_gap_cuts_filed_coverage() {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(MARKET_PRICES_DB_FILE);
    PATH.set(path.clone()).unwrap();
    let _clock = test_clock();
    let writer = Writer::default();
    let runtime = writer
        .start(test_writer_config(|| PATH.get().unwrap().clone()))
        .unwrap();
    let exchange = Arc::<str>::from("EX-XX");
    runtime.record_prices(exchange.clone(), 10_000, marked_rows(10.0));
    runtime.record_prices_after_gap(exchange, 14_000, marked_rows(14.0));
    runtime.trade_closed("EX-XX", "XALPHA", trade(1), 10_000, 14_000);

    writer.shutdown(Duration::from_secs(5)).unwrap();
    let spans = read_at(&path, "EX-XX", "XALPHA", 10_000, 16_000).unwrap();
    let bounds: Vec<_> = spans.iter().map(|s| (s.from_ms, s.to_ms)).collect();
    assert_eq!(bounds, [(10_000, 10_000), (14_000, 16_000)]);
}

/// A worker reply alone must not make shutdown successful after a rejected SQLite transaction.
#[test]
fn shutdown_reports_a_rejected_final_price_write() {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(MARKET_PRICES_DB_FILE);
    let store = Store::open(&path).unwrap();
    store
        .conn()
        .execute_batch(
            "CREATE TRIGGER reject_segment BEFORE INSERT ON segments
         BEGIN SELECT RAISE(ABORT, 'fixture rejected segment'); END;",
        )
        .unwrap();
    drop(store);
    PATH.set(path.clone()).unwrap();
    let _clock = test_clock();
    let writer = Writer::default();
    let runtime = writer
        .start(test_writer_config(|| PATH.get().unwrap().clone()))
        .unwrap();
    runtime.record_prices(Arc::from("EX-XX"), 14_000, marked_rows(14.0));
    runtime.trade_closed("EX-XX", "XALPHA", trade(1), 14_000, 14_000);

    let Err(ShutdownError::Unfiled { segments, source }) = writer.shutdown(Duration::from_secs(5))
    else {
        panic!("expected an unfiled segment after the shutdown write");
    };
    assert_eq!(segments, 1);
    assert_eq!(source.to_string(), "fixture rejected segment");
    assert!(
        read_at(&path, "EX-XX", "XALPHA", 10_000, 16_000)
            .unwrap()
            .is_empty()
    );
}

/// File the full short test trade without relying on the host's live tape settings.
fn test_writer_config(database_path: fn() -> PathBuf) -> RuntimeConfig {
    RuntimeConfig {
        database_path,
        window: || Window {
            margin_ms: 0,
            long_ms: 60_000,
            tail_ms: 0,
        },
        retention_edge_ms: |_| None,
    }
}

/// Stop the writer at a fixed horizon beyond the last quote.
fn test_clock() -> crate::clock::FrozenClock {
    crate::clock::freeze_clock(Some(std::time::UNIX_EPOCH + Duration::from_secs(16)))
}

/// A single marked market is enough to observe filed coverage and price changes.
fn marked_rows(bid: f64) -> Vec<Row> {
    let mut rows = list(0, bid).rows;
    rows[0].market = "XALPHA".to_owned();
    rows
}

/// Sharing a ring would turn a silent USDC owner's missing lists into unchanged coverage.
#[test]
fn a_silent_currency_does_not_borrow_another_groups_validity() {
    let exchange = "rec-groups:00000000";
    let (usdt, usdc) = (9_200_001, 9_200_002);
    source::set_exchange(usdt, exchange, Some("USDT".into()));
    source::set_exchange(usdc, exchange, Some("USDC".into()));
    let primary = source::claim(usdt, 0).unwrap().ring_key();
    let secondary = source::claim(usdc, 0).unwrap().ring_key();
    let mut rec = Recorder::new(Some(Store::in_memory().unwrap()));
    for (index, market) in ["BTCUSDT", "XALPHA-USDC"].iter().enumerate() {
        rec.plan((exchange.into(), (*market).into()))
            .closed(trade(index as i64), 0, 22_000);
    }
    for t in (0..=22_000).step_by(2_000) {
        for (group, market) in [(&primary, "BTCUSDT"), (&secondary, "XALPHA-USDC")] {
            if group == &secondary && t != 0 && t != 20_000 {
                continue;
            }
            let mut batch = list(t, 10.0);
            batch.exchange = group.clone();
            batch.rows[0].market = market.into();
            rec.list(batch);
        }
    }
    rec.flush(
        22_000,
        22_000,
        Window {
            margin_ms: 0,
            long_ms: 60_000,
            tail_ms: 0,
        },
    )
    .unwrap();
    let conn = rec.store.as_ref().unwrap().conn();
    let bounds = |market| {
        read_conn(conn, exchange, market, 0, 22_000)
            .unwrap()
            .iter()
            .map(|s| (s.from_ms, s.to_ms))
            .collect::<Vec<_>>()
    };
    assert_eq!(bounds("BTCUSDT"), vec![(0, 22_000)]);
    assert_eq!(bounds("XALPHA-USDC"), vec![(0, 8_000), (20_000, 22_000)]);
    assert_eq!(source::market_key(exchange, "BTCUSDT"), exchange);
    assert_eq!(&*secondary, "rec-groups:00000000|USDC");
    source::forget(usdt);
    source::forget(usdc);
}

/// Reusing the primary's coarse storage key must not reuse the former primary's listening run.
#[test]
fn a_new_primary_cannot_inherit_the_previous_currency_run() {
    let state = PriceState::default();
    let exchange = "rec-primary:00000000";
    let (usdc, usdt) = (9_200_011, 9_200_012);
    source::set_exchange(usdc, exchange, Some("USDC".into()));
    let first = source::claim(usdc, 0).unwrap();
    let mut rec = Recorder::new(Some(Store::in_memory().unwrap()));
    let mut batch = list(0, 10.0);
    batch.exchange = first.ring_key();
    rec.list(batch);
    state.note_recording(&first.ring_key(), 0);
    source::set_exchange(usdt, exchange, Some("USDT".into()));
    assert_eq!(state.recording_since_ms(exchange), None);
    rec.plan((exchange.into(), "XUSDT".into()))
        .closed(trade(1), 0, 6_000);
    rec.flush(
        6_000,
        6_000,
        Window {
            margin_ms: 0,
            long_ms: 60_000,
            tail_ms: 0,
        },
    )
    .unwrap();
    assert!(
        read_conn(
            rec.store.as_ref().unwrap().conn(),
            exchange,
            "XUSDT",
            0,
            6_000
        )
        .unwrap()
        .is_empty()
    );
    // The USDC group keeps its own run after changing from primary to secondary.
    assert_eq!(
        state.recording_since_ms("rec-primary:00000000|USDC"),
        Some(0)
    );
    source::forget(usdc);
    source::forget(usdt);
}

/// A dropped list and the first-list timestamp must affect only the batch's physical group.
#[test]
fn broken_lists_and_recording_starts_are_per_group() {
    let state = PriceState::default();
    let primary: Arc<str> = Arc::from("rec-broken:00000000");
    let secondary: Arc<str> = Arc::from("rec-broken:00000000|USDC");
    let mut rec = Recorder::new(None);
    for (key, first) in [(&primary, 0), (&secondary, 1_000)] {
        state.note_recording(key, first);
        for t in [first, 6_000] {
            let mut batch = list(t, 10.0);
            batch.exchange = key.clone();
            batch.broken = key == &secondary && t == 6_000;
            rec.list(batch);
        }
    }
    assert_eq!(state.recording_since_ms(&primary), Some(0));
    assert_eq!(state.recording_since_ms(&secondary), Some(1_000));
    assert_eq!(rec.rings[&*primary].valid(8_000).spans(), &[(0, 8_000)]);
    assert_eq!(
        rec.rings[&*secondary].valid(8_000).spans(),
        &[(1_000, 1_000), (6_000, 8_000)]
    );
}

fn read(rec: &Recorder, market: &str) -> Vec<PriceSpan> {
    let store = rec.store.as_ref().unwrap();
    read_conn(store.conn(), EX, market, 0, i64::MAX).unwrap()
}

fn spans(rec: &Recorder) -> Vec<(i64, i64)> {
    read(rec, "XUSDT")
        .iter()
        .map(|s| (s.from_ms, s.to_ms))
        .collect()
}

#[test]
fn a_trade_is_filed_from_before_its_entry_through_its_tail() {
    let mut rec = Recorder::new(Some(Store::in_memory().unwrap()));
    drive(&mut rec, 400_000, None, |rec, t| match t {
        200_000 => rec.plan(key("XUSDT")).opened(trade(1), 200_000),
        250_000 => rec.plan(key("XUSDT")).closed(trade(1), 200_000, 250_000),
        _ => {}
    });
    // From entry − margin to exit + tail, unbroken, and the key let go once filed.
    assert_eq!(spans(&rec), vec![(140_000, 320_000)]);
    assert!(rec.keys.is_empty());
    let span = &read(&rec, "XUSDT")[0];
    // Every list changed the bid: one sample per list from the first inside the span on.
    assert_eq!(span.samples.first().map(|s| s.t_ms), Some(140_000));
    assert_eq!(span.samples.len(), (320_000 - 140_000) / 2_000 + 1);
    assert!(span.samples.iter().all(|s| s.mark == s.bid + 0.5));
}

#[test]
fn a_next_trade_does_not_file_its_predecessors_tail_again() {
    let mut rec = Recorder::new(Some(Store::in_memory().unwrap()));
    drive(&mut rec, 400_000, None, |rec, t| match t {
        100_000 => rec.plan(key("XUSDT")).opened(trade(1), 100_000),
        120_000 => rec.plan(key("XUSDT")).closed(trade(1), 100_000, 120_000),
        // The first key is done (tail to 190 000) and let go at the 210 000 flush; this entry's
        // margin reaches back to 170 000.
        230_000 => rec.plan(key("XUSDT")).opened(trade(2), 230_000),
        250_000 => rec.plan(key("XUSDT")).closed(trade(2), 230_000, 250_000),
        _ => {}
    });
    let spans = read(&rec, "XUSDT");
    assert_eq!(spans.len(), 1);
    assert_eq!((spans[0].from_ms, spans[0].to_ms), (40_000, 320_000));
    assert!(
        spans[0].samples.windows(2).all(|w| w[0].t_ms < w[1].t_ms),
        "every moment once, in order"
    );
}

#[test]
fn a_silent_source_leaves_a_gap_and_nothing_across_it() {
    let mut rec = Recorder::new(Some(Store::in_memory().unwrap()));
    drive(
        &mut rec,
        400_000,
        Some((220_000, 240_000)),
        |rec, t| match t {
            200_000 => rec.plan(key("XUSDT")).opened(trade(1), 200_000),
            250_000 => rec.plan(key("XUSDT")).closed(trade(1), 200_000, 250_000),
            _ => {}
        },
    );
    // The last list before the silence vouches for GAP_MS past it; then nothing until 242 000.
    assert_eq!(
        spans(&rec),
        vec![(140_000, 218_000 + ring::GAP_MS), (242_000, 320_000)]
    );
}

#[test]
fn what_left_the_ring_before_the_entry_arrived_is_lost_not_invented() {
    let mut rec = Recorder::new(Some(Store::in_memory().unwrap()));
    // The open of a trade that entered long ago reaches the recorder now, as after a reconnect.
    drive(&mut rec, 420_000, None, |rec, t| match t {
        300_000 => rec.plan(key("XUSDT")).opened(trade(1), 100_000),
        330_000 => rec.plan(key("XUSDT")).closed(trade(1), 100_000, 330_000),
        _ => {}
    });
    // The ring reaches margin + spare back from the first flush that knew of the trade.
    let first_flush = 300_000;
    let floor = first_flush - ring_depth_ms(W.margin_ms);
    assert_eq!(spans(&rec), vec![(floor, 400_000)]);
}

#[test]
fn a_spot_trade_files_nothing_and_is_let_go() {
    let mut rec = Recorder::new(Some(Store::in_memory().unwrap()));
    drive(&mut rec, 400_000, None, |rec, t| {
        if t == 200_000 {
            rec.plan(key("SPOTUSDT")).closed(trade(1), 190_000, 200_000);
        }
    });
    assert!(read(&rec, "SPOTUSDT").is_empty());
    assert!(rec.keys.is_empty());
}

#[test]
fn what_the_file_refused_is_filed_once_it_opens() {
    let mut rec = Recorder::new(None);
    drive(&mut rec, 400_000, None, |rec, t| match t {
        200_000 => rec.plan(key("XUSDT")).opened(trade(1), 200_000),
        250_000 => rec.plan(key("XUSDT")).closed(trade(1), 200_000, 250_000),
        _ => {}
    });
    assert!(!rec.unfiled.is_empty());
    rec.store = Some(Store::in_memory().unwrap());
    rec.flush(402_000, 401_000, W).unwrap();
    assert!(rec.unfiled.is_empty());
    assert_eq!(spans(&rec), vec![(140_000, 320_000)]);
}

#[test]
fn the_ring_keeps_no_more_than_its_depth() {
    let mut rec = Recorder::new(None);
    drive(&mut rec, 1_000_000, None, |_, _| {});
    let (_, points) = rec.rings[EX].size();
    // One point per list over the depth, plus the 30 s since the last trim and the state point.
    let most = (ring_depth_ms(W.margin_ms) + 30_000) / 2_000 + 2;
    assert!(
        points as i64 <= most,
        "{points} points held, at most {most}"
    );
}

/// Reopening the terminal without an age cutoff must retain both lines of an old trade.
#[test]
fn prices_survive_restarts_until_the_station_expires_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(MARKET_PRICES_DB_FILE);
    write_golden_fixture(&path, EX, "XUSDT", 1_000).unwrap();
    let read = || load_lines_at(&path, EX, "XUSDT", 0, 5_000).unwrap().spans;
    for edge in [None, None, Some(5_000)] {
        Recorder::new(Some(Store::open(&path).unwrap())).retention(edge);
        let recorded = read();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].last[0].price, 10.25);
        assert_eq!(recorded[0].mark[1].price, 11.25);
    }
    Recorder::new(Some(Store::open(&path).unwrap())).retention(Some(5_001));
    assert!(read().is_empty());
}

/// A Compact owner lists only its whitelisted markets: a core of the group that is not Compact
/// takes the group at its first list, and a Compact claimant never takes it from a live full one.
#[test]
fn a_compact_owner_yields_its_group_to_a_full_core() {
    let exchange = "rec-compact:00000000";
    let (compact, full) = (9_200_021, 9_200_022);
    source::set_exchange(compact, exchange, Some("USDT".into()));
    source::set_exchange(full, exchange, Some("USDT".into()));
    source::set_compact(compact, Some(true));
    assert!(
        source::claim(compact, 0).is_some(),
        "first list owns the group"
    );
    assert!(
        source::claim(full, 1_000).is_some(),
        "a full core takes it from a live Compact owner"
    );
    assert!(
        source::claim(compact, 2_000).is_none(),
        "a Compact core never takes it from a live full owner"
    );
    source::forget(compact);
    source::forget(full);
}
/// An incompatible start must never obtain the existing writer's queues.
#[test]
fn repeated_start_checks_path_and_policy() {
    let slot = Writer::default();
    let config = RuntimeConfig {
        database_path: || ":memory:".into(),
        window: || Window {
            margin_ms: 10,
            long_ms: 20,
            tail_ms: 30,
        },
        retention_edge_ms: |_| None,
    };
    let first = tx(&slot, config).unwrap();
    assert!(std::ptr::eq(first, tx(&slot, config).unwrap()));
    for different in [
        RuntimeConfig {
            database_path: || "UNIT_01.sqlite".into(),
            ..config
        },
        RuntimeConfig {
            window: || Window {
                margin_ms: 11,
                long_ms: 20,
                tail_ms: 30,
            },
            ..config
        },
        RuntimeConfig {
            retention_edge_ms: Some,
            ..config
        },
    ] {
        assert_eq!(
            tx(&slot, different).err().unwrap().kind(),
            std::io::ErrorKind::AlreadyExists
        );
    }
}

/// Child modules inherit the filter prefix and keep their historical suffixes.
#[test]
fn legacy_log_targets_share_the_parent_prefix() {
    assert_eq!(LOG_TARGET, "moon_core::market::price_recorder");
    assert_eq!(
        legacy_log_target!("remote"),
        "moon_core::market::price_recorder::remote"
    );
    assert!(!include_str!("remote.rs").contains("moon_core::market::price_recorder::"));
    assert_eq!(
        legacy_log_target!("store"),
        "moon_core::market::price_recorder::store"
    );
    assert!(!include_str!("store.rs").contains("moon_core::market::price_recorder::"));
    assert_eq!(
        legacy_log_target!("lines"),
        "moon_core::market::price_recorder::lines"
    );
    assert!(!include_str!("lines.rs").contains("moon_core::market::price_recorder::"));
}
