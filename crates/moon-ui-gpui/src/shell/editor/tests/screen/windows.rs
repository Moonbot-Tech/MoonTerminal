//! Open the actual pane, work on a portable desktop and observe only the editor until Done.

use super::*;
use moon_core::config::{
    layout::GeomRect,
    presets::{DockId, PresetWindow, WindowsSection},
};
use uuid::Uuid;

mod buttons;
mod displays;
mod workspace;

/// A foreground window with a known offset, beside a fixed main dock.
fn child() -> PresetWindow {
    PresetWindow {
        id: Uuid::from_u128(71),
        name: Some("Private desk".into()),
        enabled: true,
        rect: GeomRect {
            x: 1050,
            y: 120,
            w: 710,
            h: 490,
            maximized: false,
            fullscreen: false,
            display_uuid: None,
        },
        dock: copies::row(&["News", "Report"]),
    }
}

/// Keep the main window separate from the drag source even on the first frame.
fn desk(t: &mut Terminal, child: PresetWindow) -> Entity<Editor> {
    desktop(t, child, &["Orders", "Log"], Sections::new())
}

/// Share the desktop geometry with row and corner tests while varying their real panel contents.
fn desktop(
    t: &mut Terminal,
    child: PresetWindow,
    main: &[&str],
    mut sections: Sections,
) -> Entity<Editor> {
    let set = WindowsSection {
        main: Some(GeomRect {
            x: 40,
            y: 40,
            w: 920,
            h: 720,
            display_uuid: None,
            ..child.rect
        }),
        windows: vec![child],
    };
    sections.insert("windows".into(), json!(set));
    with_entries(t, PresetMode::Manual, copies::row(main), sections)
}

/// A delayed UI action must address its stable identity, even after an undo.
fn set(t: &Terminal, editor: &Entity<Editor>) -> WindowsSection {
    editor.read_with(&t.cx, |e, _| {
        e.record
            .draft
            .view()
            .windows
            .clone()
            .expect("windows enabled")
    })
}

/// Enabling and adding insert two undo steps. The new dock starts empty and accepts library cards.
#[test]
fn the_windows_tab_adds_a_real_empty_workspace_in_one_history() {
    run(
        concat!(
            module_path!(),
            "::the_windows_tab_adds_a_real_empty_workspace_in_one_history"
        ),
        |t| {
            let ed = attach(t, PresetMode::Manual, copies::row(&["Orders"]));
            let mut v = view(t);
            let before = t.cx.update(|c| c.windows());
            click(&mut v, "moon-tab:1");
            assert!(v.debug_bounds("editor-monitor-map").is_none());
            click(&mut v, "editor-win-switch");
            t.settle();
            let initial = set(t, &ed);
            assert!(initial.windows.is_empty());
            assert_eq!(initial.main.unwrap().w, 1600);
            click(&mut v, "editor-win-add");
            t.settle();
            let added = set(t, &ed);
            assert_eq!(added.windows.len(), 1);
            assert!(added.windows[0].dock.panel_names().is_empty());
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.record.draft.focused_window()),
                DockId::Window(added.windows[0].id)
            );
            inside(rect(&mut v, "editor-scene"), rect(&mut v, "editor-float"));
            click(&mut v, "editor-card-BtcMini");
            t.settle();
            assert_eq!(set(t, &ed).windows[0].dock.panel_names(), ["BtcMini"]);
            inside(
                rect(&mut v, "editor-float-body"),
                rect(&mut v, "editor-block-BtcMini"),
            );
            click(&mut v, "editor-undo");
            assert_eq!(set(t, &ed), added);
            click(&mut v, "editor-undo");
            assert_eq!(set(t, &ed), initial);
            assert!(v.debug_bounds("editor-float").is_none());
            click(&mut v, "editor-undo");
            assert!(
                ed.read_with(&t.cx, |e, _| e.record.draft.view().windows.is_none()
                    && !e.record.draft.can_undo())
            );
            assert_eq!(before, t.cx.update(|c| c.windows()));
        },
    );
}

