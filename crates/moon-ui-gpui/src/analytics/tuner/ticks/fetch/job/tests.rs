// Explicit imports, never `use super::*`: the crate's views import `gpui::*`, whose own
// `test` shadows the built-in attribute and makes `#[test]` expand recursively.
use moon_core::db::tuner::ticks::DealId::ReportUid;
use std::collections::HashSet;
use std::time::{Duration, Instant};

use super::super::super::state::TapeStatus;
use super::{
    ClusterKey, MAX_CONTINUATIONS, MAX_IN_FLIGHT, continues, pick_cluster, pick_dispatchable,
    retain_flight, retry_wait, soonest_venue_wait, split_by_key,
};
use moon_core::market::trade_replay::TickStatus;

/// Station misses must still reach a live venue or a recent core, without queuing dead tails.
#[test]
fn after_station_only_reachable_missing_spans_are_queued() {
    use moon_core::venue::{Brand, MarketKind, Venue};
    let now = 100 * 86_400_000;
    assert!(super::reachable_after_station(
        None,
        "XALPHA",
        now - 50 * 3_600_000,
        now - 3_600_000,
        now - 3_600_000,
        now
    ));
    let core_only = Venue {
        brand: Brand::Bybit,
        kind: MarketKind::Spot,
    };
    assert!(super::reachable_after_station(
        Some(core_only),
        "XALPHAUSDT",
        now - 3_600_000,
        now - 3_500_000,
        now - 3_550_000,
        now
    ));
    assert!(!super::reachable_after_station(
        Some(core_only),
        "XALPHAUSDT",
        now - 3 * 86_400_000,
        now - 3 * 86_400_000 + 1_000,
        now - 3 * 86_400_000,
        now
    ));
    let venue = Venue {
        brand: Brand::Gate,
        kind: MarketKind::Spot,
    };
    assert!(super::reachable_after_station(
        Some(venue),
        "XALPHAUSDT",
        now - 3 * 86_400_000,
        now - 3 * 86_400_000 + 1_000,
        now - 3 * 86_400_000,
        now
    ));
}

/// Keeping the symmetric margin at thirty seconds would truncate the venue/core tail request.
#[test]
fn the_request_keeps_its_start_and_reaches_the_recorded_tail() {
    let _window = crate::test_support::SharedWindowGuard::take();
    let window =
        moon_core::market::trade_replay::replay_window_ms(100_000, 110_000, 30_000).unwrap();
    let request = super::with_record_tail(window, 60_000);
    assert_eq!(request.from_ms, window.from_ms);
    assert!(request.focus_spans().contains_ms(170_000));
    assert!(!request.focus_spans().contains_ms(170_001));
    let long = moon_core::market::trade_replay::ReplayWindow {
        from_ms: 70_000,
        to_ms: 3_140_000,
        close_ms: 3_110_000,
        long_position_ms: 100_000,
        ..window
    };
    let request = super::with_record_tail(long, 60_000);
    assert_eq!(request.from_ms, 70_000);
    assert!(request.focus_spans().contains_ms(3_170_000));
}

/// Checking only the Covered status would endlessly offer a short tail after a final refusal.
#[test]
fn a_short_tail_refusal_is_terminal_after_its_retries() {
    use super::final_tape;
    for status in [
        TickStatus::Failed,
        TickStatus::NoTrades,
        TickStatus::NoRoute,
    ] {
        assert_eq!(
            final_tape(TapeStatus::Covered, TapeStatus::Missing, status, false),
            TapeStatus::Refused(status)
        );
        assert_eq!(
            final_tape(TapeStatus::Covered, TapeStatus::Missing, status, true),
            TapeStatus::Covered
        );
        assert_eq!(
            final_tape(TapeStatus::Covered, TapeStatus::Covered, status, false),
            TapeStatus::Covered
        );
    }
    assert_eq!(
        final_tape(
            TapeStatus::Covered,
            TapeStatus::Missing,
            TickStatus::Streaming,
            false
        ),
        TapeStatus::Covered
    );
}

