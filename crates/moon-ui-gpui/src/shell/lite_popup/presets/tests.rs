//! Cached rows and user feedback without a live trading backend.

use super::{Action, Picker, PresetRefusal, Problem, RowKey, restore_notice, rows};
use moon_core::config::presets::sections::lite::LiteSectionPayload;
use moon_core::config::presets::{
    BUILTIN_LITE, PresetId, PresetMode, PresetName, PresetState, Sections,
};

/// Layout invalidation must repaint once without swallowing a click on the visible row.
#[test]
fn picker_regression_click_survives_eviction_but_not_catalogue_changes() {
    let key = RowKey {
        revision: 7,
        mode: PresetMode::Manual,
        blocked: false,
    };
    let mut picker = Picker {
        cached: Some((key, Vec::new())),
        ..Default::default()
    };
    let click = Action::Select(PresetId::from(BUILTIN_LITE));
    assert!(picker.invalidate());
    assert!(!picker.invalidate());
    assert!(key.accepts(&click, PresetMode::Manual, 7));
    assert!(!key.accepts(&click, PresetMode::Manual, 8));
    assert!(!key.accepts(&click, PresetMode::Auto, 7));
}

/// Rebuild real rows on the same catalogue revision, including when reverting an edit.
#[test]
fn picker_regression_live_edits_replace_cached_rows() {
    crate::test_locale::warm();
    let group = "GROUP_A";
    let id = PresetId::from(BUILTIN_LITE);
    let mut state = PresetState::default();
    state.group_mut(group).active_manual = id.clone();
    let key = RowKey {
        revision: state.revision,
        mode: PresetMode::Manual,
        blocked: false,
    };
    let initial: LiteSectionPayload =
        serde_json::from_value(super::factory(key.mode, &id)["lite"].clone()).expect("lite");
    let mut toggle = initial.clone();
    toggle.cfg.on = !toggle.cfg.on;
    let mut sizes = initial.clone();
    sizes.cfg.set_size_buttons(5);
    let mut sells = initial.clone();
    sells.cfg.set_sell_buttons(1);
    let capture = |state: &PresetState| rows(state, group, key.mode, [800., 600.], &[]);
    let mut picker = Picker {
        cached: Some((key, capture(&state))),
        ..Default::default()
    };
    for edited in [toggle, sizes, sells] {
        for (next, expected) in [(&edited, true), (&initial, false)] {
            state.remember(
                group,
                &id,
                Sections::from([("lite".into(), serde_json::json!(next))]),
            );
            assert!(picker.invalidate());
            assert!(picker.rows_for(key).is_none());
            picker.cached = Some((key, capture(&state)));
            let active = picker
                .rows_for(key)
                .expect("refilled")
                .iter()
                .find(|r| r.active)
                .expect("active");
            assert_eq!(active.edited, expected);
        }
    }
}

/// A collision must be named even when reselection fails. Only an order guard suggests editing.
#[test]
fn picker_regression_notices_use_actual_outcomes() {
    let _locale = crate::test_locale::force("en");
    let original = PresetName::Text("Example".into());
    let renamed = PresetName::Text("Example 2".into());
    assert!(restore_notice(&original, &original, false).is_none());
    for failed in [false, true] {
        let text = restore_notice(&original, &renamed, failed).expect("rename notice");
        assert!(text.contains("Example 2"));
        assert_eq!(text.contains("unchanged"), failed);
    }
    for (reason, clue) in [
        (PresetRefusal::ReadOnly, "read-only"),
        (PresetRefusal::MissingGroup, "group"),
        (PresetRefusal::ModeChanged, "mode"),
        (PresetRefusal::OrderEdit, "order"),
    ] {
        let (title, details) = Problem::Unavailable(reason).message();
        assert!(
            !title.is_empty() && details.contains(clue),
            "{title}: {details}"
        );
        assert!(!details.contains('\n'));
    }
}
