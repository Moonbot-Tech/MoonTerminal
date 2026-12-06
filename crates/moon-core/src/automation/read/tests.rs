//! Hedge exposure must not collapse to the dominant leg used by the compact UI row.

use super::*;

/// A zero one-way field does not erase simultaneous long and short exposure.
#[test]
fn opposite_legs_keep_their_own_quantity_and_entry() {
    let value = moonproto::state::MarketBalancePosition {
        pos_size: 0.0,
        long_pos_size: 1.0,
        short_pos_size: 2.0,
        long_pos_price: 100.0,
        short_pos_price: 120.0,
        ..Default::default()
    };
    let output = position(&value);
    assert_eq!(
        output["long"],
        json!({"size":1.0,"entry":100.0,"liquidation_price":0.0})
    );
    assert_eq!(
        output["short"],
        json!({"size":2.0,"entry":120.0,"liquidation_price":0.0})
    );
}

#[test]
fn order_review_distinguishes_leg_remainder_and_fixed_stop_evidence() {
    let mut leg = moonproto::ExchangeOrder::default();
    assert_eq!(leg_remaining(leg), None);
    leg.quantity = 3.0;
    leg.quantity_remaining = 1.25;
    assert_eq!(leg_remaining(leg), Some(1.25));
    assert_eq!(entry_completion(leg, Some(100)), None);
    leg.quantity_remaining = 0.0;
    assert_eq!(leg_remaining(leg), Some(0.0));
    assert_eq!(entry_completion(leg, Some(100)), None);
    leg.quantity_remaining = -0.5;
    assert_eq!(leg_remaining(leg), None);

    let fixed = moonproto::StopSettings::disabled().with_stop_loss_fixed(95.0, 0.25);
    let view = order_protection(fixed, true, false, false, 0.0, 0.0);
    assert_eq!(view["stop_loss"]["reported_fixed_price"], 95.0);
    assert_eq!(view["stop_loss"]["spread_pct"], 0.25);
    assert_eq!(view["use_market_stop"], true);
    assert!(view["effective_trigger_price"].is_null());

    let percent = moonproto::StopSettings::disabled().with_stop_loss_percent(3.0, 0.25);
    let view = order_protection(percent, false, false, false, 0.0, 0.0);
    assert_eq!(view["stop_loss"]["reported_level"], 3.0);
    assert!(view["stop_loss"]["reported_fixed_price"].is_null());
}
