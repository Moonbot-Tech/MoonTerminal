//! Navigation and source names must survive history travel and reopening.

use super::*;
use crate::shell::editor::key_hook_with_layout;
use moon_core::config::presets::{PresetName, sections::blocks::BlockSettings};

/// Use a fixed keyboard layout so the test cannot depend on the desktop's active input language.
#[test]
fn russian_shortcuts_undo_and_redo_with_both_bindings() {
    run(
        concat!(
            module_path!(),
            "::russian_shortcuts_undo_and_redo_with_both_bindings"
        ),
        |t| {
            let ed = attach(t, PresetMode::Manual, copies::row(&["Orders"]));
            ed.update(&mut t.cx, |e, cx| {
                e.apply(EditOp::Remove("Orders".into()), cx)
            })
            .unwrap();
            t.settle();
            let hook = key_hook_with_layout(&ed, |key| match key {
                "я" => Some("z".into()),
                "н" => Some("y".into()),
                _ => None,
            });
            let mut v = view(t);
            for (key, shift, present) in [
                ("я", false, true),
                ("н", false, false),
                ("я", false, true),
                ("я", true, false),
            ] {
                let event = gpui::KeystrokeEvent {
                    keystroke: gpui::Keystroke {
                        key: key.into(),
                        modifiers: Modifiers {
                            shift,
                            ..Modifiers::secondary_key()
                        },
                        key_char: None,
                    },
                    action: None,
                    context_stack: Vec::new(),
                    is_held: false,
                };
                assert!(!v.update(|w, cx| hook(&event, w, cx)));
                t.settle();
                assert_eq!(v.debug_bounds("editor-block-Orders").is_some(), present);
            }
        },
    );
}

/// Redo must replay the removed tab even after navigation to a different chart.
#[test]
fn chart_navigation_after_undo_keeps_redo() {
    run(
        concat!(module_path!(), "::chart_navigation_after_undo_keeps_redo"),
        |t| {
            let ed = with_entries(
                t,
                PresetMode::Manual,
                copies::row(&["ChartTabs"]),
                Sections::from([("chart_tabs".into(), json!(["main", "add", "custom"]))]),
            );
            let mut v = view(t);
            click(&mut v, "editor-chart-close-ChartTabs-2");
            t.settle();
            click(&mut v, "editor-undo");
            t.settle();
            assert!(ed.read_with(&t.cx, |e, _| e.record.draft.can_redo()));
            click(&mut v, "editor-chart-tab-ChartTabs-1");
            t.settle();
            ed.read_with(&t.cx, |e, _| {
                let draft = &e.record.draft;
                let Some(BlockSettings::Chart(chart)) =
                    &draft.view().blocks.entries["ChartTabs"].settings
                else {
                    panic!()
                };
                assert_eq!(chart.shown.as_ref(), Some(&chart.tabs[1].id));
                assert!(draft.can_redo());
                assert!(!draft.can_undo() && !draft.is_changed());
                let mut resumed: Draft = serde_json::from_value(json!(draft)).unwrap();
                assert!(resumed.redo());
                assert!(resumed.is_changed() && !resumed.can_redo());
            });
            click(&mut v, "editor-redo");
            t.settle();
            assert!(v.debug_bounds("editor-chart-tab-ChartTabs-2").is_none());
            assert!(ed.read_with(&t.cx, |e, _| e.record.draft.is_changed()
                && !e.record.draft.can_redo()));
        },
    );
}

/// A resumed rename must be visible even when the draft content still equals its source.
#[test]
fn resumed_rename_shows_the_chip_until_the_source_name_is_restored() {
    run(
        concat!(
            module_path!(),
            "::resumed_rename_shows_the_chip_until_the_source_name_is_restored"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let preset = Preset {
                id: "user.test".into(),
                name: PresetName::Text("Original".into()),
                description: Default::default(),
                mode,
                sections: Sections::from([("manual_dock".into(), json!(copies::row(&["Orders"])))]),
            };
            let record = DraftRecord {
                definition_hash: String::new(),
                import_widened: false,
                draft: Draft::open(preset, &[], 41, Default::default(), Default::default())
                    .unwrap(),
            };
            let ed = mount_record(t, mode, "Renamed".into(), record);
            let mut v = view(t);
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.is_changed()));
            rect(&mut v, "editor-chip");
            ed.update(&mut t.cx, |e, cx| {
                // Reset restores the label even if replacing the content is a no-op.
                e.name = "Original".into();
                let original = e.record.draft.start().clone();
                let _ = e.apply(EditOp::Replace(original), cx);
                cx.notify();
            });
            t.settle();
            assert!(v.debug_bounds("editor-chip").is_none());
        },
    );
}
