//! Order feedback tests using explicit millisecond observations.

use super::*;

/// A repeat must not replace the row, the initial UID set or the deadline.
#[test]
fn repeat_click_keeps_the_original_placement() {
    let mut status = OrderStatus::Idle;
    assert!(status.begin(123, 500, [7, 8]));
    assert!(status.is_locked());
    assert!(!status.begin(456, 1_000, []));
    status.observe(35_499, [8]);
    assert_eq!(status.placing_row(), Some(123));
    status.observe(35_500, [7, 8]);
    assert_eq!(status, OrderStatus::NotPlaced { at_ms: 35_500 });
    assert!(!status.is_locked());
    status.observe(65_499, [9]);
    assert_eq!(status, OrderStatus::NotPlaced { at_ms: 35_500 });
    status.observe(65_500, []);
    assert_eq!(status, OrderStatus::Idle);
}

/// A replacement can arrive without increasing the order count or changing its low bits.
#[test]
fn new_uid_unlocks_and_shows_the_result_for_thirty_seconds() {
    let mut status = OrderStatus::Idle;
    status.begin(123, 100, [7]);
    status.observe(200, [(1_u64 << 32) + 7]);
    assert_eq!(status, OrderStatus::Placed { at_ms: 200 });
    assert_eq!(status.placing_row(), None);
    status.observe(30_199, []);
    assert_eq!(status, OrderStatus::Placed { at_ms: 200 });
    status.observe(30_200, []);
    assert_eq!(status, OrderStatus::Idle);
}

/// An arrival on the deadline still counts, while a later order cannot confirm this click.
#[test]
fn deadline_is_inclusive_for_new_orders() {
    let mut status = OrderStatus::Idle;
    status.begin(123, 0, []);
    status.observe(35_000, [1]);
    assert_eq!(status, OrderStatus::Placed { at_ms: 35_000 });
    assert!(status.begin(456, 36_000, [1]));
    assert_eq!(status.placing_row(), Some(456));
    status.observe(71_001, [1, 2]);
    assert_eq!(status, OrderStatus::NotPlaced { at_ms: 71_001 });
    assert!(status.begin(789, 72_000, [1, 2]));
}

/// A coin change must prevent unrelated orders from confirming the old placement.
#[test]
fn reset_forgets_the_pending_row_and_previous_result() {
    let mut status = OrderStatus::Idle;
    status.begin(123, 10, []);
    status.reset();
    status.observe(20, [1]);
    assert_eq!(status, OrderStatus::Idle);
    status.begin(456, 30, []);
    status.observe(40, [2]);
    status.reset();
    assert_eq!(status, OrderStatus::Idle);
}
