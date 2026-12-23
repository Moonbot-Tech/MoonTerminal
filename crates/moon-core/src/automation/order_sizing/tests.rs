//! A catalogue filter is an advertised constraint with its own denomination and coverage, and an
//! emulated order's increase is announced before the order is applied, never compared at apply.

use super::*;

/// A quote-denominated filter follows the market quote, independently of base and balance.
#[test]
fn linear_catalogue_minimum_uses_native_quote_currency() {
    let limits =
        json!({"min_notional":5.0,"market_currency":"DOGE","quantity_step":1.0,"min_quantity":1.0});
    let sizing = catalogue(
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
        let sizing = catalogue(exchange, "BTC", 0.01, 0.01, 4.0, &limits, quote);
        assert_eq!(sizing["catalogue_constraints"]["minimum_notional"], 5.0);
        assert!(sizing["catalogue_constraints"]["notional_currency"].is_null());
        assert_eq!(sizing["balance_currency"], "BTC");
        assert_eq!(sizing["unrounded_quantity_estimate"], 4.0);
    }

    let limits = json!({"min_notional":0.0,"market_currency":"DOGE"});
    let sizing = catalogue(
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
    let sizing = catalogue(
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
    let sizing = catalogue(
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

/// An order placement preview on an emulated 0GUSDT market: notional floor 5, one-coin step.
fn emulated(amount: f64) -> Value {
    json!({"market_limits":{"tick_size":0.00001,"quantity_step":1.0,"min_quantity":1.0,"min_notional":5.0,
            "min_price":0.00001,"max_price":200.0,"contract_size":0.0},
        "balance_currency":"USDT","inverse":false,"initial_order_balance_amount":amount,
        "size_source":"command.balance_amount","core_emulator":true,"strategy_emulator":null,
        "strategy":null,"initial_order_quantity_estimate":amount / 0.058,"quantity_unit":"base_asset"})
}

/// The market's figures at one price, with a balance that covers a small order.
fn live(last_price: f64) -> Live {
    Live {
        min_lot_size: last_price.max(5.0),
        last_price,
        buying_power: 1000.0,
    }
}

/// The reported case: 6 USDT at 0.058 is 103.45 coins on paper, and the emulated core placed 129
/// for 7.482 USDT.
#[test]
fn a_small_emulated_order_states_the_quantity_the_core_places() {
    let warning = emulator_raise(ExchangeCode::FBinance, 0.058, &emulated(6.0), &live(0.058))
        .expect("the order is raised");
    assert_eq!(warning["status"], "will_be_raised");
    assert_eq!(warning["requested_balance_amount"], 6.0);
    assert_eq!(warning["expected_quantity"], 129.0);
    assert_eq!(warning["expected_balance_amount"], 7.482);
    assert_eq!(warning["expected_before_rounding"], false);
    let message = warning["message"].as_str().unwrap();
    assert!(
        message.starts_with(
            "Requested 6 USDT, expected 129 base-asset units for 7.482 USDT. This order is emulated"
        ),
        "{message}"
    );
}

/// The multiplier is the emulator's: a real order is left alone, whichever of the two emulator
/// switches is on raises it, and an order at the minimum already grows no further.
#[test]
fn only_an_emulated_order_below_the_minimum_is_raised() {
    let raised = |preview: &Value| {
        emulator_raise(ExchangeCode::FBinance, 0.058, preview, &live(0.058)).is_some()
    };
    let mut real = emulated(6.0);
    real["core_emulator"] = json!(false);
    assert!(!raised(&real));
    real["strategy_emulator"] = json!(false);
    assert!(!raised(&real));
    real["strategy_emulator"] = json!(true);
    assert!(raised(&real));
    assert!(!raised(&emulated(7.5)));
    assert!(!raised(&emulated(50.0)));
    // Raised to 7.5, then rounded down to 7.482: nothing grew.
    assert!(!raised(&emulated(7.49)));
}

/// Where the quantity cannot be known the raised amount is stated without one, and where rounding
/// or the balance can undo the increase no size is promised at all.
#[test]
fn an_uncertain_quantity_is_never_stated() {
    let amount_only = |exchange, preview: &Value, live: &Live, amount: f64| {
        let warning = emulator_raise(exchange, 0.058, preview, live).expect("raised");
        assert_eq!(warning["status"], "will_be_raised");
        assert!(warning["expected_quantity"].is_null(), "{warning}");
        assert_eq!(warning["expected_balance_amount"], amount);
        assert_eq!(warning["expected_before_rounding"], true);
    };
    // Another venue rounds differently.
    amount_only(ExchangeCode::FBybit, &emulated(6.0), &live(0.058), 7.5);
    // The minimum is the smallest quantity at the last price, not the fixed notional.
    amount_only(ExchangeCode::FBinance, &emulated(6.0), &live(8.0), 12.0);
    // A detecting strategy picks its own entry price; Manual keeps the requested one.
    let mut chosen = emulated(6.0);
    chosen["strategy"] = json!({"kind":StrategyKind::MOON_SHOT.ordinal()});
    amount_only(ExchangeCode::FBinance, &chosen, &live(0.058), 7.5);
    chosen["strategy"] = json!({"kind":StrategyKind::MANUAL.ordinal()});
    let manual = emulator_raise(ExchangeCode::FBinance, 0.058, &chosen, &live(0.058)).unwrap();
    assert_eq!(manual["expected_quantity"], 129.0);
}

/// An increase that rounding or the balance can undo is a possibility, not an expected size: one and
/// a half steps of an expensive coin become one step or two, and a short balance cuts the order.
#[test]
fn an_increase_that_can_be_undone_promises_no_size() {
    let possible = |price: f64, amount: f64, live: &Live, limits: &[(&str, f64)]| {
        let mut preview = emulated(amount);
        for (name, value) in limits {
            preview["market_limits"][*name] = json!(value);
        }
        let warning =
            emulator_raise(ExchangeCode::FBinance, price, &preview, live).expect("warned");
        assert_eq!(warning["status"], "can_be_raised", "{warning}");
        assert!(warning["expected_quantity"].is_null(), "{warning}");
        assert!(warning["expected_balance_amount"].is_null(), "{warning}");
        warning["emulator_minimum_balance_amount"].as_f64().unwrap()
    };
    let bitcoin = Live {
        min_lot_size: 80.0,
        last_price: 80_000.0,
        buying_power: 1000.0,
    };
    let steps = [("quantity_step", 0.001), ("min_quantity", 0.001)];
    assert_eq!(possible(80_000.0, 100.0, &bitcoin, &steps), 120.0);
    let poor = Live {
        buying_power: 7.0,
        ..live(0.058)
    };
    assert_eq!(possible(0.058, 6.0, &poor, &[]), 7.5);
}

/// 7.5 at 0.6 is 12.5 coins: the last bit of a float decides between 12 and 13, so neither is
/// stated.
#[test]
fn a_quantity_halfway_between_steps_is_not_stated() {
    let warning = emulator_raise(ExchangeCode::FBinance, 0.6, &emulated(6.0), &live(0.6)).unwrap();
    assert_eq!(warning["status"], "will_be_raised");
    assert!(warning["expected_quantity"].is_null());
    assert_eq!(warning["expected_balance_amount"], 7.5);
}

/// A minimum lot that has not arrived, or that the venue does not advertise, still warns, with no
/// figure in place of the unknown one.
#[test]
fn an_unknown_minimum_lot_warns_without_a_figure() {
    let unpriced = Live {
        min_lot_size: 0.0,
        last_price: 0.0,
        buying_power: 1000.0,
    };
    for (exchange, live) in [
        (ExchangeCode::FBinance, unpriced),
        (ExchangeCode::FHyper, live(0.058)),
    ] {
        let warning = emulator_raise(exchange, 0.058, &emulated(6.0), &live).expect("warned");
        assert_eq!(warning["status"], "can_be_raised");
        assert!(warning["expected_quantity"].is_null());
        assert!(warning["expected_balance_amount"].is_null());
    }
}

/// An inverse minimum is one contract in the settlement coin, and one and a half contracts are cut
/// to one: half a contract grows to it, a whole one stays. The market row's own lot value, a
/// contract count times a coin price, would raise every order there.
#[test]
fn an_inverse_order_grows_to_one_contract() {
    let raise = |amount: f64, price: f64| {
        let mut preview = emulated(amount);
        preview["inverse"] = json!(true);
        preview["balance_currency"] = json!("BTC");
        preview["quantity_unit"] = json!("contracts");
        // A strategy's own entry price changes nothing: it is one contract either way.
        preview["strategy"] = json!({"kind":StrategyKind::MOON_SHOT.ordinal()});
        preview["market_limits"]["contract_size"] = json!(100.0);
        let live = Live {
            min_lot_size: 80_000.0,
            last_price: 80_000.0,
            buying_power: 0.0,
        };
        emulator_raise(ExchangeCode::QBinance, price, &preview, &live)
    };
    let warning = raise(0.0005, 80_000.0).expect("raised");
    assert_eq!(warning["status"], "will_be_raised");
    assert_eq!(warning["expected_quantity"], 1.0);
    assert_eq!(warning["expected_balance_amount"], 0.00125);
    assert!(raise(0.00125, 80_000.0).is_none());
    assert!(raise(0.0015, 80_000.0).is_none());
    // Far above the market the same amount buys two contracts, if the balance allows it.
    assert_eq!(raise(0.0005, 120_000.0).unwrap()["status"], "can_be_raised");
}

/// Apply compares the preview with the core's present facts, so the warning, whose figures follow
/// the price, must be gone from it: left in, every apply after a price tick would be refused.
#[test]
fn the_warning_leads_the_preview_and_leaves_no_trace_in_the_compared_facts() {
    let facts = emulated(6.0);
    let shown = |last_price| {
        let warning = emulator_raise(ExchangeCode::FBinance, 0.058, &facts, &live(last_price));
        prepend(warning.expect("raised"), facts.clone())
    };
    let (mut before, mut after) = (shown(8.0), shown(8.1));
    assert_ne!(before, after, "the figures follow the price");
    // First in insertion order; second, after `action`, where the map sorts its keys.
    let place = before
        .as_object()
        .unwrap()
        .keys()
        .position(|key| key == AMOUNT_WARNING);
    assert!(place.is_some_and(|place| place <= 1), "{place:?}");
    assert_eq!(before["initial_order_balance_amount"], 6.0);
    drop_amount_warning(&mut before);
    drop_amount_warning(&mut after);
    assert_eq!(before, facts);
    assert_eq!(after, facts);
}