/// Only a gate refusal on a still-uncovered row is asked again, with the gate's own number;
/// a row the tiles covered anyway, and every other status, is final here (a venue's own
/// refusal gets its one retry in the thread, not in this rule).
#[test]
fn only_a_refused_uncovered_row_waits_the_gate_out() {
    let refused = TickStatus::RateLimited { retry_in_s: 27 };
    assert_eq!(retry_wait(refused, TapeStatus::Missing), Some(27));
    assert_eq!(retry_wait(refused, TapeStatus::Covered), None);
    assert_eq!(retry_wait(TickStatus::Failed, TapeStatus::Missing), None);
    assert_eq!(retry_wait(TickStatus::NoRoute, TapeStatus::Missing), None);
    assert_eq!(retry_wait(TickStatus::Served, TapeStatus::Missing), None);
}

/// One request per exchange key at a time, the oldest row first, and none past the ceiling:
/// the dispatcher skips the rows of a busy key for the next key's oldest row. A row the user is
/// looking at goes before its venue's older rows, but never onto a busy venue.
#[test]
fn the_dispatcher_takes_the_oldest_row_of_a_free_key_marked_rows_first() {
    // Queue order is newest-first; the end is the oldest.
    let keys = ["gate", "binance", "okx", "binance"];
    let plain =
        |busy: &HashSet<&str>, out| pick_dispatchable(keys.iter().map(|k| (*k, false)), busy, out);
    let none: HashSet<&str> = HashSet::new();
    assert_eq!(plain(&none, 0), Some(3), "nothing out: the oldest row goes");
    let binance_busy: HashSet<&str> = ["binance"].into_iter().collect();
    assert_eq!(
        plain(&binance_busy, 1),
        Some(2),
        "binance out: okx's oldest goes, binance's second row waits"
    );
    let all_busy: HashSet<&str> = ["binance", "okx", "gate"].into_iter().collect();
    assert_eq!(plain(&all_busy, 3), None);
    assert_eq!(
        plain(&none, MAX_IN_FLIGHT),
        None,
        "the ceiling holds whatever the keys"
    );
    // The newest binance row (index 1) and the gate row (index 0) are what the user sees.
    let marked = [
        ("gate", true),
        ("binance", true),
        ("okx", false),
        ("binance", false),
    ];
    assert_eq!(
        pick_dispatchable(marked.iter().copied(), &none, 0),
        Some(1),
        "the oldest MARKED row goes before the venue's older unmarked one"
    );
    assert_eq!(
        pick_dispatchable(marked.iter().copied(), &binance_busy, 1),
        Some(0),
        "binance busy: the marked gate row, not the unmarked okx one"
    );
    let gate_and_binance_busy: HashSet<&str> = ["binance", "gate"].into_iter().collect();
    assert_eq!(
        pick_dispatchable(marked.iter().copied(), &gate_and_binance_busy, 2),
        Some(2),
        "no marked row on a free venue: the oldest unmarked one goes"
    );
}

/// A row goes back for more tape only when the walk ran, stopped short of the focus, gained
/// on the previous walk, left the row missing, and has continuations left; a complete walk,
/// a walk without gain, a covered row, a refusal and the ceiling all end it.
#[test]
fn a_row_continues_while_a_short_walk_gains_tape() {
    let served = TickStatus::Served;
    assert!(continues(served, TapeStatus::Missing, true, 60_000, 0, 0));
    assert!(continues(
        served,
        TapeStatus::Missing,
        true,
        120_000,
        60_000,
        3
    ));
    assert!(continues(
        TickStatus::Streaming,
        TapeStatus::Missing,
        true,
        1,
        0,
        0
    ));
    assert!(
        !continues(served, TapeStatus::Missing, false, 60_000, 0, 0),
        "a walk that reached the whole focus has nothing more to fetch"
    );
    assert!(
        !continues(served, TapeStatus::Missing, true, 60_000, 60_000, 1),
        "no gain: the venue serves nothing for the stretch"
    );
    assert!(
        !continues(served, TapeStatus::Covered, true, 60_000, 0, 0),
        "a covered row is done whatever the walk did"
    );
    assert!(
        !continues(
            served,
            TapeStatus::Missing,
            true,
            60_000,
            0,
            MAX_CONTINUATIONS
        ),
        "the ceiling"
    );
    for status in [
        TickStatus::Failed,
        TickStatus::NoRoute,
        TickStatus::NoTrades,
        TickStatus::RateLimited { retry_in_s: 30 },
        TickStatus::OutOfRetention { retention_ms: 1 },
    ] {
        assert!(
            !continues(status, TapeStatus::Missing, true, 60_000, 0, 0),
            "{status:?} is the venue's word, not a budget stop"
        );
    }
}

