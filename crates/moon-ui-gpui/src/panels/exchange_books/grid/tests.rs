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
        let rows = align(&[bid(0.122999999)], tick, 0.0001, 1, 1229..=1232, Some(1.0));
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].price_ticks, 1232);
        assert_eq!(rows[2].price_ticks, 1230);
        assert_eq!(rows[2].bid_value, 0.123);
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
    let rows = align(&levels, 0.00001, 0.0001, 1, 1234..=1235, Some(1.0));
    assert_eq!(rows[0].ask_value, 0.12341);
    assert_eq!(rows[0].bid_value, 0.0);
    assert_eq!(rows[1].ask_value, 0.0);
    assert!((rows[1].bid_value - 0.37027).abs() < 1e-14);
    assert!(rows.iter().all(|row| row.buy && row.sell));
}

/// Decimal normalization alone handles this noise. Nine rows between prices must stay disabled.
#[test]
fn coarse_ticks_preserve_blanks_and_clickable_spread() {
    let rows = align(
        &[bid(0.123)],
        0.0010000001,
        0.0001,
        1,
        1230..=1240,
        Some(1.0),
    );
    assert!(rows[0].buy && rows[0].sell && rows[10].buy && rows[10].sell);
    assert_eq!(rows[10].bid_value, 0.123);
    for row in &rows[1..10] {
        assert!(!row.buy && !row.sell);
        assert_eq!((row.bid_value, row.ask_value), (0.0, 0.0));
    }
}

/// A float floor or ceil at a decimal boundary can send a click past the closest passive tick.
#[test]
fn passive_prices_use_the_closest_valid_exchange_tick() {
    for short in [false, true] {
        assert_eq!(passive_price(1234, 0.0001, 0.00001, short), Some(0.1234));
        assert_eq!(passive_price(1230, 0.0001, 0.001, short), Some(0.123));
        assert_eq!(passive_price(1231, 0.0001, 0.001, short), None);
        assert_eq!(
            passive_price(1, 0.1, 0.03, short),
            Some(if short { 0.12 } else { 0.09 })
        );
    }
}

/// Separate decimal rounding would lose the shared row despite the near-integer ratio.
#[test]
fn noisy_three_to_one_ticks_still_share_a_row() {
    let rows = align(&[bid(0.3703702)], 0.3703702, 0.1234567, 1, 2..=4, Some(1.0));
    assert!(rows[1].buy && rows[1].sell);
    assert_eq!(rows[1].bid_value, 0.37037);
    assert_eq!(passive_price(3, 0.1234567, 0.3703702, false), Some(0.37037));
    assert!(!rows[0].buy && !rows[0].sell && !rows[2].buy && !rows[2].sell);
}

/// A non-integral coarse ratio must not enable an approximate match between ticks.
#[test]
fn incompatible_grids_only_share_exact_multiples() {
    let rows = align(&[bid(0.15), bid(0.3)], 0.15, 0.1, 1, 1..=3, Some(1.0));
    assert_eq!(rows[0].bid_value, 0.3);
    assert!(rows[0].buy && rows[0].sell);
    assert!(
        rows[1..]
            .iter()
            .all(|r| !r.buy && !r.sell && r.bid_value == 0.0)
    );
}

/// Bucketing the rounded order as depth would lock a summed row and an empty spread alike.
#[test]
fn non_divisible_finer_ticks_round_passively_on_volume_and_spread_rows() {
    let fine = align(&[bid(1.06), bid(1.08)], 0.02, 0.05, 1, 20..=22, Some(1.0));
    assert_eq!(fine[1].price_ticks, 21);
    assert_eq!(fine[1].bid_value, 2.14);
    assert!(fine[1].buy && fine[1].sell);
    let spread = align(&[], 0.02, 0.05, 1, 21..=21, Some(1.0));
    assert!(spread[0].buy && spread[0].sell);
    assert_eq!(passive_price(21, 0.05, 0.02, false), Some(1.04));
    assert_eq!(passive_price(21, 0.05, 0.02, true), Some(1.06));
    for short in [false, true] {
        assert_eq!(passive_price(20, 0.05, 0.02, short), Some(1.0));
        assert_eq!(passive_price(21, 0.02, 0.05, short), None);
    }

    let coarse = align(&[], 0.05, 0.02, 1, 50..=55, None);
    assert!(coarse[0].buy && coarse[0].sell && coarse[5].buy && coarse[5].sell);
    assert!(coarse[1..5].iter().all(|row| !row.buy && !row.sell));
    for (rows, grid, col) in [(fine, 0.05, 0.02), (coarse, 0.02, 0.05)] {
        for row in rows {
            assert_eq!(
                row.buy,
                passive_price(row.price_ticks, grid, col, false).is_some()
            );
            assert_eq!(
                row.sell,
                passive_price(row.price_ticks, grid, col, true).is_some()
            );
        }
    }
}

