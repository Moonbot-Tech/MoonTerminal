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

#[test]
fn agent_market_detect_cursor_reports_recreated_core_and_trimmed_ring() {
    let nonce = "00000000000000000000000000000001";
    let cursor = format!("{nonce}:7:3:20");
    assert_eq!(
        detect_page_start(Some(&cursor), nonce, 7, 3, Some(21), Some(27)).unwrap(),
        (20, false)
    );
    assert_eq!(
        detect_page_start(Some(&cursor), nonce, 7, 3, Some(25), Some(27)).unwrap(),
        (20, true)
    );
    assert_eq!(
        detect_page_start(Some(&cursor), nonce, 7, 4, Some(21), Some(27)).unwrap(),
        (0, true)
    );
    assert!(detect_page_start(Some(&cursor), nonce, 8, 3, Some(21), Some(27)).is_err());
    let mut store = crate::session::CoreStore::default();
    store.ensure(7);
    let first = store.core(7).unwrap().incarnation;
    store.ensure(7);
    assert_eq!(store.core(7).unwrap().incarnation, first);
    store.remove(7);
    store.ensure(7);
    assert_ne!(store.core(7).unwrap().incarnation, first);
}

/// Make a native fact pass through the same normalization as a received callback.
fn native_detect_row(message: String, station_core_key: Option<&str>) -> crate::feed::DetectRow {
    let event = moonproto::events::DetectEvent {
        market_name: "DOGEUSDT".into(),
        strategy_id: 9746177883120,
        kind_bits: 0,
        msg: message,
        is_short: true,
        watcher_row: None,
        alert_obj_uid: None,
    };
    let (native, msg) = crate::feed::NativeDetect::from_sdk(&event, station_core_key);
    crate::feed::DetectRow {
        native: Some(native),
        seq: 2,
        market: event.market_name,
        time_ms: 21.0,
        sound_alert: false,
        keep_alert_secs: 0,
        add_to_chart: 0,
        keep_in_chart_secs: 0,
        sound_name: None,
        is_alert: false,
        kind: moonproto::StrategyKind::CHART_WALL.ordinal(),
        is_short: event.is_short,
        msg,
        strat_name: "ChartWall fixture".into(),
    }
}

/// The same native fact resolves or exposes attribution depending on the strategy snapshot.
#[test]
fn native_chart_wall_event_is_linked_by_id_and_leaves_trigger_unverified() {
    let mut row = native_detect_row("synthetic ChartWall event".into(), Some(""));
    let mut unrelated = row.clone();
    unrelated.market = "ETHUSDT".into();
    let selected: Vec<_> = [&unrelated, &row]
        .into_iter()
        .filter(|row| detect_selected(row, Some("DOGEUSDT")))
        .filter_map(|row| native_detect_view(row, "test:79:1:2".into()))
        .collect();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0]["market"], "DOGEUSDT");
    let linked = native_detect_view(&row, "test:79:1:2".into()).unwrap();
    assert_eq!(linked["market"], "DOGEUSDT");
    assert_eq!(linked["strategy_id"], "9746177883120");
    assert_eq!(linked["chart_wall_attribution"], true);
    assert_eq!(linked["strategy_link"], "native_strategy_id");
    assert_eq!(linked["message"], "synthetic ChartWall event");
    assert_eq!(linked["message_truncated"], false);
    assert_eq!(linked["message_original_bytes"], 25);
    assert!(linked["trigger_execution"].is_null());
    row.strat_name.clear();
    let unresolved = native_detect_view(&row, "test:79:1:2".into()).unwrap();
    assert_eq!(unresolved["strategy_link"], "native_strategy_id");
    assert!(unresolved["chart_wall_attribution"].is_null());
}

/// A diagnostic tail past the old 200-character cap remains visible after redaction.
#[test]
fn station_detect_view_preserves_long_redacted_detail() {
    let prefix = "d".repeat(220);
    let incoming = format!("{prefix} 192.0.2.1:1234 fixture-core-key V2=1.2 Spike=3.4");
    let redacted = format!("{prefix} <addr> [core key] V2=1.2 Spike=3.4");
    let row = native_detect_row(incoming, Some("fixture-core-key"));
    let view = native_detect_view(&row, "test:79:1:2".into()).unwrap();
    assert_eq!(view["message"], redacted);
    assert_eq!(view["message_truncated"], false);
    assert_eq!(view["message_original_bytes"], redacted.len());
    assert_eq!(view["cursor"], "test:79:1:2");
}

/// The cap applies after redaction and never returns a partial UTF-8 scalar.
#[test]
fn station_detect_view_marks_oversized_multibyte_text() {
    let prefix = "é".repeat(511) + " ";
    let exact = prefix.clone() + "x";
    let row = native_detect_row(exact.clone(), Some(""));
    let view = native_detect_view(&row, "test:79:1:2".into()).unwrap();
    assert_eq!(view["message"], exact);
    assert_eq!(view["message_original_bytes"], 1024);
    assert_eq!(view["message_truncated"], false);

    let incoming = format!("{prefix}🚦 fixture-core-key");
    let row = native_detect_row(incoming, Some("fixture-core-key"));
    let view = native_detect_view(&row, "test:79:1:3".into()).unwrap();
    assert_eq!(view["message"], prefix);
    assert_eq!(view["message_original_bytes"], 1038);
    assert_eq!(view["message_truncated"], true);
}

/// Desktop charts still receive their existing character-bound copy.
#[test]
fn desktop_detect_text_keeps_its_character_limit() {
    let prefix = "é".repeat(200);
    let row = native_detect_row(prefix.clone() + " tail", None);
    assert_eq!(row.msg, prefix);
}