/// A cluster is the seed plus every row of the same market whose margined window overlaps the
/// hull — through a bridge row — never another market or exchange, and never past
/// the long-position threshold from the first entry to the last exit.
#[test]
fn a_cluster_takes_the_overlapping_rows_of_one_market_within_a_long_position() {
    const SEC: i64 = 1_000;
    /// The threshold as this test hands it in: the default five minutes.
    const LONG_POSITION_MS: i64 = 5 * 60 * SEC;
    let key = |exchange_key, market, open_ms, close_ms| ClusterKey {
        exchange_key,
        market,
        open_ms,
        close_ms,
        margin_ms: 30 * SEC,
    };
    let base = 1_000_000 * SEC;
    let rows = [
        // 0: another market, same minute — never joins.
        key("binance", "BTCUSDT", base, base + 10 * SEC),
        // 1: the seed's market, 50 s after the seed's close: joins through the margins.
        key("binance", "AKEUSDT", base + 70 * SEC, base + 80 * SEC),
        // 2: joins only through row 1 (140 s after the seed, 50 after row 1).
        key("binance", "AKEUSDT", base + 130 * SEC, base + 140 * SEC),
        // 3: the seed.
        key("binance", "AKEUSDT", base, base + 20 * SEC),
        // 4: same market, but four minutes after row 2 — no overlap, stays.
        key("binance", "AKEUSDT", base + 400 * SEC, base + 410 * SEC),
        // 5: same market name on another exchange — never joins.
        key("gate", "AKEUSDT", base, base + 10 * SEC),
    ];
    const _: () = assert!(
        140 * SEC + 30 * SEC < LONG_POSITION_MS,
        "the cluster stays short"
    );
    assert_eq!(pick_cluster(&rows, 3, LONG_POSITION_MS), vec![1, 2, 3]);
    assert_eq!(
        pick_cluster(&rows, 0, LONG_POSITION_MS),
        vec![0],
        "a lone row is its own cluster"
    );
    // Overlapping rows whose hull would pass a long position's length: the hull stops growing.
    let long = [
        key(
            "okx",
            "ONE-USDT-SWAP",
            base,
            base + LONG_POSITION_MS - 30 * SEC,
        ),
        key(
            "okx",
            "ONE-USDT-SWAP",
            base + LONG_POSITION_MS - 20 * SEC,
            base + LONG_POSITION_MS + 60 * SEC,
        ),
    ];
    assert_eq!(pick_cluster(&long, 0, LONG_POSITION_MS), vec![0]);
    // A wider threshold takes the same two rows as one cluster.
    assert_eq!(pick_cluster(&long, 0, 2 * LONG_POSITION_MS), vec![0, 1]);
}

/// A deferral takes every queued row of the refused venue, in queue order, and leaves the
/// other venues' rows in theirs.
#[test]
fn a_deferral_takes_the_venues_rows_and_keeps_the_rest_in_order() {
    let rows = vec![
        (1, "binance"),
        (2, "gate"),
        (3, "binance"),
        (4, "okx"),
        (5, "gate"),
    ];
    let (same, other) = split_by_key(rows, "gate", |r| r.1);
    assert_eq!(same, vec![(2, "gate"), (5, "gate")]);
    assert_eq!(other, vec![(1, "binance"), (3, "binance"), (4, "okx")]);
    let (none, all) = split_by_key(vec![(1, "binance")], "", |r| r.1);
    assert!(none.is_empty(), "a row of no venue never joins a wait");
    assert_eq!(all, vec![(1, "binance")]);
}

