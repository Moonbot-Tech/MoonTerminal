//! Order feedback tests using explicit millisecond observations.

use super::*;

/// One submitted limit with a one-cent tick.
const LIMIT: SentOrder = SentOrder {
    side_short: false,
    pending: false,
    price: 1.23,
    col_tick: 0.01,
};

/// A matching limit with an independently assigned core UID.
fn candidate(uid: u64) -> Candidate {
    Candidate {
        uid,
        short: false,
        pending: false,
        price: 1.23,
    }
}

/// A repeat must not replace the row, the initial UID set or the deadline.
#[test]
fn repeat_click_keeps_the_original_placement() {
    let mut status = OrderStatus::Idle;
    assert!(status.begin(123, LIMIT, 500, [7, 8]));
    assert!(status.is_locked());
    assert!(!status.begin(456, LIMIT, 1_000, []));
    status.observe(35_499, [candidate(8)]);
    assert_eq!(status.placing_price(), Some(123));
    status.observe(35_500, [candidate(7), candidate(8)]);
    assert_eq!(status, OrderStatus::NotPlaced { at_ms: 35_500 });
    assert!(!status.is_locked());
    status.observe(65_499, [candidate(9)]);
    assert_eq!(status, OrderStatus::NotPlaced { at_ms: 35_500 });
    status.observe(65_500, []);
    assert_eq!(status, OrderStatus::Idle);
}

/// A replacement can arrive without increasing the order count or changing its low bits.
#[test]
fn new_uid_unlocks_and_shows_the_result_for_thirty_seconds() {
    let mut status = OrderStatus::Idle;
    status.begin(123, LIMIT, 100, [7]);
    status.observe(200, [candidate((1_u64 << 32) + 7)]);
    assert_eq!(status, OrderStatus::Placed { at_ms: 200 });
    assert_eq!(status.placing_price(), None);
    status.tick(30_199);
    assert_eq!(status, OrderStatus::Placed { at_ms: 200 });
    status.tick(30_200);
    assert_eq!(status, OrderStatus::Idle);
}

/// An arrival on the deadline still counts, while a later order cannot confirm this click.
#[test]
fn deadline_is_inclusive_for_new_orders() {
    let mut status = OrderStatus::Idle;
    status.begin(123, LIMIT, 0, []);
    status.observe(35_000, [candidate(1)]);
    assert_eq!(status, OrderStatus::Placed { at_ms: 35_000 });
    assert!(status.begin(456, LIMIT, 36_000, [1]));
    assert_eq!(status.placing_price(), Some(456));
    status.observe(71_001, [candidate(1), candidate(2)]);
    assert_eq!(status, OrderStatus::NotPlaced { at_ms: 71_001 });
    assert!(status.begin(789, LIMIT, 72_000, [1, 2]));
}

/// A coin change must prevent unrelated orders from confirming the old placement.
#[test]
fn reset_forgets_the_pending_row_and_previous_result() {
    let mut status = OrderStatus::Idle;
    status.begin(123, LIMIT, 10, []);
    status.reset();
    status.observe(20, [candidate(1)]);
    assert_eq!(status, OrderStatus::Idle);
    status.begin(456, LIMIT, 30, []);
    status.observe(40, [candidate(2)]);
    status.reset();
    assert_eq!(status, OrderStatus::Idle);
}

/// An unrelated strategy order, an opposite side or a baseline UID must not unlock the column.
#[test]
fn confirmation_requires_a_new_uid_and_matching_side_and_price() {
    let mut status = OrderStatus::Idle;
    status.begin(123, LIMIT, 0, [7]);
    status.observe(1, [candidate(7)]);
    assert_eq!(status.placing_price(), Some(123));
    status.observe(
        2,
        [Candidate {
            price: 1.235001,
            ..candidate(8)
        }],
    );
    assert_eq!(status.placing_price(), Some(123));
    status.observe(
        3,
        [Candidate {
            short: true,
            ..candidate(9)
        }],
    );
    assert_eq!(status.placing_price(), Some(123));
    status.observe(
        4,
        [Candidate {
            price: 1.235,
            ..candidate(10)
        }],
    );
    assert_eq!(status, OrderStatus::Placed { at_ms: 4 });
}

/// A new order at an adjacent price or of the opposite kind must not unlock a column.
#[test]
fn rejects_the_other_order_kind_and_a_whole_tick_away() {
    for pending in [false, true] {
        let mut status = OrderStatus::Idle;
        status.begin(123, SentOrder { pending, ..LIMIT }, 0, []);
        status.observe(
            1,
            [Candidate {
                pending: !pending,
                ..candidate(1)
            }],
        );
        assert_eq!(status.placing_price(), Some(123));
        status.observe(
            2,
            [Candidate {
                pending,
                price: 1.24,
                ..candidate(2)
            }],
        );
        assert_eq!(status.placing_price(), Some(123));
        status.observe(
            3,
            [Candidate {
                pending,
                ..candidate(3)
            }],
        );
        assert_eq!(status, OrderStatus::Placed { at_ms: 3 });
    }
}

/// Requiring a unique match would time out indistinguishable pending orders at the same trigger.
#[test]
fn multiple_matching_short_triggers_confirm_the_placement() {
    let sent = SentOrder {
        side_short: true,
        pending: true,
        price: 2.50,
        col_tick: 0.02,
    };
    let mut status = OrderStatus::Idle;
    status.begin(50, sent, 0, []);
    let trigger = |uid| Candidate {
        uid,
        short: true,
        pending: true,
        price: 2.50,
    };
    status.observe(100, [trigger(1), trigger(2)]);
    assert_eq!(status, OrderStatus::Placed { at_ms: 100 });
}

/// Without timer-driven transitions a quiet book would leave a pending column locked forever.
#[test]
fn timer_expires_placement_and_feedback_without_orders() {
    let mut status = OrderStatus::Idle;
    status.begin(123, LIMIT, 100, []);
    status.tick(35_099);
    assert_eq!(status.placing_price(), Some(123));
    status.tick(35_100);
    assert_eq!(status, OrderStatus::NotPlaced { at_ms: 35_100 });
    status.tick(65_099);
    assert_eq!(status, OrderStatus::NotPlaced { at_ms: 35_100 });
    status.tick(65_100);
    assert_eq!(status, OrderStatus::Idle);
}
