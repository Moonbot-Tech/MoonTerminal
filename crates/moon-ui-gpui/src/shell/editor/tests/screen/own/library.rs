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
            // The shelf follows the cards. Reach the new provisional tile in display order,
            // then move backwards to the saved command immediately before it.
            for id in [
                "editor-card-Tile",
                "editor-card-Button",
                "editor-own-card-0",
                "editor-own-card-1",
            ] {
                v.simulate_keystrokes("tab");
                t.settle();
                inside(rect(&mut v, "editor-page"), rect(&mut v, id));
            }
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

/// Measure the caption boxes themselves, then click beyond the end of the short label.
#[test]
fn the_back_button_and_action_list_start_on_the_left_in_the_light_inspector() {
    run_in(
        concat!(
            module_path!(),
            "::the_back_button_and_action_list_start_on_the_left_in_the_light_inspector"
        ),
        "ru",
        |t| {
            let mut v = view(t);
            v.update(|w, app| {
                moon_ui::MoonTheme::install_config(
                    crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
                    app,
                );
                w.set_content_zoom(1., app);
            });
            let ed = attach(t, PresetMode::Manual, copies::row(&[]));
            press(&mut v, "editor-card-Button");
            t.settle();
            let list = rect(&mut v, "editor-actions");
            let back = rect(&mut v, "editor-back");
            assert!(
                (back.left() - list.left()).abs() <= px(1.),
                "{back:?} {list:?}"
            );
            assert!(back.right() < list.right() - px(20.), "{back:?} {list:?}");
            let group = rect(&mut v, "editor-action-group-0");
            for (row, label) in [
                ("editor-action-0", "editor-option-own-action-0"),
                ("editor-action-1", "editor-option-own-action-1"),
            ] {
                let item = rect(&mut v, row);
                let text = rect(&mut v, label);
                inside(list, item);
                inside(item, text);
                assert_eq!(item.size.height, px(26.));
                assert_eq!(text.left(), item.left() + px(8.));
                assert_eq!(text.right(), item.right() - px(8.));
                assert_eq!(group.left(), text.left());
            }
            let first = rect(&mut v, "editor-action-0");
            v.simulate_click(
                point(first.right() - px(12.), first.center().y),
                Modifiers::none(),
            );
            t.settle();
            let OwnBlock::Button(button) = placed(t, &ed, "Button").1 else {
                unreachable!()
            };
            assert_eq!(button.action, Some(ButtonAction::Key(KeySlot::CancelBuy)));
            press(&mut v, "editor-back");
            t.settle();
            assert!(v.debug_bounds("editor-card-Button").is_some());
        },
    );
}

/// Drop against a lower tab strip whose existing width leaves only the draggable
/// minimum. The new block can borrow room from the flexible chart beside the stack.
#[test]
fn new_own_columns_preview_the_width_of_every_default_translation() {
    use moon_core::config::presets::Axis;
    run_in(
        concat!(
            module_path!(),
            "::new_own_columns_preview_the_width_of_every_default_translation"
        ),
        "ru",
        |t| {
            let mut v = view(t);
            let mut tree = copies::row(&["Log", "ChartTabs"]);
            let PresetNode::Split { children, .. } = &mut tree.center else {
                unreachable!()
            };
            children[0] = (
                PresetNode::Split {
                    axis: Axis::Vertical,
                    fixed_px: Some(318.),
                    children: vec![
                        (copies::row(&["Log"]).center, None),
                        (
                            PresetNode::Tabs {
                                panels: vec!["Orders".into(), "Report".into()],
                                active: Some("Orders".into()),
                            },
                            Some(0.45),
                        ),
                    ],
                },
                Some(0.),
            );
            let ed = attach(t, PresetMode::Manual, tree);
            for (card, block, button) in [
                ("editor-card-Button", "editor-block-Button", true),
                ("editor-card-Tile", "editor-block-Tile", false),
            ] {
                let page = rect(&mut v, "editor-page");
                reach(&mut v, page, card);
                let start = rect(&mut v, card).center();
                let at = rect(&mut v, "editor-block-Orders");
                let to = point(at.right() - px(25.), at.center().y);
                drag(&mut v, start, to);
                let preview = rect(&mut v, "editor-highlight");
                v.simulate_mouse_up(to, LEFT, Modifiers::none());
                t.settle();
                let actual = rect(&mut v, block);
                assert_eq!(preview, actual, "{card}");
                let neighbor = rect(&mut v, "editor-block-Orders");
                assert!(neighbor.right() < actual.left());
                assert!(actual.size.width <= neighbor.size.width + px(1.));
                v.update(|_, cx| {
                    for lang in Language::ALL {
                        let locale = lang.code();
                        let width = if button {
                            let label = rust_i18n::t!("own_button.choose", locale = locale);
                            crate::design::ui_text_width_zoomed(cx, &label, 13., 600., false) + 12.
                        } else {
                            let label =
                                rust_i18n::t!("profit_monitor.column.profit", locale = locale);
                            crate::design::ui_caption_text_width(cx, &label, 500.) + 24.
                        };
                        assert!(
                            actual.size.width >= px(width.ceil()),
                            "{card} {locale}: {width} {actual:?}"
                        );
                    }
                });
                ed.update(&mut t.cx, |e, cx| e.undo(cx));
                t.settle();
                assert_eq!(rect(&mut v, "editor-block-Orders"), at);
            }
        },
    );
}
