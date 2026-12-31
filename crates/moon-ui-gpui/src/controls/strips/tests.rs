//! Regression coverage for preset-strip wheel gating and handler wiring.

// NOT `use super::*`: the glob would pull in the `gpui::test` macro, and `#[test]` would
// expand into itself (recursion limit).
use super::{
    SellClickAction, SizeClickAction, sell_click_action, size_click_action, size_labels,
    wheel_step_dir,
};
use gpui::{Modifiers, Point, ScrollDelta};
use moon_app::manual_trading::apply_group_exit_edit;
use moon_core::config::GroupExitSettings;

/// A single configured size can use its second cell only for a grant or a real selection.
/// With more buttons the whole prefix is available, even if the input is on another slot.
#[test]
fn size_tail_keeps_the_resting_prefix_and_never_renumbers_an_editor() {
    for count in 1..=6 {
        for selected in 0..6_usize {
            for editing in std::iter::once(None).chain((0..6).map(Some)) {
                for grant in [None, Some(1), Some(4), Some(5)] {
                    let slots = crate::backend::bars::TradeSlots {
                        first_size_button: grant,
                        ..crate::backend::bars::TradeSlots::ALL
                    };
                    let focus = super::SizeFocus::new(selected, editing, slots);
                    let mut visible = (0..count).collect::<Vec<_>>();
                    if count == 1
                        && let Some(slot) = grant
                    {
                        visible.push(slot);
                    }
                    let last = visible.len() - 1;
                    if selected >= last {
                        visible[last] = selected;
                    }
                    if let Some(slot) = editing
                        && slot >= last
                    {
                        visible[last] = slot;
                    }
                    assert_eq!(
                        focus.last_slot(count),
                        visible[last],
                        "count={count} selected={selected} editing={editing:?} grant={grant:?}"
                    );
                }
            }
        }
    }
}

/// Build a vertical line-based scroll delta for wheel-gate tests.
///
/// Args:
///     y: Signed vertical line delta.
///
/// Returns:
///     A vertical `ScrollDelta`.
fn lines(y: f32) -> ScrollDelta {
    ScrollDelta::Lines(Point { x: 0.0, y })
}

/// Build modifiers containing only Ctrl.
///
/// Returns:
///     Ctrl-only modifiers.
fn ctrl() -> Modifiers {
    Modifiers {
        control: true,
        ..Modifiers::default()
    }
}

/// `strips.rs:wheel_step_dir` must reject an unmodified wheel gesture.
///
/// Removing the modifier gate would let ordinary toolbar scrolling silently rewrite an order size
/// or sell percentage.
#[test]
fn bare_wheel_never_changes_a_preset() {
    assert_eq!(wheel_step_dir(Modifiers::default(), lines(1.0)), None);
    assert_eq!(wheel_step_dir(Modifiers::default(), lines(-1.0)), None);
}

/// `strips.rs:wheel_step_dir` must preserve both Ctrl-wheel directions.
///
/// Reversing the Y comparison or rejecting Ctrl-modified input changes a trading value in the
/// wrong direction or leaves it unchanged.
#[test]
fn ctrl_wheel_reports_direction() {
    assert_eq!(wheel_step_dir(ctrl(), lines(1.0)), Some(true));
    assert_eq!(wheel_step_dir(ctrl(), lines(-1.0)), Some(false));
}

/// `strips.rs:wheel_step_dir` must reject a horizontal trackpad gesture.
///
/// Treating zero Y as a downward step would shrink a trading parameter during sideways scrolling.
#[test]
fn horizontal_gesture_is_not_a_downward_step() {
    assert_eq!(wheel_step_dir(ctrl(), lines(0.0)), None);
}

/// `strips.rs:size_click_action` must preserve selection and double-click editing with the native
/// clicked index. Reversing or collapsing the click-count branch selects a preset when the user
/// requested its inline editor.
#[test]
fn order_size_clicks_preserve_selection_and_edit_semantics() {
    assert_eq!(size_click_action(4, 1), SizeClickAction::Select(4));
    assert_eq!(size_click_action(2, 2), SizeClickAction::Edit(2));
    assert_eq!(size_click_action(5, 3), SizeClickAction::Edit(5));
}

