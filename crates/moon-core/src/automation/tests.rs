use super::{Action, preview_matches};
use serde_json::{Value, json};

#[test]
fn close_checks_both_remaining_legs_not_price_or_other_orders() {
    let action = Action::PositionClose {
        market: "TEST".into(),
        aggressive_limit: false,
    };
    let reviewed = json!({"before":{"position":{"direction":"Long","size":2,"long":{"size":3},"short":{"size":1},"entry":10},"orders":[1],"core_emulator":true}});
    let mut current = reviewed.clone();
    current["before"]["position"]["entry"] = json!(10.1);
    current["before"]["orders"] = json!([]);
    assert!(preview_matches(&action, &reviewed, &current));
    for field in [
        "/before/position/direction",
        "/before/position/size",
        "/before/position/long/size",
        "/before/position/short/size",
        "/before/core_emulator",
    ] {
        let mut changed = current.clone();
        *changed.pointer_mut(field).unwrap() = Value::Null;
        assert!(!preview_matches(&action, &reviewed, &changed));
    }
}

#[test]
fn start_keeps_checked_membership_while_stop_needs_no_runtime_state() {
    let start = Action::Trading { running: true };
    let stop = Action::Trading { running: false };
    let mut reviewed = json!({"before":{"strategies_running":false},"start_membership":{"checked_ids":["3"],"pending_edit_ids":["3"]}});
    let mut current = reviewed.clone();
    current["start_membership"]["pending_edit_ids"] = json!([]);
    assert!(preview_matches(&start, &reviewed, &current));
    current["before"]["strategies_running"] = json!(true);
    assert!(!preview_matches(&start, &reviewed, &current));
    assert!(preview_matches(&stop, &reviewed, &current));
    current["before"]["strategies_running"] = json!(false);
    current["start_membership"]["checked_ids"] = json!([]);
    assert!(!preview_matches(&start, &reviewed, &current));
    current["start_membership"]["checked_ids"] = Value::Null;
    reviewed["start_membership"]["checked_ids"] = Value::Null;
    assert!(!preview_matches(&start, &reviewed, &current));
    assert!(preview_matches(&start, &reviewed, &reviewed));
}

#[test]
fn cancel_and_panic_follow_the_same_order_phase_but_a_move_keeps_its_price_check() {
    let reviewed = json!({"before":{"uid":"9","local_incarnation":"7","status":"SellSet","target_sell_price":10}});
    let mut current = reviewed.clone();
    current["before"]["target_sell_price"] = json!(11);
    for action in [
        Action::OrderCancel { uid: 9 },
        Action::PanicSell {
            uid: 9,
            enabled: true,
        },
    ] {
        assert!(preview_matches(&action, &reviewed, &current));
        for (field, new) in [
            ("uid", "10"),
            ("local_incarnation", "8"),
            ("status", "BuySet"),
        ] {
            let mut changed = current.clone();
            changed["before"][field] = json!(new);
            assert!(!preview_matches(&action, &reviewed, &changed));
        }
    }
    assert!(!preview_matches(
        &Action::OrderMove {
            uid: 9,
            price: 12.0
        },
        &reviewed,
        &current
    ));
}

#[test]
fn a_new_order_still_requires_the_complete_preview() {
    let action = Action::OrderPlace {
        market: "TEST".into(),
        price: 10.0,
        short: false,
        balance_amount: 100.0,
        strategy_id: None,
        use_market_stop: false,
        planned_sell_price: None,
    };
    let reviewed = json!({"action":action,"core_emulator":true});
    let mut current = reviewed.clone();
    current["core_emulator"] = json!(false);
    assert!(!preview_matches(&action, &reviewed, &current));
}