/// Map position and size use the pointer offset within the miniature and never touch live bounds.
#[test]
fn map_move_and_resize_apply_once_at_release() {
    run(
        concat!(
            module_path!(),
            "::map_move_and_resize_apply_once_at_release"
        ),
        |t| {
            let ed = desk(t, child());
            let before = set(t, &ed);
            let bounds = |t: &mut Terminal| t.with_shell(|_, w, _| w.bounds());
            let live = bounds(t);
            let mut v = view(t);
            click(&mut v, "moon-tab:1");
            click(&mut v, "editor-win-row-1");
            let monitor = rect(&mut v, "editor-monitor-1");
            let thumb = rect(&mut v, "editor-win-map-1");
            let from = point(thumb.left() + px(6.), thumb.top() + px(6.));
            let to = point(
                monitor.left() + monitor.size.width * 0.52 + px(6.),
                monitor.top() + monitor.size.height * 0.40 + px(6.),
            );
            drag(&mut v, from, to);
            assert_eq!(set(t, &ed), before);
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            let moved = set(t, &ed);
            let at = moved.windows[0].rect;
            assert!(
                (at.x - 998).abs() <= 15 && (at.y - 432).abs() <= 15,
                "{at:?}"
            );
            assert!(at.display_uuid.is_some());
            assert_eq!((at.w, at.h), (710, 490));
            let resize = rect(&mut v, "editor-win-resize-1").center();
            let edge = point(monitor.right() + px(8.), monitor.bottom() + px(18.));
            drag(&mut v, resize, edge);
            assert_eq!(set(t, &ed), moved);
            v.simulate_mouse_up(edge, LEFT, Modifiers::none());
            t.settle();
            let size = set(t, &ed).windows[0].rect;
            assert_eq!(
                (size.x + size.w as i32, size.y + size.h as i32),
                (1920, 1080)
            );
            click(&mut v, "editor-undo");
            assert_eq!(set(t, &ed), moved);
            click(&mut v, "editor-undo");
            assert_eq!(set(t, &ed), before);
            assert_eq!(bounds(t), live);
        },
    );
}

/// Only enabled children offer editing. Deleting the selected one cannot leave a stale editor.
#[test]
fn window_switch_delete_and_undo_preserve_the_dock_and_geometry() {
    run(
        concat!(
            module_path!(),
            "::window_switch_delete_and_undo_preserve_the_dock_and_geometry"
        ),
        |t| {
            let ed = desk(t, child());
            let mut v = view(t);
            let before = set(t, &ed);
            click(&mut v, "moon-tab:1");
            click(&mut v, "editor-win-toggle-1");
            assert!(!set(t, &ed).windows[0].enabled);
            assert!(v.debug_bounds("editor-win-map-1").is_none());
            click(&mut v, "editor-win-open-1");
            assert!(v.debug_bounds("editor-float").is_none());
            click(&mut v, "editor-win-toggle-1");
            click(&mut v, "editor-win-open-1");
            assert!(v.debug_bounds("editor-float").is_some());
            click(&mut v, "editor-win-delete-1");
            assert!(set(t, &ed).windows.is_empty());
            assert!(v.debug_bounds("editor-float").is_none());
            click(&mut v, "editor-undo");
            assert_eq!(set(t, &ed), before);
            click(&mut v, "editor-win-switch");
            assert!(v.debug_bounds("editor-monitor-map").is_none());
            click(&mut v, "editor-undo");
            assert_eq!(set(t, &ed), before);
        },
    );
}

/// Read the displayed number with the same field selection a trader would use.
fn contents(v: &mut VisualTestContext, id: &'static str) -> String {
    click(v, id);
    v.simulate_keystrokes("ctrl-a ctrl-c");
    v.update(|_, c| {
        c.read_from_clipboard()
            .and_then(|item| item.text())
            .expect("copied field")
    })
}

/// Change one value without typing into a model fixture.
fn type_value(v: &mut VisualTestContext, id: &'static str, value: &str) {
    click(v, id);
    v.simulate_keystrokes("ctrl-a");
    v.simulate_input(value);
    v.simulate_keystrokes("enter");
    v.simulate_frame();
}

/// A rejected dimension belongs to the window form, independent of preset-switch guards.
#[test]
fn invalid_window_input_reports_a_geometry_problem_and_preserves_the_field() {
    run(
        concat!(
            module_path!(),
            "::invalid_window_input_reports_a_geometry_problem_and_preserves_the_field"
        ),
        |t| {
            let ed = desk(t, child());
            let mut v = view(t);
            click(&mut v, "moon-tab:1");
            click(&mut v, "editor-win-row-1");
            type_value(&mut v, "editor-win-width", "oops");
            t.settle();
            let text = ed.read_with(&t.cx, |e, _| match &e.issue {
                Some(Issue::Window(why)) => crate::shell::editor::pane::windows::refusal(*why),
                _ => panic!("missing geometry problem"),
            });
            assert_eq!(text, rust_i18n::t!("editor.windows.invalid").to_string());
            assert_eq!(contents(&mut v, "editor-win-width"), "710");
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
        },
    );
}

