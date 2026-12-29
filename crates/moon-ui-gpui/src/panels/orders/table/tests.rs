//! Static regressions for delayed Orders-table action authority.

// Named imports, never a glob: `table.rs` pulls in the GPUI prelude, whose own `test` attribute
// macro would shadow the standard one and blow the expansion recursion limit.
use super::{MoonTone, OrdCol, OrderStopKind, column_def, stop_look};

/// `orders/table.rs:column_def` must opt every substantive Orders column into header sorting.
///
/// Mutation: remove `.sortable(true)` from any descriptor, such as VStop. That header would stop
/// reacting to clicks while its neighbours still sort, and the matching assertion reddens.
#[test]
fn every_order_column_descriptor_is_sortable() {
    let _locale = crate::test_locale::force("en");
    for column in OrdCol::ALL {
        assert!(
            column_def(column).sortable,
            "Orders column {} must remain sortable",
            column.key()
        );
    }
}

/// All disabled stops share MoonBot's muted status convention; enabled stops stay positive.
///
/// Mutation: restore Danger for SL OFF. A disabled stop would again read as an error while
/// neighbouring disabled statuses remain neutral. Muting any ON would hide its active state.
///
/// Returns:
///     Nothing; every stop kind follows the same state-to-tone rule.
#[test]
fn all_stop_statuses_use_muted_off_and_positive_on() {
    for kind in [
        OrderStopKind::StopLoss,
        OrderStopKind::Trailing,
        OrderStopKind::VStop,
    ] {
        assert_eq!(stop_look(kind, false), ("OFF", MoonTone::Muted));
        assert_eq!(stop_look(kind, true), ("ON", MoonTone::Positive));
    }
}

/// `table.rs:flag_toggle_cell` must authorize its captured core inside the Backend update before
/// sending the stop command, and must not publish an optimistic overlay when authority is stale.
///
/// Mutation: insert the overlay before validation or send `set_order_stop` before the guard. Auto
/// could display or submit a stop change for core 7 after the group switched to core 9.
///
/// Returns:
///     Nothing; authority must precede both the command and optimistic UI state.
#[test]
fn stop_toggle_authorizes_before_command_and_optimistic_overlay() {
    let source = include_str!("../table.rs");
    let callback = source
        .split_once("fn flag_toggle_cell(")
        .expect("Orders stop-toggle cell must exist")
        .1;
    let backend_update = callback
        .find("this.backend.update(cx, |b, _|")
        .expect("stop dispatch must use one Backend update");
    let authority = callback
        .find("b.workspace_action_allows_core(Some(&group), core)")
        .expect("stop dispatch must validate current group authority");
    let command = callback
        .find("b.session.set_order_stop(")
        .expect("stop command must remain reachable");
    let overlay = callback
        .find("this.stop_overlay.insert(")
        .expect("authorized stop dispatch must retain its optimistic overlay");

    assert!(backend_update < authority && authority < command && command < overlay);
}

/// Orders must leave Auto selection to the Shell rail and revalidate chart/strategy navigation.
///
/// Mutation: restore the Core-cell Auto writer, call `open_on_main`, or omit the group argument to
/// `open_goto`. A retained row could then select or reveal its old core after a rail switch.
#[test]
fn row_shortcuts_preserve_rail_authority_at_dispatch() {
    let table = include_str!("../table.rs");
    let panel = include_str!("../mod.rs");

    assert!(!panel.contains("select_auto_workspace_core"));
    assert!(table.contains("b.open_on_main_if_authorized("));
    assert!(table.contains("Some(&group)"));
    assert!(table.contains("Some(workspace_group),"));
}

/// Equal expansion of a tiny Core base clips long labels beside half-empty price columns.
#[gpui::test]
fn dock_orders_core_fits_a_full_name(cx: &mut gpui::TestAppContext) {
    use crate::controls::trigger_fit::probe;
    probe::at_width(
        cx,
        2131.0,
        |_, app| {
            crate::panels::common::tests::dock_table(
                OrdCol::ALL.into_iter().map(column_def).collect(),
                app,
            )
        },
        |frame| {
            let width = frame.bounds("moon-table-cell-0-0-content").size.width;
            let name = frame.measure(|app| {
                crate::design::mono_body_text_width(
                    app,
                    "CORE_A / SYNTHETIC GROUP / UNIT_01",
                    400.0,
                )
            });
            assert!(
                f32::from(width) >= name,
                "{width:?} < {name} at {}",
                frame.at
            );
            frame.assert_inside("moon-table-cell-0-15", "dock-table");
        },
    );
}

/// Dropping `common.rs:refit_on_resize` must fail: on a first start the Orders columns stay fitted
/// to the window's width while the tab is narrower, and the last ones stand past its edge.
#[gpui::test]
fn a_first_start_fits_the_columns_to_the_tab(cx: &mut gpui::TestAppContext) {
    let _locale = crate::test_locale::force("en");
    let columns = OrdCol::ALL.map(column_def).to_vec();
    crate::panels::common::tests::assert_first_start(
        cx,
        columns,
        &Default::default(),
        &[1_902.0, 1_552.0, 1_700.0],
    );
}

/// Spare space must follow the saved proportions without overwriting them on either resize.
#[gpui::test]
fn a_first_start_keeps_the_widths_set_by_hand(cx: &mut gpui::TestAppContext) {
    let _locale = crate::test_locale::force("en");
    let mut columns = OrdCol::ALL.map(column_def).to_vec();
    // Hide the dedicated filler so every saved column shares the extra space.
    columns.pop();
    let set = columns
        .iter()
        .enumerate()
        .map(|(ix, column)| (column.key.to_string(), 60.0 + ix as f32))
        .collect();
    crate::panels::common::tests::assert_first_start(
        cx,
        columns,
        &set,
        // The middle tab is narrower than the saved total, still above every Fit floor.
        &[1_902.0, 900.0, 1_700.0],
    );
}
