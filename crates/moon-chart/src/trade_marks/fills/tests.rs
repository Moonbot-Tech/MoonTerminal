//! Regressions for report reconciliation and the no-fill fallback.

use super::*;

/// One observed partial close and the report that accounts for the rest.
fn short_exits() -> Vec<ExitFill> {
    let first = ExitFill {
        t_ms: 100,
        price: 0.94940,
        qty: 758.0,
    };
    let mut exits = Vec::new();
    complete_fills(&[first], 0.96484, 1524.0, 200, &mut exits);
    exits
}

/// Using the report average for the remainder would shift both the arrow and the average.
#[test]
fn last_piece_reproduces_report_avg() {
    let exits = short_exits();
    assert_eq!(exits.len(), 2);
    assert_eq!(exits[1].qty, 766.0);
    assert_eq!(round_to(exits[1].price, 5), Some(0.98012));
    let value = exits.iter().map(|fill| fill.price * fill.qty).sum::<f64>();
    assert!((value / 1524.0 - 0.96484).abs() < 1e-12);
}

/// A missed close needs the residual quantity and close time, even with unordered observations.
#[test]
fn missed_final_fill_derived() {
    let fill = |t_ms, price| ExitFill {
        t_ms,
        price,
        qty: 1.0,
    };
    let mut out = Vec::new();
    complete_fills(&[], 10.0, 3.0, 30, &mut out);
    assert!(out.is_empty());
    complete_fills(&[fill(20, 10.0), fill(10, 9.0)], 10.0, 3.0, 30, &mut out);
    assert_eq!(out, [fill(10, 9.0), fill(20, 10.0), fill(30, 11.0)]);
}

/// Surplus observations and rounding dust must never create a phantom final arrow.
#[test]
fn recorded_overshoot_clamps() {
    let first = ExitFill {
        t_ms: 10,
        price: 9.0,
        qty: 3.0,
    };
    let next = ExitFill { t_ms: 20, ..first };
    let mut out = vec![first];
    complete_fills(&[first, next, next], 9.0, 4.0, 30, &mut out);
    assert_eq!(out, [first, first, ExitFill { qty: 1.0, ..next }]);
    out.clear();
    complete_fills(&[first], 9.0, 3.0 + 1e-10, 30, &mut out);
    assert_eq!(out.len(), 1);
}

/// Wrong side, equal fee shares or independently rounded last pieces distort the card total.
#[test]
fn pieces_sum_to_total() {
    let pieces = piece_pnl(0.97420, true, &short_exits(), 13.61, 2);
    assert_eq!(pieces, [18.47, -4.86]);
    assert!((pieces.iter().sum::<f64>() - 13.61).abs() < 1e-12);

    let fill = ExitFill {
        t_ms: 1,
        price: 1.125,
        qty: 1.0,
    };
    assert_eq!(piece_pnl(1.0, false, &[fill; 2], 0.25, 2), [0.13, 0.12]);
    assert_eq!(piece_pnl(1.0, true, &[fill; 2], -0.25, 2), [-0.13, -0.12]);
}

/// The candle includes both extrema. Fading at either edge hides a plausible execution.
#[test]
fn faded_only_outside_minute_candle() {
    let minute = Some((9.0, 11.0));
    for avg in [9.0, 10.0, 11.0] {
        assert!(!avg_outside_minute(avg, minute));
    }
    assert!(avg_outside_minute(8.99, minute));
    assert!(avg_outside_minute(11.01, minute));
}

/// Missing candle history cannot establish an implausible exit.
#[test]
fn no_minute_data_not_faded() {
    assert!(!avg_outside_minute(10.0, None));
}