/// `strips.rs:sell_click_action` must distinguish fixed-slot selection, active-slot restoration,
/// and double-click editing. Treating the selected slot as zero-based or evaluating it before the
/// double-click branch changes the live take-profit mode instead of opening the editor.
#[test]
fn fixed_sell_clicks_preserve_slot_and_edit_semantics() {
    assert_eq!(
        sell_click_action(3, Some(1), 1),
        SellClickAction::SelectFixed(4)
    );
    assert_eq!(
        sell_click_action(3, Some(4), 1),
        SellClickAction::EngageMain
    );
    assert_eq!(sell_click_action(3, Some(4), 2), SellClickAction::Edit(3));
}

/// A double click on an S button must leave that button engaged, whatever was engaged before it.
///
/// GPUI reports the gesture as two clicks, and the first one on the engaged slot hands the sell
/// back to the main take profit. If the second click only opens the editor, editing the engaged S1
/// of a new install leaves the next order selling at the main take profit: 0 %, hidden in Lite.
#[test]
fn double_click_leaves_the_edited_sell_slot_engaged() {
    for before in [Some(1), Some(4), None] {
        let mut exit = GroupExitSettings {
            fixed_sell_slot: before,
            ..GroupExitSettings::newcomer()
        };
        for click_count in 1..=2 {
            let action = sell_click_action(0, exit.fixed_sell_slot, click_count);
            assert!(apply_group_exit_edit(&mut exit, action.exit_edit()));
        }
        assert_eq!(exit.fixed_sell_slot, Some(1), "engaged before: {before:?}");
        assert_eq!(exit.effective_take_profit_pct(), 1.0);
    }
}

/// The production preset-label path must compact large values without mutating its inputs.
///
/// Routing `size_labels` back through raw adaptive formatting makes the final two literal labels
/// fail while leaving the shared formatter's own tests green.
#[test]
fn order_size_labels_use_shared_compact_formatter() {
    let values = [50.0, 100.0, 250.0, 500.0, 10_000.0, 1_000_000.0];

    assert_eq!(
        size_labels(values),
        ["50", "100", "250", "500", "10 k", "1 m"].map(str::to_string)
    );
    assert_eq!(values, [50.0, 100.0, 250.0, 500.0, 10_000.0, 1_000_000.0]);
}

/// Both `strips.rs:size_strip` and `sell_strip` must route native MoonUI scroll callbacks through
/// the Ctrl gate.
///
/// Reading the raw delta in either callback would defeat the gate while leaving the pure helper
/// tests green.
#[test]
fn both_wheel_handlers_consult_the_gate_rather_than_the_raw_delta() {
    let source = include_str!("../strips.rs");
    let implementation = source.split("#[cfg(test)]").next().unwrap_or(source);

    assert_eq!(
        implementation
            .matches("wheel_step_dir(event.modifiers, event.delta)")
            .count(),
        2,
        "both preset strips must route native wheel events through wheel_step_dir"
    );
}

/// A detached active slot switches back to the main take profit, with no inline edit.
#[test]
fn the_detached_sell_hint_names_the_next_click_in_each_language() {
    for language in moon_core::config::Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        let select = super::sell_hint(5, false, false);
        let release = super::sell_hint(5, true, false);
        assert!(
            select.contains("S6") && release.contains("S6"),
            "{language:?}: {select} {release}"
        );
        assert!(
            release.contains("TP") && release.contains("Ctrl") && select.contains("Ctrl"),
            "{language:?}: {release}"
        );
        assert!(
            !select.contains("TP") && !release.contains("%{"),
            "{language:?}"
        );
        if language.code() == "en" {
            assert!(release.contains("main TP") && !select.contains("group window"));
        }
    }
}
