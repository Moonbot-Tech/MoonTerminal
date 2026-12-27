//! Dispatch-authority regressions for the active-order editor.

use super::submit::order_edit_core_is_authorized;
use super::{fmt_edit, parse_num};

/// Changing fixed precision or removing the empty-value guard changes the editor's seeded text.
#[test]
fn numeric_editor_preserves_seed_text_and_decimal_comma() {
    for value in [0.0, f64::NAN, f64::INFINITY] {
        assert_eq!(fmt_edit(value), "");
    }
    for (value, expected) in [(1.23, "1.23"), (-0.5, "-0.5"), (123456.0, "123456")] {
        assert_eq!(fmt_edit(value), expected);
    }
    assert_eq!(parse_num("1,5"), Some(1.5));
    assert!(parse_num("nan").expect("accepted numeric syntax").is_nan());
}

/// `submit.rs:order_edit_core_is_authorized` must require the captured core only while Auto owns
/// the originating group; Classic and global/chart authority keep their prior behavior.
///
/// Mutation: accept any nonempty Auto scope. An editor opened on core 7 could then submit after the
/// workspace moves to core 9.
#[test]
fn auto_order_editor_requires_its_origin_core_to_remain_effective() {
    assert!(order_edit_core_is_authorized(true, &[7], 7));
    assert!(!order_edit_core_is_authorized(true, &[9], 7));
    assert!(!order_edit_core_is_authorized(true, &[], 7));
    assert!(order_edit_core_is_authorized(false, &[9], 7));
    assert!(order_edit_core_is_authorized(false, &[], 7));
}

/// `submit.rs:apply` must validate Auto authority inside the Backend update before its first command.
///
/// Mutation: move validation between `move_order` and `update_order_stops`. A changed price would
/// be queued before stale scope rejects the stop form, creating a partial user action. Or drop the
/// phase check: the dialog would close as if a price typed for an entry had moved its take.
#[test]
fn order_editor_revalidates_before_the_first_command() {
    let source = include_str!("submit.rs");
    let apply = source
        .split_once("pub(super) fn apply(")
        .expect("order-edit submit entry point must exist")
        .1;
    let backend_update = apply
        .find("backend.update(cx")
        .expect("commands must share one Backend update");
    let validation = apply
        .find("order_edit_core_is_authorized(")
        .expect("Auto membership must be revalidated");
    let same_leg = apply
        .find("row.status == status")
        .expect("the price must be refused once the order left the edited leg");
    let move_order = apply
        .find("b.session.move_order(core, order, price)")
        .expect("price move command must remain reachable");
    let update_stops = apply
        .find("b.session.update_order_stops(")
        .expect("stop update command must remain reachable");

    assert!(backend_update < validation && validation < same_leg);
    assert!(same_leg < move_order && move_order < update_stops);
}

/// Every order-editor constructor must retain its originating group authority.
///
/// Mutation: pass `None` from Orders or ChartLine. The wiring check reddens before Auto can let a
/// stale order edit escape the rail-selected core.
///
/// Returns:
///     Nothing; group and chart callers must retain their distinct authority wiring.
#[test]
fn order_editor_callers_preserve_group_and_chart_authority() {
    let compact =
        |source: &str| -> String { source.chars().filter(|ch| !ch.is_whitespace()).collect() };
    let orders = compact(include_str!("../orders/table.rs"));
    let menu = compact(include_str!("../../controls/coin_menu/own.rs"));
    let chart = compact(include_str!("../chart/trade.rs"));

    assert!(orders.contains("workspace_group:Some(workspace_group)"));
    assert!(orders.contains("open_order_edit(backend,Some(group),core,uid,window,app)"));
    assert!(menu.contains(
        "open_order_edit(backend_e.clone(),workspace_group.clone(),core,uid,window,app,)"
    ));
    assert!(menu.contains(
        "backend_e.update(app,|b,_|{workspace_action_allows_cores(b,workspace_group.as_deref(),&[core])})"
    ));
    assert!(chart.contains("workspace_group:self.workspace_group.clone()"));
}

/// A sign or decimal separator must never turn a trailing percentage into a price or clear Fixed.
#[test]
fn trailing_percentage_round_trips_and_rejects_invalid_edits() {
    use super::submit::trailing_edit;
    crate::test_locale::warm();
    for input in ["-3.25", "3,25%", " 3.25 % "] {
        let edit = trailing_edit(false, None, true, true, input)
            .unwrap()
            .unwrap();
        assert!(edit.on && edit.fixed);
        assert_eq!(edit.level, -3.25);
        assert_eq!(
            trailing_edit(true, Some(-3.25), true, true, input).unwrap(),
            None
        );
    }
    for pct in [95.0_f64, 0.0, -3.123456789] {
        let restored = trailing_edit(false, Some(pct), true, true, &pct.to_string())
            .unwrap()
            .unwrap();
        assert!(restored.fixed && restored.on);
        assert_eq!(restored.level, pct);
        assert_eq!(
            trailing_edit(true, Some(pct), true, true, &pct.to_string()).unwrap(),
            None
        );
    }
    for input in ["", "0", "nan", "inf", "-inf", "bad"] {
        assert!(trailing_edit(false, None, true, true, input).is_err());
        let global = trailing_edit(true, Some(-3.0), true, false, input)
            .unwrap()
            .unwrap();
        assert!(global.on && !global.fixed);
    }
}
