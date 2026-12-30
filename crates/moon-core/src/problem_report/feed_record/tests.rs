//! Feed replacement, resume and retirement regressions.

use super::*;
use moonproto::state::OrderEvent;

const CREATED: i64 = 100;
const RECEIVED: i64 = 200;

/// A synthetic receipt without feed delay.
fn turn(now_ms: i64) -> Turn {
    Turn {
        now_ms,
        at: Instant::now(),
        busy: Duration::ZERO,
        excess: Duration::ZERO,
        skew_ms: None,
        delta_ms: None,
    }
}

/// A resumed transport keeps the wait. Replacing the observer ends it with an unknown outcome.
#[test]
fn replacing_client_interrupts_wait_once_and_same_uid_can_wait_again() {
    use crate::problem_report::history::EventKind;
    let registry = Registry::default();
    let first = register(&registry, 1, ("A", "A"), 0).unwrap();
    let rows = [moonproto::state::ParkedOrder {
        uid: 12,
        market_name: "XBETA".into(),
        is_terminal: false,
        emulator_mode: false,
    }];
    let sample = || Some(Observation::new(&rows, Some(false)));
    first.observe(turn(100), &[], sample());
    first.lifecycle(&LifecycleEvent::Reconnecting);
    first.lifecycle(&LifecycleEvent::Connected { fresh: false });
    first.observe(turn(200), &[], sample());
    let soft = first.read_orders(201).unwrap();
    assert_eq!(soft.waiting.unwrap().count, 1);
    assert_eq!(soft.events.len(), 1);
    let next = register(&registry, 1, ("A", "A"), 300).unwrap();
    assert!(next.read_orders(299).unwrap().waiting.is_some());
    let ended = next.read_orders(300).unwrap();
    assert!(ended.waiting.is_none());
    assert_eq!(ended.events.len(), 2);
    assert!(
        matches!(&ended.events[1].kind, EventKind::WaitInterrupted { uid: 12, since_ms: 100, coin } if coin.as_ref() == "XBETA")
    );
    next.observe(turn(400), &[], sample());
    let again = next.read_orders(401).unwrap();
    assert!(matches!(
        again.events[2].kind,
        EventKind::Waiting { uid: 12, .. }
    ));
    assert_eq!(again.events[2].at_ms, 400);
    next.retire_at(500);
    let last = next.read_orders(501).unwrap();
    assert_eq!(last.events.len(), 4);
    assert!(matches!(
        last.events[3].kind,
        EventKind::WaitInterrupted {
            uid: 12,
            since_ms: 400,
            ..
        }
    ));
    assert!(
        !last
            .events
            .iter()
            .any(|e| matches!(e.kind, EventKind::Released { .. }))
    );
}

/// A disabled feed is neither losing its link nor proving uninterrupted coverage.
#[test]
fn disabled_endpoint_excludes_unwatched_time_with_or_without_a_loss() {
    const MIN: i64 = 60_000;
    for lost in [false, true] {
        let registry = Registry::default();
        let feed = register(&registry, 1, ("A", "A"), 0).unwrap();
        feed.status(0, true);
        if lost {
            feed.status(MIN, false);
        }
        feed.retire_at(2 * MIN);
        feed.status(3 * MIN, true);
        let early = feed.read_drops(4 * MIN).unwrap();
        assert_eq!(early.count, u64::from(lost));
        assert_eq!(early.longest_ms, lost.then_some(MIN));
        assert_eq!(early.covered_ms(4 * MIN), Some(2 * MIN));
        assert_eq!(
            early.unwatched,
            [Unwatched {
                from_ms: 2 * MIN,
                to_ms: 4 * MIN
            }]
        );
        let resume = 181 * MIN;
        assert_eq!(
            feed.read_orders(resume).unwrap().covered_ms(resume),
            Some(0)
        );
        let next = register(&registry, 1, ("A", "A"), resume).unwrap();
        next.status(resume, true);
        let now = resume + MIN;
        let orders = next.read_orders(now).unwrap();
        let links = next.read_drops(now).unwrap();
        assert_eq!(links.count, 0);
        assert_eq!(
            links.unwatched,
            [Unwatched {
                from_ms: now - WINDOW_MS,
                to_ms: resume
            }]
        );
        assert_eq!(orders.unwatched, links.unwatched);
        assert_eq!(orders.covered_ms(now), Some(MIN));
        assert_eq!(links.covered_ms(now), Some(MIN));
        let other = register(&registry, 1, ("B", "A"), now).unwrap();
        assert!(other.read_orders(now).unwrap().unwatched.is_empty());
    }
}