/// Taking the ceiling before snapping would move a noisy ask up to 1.10.
#[test]
fn noisy_ask_stays_on_its_exact_grid_boundary() {
    let ask = BookLevel {
        ask: true,
        ..bid(1.0500000001)
    };
    let rows = align(&[ask], 0.01, 0.05, 1, 21..=22, Some(1.0));
    assert_eq!(rows[1].ask_value, 1.05);
    assert_eq!(rows[0].ask_value, 0.0);
}

/// Integral steps must match the chart ladder even when several levels share each side.
#[test]
fn ten_tick_rows_agree_with_the_core_ladder() {
    use moon_core::data::{LadderGrid, OrderBookModel};
    use moon_core::feed::{Level, OrderBook};

    let levels = [
        bid(0.1234),
        bid(0.1231),
        BookLevel {
            ask: true,
            ..bid(0.1236)
        },
        BookLevel {
            ask: true,
            ..bid(0.1239)
        },
    ];
    let side = |ask| {
        levels
            .iter()
            .filter(|level| level.ask == ask)
            .map(|level| Level {
                price: level.price as f32,
                qty: level.qty as f32,
            })
            .collect()
    };
    let mut model = OrderBookModel::default();
    model.update(&OrderBook {
        bids: side(false),
        asks: side(true),
    });
    let grid = LadderGrid {
        tick: 0.0001,
        step: 10,
    };
    let mut ladder = Vec::new();
    model.build_ladder(grid, 0.122, 0.125, &mut ladder);
    assert_eq!(ladder.len(), 2);
    let rows = align(&levels, 0.0001, 0.001, 1, 123..=124, Some(1.0));
    for (row, reference) in rows.iter().rev().zip(ladder) {
        assert_eq!(row.price_ticks, (reference.price * 1000.0).round() as i64);
        let (volume, opposite) = if reference.is_ask {
            (row.ask_value, row.bid_value)
        } else {
            (row.bid_value, row.ask_value)
        };
        assert_eq!(opposite, 0.0);
        assert!((volume - f64::from(reference.notional)).abs() < 1e-7);
    }
}

/// An unknown BTC rate must not turn a BTC notional into a USD label or zero.
#[test]
fn quote_rate_converts_both_sides_or_preserves_quote_units() {
    let levels = [
        BookLevel {
            qty: 2.0,
            ..bid(0.001)
        },
        BookLevel {
            ask: true,
            ..bid(0.002)
        },
    ];
    let usd = align(&levels, 0.001, 0.001, 1, 1..=2, Some(50_000.0));
    assert!(usd.iter().all(|row| row.in_usd));
    assert_eq!((usd[1].bid_value, usd[0].ask_value), (100.0, 100.0));
    let quote = align(&levels, 0.001, 0.001, 1, 1..=2, None);
    assert!(quote.iter().all(|row| !row.in_usd));
    assert_eq!((quote[1].bid_value, quote[0].ask_value), (0.002, 0.002));
}

/// A feed deletion or malformed quantity must not subtract depth from a positive level.
#[test]
fn non_positive_quantities_do_not_change_either_side() {
    let levels = [
        bid(1.0),
        BookLevel {
            qty: -3.0,
            ..bid(1.0)
        },
        BookLevel {
            qty: 0.0,
            ask: true,
            ..bid(1.0)
        },
        BookLevel {
            qty: -1.0,
            ask: true,
            ..bid(1.0)
        },
    ];
    let rows = align(&levels, 0.01, 0.01, 1, 100..=100, Some(1.0));
    assert_eq!((rows[0].bid_value, rows[0].ask_value), (1.0, 0.0));
}

/// A wide row must not admit incompatible native levels when it spans more than one venue tick.
#[test]
fn zoom_rejects_non_native_levels_before_summing() {
    let rows = align(
        &[bid(0.45), bid(0.60), bid(0.75), bid(0.90)],
        0.15,
        0.1,
        4,
        1..=2,
        None,
    );
    assert!((rows.iter().map(|row| row.bid_value).sum::<f64>() - 1.5).abs() < 1e-12);
}

/// Noise in either tick must neither drop an aggregated level nor push it a row outward.
/// Each case is (venue tick, chart tick, step, price, ask, expected bucket).
#[test]
fn zoom_keeps_noisy_coarse_levels_on_their_native_ticks() {
    for (col, grid, step, price, ask, expected) in [
        (0.0010000001, 0.0001, 2, 600.0, true, Some(3_000_000)),
        (2.5, 1.0, 2, 7.5, false, None),
        (10.0, 1.0000001, 4, 6_200_000.0, false, Some(1_550_000)),
        (0.4938268, 0.1234567, 2, 0.4938268, true, Some(2)),
    ] {
        let level = BookLevel { ask, ..bid(price) };
        let around = expected.unwrap_or((price / grid) as i64 / step);
        let rows = align(&[level], col, grid, step, around - 2..=around + 2, None);
        let filled: Vec<_> = rows
            .iter()
            .filter(|row| row.bid_value + row.ask_value > 0.0)
            .map(|row| row.price_ticks)
            .collect();
        let expected: Vec<_> = expected.map(|bucket| bucket * step).into_iter().collect();
        assert_eq!(filled, expected, "venue tick {col}, chart tick {grid}");
    }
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
