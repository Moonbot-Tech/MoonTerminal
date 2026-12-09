use super::*;

#[test]
fn start_delta_requires_membership_and_keeps_orders_unknown() {
    let run = |members, engine, current| {
        membership(Some([3, 10].into()), [21].into(), members, engine, current)
    };
    let result = run(Some(&[3, 20]), Some(true), true);
    assert_eq!(result["checked_ids"], json!(["3", "10"]));
    assert_eq!(result["expected_enter_ids"], json!(["10"]));
    assert_eq!(result["expected_leave_ids"], json!(["20"]));
    assert!(result["orders"].is_null());
    assert_eq!(
        run(Some(&[10, 3]), Some(true), true)["expected_enter_ids"],
        json!([])
    );
    assert_eq!(run(None, Some(false), true)["active_ids"], json!([]));
    let saved_unknown = membership(None, BTreeSet::new(), Some(&[3]), Some(true), true);
    assert_eq!(saved_unknown["active_ids"], json!(["3"]));
    assert!(saved_unknown["checked_ids"].is_null());
    assert!(saved_unknown["expected_leave_ids"].is_null());
    assert!(run(None, Some(true), true)["expected_leave_ids"].is_null());
    assert!(run(Some(&[3, 10]), Some(true), false)["expected_enter_ids"].is_null());
}

#[test]
fn omitted_zero_and_false_are_distinct_from_observed_false() {
    use moonproto::{FieldValue, StrategyFields, StrategyKind, StrategySnapshot};
    let mut fields = StrategyFields::new();
    fields.insert("IgnoreSession", FieldValue::Bool(false));
    fields.insert("OrdersCount", FieldValue::Int64(2));
    let actual = StrategySnapshot::new(1, 7, 42, true, StrategyKind::WATCHER, "", fields);
    let request = json!({"attributes":{"checked":true},"fields":{"AutoBuy":false,"OrderSize":0.0,"IgnoreSession":false}});
    let found = compare(&request, &actual, None);
    assert_eq!(
        found["fields"]["omitted_unverified"]["names"],
        json!(["AutoBuy", "OrderSize"])
    );
    assert_eq!(
        found["fields"]["observed_equal"]["names"],
        json!(["IgnoreSession"])
    );
    assert_eq!(found["attributes"]["checked"]["status"], "equal");
    assert_eq!(found["requested_state_observed"], false);
    assert!(found["effective"].is_null());
    assert_eq!(
        observed_values(&request, &actual)["values"],
        json!({"IgnoreSession":false})
    );
    let different = json!({"fields":{"OrdersCount":"3"}});
    assert_eq!(
        compare(&different, &actual, None)["fields"]["observed_different"]["names"],
        json!(["OrdersCount"])
    );
    assert_eq!(
        observed_values(&different, &actual)["values"]["OrdersCount"],
        "2"
    );
    assert_eq!(
        compare(&json!({"attributes":{"checked":true}}), &actual, None)["requested_state_observed"],
        true
    );
}