/// A sleeping venue keeps its batch and caption but releases the list's replay until due.
#[test]
fn tape_activity_skips_dormant_venues_and_resumes_with_the_queue() {
    let _window = crate::test_support::SharedWindowGuard::take();
    let resolver = super::super::FetchResolver {
        source: moon_core::fixture::unlisted::source(1),
        quotes: Default::default(),
        addresses: Default::default(),
        btc_markets: Default::default(),
        archive: None,
        unlisted: Default::default(),
    };
    let address = std::sync::Arc::new(super::RowAddress {
        core_uid: 1,
        venue: None,
        exchange_key: moon_core::fixture::unlisted::EXCHANGE_KEY.into(),
        market: "XALPHA".into(),
        btc_market: None,
        tick_value: moon_core::market::trade_replay::venue_caps::TickValue::Base,
    });
    let row = resolver
        .queued_row(super::super::tests::synthetic_deal(), address)
        .unwrap();
    let mut state = super::State::default();
    state.defer(row, super::VENUE_REFUSAL_WAIT);
    assert!(state.active() && !state.working());
    assert!(state.resume_due(Instant::now() + super::VENUE_REFUSAL_WAIT));
    assert!(state.working());
    assert!(state.drop_autoload().is_empty());
    assert!(!state.active() && !state.working());
}

/// Cancellation must empty queued work, signal every walk and keep already-filed totals.
#[test]
fn cancelling_autoload_clears_the_batch_and_signals_walks() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let mut state = super::State {
        total: 2,
        done: 1,
        ..Default::default()
    };
    state.finished.push(((1, ReportUid(1)), Instant::now()));
    state.in_flight.push(super::InFlight {
        id: 7,
        uids: vec![(1, ReportUid(1)), (1, ReportUid(2))],
        market: "SYN".into(),
        exchange_key: "synthetic".into(),
        cancel: cancel.clone(),
    });
    assert!(state.working());
    assert_eq!(
        state.drop_autoload(),
        vec![(1, ReportUid(1)), (1, ReportUid(2))]
    );
    assert!(!state.working());
    assert!(cancel.load(Ordering::Relaxed));
    assert!(state.in_flight.is_empty());
    assert_eq!(state.total, 1, "the already-filed row remains counted");
    assert!(
        state.drop_autoload().is_empty(),
        "a second cancel cannot subtract twice"
    );
    assert_eq!(state.total, 1);
}

/// A cancelled walk's late return must leave a newer flight for the same rows booked.
#[test]
fn a_returning_walk_removes_only_its_own_flight() {
    let mut booked = vec![2];
    assert!(!retain_flight(&mut booked, 1));
    assert_eq!(booked, vec![2]);
    assert!(retain_flight(&mut booked, 2));
    assert!(booked.is_empty());
}

/// Stop cancels every outstanding request, including a new version of an already filed id.
/// The completed count is left intact even if a flight repeats one of the dropped keys.
#[test]
fn a_filed_row_is_not_subtracted_from_the_total_again() {
    let key = (1, ReportUid(1));
    for dropped in [
        vec![key, (1, ReportUid(2)), (1, ReportUid(2)), (1, ReportUid(3))],
        vec![key],
        vec![key, (2, ReportUid(1))],
        vec![],
    ] {
        let mut state = super::State {
            done: 1,
            total: 1 + dropped.len(),
            finished: vec![(key, Instant::now())],
            ..Default::default()
        };
        state.in_flight.push(super::InFlight {
            id: 1,
            uids: dropped.clone(),
            market: "XALPHA".into(),
            exchange_key: "EX-XX".into(),
            cancel: Default::default(),
        });
        assert_eq!(state.drop_autoload(), dropped);
        assert_eq!((state.done, state.total), (1, 1));
    }
}

/// Naming a later host, or a wait while a walk is still out, would tell the user the next
/// try is further away than the dispatcher will wait — or hide the market the batch is on.
/// Treating a deadline that has already passed as "not waiting" drops the number in the
/// moment before the thread resumes, and the caption goes back to a bare "waiting".
#[test]
fn the_caption_wait_is_the_soonest_idle_host() {
    let now = Instant::now();
    let soon = now + Duration::from_secs(30);
    let later = now + Duration::from_secs(600);
    assert_eq!(
        soonest_venue_wait(false, [later, soon], now),
        Some(Duration::from_secs(30)),
        "two hosts waiting: the sooner deadline is the one the next try honours"
    );
    assert_eq!(
        soonest_venue_wait(true, [later, soon], now),
        None,
        "a walk still out is the progress line, not a wait"
    );
    assert_eq!(soonest_venue_wait(false, None, now), None);
    assert_eq!(
        soonest_venue_wait(
            false,
            [now.checked_sub(Duration::from_secs(5)).unwrap()],
            now
        ),
        Some(Duration::ZERO)
    );
}