/// Keep the display field attached to the selected row. Its expanded menu must
/// give every label the same left edge and side padding even at the narrowest pane.
#[test]
fn the_labelled_monitor_choice_precedes_add_in_each_locale() {
    run(
        concat!(
            module_path!(),
            "::the_labelled_monitor_choice_precedes_add_in_each_locale"
        ),
        |t| {
            t.backend
                .update(&mut t.cx, |b, _| b.layout.editor_pane_width = Some(260.));
            let _ed = desk(t, child());
            let mut v = view(t);
            click(&mut v, "moon-tab:1");
            click(&mut v, "editor-win-row-1");
            for language in Language::ALL {
                rust_i18n::set_locale(language.code());
                t.settle();
                let field = rect(&mut v, "editor-win-monitor");
                let add = rect(&mut v, "editor-win-add");
                assert!(field.bottom() <= add.top());
                let label = rect(&mut v, "editor-win-screen-label");
                assert!(label.top() >= rect(&mut v, "editor-win-row-1").bottom());
                assert!(label.bottom() <= field.top());
                assert!(label.size.height > px(0.) && field.size.width <= px(260.));
                click(&mut v, "editor-win-monitor");
                t.settle();
                let row = rect(&mut v, "editor-win-display-1");
                let text = rect(&mut v, "editor-option-editor-win-display-1");
                assert_eq!(text.left(), row.left() + px(10.), "{language:?}");
                assert_eq!(text.right(), row.right() - px(10.), "{language:?}");
                click(&mut v, "editor-win-monitor");
                t.settle();
                assert!(v.debug_bounds("editor-win-display-1").is_none());
            }
        },
    );
}

/// Escape cancels the text before Blur, including invalid input, without spending Redo.
#[test]
fn escape_restores_window_fields_and_preserves_redo() {
    run(
        concat!(
            module_path!(),
            "::escape_restores_window_fields_and_preserves_redo"
        ),
        |t| {
            let ed = desk(t, child());
            let mut v = view(t);
            click(&mut v, "moon-tab:1");
            click(&mut v, "editor-win-row-1");
            let before = set(t, &ed);
            type_value(&mut v, "editor-win-x", "180");
            click(&mut v, "editor-undo");
            assert_eq!(set(t, &ed), before);
            for (field, text, original) in [
                ("editor-win-x", "224", "1050"),
                ("editor-win-width", "9999", "710"),
                ("editor-win-name", "Temporary", "Private desk"),
            ] {
                click(&mut v, field);
                v.simulate_keystrokes("ctrl-a");
                v.simulate_input(text);
                v.simulate_keystrokes("escape");
                t.settle();
                assert_eq!(set(t, &ed), before);
                assert_eq!(contents(&mut v, field), original);
                assert!(v.debug_bounds("editor-trouble").is_none());
            }
            click(&mut v, "editor-redo");
            assert_eq!(set(t, &ed).windows[0].rect.x, 180);
        },
    );
}

/// A row and a block must never be simultaneous keyboard deletion targets.
#[test]
fn delete_follows_the_windows_page_and_main_has_no_delete_action() {
    run(
        concat!(
            module_path!(),
            "::delete_follows_the_windows_page_and_main_has_no_delete_action"
        ),
        |t| {
            let ed = desk(t, child());
            let before = set(t, &ed);
            let mut v = view(t);
            click(&mut v, "editor-block-Orders");
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.selected.clone()).as_deref(),
                Some("Orders")
            );
            click(&mut v, "moon-tab:1");
            v.simulate_keystrokes("delete");
            t.settle();
            assert_eq!(set(t, &ed), before);
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
            click(&mut v, "editor-win-row-1");
            v.simulate_keystrokes("delete");
            t.settle();
            assert!(set(t, &ed).windows.is_empty());
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.record.draft.view().dock.panel_names()),
                ["Orders", "Log"]
            );
            click(&mut v, "editor-undo");
            assert_eq!(set(t, &ed), before);
            click(&mut v, "editor-block-Orders");
            rect(&mut v, "editor-back");
        },
    );
}

