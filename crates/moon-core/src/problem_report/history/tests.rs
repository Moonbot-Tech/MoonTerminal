//! Feed receipt, clock correction and retention regressions.

use super::*;

const CREATED: i64 = (11 * 3600 + 14 * 60 + 2) * 1000;
const RECEIVED: i64 = (11 * 3600 + 19 * 60 + 40) * 1000;

/// Give the order an operational connection outside its initial catalogue grace period.
fn warm() -> OrderHistory {
    let mut history = OrderHistory::default();
    history.status(CREATED, true);
    history
}

/// Construct the borrowed projection without a live protocol client.
fn created(uid: u64) -> Receipt<'static> {
    Receipt::Created {
        uid,
        coin: "XALPHA",
        created_ms: CREATED,
        closed: false,
    }
}

/// Equal receipt times must preserve both orders and the core's original time.
#[test]
fn two_late_orders_keep_both_clocks() {
    let mut history = warm();
    history.observe(
        RECEIVED,
        [created(1), created(2), Receipt::Snapshot],
        None,
        Some(1000),
    );
    let snapshot = history.snapshot(RECEIVED);
    assert_eq!(snapshot.last_order_set_ms, Some(RECEIVED));
    assert_eq!(snapshot.events.len(), 2);
    for (event, uid) in snapshot.events.iter().zip([1, 2]) {
        assert_eq!(event.at_ms, RECEIVED);
        assert_eq!(
            event.kind,
            EventKind::FirstSeen {
                uid,
                coin: Arc::from("XALPHA"),
                created_ms: CREATED,
                clock_checked: true,
                with_new_market: false,
            }
        );
    }
}

/// Two pages at startup and a replay outside the grace period must all stay silent.
#[test]
fn initial_pages_and_closed_or_undated_rows_are_not_late() {
    let mut history = OrderHistory::default();
    history.status(RECEIVED, true);
    history.observe(RECEIVED, [created(1)], None, None);
    for tick in 1..12 {
        history.observe(RECEIVED + tick * 5000, [], None, None);
    }
    history.observe(RECEIVED + 60_000, [created(2)], None, None);
    history.observe(
        RECEIVED + 60_001,
        [
            created(1),
            created(2),
            Receipt::Created {
                uid: 3,
                coin: "XALPHA",
                created_ms: 0,
                closed: false,
            },
            Receipt::Created {
                uid: 4,
                coin: "XALPHA",
                created_ms: CREATED,
                closed: true,
            },
            created(5),
        ],
        None,
        None,
    );
    assert_eq!(history.events.len(), 1);
    assert!(matches!(
        history.events[0].kind,
        EventKind::FirstSeen { uid: 5, .. }
    ));
}

/// Subtracting a negative skew must eliminate an eight-hour apparent delay.
#[test]
fn lagging_clock_is_only_corrected_with_evidence() {
    let mut history = warm();
    let lag = 8 * 3_600_000;
    let now = CREATED + lag;
    history.observe(now, [created(1)], None, Some(-lag));
    history.observe(now, [created(2)], None, None);
    assert_eq!(history.events.len(), 1);
    assert!(matches!(
        history.events[0].kind,
        EventKind::FirstSeen {
            uid: 2,
            clock_checked: false,
            ..
        }
    ));
}

/// Do not blame an order for time lost by the feed itself or a repeated delivery.
#[test]
fn stall_suppresses_only_its_turn_and_the_known_uid() {
    let mut history = warm();
    history.observe(RECEIVED - 5001, [], None, None);
    history.observe(RECEIVED, [created(1)], None, None);
    history.observe(RECEIVED + 1, [created(1), created(2)], None, None);
    assert_eq!(history.events.len(), 2);
    assert_eq!(history.events[0].kind, EventKind::FeedStalled { ms: 5001 });
    assert!(matches!(
        history.events[1].kind,
        EventKind::FirstSeen { uid: 2, .. }
    ));
}

/// Removal churn must evict old events, free identities and disclose the cut.
#[test]
fn churn_and_expiration_bound_the_history() {
    let mut history = warm();
    for uid in 1..=10_000 {
        history.observe(
            RECEIVED + uid as i64,
            [created(uid), Receipt::Removed(uid)],
            None,
            None,
        );
    }
    assert!(history.known.is_empty());
    let snapshot = history.snapshot(RECEIVED + 10_000);
    assert_eq!(snapshot.events.len(), 4096);
    assert_eq!(snapshot.complete_from_ms, Some(RECEIVED + 7953));
    assert_eq!(snapshot.events[0].at_ms, RECEIVED + 7953);
    history.observe(RECEIVED + 10_001, [created(1)], None, None);
    assert!(history.known.contains_key(&1));
    let expired = history.snapshot(RECEIVED + 10_002 + 30 * 60_000);
    assert!(history.known.is_empty());
    assert!(expired.events.is_empty());
}