/// Build the smallest answered row that still has an independently checkable identity.
fn answer(uid: i64) -> super::FetchAnswer {
    let deal = moon_core::db::tuner::ticks::Deal {
        report_uid: uid,
        ..super::super::tests::synthetic_deal()
    };
    let row = super::super::super::state::DealRow {
        deal,
        tape: TapeStatus::Missing,
        verdict: None,
        address: None,
        ticks: None,
        entry_line: None,
        held: None,
    };
    super::FetchAnswer {
        row,
        report_hook_depth: None,
        model: Default::default(),
        sample: super::super::super::signature::SamplePolicy::current(),
    }
}

/// Batching a cluster must reduce channel ownership without dropping or reordering any answer.
#[test]
fn one_cluster_event_carries_every_answer_in_order() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut state = super::State {
        listener: Some(tx),
        ..Default::default()
    };
    state.notify_answers((1..=3).map(answer).collect());

    let super::JobEvent::Rows(rows) = rx.recv().unwrap() else {
        panic!("expected a batched row event");
    };
    let ids: Vec<_> = rows
        .iter()
        .map(|answer| answer.row.deal.report_uid)
        .collect();
    assert_eq!(ids, [1, 2, 3]);
    assert!(rx.try_recv().is_err(), "one cluster costs one event");
}

/// Going idle must leave the final answers already queued for the listener to drain.
#[test]
fn final_answers_arrive_before_the_job_goes_idle() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut state = super::State {
        listener: Some(tx),
        ..Default::default()
    };
    state.in_flight.push(super::InFlight {
        id: 7,
        uids: vec![(1, ReportUid(1))],
        market: "XALPHAUSDT".into(),
        exchange_key: "synthetic".into(),
        cancel: Default::default(),
    });

    state.finish_flight(7, vec![answer(1)]);

    assert!(!state.active());
    let super::JobEvent::Rows(rows) = rx.try_recv().unwrap() else {
        panic!("the final batch was lost as the job went idle");
    };
    assert_eq!(rows.len(), 1);
}

/// Measure a synthetic day of 100,000 answered rows arriving as one lossless cluster event.
#[test]
#[ignore = "manual tuner answer batching scale measurement"]
fn bench_cluster_answer_batching_day() {
    let mut samples = Vec::new();
    for _ in 0..5 {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut state = super::State {
            listener: Some(tx),
            ..Default::default()
        };
        let start = Instant::now();
        state.notify_answers((1..=100_000).map(answer).collect());
        samples.push(start.elapsed().as_secs_f64() * 1_000.0);
        let super::JobEvent::Rows(rows) = rx.recv().unwrap() else {
            panic!("expected a batched row event");
        };
        assert_eq!(rows.len(), 100_000);
        assert!(rx.try_recv().is_err());
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "[bench] tuner answer channel events=100000 -> 1 rows=100000 send median={:.6} ms",
        samples[2]
    );
}

/// A long autoload can outlive a clock correction or a market remap. A finished request for
/// the old window must not silence the corrected one, or a different core's matching number.
#[test]
fn one_walk_per_version_of_a_report_record() {
    let mut state = super::State::default();
    let mut deal = super::super::tests::synthetic_deal();
    let mut address = super::RowAddress {
        core_uid: deal.core_uid,
        venue: None,
        exchange_key: "EX-XX".into(),
        market: "XALPHA".into(),
        btc_market: None,
        tick_value: moon_core::market::trade_replay::venue_caps::TickValue::Base,
    };
    assert!(state.admit(&deal, &address));
    deal.pnl_pct = !deal.pnl_pct;
    assert!(!state.admit(&deal, &address), "two units, one walk");
    deal.close_ms += 1;
    assert!(state.admit(&deal, &address));
    assert!(!state.admit(&deal, &address));
    address.market = "XBETA".into();
    assert!(state.admit(&deal, &address));
    deal.deltas.d5s += 0.1;
    assert!(state.admit(&deal, &address));
    deal.corridor = Some((1.0, 2.0));
    assert!(state.admit(&deal, &address));
    let uid = deal.report_uid;
    deal.report_uid = 0;
    deal.record_id = uid;
    assert!(
        state.admit(&deal, &address),
        "local and report numbers differ"
    );
    deal.core_uid += 1;
    address.core_uid = deal.core_uid;
    assert!(state.admit(&deal, &address));
    assert!(!state.admit(&deal, &address));
}