/// Both directions of the binding, including a refusal and a canceled gesture, use one undo cursor.
#[test]
fn the_map_and_numeric_fields_share_positions_sizes_and_undo() {
    run(
        concat!(
            module_path!(),
            "::the_map_and_numeric_fields_share_positions_sizes_and_undo"
        ),
        |t| {
            let ed = desk(t, child());
            let mut v = view(t);
            click(&mut v, "moon-tab:1");
            click(&mut v, "editor-win-row-1");
            let before = set(t, &ed);
            assert_eq!(contents(&mut v, "editor-win-width"), "710");
            type_value(&mut v, "editor-win-x", "224");
            type_value(&mut v, "editor-win-width", "830");
            t.settle();
            let changed = set(t, &ed);
            let saved = changed.windows[0].rect;
            assert_eq!((saved.x, saved.w), (224, 830));
            let display = rect(&mut v, "editor-monitor-1");
            let tile = rect(&mut v, "editor-win-map-1");
            assert!(
                ((tile.left() - display.left()).as_f32()
                    - display.size.width.as_f32() * 224. / 1920.)
                    .abs()
                    < 1.5
            );
            assert!(
                (tile.size.width.as_f32() - display.size.width.as_f32() * 830. / 1920.).abs() < 1.5
            );
            type_value(&mut v, "editor-win-height", "9999");
            t.settle();
            rect(&mut v, "editor-trouble");
            assert_eq!(set(t, &ed), changed);
            assert_eq!(contents(&mut v, "editor-win-height"), "490");
            let from = rect(&mut v, "editor-win-resize-1").center();
            let to = from + point(px(18.), px(10.));
            drag(&mut v, from, to);
            assert!(rect(&mut v, "editor-win-map-1").size.width > tile.size.width);
            v.simulate_keystrokes("escape");
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            assert_eq!(set(t, &ed), changed);
            assert_eq!(contents(&mut v, "editor-win-width"), "830");
            click(&mut v, "editor-undo");
            assert_eq!(set(t, &ed).windows[0].rect.w, 710);
            click(&mut v, "editor-undo");
            assert_eq!(set(t, &ed), before);
        },
    );
}

/// The plate must cover what was actually painted, including the floating header. Measure
/// the public metadata separately so covering the whole pane cannot pass this test.
#[test]
fn report_pictures_keep_monitor_numbers_but_hide_every_typed_window_name() {
    use crate::problem_report::covers;
    run(
        concat!(
            module_path!(),
            "::report_pictures_keep_monitor_numbers_but_hide_every_typed_window_name"
        ),
        |t| {
            let ed = desk(t, child());
            let mut v = view(t);
            click(&mut v, "moon-tab:1");
            click(&mut v, "editor-win-open-1");
            type_value(&mut v, "editor-win-name", "USER_WINDOW");
            t.settle();
            assert_eq!(set(t, &ed).windows[0].name.as_deref(), Some("USER_WINDOW"));
            let private = [
                "editor-win-title-1",
                "editor-win-name",
                "editor-float-title",
            ]
            .map(|id| rect(&mut v, id));
            let public = ["editor-win-meta-1", "editor-win-width", "editor-float-size"]
                .map(|id| rect(&mut v, id));
            let map = v.update(|w, c| {
                let capture = covers::arm(w, c).expect("arm a real shell");
                let _ = w.draw(c);
                capture.take_union(w, c).expect("complete capture")
            });
            let covered = |b: Bounds<Pixels>| {
                let x = (b.center().x.as_f32() * map.scale) as u32;
                let y = (b.center().y.as_f32() * map.scale) as u32;
                map.plates
                    .iter()
                    .any(|r| r.left <= x && x < r.right && r.top <= y && y < r.bottom)
            };
            for b in private {
                assert!(covered(b), "{b:?} in {:?}", map.plates);
            }
            for b in public {
                assert!(!covered(b), "{b:?} in {:?}", map.plates);
            }
            click(&mut v, "editor-undo");
            assert_eq!(set(t, &ed).windows[0].name.as_deref(), Some("Private desk"));
        },
    );
}

