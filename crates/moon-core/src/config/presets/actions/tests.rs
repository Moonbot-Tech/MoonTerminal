//! Button identities follow the editable key vocabulary without carrying bindings.

use super::*;
use std::collections::HashSet;

/// Every usable key and window must travel under one stable name and round-trip independently.
#[test]
fn the_catalogue_round_trips_every_offered_slot_exactly_once() {
    let offered = ButtonAction::all().collect::<Vec<_>>();
    let unique = offered.iter().copied().collect::<HashSet<_>>();
    assert_eq!(unique.len(), offered.len());
    assert_eq!(offered.len(), 39);
    assert_eq!(offered[0], ButtonAction::Key(KeySlot::CancelBuy));
    assert_eq!(offered[11], ButtonAction::Key(KeySlot::OrderSize(0)));
    assert_eq!(offered[17], ButtonAction::Key(KeySlot::SellPreset(0)));
    assert_eq!(offered[23], ButtonAction::Key(KeySlot::SwitchCharts));
    assert_eq!(offered[30], ButtonAction::Key(KeySlot::ShiftBuyUp));
    assert_eq!(offered[34], ButtonAction::Window(WindowAction::Strategies));
    for slot in KeySlot::all() {
        let expected = !matches!(
            slot,
            KeySlot::ManualStrategy(_)
                | KeySlot::ReportProblem
                | KeySlot::ToggleLive
                | KeySlot::CenterChart
                | KeySlot::SuperZoomIn
                | KeySlot::SuperZoomOut
                | KeySlot::DrawHline
                | KeySlot::DrawHorizontalRay
                | KeySlot::DrawSegment
                | KeySlot::DrawTriangle
                | KeySlot::DrawChannel
                | KeySlot::FigDelete
                | KeySlot::FigAlert
                | KeySlot::FigUndo
                | KeySlot::ImmuneAll
                | KeySlot::ImmuneClear
        );
        assert_eq!(unique.contains(&ButtonAction::Key(slot)), expected);
        let wire = serde_json::json!({"key": slot.name()});
        assert_eq!(
            serde_json::from_value::<ButtonAction>(wire).is_ok(),
            expected
        );
        assert_eq!(
            serde_json::to_string(&ButtonAction::Key(slot)).is_ok(),
            expected
        );
    }
    for action in offered {
        let wire = serde_json::to_string(&action).unwrap();
        assert_eq!(serde_json::from_str::<ButtonAction>(&wire).unwrap(), action);
    }
}

/// A corrupt slot must never fall back to another trading action.
#[test]
fn invalid_actions_are_neither_saved_nor_accepted() {
    for slot in [
        KeySlot::ManualStrategy(0),
        KeySlot::OrderSize(6),
        KeySlot::SellPreset(6),
    ] {
        assert!(serde_json::to_string(&ButtonAction::Key(slot)).is_err());
    }
    for text in [
        r#"{"key":"order_size.6"}"#,
        r#"{"key":"sell_preset.06"}"#,
        r#"{"key":"panic_sell.0"}"#,
        r#"{"key":"unknown"}"#,
        r#"{"window":"unknown"}"#,
    ] {
        assert!(
            serde_json::from_str::<ButtonAction>(text).is_err(),
            "{text}"
        );
    }
}
