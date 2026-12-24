//! Exercise close events across the host queue and the recording retention machine.

use super::super::catchup::control;
use super::*;
use catchup::tests::SWITCH_LOCK;

const DAY: i64 = 86_400_000;
const NOW: i64 = 500 * DAY;

/// Restore the previous station enablement and protection barrier after a host fixture.
struct RestoreHostRetention {
    enabled: bool,
    required: Option<Vec<u64>>,
    progress: crate::station_api::TapeCatchup,
}

impl RestoreHostRetention {
    /// Capture the state before overriding it for an in-memory recorder.
    fn capture() -> Self {
        Self {
            enabled: catchup::enabled(),
            required: control().required_cores_for_test(),
            progress: catchup::status(),
        }
    }
}

impl Drop for RestoreHostRetention {
    /// Avoid leaving station-specific visibility or retention in other host tests.
    fn drop(&mut self) {
        control().swap_enabled_for_test(self.enabled);
        control().restore_required_cores_for_test(self.required.take());
        control().restore_progress_for_test(std::mem::take(&mut self.progress));
    }
}

/// A synthetic archive-only closed trade is old enough to leave the live recorder tail.
fn retention_row() -> catchup::CatchupTrade {
    catchup::CatchupTrade {
        id: TradeId {
            core: 7,
            rec_id: 91,
        },
        exchange: "synthetic".into(),
        market: "SYNUSDT".into(),
        venue: Some(crate::venue::Venue {
            brand: crate::venue::Brand::Bybit,
            kind: crate::venue::MarketKind::Futures,
        }),
        open_ms: NOW - DAY - 60_000,
        core: None,
        close_ms: NOW - DAY,
        emulator: false,
        tunable: true,
    }
}

/// Without the station guard, every terminal close accumulates a permanent protection row.
#[test]
fn review_terminal_closes_do_not_accumulate_retention_rows() {
    let _lock = SWITCH_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let saved = catchup::tests::RestoreKeep::new();
    let _guards = (saved, RestoreHostRetention::capture());
    catchup::require_listings(vec![]);
    let now = std::time::Instant::now();
    let mut recorder = Recorder {
        cache: TradeCache::open_evictable(":memory:".into()).unwrap(),
        catchup: catchup::new_recorder_catchup(),
        tasks: HashMap::new(),
        donors: HashMap::new(),
        routes: HashMap::new(),
        shunned: HashMap::new(),
        stats: Stats::default(),
        last_summary: now,
        next_drain: now,
        replies: Vec::new(),
        ticks: Vec::new(),
        compares: Vec::new(),
        closed: peek::ClosedTrades::default(),
        pending_bytes: Arc::default(),
        live: HashMap::new(),
        live_revisions: HashMap::new(),
    };
    let trade = retention_row();
    for enabled in [false, true] {
        control().swap_enabled_for_test(enabled);
        recorder.apply(
            Cmd::Closed {
                exchange: trade.exchange.clone(),
                market: trade.market.clone(),
                venue: trade.venue,
                trade: trade.id,
                open_ms: trade.open_ms,
                close_ms: trade.close_ms,
                emulator: Some(false),
            },
            NOW,
        );
        assert_eq!(recorder.catchup.knows(trade.id), enabled);
        assert!(
            recorder
                .peek(trade.id, 0, 0, Box::new(|_: &str| TickValue::Base))
                .is_ok(),
            "terminal peek tracking must survive"
        );
    }
}

/// A close received between listings must protect shared tape after its live task settles.
#[test]
fn real_trade_closed_after_listing_protects_shared_emulator_tape() {
    let _lock = SWITCH_LOCK.lock().unwrap();
    let saved = catchup::tests::RestoreKeep::new();
    let _guards = (saved, RestoreHostRetention::capture());
    catchup::require_listings(vec![]);
    catchup::enable();
    catchup::set_keep(0, false);
    let real = retention_row();
    let mut emu = real.clone();
    emu.id.rec_id += 1;
    emu.emulator = true;
    let cache = TradeCache::open_evictable(":memory:".into()).unwrap();
    let margin_ms = crate::market::trade_replay::margin_ms();
    let shape = catchup::Shape {
        margin_ms,
        long_ms: crate::market::trade_replay::long_position_ms(),
        tail_ms: margin_ms,
    };
    let focus = catchup::needed(&real, &shape);
    let (from, to) = focus.hull().unwrap();
    cache.insert(
        &real.exchange,
        &real.market,
        from,
        to,
        vec![],
        crate::market::trade_replay::tick_tiles::TileSource::Core,
    );
    let now = Instant::now();
    let mut recorder = Recorder {
        cache,
        catchup: catchup::new_recorder_catchup(),
        tasks: HashMap::new(),
        donors: HashMap::new(),
        routes: HashMap::new(),
        shunned: HashMap::new(),
        stats: Stats::default(),
        last_summary: now,
        next_drain: now,
        replies: Vec::new(),
        ticks: Vec::new(),
        compares: Vec::new(),
        closed: peek::ClosedTrades::default(),
        pending_bytes: Arc::default(),
        live: HashMap::new(),
        live_revisions: HashMap::new(),
    };
    recorder.catchup.submit(vec![emu]);
    recorder.apply(
        Cmd::Closed {
            exchange: real.exchange.clone(),
            market: real.market.clone(),
            venue: real.venue,
            trade: real.id,
            open_ms: real.open_ms,
            close_ms: real.close_ms,
            emulator: Some(false),
        },
        NOW,
    );
    // The protection must outlive the live task's removal after its recording settles.
    recorder.tasks.clear();
    let deadline = Instant::now() + Duration::from_secs(5);
    while recorder
        .catchup
        .retention_tick(&recorder.cache, NOW, &HashMap::new(), &shape)
    {
        assert!(Instant::now() < deadline, "maintenance did not settle");
        std::thread::yield_now();
    }
    assert!(
        Coverage::from_spans(
            recorder
                .cache
                .held_spans(&real.exchange, &real.market, from, to)
                .unwrap()
        )
        .covers(&focus)
    );
}