/// Unavailable queue reads cannot masquerade as releases or repeat a waiting event.
#[test]
fn waiting_until_confirmed_release() {
    let mut history = warm();
    let order = ParkedOrder {
        uid: 7,
        coin: Arc::from("XALPHA"),
        created_ms: Some(CREATED),
    };
    history.observe(RECEIVED, [], Some(vec![order.clone()]), None);
    history.observe(RECEIVED + 1, [], None, None);
    history.observe(RECEIVED + 2, [], Some(vec![order]), None);
    history.observe(RECEIVED + 3, [], Some(vec![]), None);
    assert_eq!(history.events.len(), 2);
    assert!(matches!(
        history.events[0].kind,
        EventKind::Waiting { uid: 7, .. }
    ));
    assert_eq!(history.events[1].at_ms, RECEIVED + 3);
    assert_eq!(history.events[1].kind, EventKind::Released { uid: 7 });
}

/// A market notification belongs to its drain, even when two drains share a timestamp.
#[test]
fn new_market_is_scoped_to_one_turn_in_either_order() {
    let registry = Registry::default();
    let feed = register(&registry, 1, ("", "A"), CREATED).unwrap();
    feed.status(CREATED, true);
    let market = Event::Markets(MarketsEvent::NewMarketsAdded {
        names: vec!["XALPHA".into()],
    });
    feed.observe(RECEIVED, std::slice::from_ref(&market), None);
    feed.record(RECEIVED, [created(1)], None);
    feed.record(
        RECEIVED,
        [created(2), receipt(&market).unwrap(), created(3)],
        None,
    );
    let snapshot = feed.read_orders(RECEIVED).unwrap();
    assert_eq!(snapshot.events.len(), 3);
    for (event, expected) in snapshot.events.iter().zip([false, true, true]) {
        assert!(
            matches!(event.kind, EventKind::FirstSeen { with_new_market, .. }
            if with_new_market == expected)
        );
    }
}

/// A retiring feed must not stamp its successor or undo its current epoch on drop.
#[test]
fn respawn_keeps_only_the_same_endpoint_and_key() {
    let registry = Registry::default();
    let first = register(&registry, 1, ("A", "A"), CREATED).unwrap();
    let snapshot = [Event::Order(OrderEvent::Snapshot)];
    first.observe(CREATED, &snapshot, None);
    let second = register(&registry, 1, ("A", "A"), RECEIVED).unwrap();
    first.observe(RECEIVED, &snapshot, None);
    first.retire();
    assert_eq!(
        second.read_orders(RECEIVED).unwrap().last_order_set_ms,
        Some(CREATED)
    );
    let third = register(&registry, 1, ("B", "A"), RECEIVED).unwrap();
    first.observe(RECEIVED, &snapshot, None);
    assert_eq!(third.read_orders(RECEIVED).unwrap().last_order_set_ms, None);
    third.observe(RECEIVED, &snapshot, None);
    let fourth = register(&registry, 1, ("B", "B"), RECEIVED).unwrap();
    assert_eq!(
        fourth.read_orders(RECEIVED).unwrap().last_order_set_ms,
        None
    );
}

/// A confirmed zero and a missing estimate have different diagnostic meanings at the boundary.
#[test]
fn adopted_clock_and_lateness_boundary() {
    let registry = Registry::default();
    let feed = register(&registry, 1, ("", "A"), 0).unwrap();
    feed.status(0, true);
    feed.adopt_clock(-1000.0);
    feed.record(CREATED + 60_000, [created(1)], None);
    feed.adopt_clock(0.0);
    feed.record(CREATED + 60_000, [created(2)], None);
    let snapshot = feed.read_orders(CREATED + 60_000).unwrap();
    assert_eq!(snapshot.events.len(), 1);
    assert!(matches!(
        snapshot.events[0].kind,
        EventKind::FirstSeen {
            uid: 2,
            clock_checked: true,
            ..
        }
    ));
}

/// Replay a minute of duplicate catalogue traffic to expose growth or expensive hot paths.
#[test]
#[ignore = "manual timing and retained payload measurement"]
fn measure_order_history() {
    let mut cores = [warm(), warm(), warm(), warm()];
    let start = std::time::Instant::now();
    for turn in 0..1200 {
        for history in &mut cores {
            history.observe(RECEIVED + turn * 50, (1..=200).map(created), None, None);
        }
    }
    let elapsed = start.elapsed();
    let mut bytes = size_of_val(&cores);
    for history in &cores {
        assert_eq!(history.known.len(), 200);
        assert_eq!(history.events.len(), 200);
        bytes += history.known.capacity() * size_of::<(u64, Seen)>()
            + history.events.capacity() * size_of::<HistoryEvent>();
        for event in &history.events {
            if let EventKind::FirstSeen { coin, .. } = &event.kind {
                bytes += 2 * size_of::<usize>() + coin.len();
            }
        }
    }
    println!("4 cores x 200 orders x 20 Hz for 60 s: {elapsed:?}, estimated payload {bytes} bytes");
}
