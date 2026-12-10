//! A catalogue filter is an advertised constraint with its own denomination and coverage.

use super::order_sizing;
use moonproto::ExchangeCode;
use serde_json::json;

/// A quote-denominated filter follows the market quote, independently of base and balance.
#[test]
fn linear_catalogue_minimum_uses_native_quote_currency() {
    let limits =
        json!({"min_notional":5.0,"market_currency":"DOGE","quantity_step":1.0,"min_quantity":1.0});
    let sizing = order_sizing(
        ExchangeCode::FBinance,
        "USDC",
        100.0,
        100.0,
        2500.0,
        &limits,
        "USDT",
    );
    let constraints = &sizing["catalogue_constraints"];
    assert_eq!(constraints["minimum_notional"], 5.0);
    assert_eq!(constraints["notional_currency"], "USDT");
    assert_eq!(constraints["quantity_step"], 1.0);
    assert_eq!(sizing["balance_currency"], "USDC");
    assert_eq!(sizing["unrounded_quantity_estimate"], 2500.0);
    assert!(sizing["native_execution_floor"].is_null());
}

/// An available minimum can have an unknown unit, including on an inverse venue.
#[test]
fn catalogue_minimum_leaves_unqualified_denomination_unknown() {
    let limits = json!({"min_notional":5.0,"market_currency":"BTC"});
    for (exchange, quote) in [
        (ExchangeCode::FBinance, ""),
        (ExchangeCode::FBinance, " "),
        (ExchangeCode::QBinance, "USD"),
        (ExchangeCode::None, "USDT"),
    ] {
        let sizing = order_sizing(exchange, "BTC", 0.01, 0.01, 4.0, &limits, quote);
        assert_eq!(sizing["catalogue_constraints"]["minimum_notional"], 5.0);
        assert!(sizing["catalogue_constraints"]["notional_currency"].is_null());
        assert_eq!(sizing["balance_currency"], "BTC");
        assert_eq!(sizing["unrounded_quantity_estimate"], 4.0);
    }

    let limits = json!({"min_notional":0.0,"market_currency":"DOGE"});
    let sizing = order_sizing(
        ExchangeCode::FBinance,
        "USDT",
        100.0,
        100.0,
        2500.0,
        &limits,
        "USDT",
    );
    assert!(sizing["catalogue_constraints"]["minimum_notional"].is_null());
    assert!(sizing["catalogue_constraints"]["notional_currency"].is_null());
}

/// A native floor can exceed an absent or positive Hyperliquid catalogue minimum.
#[test]
fn hyperliquid_zero_catalogue_minimum_leaves_native_floor_unverified() {
    let limits =
        json!({"min_quantity":0.0,"min_notional":0.0,"quantity_step":1.0,"market_currency":"DOGE"});
    let sizing = order_sizing(
        ExchangeCode::FHyper,
        "USDC",
        0.95,
        0.95,
        19.5876,
        &limits,
        "USDC",
    );
    assert_eq!(sizing["requested_balance_amount"], 0.95);
    assert_eq!(sizing["balance_currency"], "USDC");
    assert_eq!(sizing["catalogue_constraints"]["quantity_step"], 1.0);
    for field in [
        "native_execution_floor",
        "effective_rounded_quantity",
        "effective_balance_amount",
        "executable_upper_bound",
    ] {
        assert!(sizing[field].is_null());
    }
    let limits = json!({"min_quantity":20.0,"min_notional":7.0,"market_currency":"DOGE"});
    let sizing = order_sizing(
        ExchangeCode::FHyper,
        "USDC",
        0.95,
        0.95,
        19.58,
        &limits,
        "USDC",
    );
    assert_eq!(sizing["catalogue_constraints"]["minimum_notional"], 7.0);
    assert!(sizing["catalogue_constraints"]["notional_currency"].is_null());
    assert_eq!(
        sizing["catalogue_constraints"]["unrounded_below_minimum_quantity"],
        true
    );
    assert!(sizing["native_execution_floor"].is_null());
}
