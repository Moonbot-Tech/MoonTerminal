//! Feed receipt, clock correction and retention regressions.

use super::*;

const CREATED: i64 = (11 * 3600 + 14 * 60 + 2) * 1000;
const RECEIVED: i64 = (11 * 3600 + 19 * 60 + 40) * 1000;

/// Advance both clocks explicitly so no test waits for grace or scheduler delays.
fn turn(now_ms: i64) -> Turn {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    Turn {
        now_ms,
        at: *START.get_or_init(Instant::now) + Duration::from_millis(now_ms as u64),
        busy: Duration::ZERO,
        excess: Duration::ZERO,
        skew_ms: None,
        delta_ms: None,
    }
}

/// Give the order an operational connection outside its initial catalogue grace period.
fn warm() -> OrderHistory {
    let mut history = OrderHistory::default();
    history.ready(CREATED, turn(CREATED).at);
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
        Turn {
            skew_ms: Some(1000),
            ..turn(RECEIVED)
        },
        [created(1), created(2), Receipt::Snapshot],
        None,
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
                skew_ms: Some(1000),
                with_new_market: false,
            }
        );
    }
}

/// Two pages at startup and a replay outside the grace period must all stay silent.
#[test]
fn initial_pages_and_closed_or_undated_rows_are_not_late() {
    let mut history = OrderHistory::default();
    history.ready(RECEIVED, turn(RECEIVED).at);
    history.observe(turn(RECEIVED), [created(1)], None);
    for tick in 1..12 {
        history.observe(turn(RECEIVED + tick * 5000), [], None);
    }
    history.observe(turn(RECEIVED + 60_000), [created(2)], None);
    history.observe(
        turn(RECEIVED + 60_001),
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
    history.observe(
        Turn {
            skew_ms: Some(-lag),
            ..turn(now)
        },
        [created(1)],
        None,
    );
    history.observe(turn(now), [created(2)], None);
    assert_eq!(history.events.len(), 1);
    assert!(matches!(
        history.events[0].kind,
        EventKind::FirstSeen {
            uid: 2,
            skew_ms: None,
            ..
        }
    ));
}

/// Do not blame an order for time lost by the feed itself or a repeated delivery.
#[test]
fn stall_suppresses_only_its_turn_and_the_known_uid() {
    let mut history = warm();
    history.observe(
        Turn {
            busy: Duration::from_millis(5001),
            ..turn(RECEIVED)
        },
        [created(1)],
        None,
    );
    history.observe(turn(RECEIVED + 1), [created(1), created(2)], None);
    assert_eq!(history.events.len(), 2);
    assert_eq!(history.events[0].kind, EventKind::FeedStalled { ms: 5001 });
    assert!(matches!(
        history.events[1].kind,
        EventKind::FirstSeen { uid: 2, .. }
    ));
}

/// A wait must preserve pre-wait work and distinguish scheduler delay from a slow drain.
#[test]
fn sleep_is_free_but_busy_time_and_oversleep_count() {
    let registry = feed_record::Registry::default();
    let feed = feed_record::register(&registry, 1, ("", "A"), CREATED).unwrap();
    let mut clock = feed.begin_client();
    let mut history = warm();
    let start = turn(RECEIVED).at;
    let wait = Duration::from_secs(5);
    clock.drain(start, RECEIVED, None);
    let first = start + Duration::from_millis(5020);
    clock.waited(start + Duration::from_millis(10), first, wait);
    history.observe(
        clock.drain(first, RECEIVED + 5020, None),
        [created(1)],
        None,
    );
    let busy = first + Duration::from_secs(6);
    let second = busy + wait;
    clock.waited(busy, second, wait);
    history.observe(
        clock.drain(second, RECEIVED + 16_020, None),
        [created(2)],
        None,
    );
    assert_eq!(history.events.len(), 2);
    assert!(matches!(
        history.events[0].kind,
        EventKind::FirstSeen { uid: 1, .. }
    ));
    assert_eq!(history.events[1].kind, EventKind::FeedStalled { ms: 6000 });

    let wake = second + Duration::from_secs(8 * 3600);
    clock.waited(second, wake, wait);
    let now = RECEIVED + 16_020 + 28_800_000;
    history.observe(clock.drain(wake, now, None), [created(3)], None);
    assert_eq!(history.events.len(), 1);
    assert_eq!(
        history.events[0].kind,
        EventKind::Overslept { ms: 28_795_000 }
    );
    history.observe(clock.drain(wake, now, None), [created(4)], None);
    assert!(matches!(
        history.events[1].kind,
        EventKind::FirstSeen { uid: 4, .. }
    ));
}

/// Removal churn must evict old events, free identities and disclose the cut.
#[test]
fn churn_and_expiration_bound_the_history() {
    let mut history = warm();
    for uid in 1..=10_000 {
        history.observe(
            turn(RECEIVED + uid as i64),
            [
                created(uid),
                Receipt::Removed {
                    uid,
                    terminal: true,
                },
            ],
            None,
        );
    }
    assert!(history.known.is_empty());
    let snapshot = history.snapshot(RECEIVED + 10_000);
    assert_eq!(snapshot.events.len(), 4096);
    assert_eq!(snapshot.complete_from_ms, Some(RECEIVED + 7953));
    assert_eq!(snapshot.events[0].at_ms, RECEIVED + 7953);
    history.observe(turn(RECEIVED + 10_001), [created(1)], None);
    assert!(history.known.contains_key(&1));
    let expired = history.snapshot(RECEIVED + 10_002 + 30 * 60_000);
    assert!(history.known.is_empty());
    assert!(expired.events.is_empty());
}

/// Unavailable queue reads cannot masquerade as releases or repeat a waiting event.
#[test]
fn waiting_until_confirmed_release() {
    let mut history = warm();
    let order = moonproto::state::ParkedOrder {
        uid: 7,
        market_name: "XALPHA".into(),
        emulator_mode: false,
        is_terminal: false,
    };
    let waiting = || Some(Observation::new(std::slice::from_ref(&order), None));
    history.observe(turn(RECEIVED), [], waiting());
    history.observe(turn(RECEIVED + 1), [], None);
    history.observe(turn(RECEIVED + 2), [], waiting());
    history.observe(turn(RECEIVED + 3), [], Some(Observation::new(&[], None)));
    assert_eq!(history.events.len(), 2);
    assert!(matches!(
        history.events[0].kind,
        EventKind::Waiting {
            uid: 7,
            created_ms: None,
            ..
        }
    ));
    assert_eq!(history.events[1].at_ms, RECEIVED + 3);
    assert_eq!(
        history.events[1].kind,
        EventKind::Released {
            uid: 7,
            coin: "XALPHA".into()
        }
    );
    history.observe(
        turn(RECEIVED + 4),
        [Receipt::Removed {
            uid: 7,
            terminal: true,
        }],
        None,
    );
    assert_eq!(history.events[2].kind, EventKind::Removed { uid: 7 });
}

/// A terminal parked row and an attached order both leave the queue, for different reasons.
#[test]
fn attached_and_finished_rows_leave_independently_at_the_press() {
    let mut history = warm();
    let mut rows = [1, 2].map(|uid| moonproto::state::ParkedOrder {
        uid,
        market_name: "XALPHA".into(),
        is_terminal: false,
        emulator_mode: uid == 2,
    });
    history.observe(
        turn(RECEIVED),
        [],
        Some(Observation::new(&rows, Some(false))),
    );
    history.observe(
        turn(RECEIVED + 1),
        [created(1)],
        Some(Observation::new(&rows[1..], None)),
    );
    rows[1].is_terminal = true;
    history.observe(
        turn(RECEIVED + 2),
        [],
        Some(Observation::new(&rows[1..], None)),
    );
    assert!(history.snapshot(RECEIVED - 1).waiting.is_none());
    let first = history.snapshot(RECEIVED).waiting.unwrap();
    assert_eq!((first.count, first.emulator), (2, 1));
    let next = history.snapshot(RECEIVED + 1).waiting.unwrap();
    assert_eq!((next.count, next.orders[0].uid), (1, 2));
    let last = history.snapshot(RECEIVED + 2);
    assert_eq!(last.waiting.unwrap().count, 0);
    assert_eq!(
        last.events
            .iter()
            .filter_map(|e| match &e.kind {
                EventKind::Released { uid, coin } => Some((*uid, coin.as_ref())),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [(1, "XALPHA"), (2, "XALPHA")]
    );
    assert!(
        !last
            .events
            .iter()
            .any(|e| matches!(e.kind, EventKind::FirstSeen { uid: 2, .. }))
    );
}

/// A later recovery must not change the answer at the press or hide a same-drain warning.
#[test]
fn gap_edges_survive_the_worker_delay_and_expire_only_after_recovery() {
    let mut history = warm();
    let change = |has_gaps| Event::Order(OrderEvent::GapsChanged { has_gaps });
    history.drain(turn(RECEIVED), &[], Some(Observation::new(&[], Some(true))));
    history.drain(
        turn(RECEIVED + 3),
        &[change(false), change(true), change(false)],
        None,
    );
    history.drain(turn(RECEIVED + 4), &[change(true), change(true)], None);
    assert_eq!(
        history.snapshot(RECEIVED + 2).order_gaps,
        [OrderGap {
            since_ms: RECEIVED,
            until_ms: None
        }]
    );
    assert_eq!(
        history.snapshot(RECEIVED + 5).order_gaps,
        [
            OrderGap {
                since_ms: RECEIVED,
                until_ms: Some(RECEIVED + 3)
            },
            OrderGap {
                since_ms: RECEIVED + 3,
                until_ms: Some(RECEIVED + 3)
            },
            OrderGap {
                since_ms: RECEIVED + 4,
                until_ms: None
            },
        ]
    );
    assert_eq!(
        history.snapshot(RECEIVED + WINDOW_MS + 5).order_gaps,
        [OrderGap {
            since_ms: RECEIVED + 4,
            until_ms: None
        }]
    );
}

/// Keep full totals under pressure without declaring a release for a row outside the sample.
#[test]
fn bounded_queue_keeps_counts_and_a_long_wait_keeps_its_market() {
    let mut history = warm();
    let mut rows = (0..=MAX_EVENTS)
        .map(|uid| moonproto::state::ParkedOrder {
            uid: uid as u64,
            market_name: "XALPHA".into(),
            is_terminal: false,
            emulator_mode: uid == MAX_EVENTS,
        })
        .collect::<Vec<_>>();
    history.observe(
        turn(RECEIVED),
        [],
        Some(Observation::new(&rows, Some(false))),
    );
    let queue = history.snapshot(RECEIVED).waiting.unwrap();
    assert_eq!((queue.count, queue.emulator), (4097, 1));
    assert_eq!(queue.orders.len(), 12);
    rows.reverse();
    history.observe(turn(RECEIVED + 1), [], Some(Observation::new(&rows, None)));
    assert!(
        !history
            .events
            .iter()
            .any(|e| matches!(e.kind, EventKind::Released { .. }))
    );
    let later = RECEIVED + WINDOW_MS + 2;
    assert_eq!(history.snapshot(later).waiting.unwrap().count, 4097);
    history.observe(turn(later), [], Some(Observation::new(&[], None)));
    assert!(history.snapshot(later).events.iter().any(|e| matches!(
        &e.kind, EventKind::Released { uid: 4096, coin } if coin.as_ref() == "XALPHA"
    )));
}

/// A market notification belongs to its drain, even when two drains share a timestamp.
#[test]
fn new_market_is_scoped_to_one_turn_in_either_order() {
    let mut history = warm();
    let market = Event::Markets(MarketsEvent::NewMarketsAdded {
        names: vec!["XALPHA".into()],
    });
    let other = Event::Markets(MarketsEvent::NewMarketsAdded {
        names: vec!["XBETA".into()],
    });
    history.drain(turn(RECEIVED), std::slice::from_ref(&market), None);
    history.observe(turn(RECEIVED), [created(1), receipt(&other).unwrap()], None);
    history.observe(
        turn(RECEIVED),
        [created(2), receipt(&market).unwrap(), created(3)],
        None,
    );
    let snapshot = history.snapshot(RECEIVED);
    assert_eq!(snapshot.events.len(), 3);
    for (event, expected) in snapshot.events.iter().zip([false, true, true]) {
        assert!(
            matches!(event.kind, EventKind::FirstSeen { with_new_market, .. }
            if with_new_market == expected)
        );
    }
}

/// A confirmed zero and a missing estimate have different diagnostic meanings at the boundary.
#[test]
fn measured_clock_and_lateness_boundary() {
    let mut history = warm();
    let mut sample = turn(CREATED + 60_001);
    sample.now_ms = CREATED + 60_000;
    sample.skew_ms = Some(-1000);
    history.observe(sample, [created(1)], None);
    sample.skew_ms = Some(0);
    history.observe(sample, [created(2)], None);
    let snapshot = history.snapshot(sample.now_ms);
    assert_eq!(snapshot.events.len(), 1);
    assert!(matches!(
        snapshot.events[0].kind,
        EventKind::FirstSeen {
            uid: 2,
            skew_ms: Some(0),
            ..
        }
    ));
}

/// The same Ping covers UTC orders and older local stamps. A late western local stamp
/// could equally be a much older UTC order, so it must never attest a checked delay.
#[test]
fn ping_separates_zone_and_error_for_live_orders() {
    let registry = feed_record::Registry::default();
    let feed = feed_record::register(&registry, 1, ("A", "A"), 0).unwrap();
    for minutes in [120, -300, 330] {
        for error in [0, 180_000] {
            let full = minutes * 60_000 + error;
            for local in [false, true] {
                let mut history = warm();
                let mut clock = feed.begin_client();
                let at = turn(RECEIVED).at;
                clock.drain(at, RECEIVED, None);
                let sample = clock.drain(at, RECEIVED, Some((full, minutes)));
                let stamp = RECEIVED + if local { full } else { error };
                let row = |uid, delay| Receipt::Created {
                    uid,
                    coin: "XALPHA",
                    created_ms: stamp - delay,
                    closed: false,
                };
                history.observe(sample, [row(1, 0), row(2, 300_000)], None);
                assert_eq!(history.events.len(), 1);
                let checked = if !local {
                    Some(error)
                } else if minutes > 0 {
                    Some(full)
                } else {
                    None
                };
                assert_eq!(
                    history.events[0].kind,
                    EventKind::FirstSeen {
                        uid: 2,
                        coin: Arc::from("XALPHA"),
                        created_ms: stamp - 300_000,
                        skew_ms: checked,
                        with_new_market: false,
                    }
                );
            }
        }
    }
}

/// A short resume keeps the original timer, while a changed process starts a new catalogue.
#[test]
fn resume_keeps_watch_and_restart_discloses_grace() {
    let mut history = warm();
    history.ready(RECEIVED + 2000, turn(RECEIVED + 2000).at);
    history.observe(turn(RECEIVED + 42_000), [created(1)], None);
    history.server_restarted();
    let restart = RECEIVED + 50_000;
    history.ready(restart, turn(restart).at);
    history.observe(turn(restart + 40_000), [created(2)], None);
    history.observe(turn(restart + 60_001), [created(3)], None);
    let snapshot = history.snapshot(restart + 60_001);
    assert_eq!(
        snapshot.grace_intervals,
        [
            GraceInterval {
                from_ms: CREATED,
                to_ms: CREATED + 60_000
            },
            GraceInterval {
                from_ms: restart,
                to_ms: restart + 60_000
            },
        ]
    );
    assert_eq!(snapshot.events.len(), 2);
    assert!(matches!(
        snapshot.events[0].kind,
        EventKind::FirstSeen { uid: 1, .. }
    ));
    assert!(matches!(
        snapshot.events[1].kind,
        EventKind::FirstSeen { uid: 3, .. }
    ));
    assert!(
        history
            .snapshot(restart + 31 * 60_000 + 1)
            .grace_intervals
            .is_empty()
    );
}

/// A placeholder on the unplaced leg must not turn a prompt sale into a day-long delay.
#[test]
fn sale_without_entry_uses_the_later_leg() {
    let now = RECEIVED + 86_400_000;
    let mut history = warm();
    let sale = |uid, filled| Receipt::Created {
        uid,
        coin: "XALPHA",
        created_ms: creation_ms(OrderWorkerStatus::SellSet, filled, RECEIVED, now),
        closed: false,
    };
    history.observe(turn(now), [sale(1, false), sale(2, true)], None);
    assert_eq!(history.events.len(), 1);
    assert!(matches!(
        history.events[0].kind,
        EventKind::FirstSeen {
            uid: 2,
            created_ms: RECEIVED,
            ..
        }
    ));
}

/// A reset of a whole catalogue can cross the two independently drained queues in either order.
#[test]
fn restart_collapses_open_orders_in_either_drain_order() {
    for lifecycle_first in [true, false] {
        let mut history = warm();
        history.observe(turn(CREATED), (1..=200).map(created), None);
        if lifecycle_first {
            history.server_restarted();
            history.observe(turn(RECEIVED - 1), [], None);
        }
        let removed = (1..=200).map(|uid| Receipt::Removed {
            uid,
            terminal: false,
        });
        history.observe(
            turn(RECEIVED),
            removed.chain([created(201), Receipt::Snapshot]),
            None,
        );
        if !lifecycle_first {
            history.server_restarted();
        }
        assert_eq!(
            history.snapshot(RECEIVED).events,
            [HistoryEvent {
                at_ms: RECEIVED,
                kind: EventKind::OrderSetReset { count: 200 }
            }]
        );
    }
}

/// OrderNotFound removes an open row too. Only a reported uid warrants an ordinary detail.
#[test]
fn ordinary_removals_need_a_report_and_cannot_pair_with_a_later_restart() {
    let mut history = warm();
    history.observe(turn(CREATED), [created(1)], None);
    history.observe(turn(RECEIVED), [created(2)], None);
    history.observe(
        turn(RECEIVED + 1),
        [
            Receipt::Removed {
                uid: 1,
                terminal: true,
            },
            Receipt::Removed {
                uid: 2,
                terminal: false,
            },
            Receipt::Removed {
                uid: 3,
                terminal: false,
            },
        ],
        None,
    );
    history.observe(turn(RECEIVED + 2), [], None);
    history.server_restarted();
    assert_eq!(history.events.len(), 2);
    assert_eq!(history.events[1].kind, EventKind::Removed { uid: 2 });
}

/// The previous client's removals cannot be reclassified by a replacement client's restart.
#[test]
fn reset_pairing_is_local_to_the_client() {
    let mut history = warm();
    history.observe(
        turn(RECEIVED),
        [
            created(1),
            Receipt::Removed {
                uid: 1,
                terminal: false,
            },
        ],
        None,
    );
    history.fresh_client();
    history.server_restarted();
    assert_eq!(history.events[1].kind, EventKind::Removed { uid: 1 });
}

/// Coverage cannot begin in the future or let a future event hide an expired later receipt.
#[test]
fn backward_jump_keeps_monotonic_grace_and_expires_out_of_order_rows() {
    let later = RECEIVED + 3_600_000;
    let mut history = OrderHistory::new(later);
    history.ready(later, turn(later).at);
    assert_eq!(history.snapshot(RECEIVED).complete_from_ms, Some(RECEIVED));
    let mut sample = turn(later + 40_000);
    sample.now_ms = RECEIVED;
    history.observe(sample, [created(1)], None);
    assert!(history.events.is_empty());
    history.observe(turn(later + 61_000), [created(2)], None);
    sample.at = turn(later + 62_000).at;
    history.observe(sample, [created(3)], None);
    let snapshot = history.snapshot(RECEIVED + 1_800_001);
    assert!(
        !snapshot
            .events
            .iter()
            .any(|e| matches!(e.kind, EventKind::FirstSeen { uid: 3, .. }))
    );
}

/// Replay a minute of duplicate catalogue traffic to expose growth or expensive hot paths.
#[test]
#[ignore = "manual timing and retained payload measurement"]
fn measure_order_history() {
    let mut cores = [warm(), warm(), warm(), warm()];
    let start = std::time::Instant::now();
    for tick in 0..1200 {
        for history in &mut cores {
            history.observe(turn(RECEIVED + tick * 50), (1..=200).map(created), None);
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

/// A future row must stay out of an earlier report, and old evictions cannot extend coverage.
#[test]
fn only_past_receipts_inside_known_coverage() {
    let mut history = OrderHistory::new(1);
    history.push(900, EventKind::Removed { uid: 1 });
    history.push(200, EventKind::Removed { uid: 2 });
    assert_eq!(history.snapshot(500).events.len(), 1);
    for uid in 0..MAX_EVENTS {
        history.push(1000, EventKind::Removed { uid: uid as u64 });
    }
    assert_eq!(history.snapshot(1000).complete_from_ms, Some(901));
}

/// The start remains part of an interruption even after the initial event aged out.
#[test]
fn old_wait_can_be_interrupted_after_event_expiry() {
    let mut history = warm();
    let rows = [moonproto::state::ParkedOrder {
        uid: 44,
        market_name: "XGAMMA".into(),
        is_terminal: false,
        emulator_mode: false,
    }];
    history.observe(
        turn(RECEIVED),
        [],
        Some(Observation::new(&rows, Some(false))),
    );
    let end = RECEIVED + WINDOW_MS + 1;
    assert!(history.snapshot(end).events.is_empty());
    history.end_observation(end);
    history.end_observation(end + 1);
    let events = history.snapshot(end + 1).events;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].at_ms, end);
    assert!(
        matches!(&events[0].kind, EventKind::WaitInterrupted { uid: 44, since_ms: RECEIVED, coin } if coin.as_ref() == "XGAMMA")
    );
}
