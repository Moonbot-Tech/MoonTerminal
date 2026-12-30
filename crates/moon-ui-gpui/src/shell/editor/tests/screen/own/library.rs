//! Keyboard, scrolling and measurements in the library and button inspector.

use super::*;

/// A command in the library always creates a placement. It never submits that command.
#[test]
fn keyboard_places_new_and_linked_cards_inside_the_editor_lock() {
    run(
        concat!(
            module_path!(),
            "::keyboard_places_new_and_linked_cards_inside_the_editor_lock"
        ),
        |t| {
            let mut v = view(t);
            let id = t.backend.update(&mut t.cx, |b, _| {
                std::sync::Arc::make_mut(&mut b.presets.library)
                    .add(OwnBlock::Button(Button {
                        action: Some(ButtonAction::Key(KeySlot::NewLong)),
                        ..Default::default()
                    }))
                    .unwrap()
            });
            let ed = attach(t, PresetMode::Manual, copies::row(&[]));
            take_sent_core_commands();
            v.simulate_keystrokes("tab");
            t.settle();
            inside(
                rect(&mut v, "editor-page"),
                rect(&mut v, "editor-card-Tile"),
            );
            v.simulate_keystrokes("enter");
            t.settle();
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.selected.clone()).as_deref(),
                Some("Tile")
            );
            press(&mut v, "editor-back");
            t.settle();
            // The new Tile is the last provisional card. The saved button precedes it.
            v.simulate_keystrokes("shift-tab");
            t.settle();
            v.simulate_keystrokes("shift-tab");
            t.settle();
            inside(
                rect(&mut v, "editor-page"),
                rect(&mut v, "editor-own-card-0"),
            );
            v.simulate_keystrokes("enter");
            t.settle();
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.selected.clone()).as_deref(),
                Some("Button")
            );
            assert_eq!(placed(t, &ed, "Button").0, id);
            assert!(take_sent_core_commands().is_empty());
        },
    );
}

/// At high zoom a row of eight capital letters must clear the hover cross even on an
/// iconless card. The next card has independent cached lines and selectors.
#[test]
fn wrapped_labels_clear_the_delete_control_and_keep_separate_rows() {
    run(
        concat!(
            module_path!(),
            "::wrapped_labels_clear_the_delete_control_and_keep_separate_rows"
        ),
        |t| {
            let mut v = view(t);
            minimum(t, &mut v);
            t.backend.update(&mut t.cx, |b, _| {
                for length in [24, 32] {
                    std::sync::Arc::make_mut(&mut b.presets.library)
                        .add(OwnBlock::Button(Button {
                            label: Some("W".repeat(length)),
                            action: Some(ButtonAction::Window(WindowAction::Analytics)),
                            ..Default::default()
                        }))
                        .unwrap();
                }
            });
            let _ed = attach(t, PresetMode::Manual, copies::row(&[]));
            pair(&mut v, "editor-own-card-0", "editor-own-card-1");
            for (root, cross, row) in [
                (
                    "editor-own-card-0",
                    "editor-own-delete-0",
                    "own-button-lines-0-0",
                ),
                (
                    "editor-own-card-1",
                    "editor-own-delete-1",
                    "own-button-lines-1-0",
                ),
            ] {
                let at = rect(&mut v, root).center() * 2.;
                v.simulate_mouse_move(at, None, Modifiers::none());
                v.simulate_frame();
                let text = rect(&mut v, row);
                inside(rect(&mut v, root), text);
                assert!(text.intersect(&rect(&mut v, cross)).is_empty());
            }
        },
    );
}

/// Three equally sized custom cards fit at maximum pane width, just like built-ins.
#[test]
fn wide_library_uses_the_same_three_columns_for_all_cards() {
    run(
        concat!(
            module_path!(),
            "::wide_library_uses_the_same_three_columns_for_all_cards"
        ),
        |t| {
            let mut v = view(t);
            t.backend.update(&mut t.cx, |b, _| {
                b.layout.editor_pane_width = Some(480.);
                for _ in 0..4 {
                    std::sync::Arc::make_mut(&mut b.presets.library)
                        .add(OwnBlock::Tile(Tile::default()))
                        .unwrap();
                }
            });
            let _ed = attach(t, PresetMode::Manual, copies::row(&[]));
            let built_in = rect(&mut v, "editor-card-Orders");
            let row = [
                "editor-card-Tile",
                "editor-card-Button",
                "editor-own-card-0",
            ]
            .map(|id| rect(&mut v, id));
            for card in row {
                assert_eq!(card.top(), row[0].top());
                assert!((card.size.width - built_in.size.width).abs() <= px(1.));
            }
            assert!(row[0].right() < row[1].left() && row[1].right() < row[2].left());
            assert_eq!(rect(&mut v, "editor-own-card-1").left(), row[0].left());
        },
    );
}

/// All 39 actions remain reachable while the caption stays below a compact menu.
#[test]
fn action_menu_scrolls_independently_of_the_caption_and_swatches() {
    run(
        concat!(
            module_path!(),
            "::action_menu_scrolls_independently_of_the_caption_and_swatches"
        ),
        |t| {
            let mut v = view(t);
            let _ed = attach(t, PresetMode::Manual, copies::row(&[]));
            press(&mut v, "editor-card-Button");
            t.settle();
            let page = rect(&mut v, "editor-page");
            let first = rect(&mut v, "editor-action-0");
            let caption = rect(&mut v, "editor-field-own-caption");
            assert!(caption.top() - first.top() < px(380.));
            let list = rect(&mut v, "editor-actions");
            assert!(list.size.height <= px(310.));
            action_row(&mut v, page, "editor-action-38");
            assert_eq!(caption, rect(&mut v, "editor-field-own-caption"));
            assert!(v.debug_bounds("editor-swatch-4").is_some());
        },
    );
}

/// The button preview, selected action and open list must show the same split count.
#[test]
fn split_choice_and_caption_follow_the_settings_preview() {
    run(
        concat!(
            module_path!(),
            "::split_choice_and_caption_follow_the_settings_preview"
        ),
        |t| {
            let mut v = view(t);
            t.backend.update(&mut t.cx, |b, _| {
                b.config.hotkeys.split_parts = 2;
                let mut preview = b.config.clone();
                preview.hotkeys.split_parts = 8;
                b.preview = Some(preview);
            });
            let _ed = attach(t, PresetMode::Manual, copies::row(&[]));
            press(&mut v, "editor-card-Button");
            t.settle();
            assert!(v.debug_bounds("editor-choice-Split Order X (8)").is_some());
            press(&mut v, "editor-action-9");
            t.settle();
            assert!(v.debug_bounds("editor-command-Split Order X (8)").is_some());
        },
    );
}