/// MoonProto retains a soft reconnect and publishes both changes when the order world ends.
#[test]
fn reconnect_keeps_waiting_but_a_new_order_world_releases_it() {
    let registry = Registry::default();
    let feed = register(&registry, 1, ("A", "A"), 0).unwrap();
    let rows = [moonproto::state::ParkedOrder {
        uid: 12,
        market_name: "XBETA".into(),
        is_terminal: false,
        emulator_mode: true,
    }];
    assert!(feed.read_orders(90).unwrap().waiting.is_none());
    feed.observe(turn(100), &[], Some(Observation::new(&rows, Some(true))));
    feed.lifecycle(&LifecycleEvent::Reconnecting);
    feed.lifecycle(&LifecycleEvent::Connected { fresh: false });
    feed.observe(turn(200), &[], None);
    feed.lifecycle(&LifecycleEvent::ServerRestart);
    feed.observe(
        turn(300),
        &[
            Event::Order(OrderEvent::ParkedChanged),
            Event::Order(OrderEvent::GapsChanged { has_gaps: false }),
        ],
        Some(Observation::new(&[], None)),
    );
    let kept = feed.read_orders(200).unwrap();
    assert_eq!(kept.waiting.unwrap().orders[0].uid, 12);
    assert_eq!(kept.order_gaps[0].until_ms, None);
    let reset = feed.read_orders(300).unwrap();
    assert_eq!(reset.waiting.unwrap().count, 0);
    assert_eq!(reset.order_gaps[0].until_ms, Some(300));
    feed.retire_at(400);
    assert!(feed.read_orders(401).unwrap().waiting.is_none());
}

/// A retiring feed must not stamp its successor or undo its current epoch on drop.
#[test]
fn respawn_keeps_only_the_same_endpoint_and_key() {
    let registry = Registry::default();
    let first = register(&registry, 1, ("A", "A"), CREATED).unwrap();
    let snapshot = [Event::Order(OrderEvent::Snapshot)];
    first.observe(turn(CREATED), &snapshot, None);
    let second = register(&registry, 1, ("A", "A"), RECEIVED).unwrap();
    first.observe(turn(RECEIVED), &snapshot, None);
    first.retire();
    assert_eq!(
        second.read_orders(RECEIVED).unwrap().last_order_set_ms,
        Some(CREATED)
    );
    let third = register(&registry, 1, ("B", "A"), RECEIVED).unwrap();
    first.observe(turn(RECEIVED), &snapshot, None);
    assert_eq!(third.read_orders(RECEIVED).unwrap().last_order_set_ms, None);
    third.observe(turn(RECEIVED), &snapshot, None);
    let fourth = register(&registry, 1, ("B", "B"), RECEIVED).unwrap();
    assert_eq!(
        fourth.read_orders(RECEIVED).unwrap().last_order_set_ms,
        None
    );
}

/// Disabling a core retires writes but keeps its history until configuration deletion.
#[test]
fn inactive_core_is_readable_until_removed() {
    let registry = Registry::default();
    let feed = register(&registry, 1, ("A", "A"), 0).unwrap();
    feed.status(100, true);
    feed.status(200, false);
    feed.status(300, true);
    let snapshot = [Event::Order(OrderEvent::Snapshot)];
    feed.observe(turn(310), &snapshot, None);
    feed.retire();
    retain_configured(&registry, [(1, ("A", "A")), (2, ("B", "A"))]);
    feed.observe(turn(320), &snapshot, None);
    let disabled = registry.lock().unwrap().get(&1).unwrap().clone();
    assert_eq!(
        disabled.read_orders(330).unwrap().last_order_set_ms,
        Some(310)
    );
    assert_eq!(disabled.read_drops(330).unwrap().longest_ms, Some(100));
    retain_configured(&registry, [(2, ("B", "A"))]);
    assert!(registry.lock().unwrap().is_empty());
}