/// A missing display is a visible source, never a drop target. A monitor pick is reversible.
#[test]
fn a_missing_monitor_stays_saved_until_an_explicit_move() {
    run(
        concat!(
            module_path!(),
            "::a_missing_monitor_stays_saved_until_an_explicit_move"
        ),
        |t| {
            let mut item = child();
            item.rect.display_uuid = Some(Uuid::from_u128(911));
            let ed = desk(t, item);
            let saved = set(t, &ed);
            let mut v = view(t);
            click(&mut v, "moon-tab:1");
            click(&mut v, "editor-win-row-1");
            inside(
                rect(&mut v, "editor-monitor-2"),
                rect(&mut v, "editor-win-map-1"),
            );
            assert!(v.debug_bounds("editor-win-resize-1").is_none());
            let main = rect(&mut v, "editor-win-map-0").center();
            let absent = rect(&mut v, "editor-monitor-2").center();
            drag(&mut v, main, absent);
            v.simulate_mouse_up(absent, LEFT, Modifiers::none());
            t.settle();
            assert_eq!(set(t, &ed), saved);
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
            click(&mut v, "editor-win-row-1");
            click(&mut v, "editor-win-monitor");
            click(&mut v, "editor-win-display-1");
            t.settle();
            let actual =
                t.cx.update(|c| c.primary_display().unwrap().uuid().unwrap());
            assert_eq!(set(t, &ed).windows[0].rect.display_uuid, Some(actual));
            inside(
                rect(&mut v, "editor-monitor-1"),
                rect(&mut v, "editor-win-map-1"),
            );
            assert!(v.debug_bounds("editor-monitor-2").is_none());
            click(&mut v, "editor-undo");
            assert_eq!(set(t, &ed), saved);
        },
    );
}

/// The map reads today's actual terminal without updating the older portable position.
#[test]
fn the_map_follows_the_real_terminal_until_the_first_deliberate_move() {
    run(
        concat!(
            module_path!(),
            "::the_map_follows_the_real_terminal_until_the_first_deliberate_move"
        ),
        |t| {
            let ed = desk(t, child());
            let mut v = view(t);
            let before = set(t, &ed);
            click(&mut v, "moon-tab:1");
            let primary = rect(&mut v, "editor-monitor-1");
            let tile = rect(&mut v, "editor-win-map-0");
            assert!((tile.left() - primary.left()).abs() < px(1.));
            assert!((tile.size.width - primary.size.width * (1600. / 1920.)).abs() < px(1.));
            let from = point(tile.left() + px(7.), tile.top() + px(7.));
            let to = point(primary.left() + px(19.), primary.top() + px(16.));
            drag(&mut v, from, to);
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            let moved = set(t, &ed).main.unwrap();
            assert_eq!((moved.w, moved.h), (1600, 900));
            assert_ne!(moved.x, 0);
            click(&mut v, "editor-undo");
            assert_eq!(set(t, &ed), before);
            assert_eq!(rect(&mut v, "editor-win-map-0"), tile);
        },
    );
}

/// The first move of an omitted main position uses the terminal's measured size
/// and undo restores the omission, without applying the move to the real terminal.
#[test]
fn the_map_can_place_an_initially_unspecified_main_window() {
    run(
        concat!(
            module_path!(),
            "::the_map_can_place_an_initially_unspecified_main_window"
        ),
        |t| {
            let ed = with_entries(
                t,
                PresetMode::Manual,
                copies::row(&["Orders"]),
                Sections::from([("windows".into(), json!(WindowsSection::default()))]),
            );
            let mut v = view(t);
            let before = v.update(|w, _| w.bounds());
            click(&mut v, "moon-tab:1");
            assert!(set(t, &ed).main.is_none());
            let tile = rect(&mut v, "editor-win-map-0");
            let monitor = rect(&mut v, "editor-monitor-1");
            let from = point(tile.left() + px(8.), tile.top() + px(8.));
            let to = point(monitor.right() - px(1.), monitor.bottom() - px(1.));
            drag(&mut v, from, to);
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            let moved = set(t, &ed).main.unwrap();
            assert_eq!((moved.x, moved.y, moved.w, moved.h), (320, 180, 1600, 900));
            assert_eq!(v.update(|w, _| w.bounds()), before);
            click(&mut v, "editor-undo");
            assert!(set(t, &ed).main.is_none());
        },
    );
}
