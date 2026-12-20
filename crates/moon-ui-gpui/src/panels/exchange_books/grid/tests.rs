//! Regression cases for price alignment, order rounding and ladder stability.

use super::*;

/// A bid of one base unit makes its notional equal its price.
fn bid(price: f64) -> BookLevel {
    BookLevel {
        price,
        qty: 1.0,
        ask: false,
    }
}

/// Rounding a noisy input before snapping to its own tick can shift equal prices apart.
#[test]
fn equal_prices_share_a_descending_row() {
    for tick in [0.0001, 0.001] {
        let rows = align(&[bid(0.122999999)], tick, 0.0001, 1229..=1232);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].price_ticks, 1232);
        assert_eq!(rows[2].price_ticks, 1230);
        assert_eq!(rows[2].bid_usdt, 0.123);
        assert_eq!(rows[3].price_ticks, 1229);
    }
}

/// Nearest rounding would cross sides and valuing the bucket at its edge loses notional.
#[test]
fn finer_levels_sum_outward_at_their_own_prices() {
    let levels = [
        bid(0.12345),
        BookLevel {
            qty: 2.0,
            ..bid(0.12341)
        },
        BookLevel {
            ask: true,
            ..bid(0.12341)
        },
        bid(0.1236),
        bid(0.1233),
    ];
    let rows = align(&levels, 0.00001, 0.0001, 1234..=1235);
    assert_eq!(rows[0].ask_usdt, 0.12341);
    assert_eq!(rows[0].bid_usdt, 0.0);
    assert_eq!(rows[1].ask_usdt, 0.0);
    assert!((rows[1].bid_usdt - 0.37027).abs() < 1e-14);
    assert!(rows.iter().all(|row| row.clickable));
}

/// A noisy tick must leave exactly nine disabled rows between adjacent exchange prices.
#[test]
fn coarse_ticks_preserve_blanks_and_clickable_spread() {
    let rows = align(&[bid(0.123)], 0.0010000001, 0.0001, 1230..=1240);
    assert!(rows[0].clickable && rows[10].clickable);
    assert_eq!(rows[10].bid_usdt, 0.123);
    for row in &rows[1..10] {
        assert!(!row.clickable);
        assert_eq!((row.bid_usdt, row.ask_usdt), (0.0, 0.0));
    }
}

/// A float floor or ceil at a decimal boundary can send a click to an adjacent price.
#[test]
fn passive_prices_must_round_trip_to_the_clicked_row() {
    for short in [false, true] {
        assert_eq!(passive_price(1234, 0.0001, 0.00001, short), Some(0.1234));
        assert_eq!(passive_price(1230, 0.0001, 0.001, short), Some(0.123));
        assert_eq!(passive_price(1231, 0.0001, 0.001, short), None);
        // 0.10 is between 0.09 and 0.12. Rounding either way leaves the clicked row.
        assert_eq!(passive_price(1, 0.1, 0.03, short), None);
    }
}

/// Separate decimal rounding can break a near-integer ratio on a non-decimal step.
#[test]
fn noisy_three_to_one_ticks_still_share_a_row() {
    let rows = align(&[bid(0.3703702)], 0.3703702, 0.1234567, 2..=4);
    assert!(rows[1].clickable);
    assert_eq!(rows[1].bid_usdt, 0.37037);
    assert_eq!(passive_price(3, 0.1234567, 0.3703702, false), Some(0.37037));
    assert!(!rows[0].clickable && !rows[2].clickable);
}

/// A non-integral coarse ratio must not enable an approximate match between ticks.
#[test]
fn incompatible_grids_only_share_exact_multiples() {
    let rows = align(&[bid(0.15), bid(0.3)], 0.15, 0.1, 1..=3);
    assert_eq!(rows[0].bid_usdt, 0.3);
    assert!(rows[0].clickable);
    assert!(rows[1..].iter().all(|r| !r.clickable && r.bid_usdt == 0.0));
}

/// Recentering on every move would shift the price under the pointer.
#[test]
fn anchor_holds_through_both_edges_of_the_middle_third() {
    assert_eq!(anchor(100, 30, None), 100);
    for mid in [95, 105] {
        assert_eq!(anchor(mid, 30, Some(100)), 100);
    }
    for mid in [94, 106] {
        assert_eq!(anchor(mid, 30, Some(100)), mid);
    }
}
