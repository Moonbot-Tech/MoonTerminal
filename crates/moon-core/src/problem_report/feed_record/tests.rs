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
    }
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
    retain_configured(&registry, &[1, 2]);
    feed.observe(turn(320), &snapshot, None);
    let disabled = registry.lock().unwrap().get(&1).unwrap().clone();
    assert_eq!(
        disabled.read_orders(330).unwrap().last_order_set_ms,
        Some(310)
    );
    assert_eq!(disabled.read_drops(330).unwrap().longest_ms, Some(100));
    retain_configured(&registry, &[2]);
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