/// A resume must close the link drop without resetting grace, even before a repeated Ready.
#[test]
fn only_fresh_clients_and_restarts_rearm_grace() {
    let registry = Registry::default();
    let feed = register(&registry, 1, ("A", "A"), 0).unwrap();
    feed.begin_client();
    feed.lifecycle(&LifecycleEvent::Connected { fresh: true });
    feed.status(100, true);
    feed.status(100_000, false);
    feed.lifecycle(&LifecycleEvent::Connected { fresh: false });
    feed.status(102_000, true);
    feed.status(103_000, true);
    assert_eq!(feed.read_drops(142_000).unwrap().longest_ms, Some(2000));
    assert_eq!(feed.read_orders(142_000).unwrap().grace_intervals.len(), 1);
    feed.lifecycle(&LifecycleEvent::ServerRestart);
    feed.status(150_000, false);
    feed.lifecycle(&LifecycleEvent::Connected { fresh: false });
    feed.status(152_000, true);
    feed.begin_client();
    feed.status(250_000, true);
    let grace = feed.read_orders(260_000).unwrap().grace_intervals;
    assert_eq!(grace.len(), 3);
    assert_eq!(grace[1].from_ms, 152_000);
    assert_eq!(grace[1].to_ms, 212_000);
    assert_eq!(grace[2].to_ms, 260_000);
}

/// Startup and re-enable gaps last until Ready, even across a cosmetic endpoint edit.
#[test]
fn ready_closes_the_unwatched_gap() {
    let registry = Registry::default();
    let first = register(&registry, 1, ("Node.Example:12", "A"), 100).unwrap();
    assert_eq!(first.read_orders(200).unwrap().covered_ms(200), Some(0));
    first.status(300, true);
    first.status(400, false);
    first.retire_at(450);
    let next = register(&registry, 1, (" node.example:12 ", "A"), 500).unwrap();
    let snapshot = next.read_drops(600).unwrap();
    assert_eq!(snapshot.covered_ms(600), Some(150));
    assert_eq!(
        (snapshot.drops[0].back_ms, snapshot.drops[0].ended_ms),
        (None, Some(450))
    );
    next.status(700, true);
    assert_eq!(next.read_orders(750).unwrap().covered_ms(750), Some(200));
    assert_eq!(next.read_drops(750).unwrap().covered_ms(750), Some(200));
}

/// An intentional client replacement is silent, but a real retry failure still starts a loss.
#[test]
fn requalification_is_not_an_outage() {
    let registry = Registry::default();
    let feed = register(&registry, 1, ("A", "A"), 0).unwrap();
    feed.status(100, true);
    feed.rebuilding();
    feed.status(200, false);
    feed.status(300, true);
    assert_eq!(feed.read_drops(300).unwrap().count, 0);
    feed.rebuilding();
    feed.failed(400);
    assert_eq!(feed.read_drops(450).unwrap().longest_ms, Some(50));
}

/// A suspended monotonic clock must suppress a false late-order diagnosis.
#[test]
fn wall_clock_advances_while_the_monotonic_clock_sleeps() {
    let registry = Registry::default();
    let feed = register(&registry, 1, ("A", "A"), 0).unwrap();
    let mut clock = feed.begin_client();
    let start = Instant::now();
    clock.drain(start, 100, None);
    feed.observe(
        clock.drain(start + Duration::from_millis(100), 8200, None),
        &[],
        None,
    );
    let events = feed.read_orders(8200).unwrap().events;
    assert_eq!(
        events[0].kind,
        super::super::history::EventKind::Overslept { ms: 8000 }
    );
}

/// Unwinding a feed must end observation even when its handle outlives the thread.
#[test]
fn feed_panic_retires_the_epoch() {
    let registry = Registry::default();
    let feed = register(&registry, 1, ("A", "A"), 0).unwrap();
    feed.status(1, true);
    let now = now_unix_ms_i64();
    let result = std::panic::catch_unwind(|| {
        let _guard = crate::feed::FeedObservation(Some(&feed));
        panic!("feed failed");
    });
    assert!(result.is_err());
    feed.status(now + 1, false);
    let snapshot = feed.read_drops(now + 60_000).unwrap();
    assert_eq!(snapshot.count, 0);
    assert!(!snapshot.unwatched.is_empty());
}

/// Disabled cores must lose their old evidence immediately when either dial input changes.
#[test]
fn changed_disabled_connections_are_forgotten() {
    for changed in [("B", "A"), ("A", "B")] {
        let registry = Registry::default();
        let feed = register(&registry, 1, ("A", "A"), 0).unwrap();
        feed.status(1, true);
        feed.retire_at(2);
        retain_configured(&registry, [(1, ("a", "A"))]);
        assert_eq!(registry.lock().unwrap().len(), 1);
        retain_configured(&registry, [(1, changed)]);
        assert!(registry.lock().unwrap().is_empty());
    }
}
