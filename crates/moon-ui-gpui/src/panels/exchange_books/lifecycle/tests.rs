//! Order feedback tests using explicit millisecond observations.

use super::*;

/// One submitted limit with a one-cent tick.
const LIMIT: SentOrder = SentOrder {
    side_short: false,
    pending: false,
    price: 1.23,
    col_tick: 0.01,
    grid_tick: 0.01,
};

/// A matching limit with an independently assigned core UID.
fn candidate(uid: u64) -> Candidate {
    Candidate {
        uid,
        short: false,
        pending: false,
        entry_filled: false,
        price: 1.23,
    }
}

/// A result for the 1.23 row must keep its original grid coordinate throughout the feedback TTL.
fn placed(at_ms: u64) -> OrderStatus {
    OrderStatus::Placed {
        at_ms,
        row_price_ticks: 123,
        grid_tick: 0.01,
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
    assert_eq!(status, placed(200));
    assert_eq!(status.placing_price(), None);
    status.tick(30_199);
    assert_eq!(status, placed(200));
    status.tick(30_200);
    assert_eq!(status, OrderStatus::Idle);
}

/// An arrival on the deadline still counts, while a later order cannot confirm this click.
#[test]
fn deadline_is_inclusive_for_new_orders() {
    let mut status = OrderStatus::Idle;
    status.begin(123, LIMIT, 0, []);
    status.observe(35_000, [candidate(1)]);
    assert_eq!(status, placed(35_000));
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
    assert_eq!(status, placed(4));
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
        assert_eq!(status, placed(3));
    }
}

/// A marketable limit can fill across several ticks, but a working order, worse fill or
/// pending trigger at a different price cannot establish that this click succeeded.
#[test]
fn only_actual_entry_fills_can_improve_on_the_limit() {
    for (short, better, worse) in [(false, 100.0, 100.1), (true, 100.1, 100.0)] {
        let sent = SentOrder {
            side_short: short,
            price: 100.05,
            ..LIMIT
        };
        let mut status = OrderStatus::Idle;
        status.begin(10_005, sent, 0, []);
        let fill = |price| Candidate {
            short,
            entry_filled: true,
            price,
            ..candidate(1)
        };
        let worse_average = if short { 100.049 } else { 100.051 };
        for price in [0.0, f64::NAN, f64::INFINITY, worse, worse_average] {
            status.observe(1, [fill(price)]);
            assert!(status.is_locked());
        }
        status.observe(
            2,
            [Candidate {
                entry_filled: false,
                ..fill(better)
            }],
        );
        assert!(status.is_locked());
        status.observe(3, [fill(better)]);
        assert!(matches!(status, OrderStatus::Placed { at_ms: 3, .. }));
        status.begin(
            10_005,
            SentOrder {
                pending: true,
                ..sent
            },
            4,
            [],
        );
        status.observe(
            5,
            [Candidate {
                pending: true,
                ..fill(better)
            }],
        );
        assert!(status.is_locked());
    }
}

/// Two different new UIDs must keep the original deadline. Duplicate views of one UID
/// and pre-existing orders must not count as competing confirmations.
#[test]
fn ambiguous_matches_lock_until_unique_or_timeout() {
    let sent = SentOrder {
        side_short: true,
        pending: true,
        price: 2.50,
        col_tick: 0.02,
        grid_tick: 0.05,
    };
    let mut status = OrderStatus::Idle;
    status.begin(50, sent, 0, [7]);
    let trigger = |uid| Candidate {
        uid,
        short: true,
        pending: true,
        entry_filled: false,
        price: 2.50,
    };
    status.observe(100, [trigger(1), trigger(2)]);
    assert!(status.is_locked());
    assert!(!status.begin(51, sent, 200, []));
    let mut stuck = status.clone();
    stuck.observe(34_999, [trigger(1), trigger(2), trigger(3)]);
    assert!(stuck.is_locked());
    stuck.observe(35_000, [trigger(1), trigger(2)]);
    assert_eq!(stuck, OrderStatus::NotPlaced { at_ms: 35_000 });
    status.observe(300, [trigger(7), trigger(2), trigger(2)]);
    assert_eq!(
        status,
        OrderStatus::Placed {
            at_ms: 300,
            row_price_ticks: 50,
            grid_tick: 0.05,
        }
    );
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
