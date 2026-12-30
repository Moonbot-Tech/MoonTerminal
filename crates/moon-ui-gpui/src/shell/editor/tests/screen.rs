//! Drive the painted editor through the same window and input gate as the live workspace.

use gpui::{
    AppContext, Bounds, Entity, Modifiers, MouseButton, Pixels, Point, VisualTestContext, point,
    px, size,
};
use moon_core::config::{
    Language, UiThemeMode,
    presets::{
        Preset, PresetMode, PresetNode, PresetTopology, Sections,
        edit::{Area, Draft, DraftRecord, EditOp},
        ids::BlockKind,
    },
};
use serde_json::json;

use super::super::{Editor, EditorEvent, Issue, gate, key_hook};
use crate::shell::presets::tests::{copies, terminal::Terminal};
use crate::test_support::fixtures;

mod buttons;
mod corners;
mod forms;
mod frames;
mod headers;
mod matrix;
mod navigation;
mod overflow;
mod own;
mod windows;

const GROUP: &str = "UNIT_01";
const LEFT: MouseButton = MouseButton::Left;
const NORMAL: [f32; 2] = [1600., 900.];

/// Most gesture checks use English so their expected captions are independent of the OS.
fn run(test: &str, check: fn(&mut Terminal)) {
    run_in(test, "en", check);
}

/// Hold one locale guard from the first paint. The guard cannot be acquired twice.
fn run_in(test: &str, language: &'static str, check: fn(&mut Terminal)) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            let _locale = crate::test_locale::force(language);
            let mut cx = Terminal::app();
            let backend = cx.update(|app| fixtures::backend_with_cores(3, app));
            cx.update(|app| crate::startup::boot::install_key_interceptor(&backend, app));
            backend.update(&mut cx, |b, _| {
                copies::seed(b);
                b.presets.group_mut(GROUP);
                b.presets_writable = true;
            });
            let mut t = Terminal::open(cx, backend, GROUP, NORMAL, None);
            check(&mut t);
        });
    });
}

/// Supply a deterministic entry identity without depending on the active preset or its language.
fn attach(t: &mut Terminal, mode: PresetMode, tree: PresetTopology) -> Entity<Editor> {
    with_entries(t, mode, tree, Default::default())
}

/// Keep pre-existing choices in the opening snapshot so a tab switch can be checked for dirtiness.
fn with_entries(
    t: &mut Terminal,
    mode: PresetMode,
    tree: PresetTopology,
    mut sections: Sections,
) -> Entity<Editor> {
    let key = if mode == PresetMode::Auto {
        "auto_dock"
    } else {
        "manual_dock"
    };
    sections.insert(key.into(), json!(tree));
    let preset = Preset {
        id: "user.test".into(),
        name: moon_core::config::presets::PresetName::Text("W".repeat(64)),
        description: Default::default(),
        mode,
        sections,
    };
    let draft = Draft::open(preset, &[], 41, Default::default(), Default::default()).unwrap();
    mount_record(
        t,
        mode,
        "W".repeat(64),
        DraftRecord {
            definition_hash: String::new(),
            import_widened: false,
            draft,
        },
    )
}

/// Reopening a draft receives only the journal values, with fresh window-local controls.
fn mount_record(
    t: &mut Terminal,
    mode: PresetMode,
    name: String,
    record: DraftRecord,
) -> Entity<Editor> {
    // The gate closes root menus. Enter through the window without leasing Root itself.
    let entity = gpui::AnyWindowHandle::from(t.window)
        .update(&mut t.cx, |_, window, cx| {
            let dock = t.shell.read(cx).dock.entity_id();
            let entity = cx.new(|_| Editor {
                dock,
                backend: t.backend.clone(),
                group: GROUP.into(),
                window: window.window_handle(),
                mode,
                name,
                record,
                area: Area {
                    size: NORMAL,
                    gap: 8.,
                },
                selected: None,
                buttons: Default::default(),
                issue: None,
                scale: Default::default(),
                saving: false,
            });
            t.shell.update(cx, |shell, cx| {
                shell.editing = Some(entity.clone());
                cx.notify();
            });
            gate::begin(&t.backend, window, cx, Some(key_hook(&entity)));
            entity
        })
        .unwrap();
    t.settle();
    entity
}

/// Inspect the current frame through the registered application root, including its overlays.
fn view(t: &Terminal) -> VisualTestContext {
    VisualTestContext::from_window(t.window.into(), &t.cx)
}

/// A missing or zero-sized control is never a successful layout.
fn rect(v: &mut VisualTestContext, id: &'static str) -> Bounds<Pixels> {
    let bounds = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
    assert!(!bounds.is_empty(), "{id} {bounds:?}");
    bounds
}

/// Click the actual painted hit target and process the event before the next assertion.
fn click(v: &mut VisualTestContext, id: &'static str) {
    // Debug bounds use content pixels. Platform input is divided by the zoom on dispatch.
    let zoom = v.update(|w, _| w.content_zoom());
    let pt = rect(v, id).center().map(|x| x * zoom);
    v.simulate_mouse_move(pt, None, Modifiers::none());
    v.simulate_click(pt, Modifiers::none());
    v.simulate_frame();
}

/// Route a primary drag over another element, including the frame that paints its target.
fn drag(v: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    v.simulate_mouse_move(from, None, Modifiers::none());
    v.simulate_mouse_down(from, LEFT, Modifiers::none());
    v.simulate_mouse_move(to, LEFT, Modifiers::none());
    v.simulate_frame();
}

/// An overhanging descendant can be clipped by an apparently well-fitting parent.
fn inside(outer: Bounds<Pixels>, item: Bounds<Pixels>) {
    assert!(
        item.left() >= outer.left() - px(1.)
            && item.right() <= outer.right() + px(1.)
            && item.top() >= outer.top() - px(1.)
            && item.bottom() <= outer.bottom() + px(1.),
        "{item:?} outside {outer:?}"
    );
}

/// Assert the actual allocated area of each sibling, not just their summed natural sizes.
fn separate(v: &mut VisualTestContext, outer: Bounds<Pixels>, ids: &[&'static str]) {
    for (i, &id) in ids.iter().enumerate() {
        let cell = rect(v, id);
        inside(outer, cell);
        for &peer in &ids[..i] {
            let overlap = cell.intersect(&rect(v, peer));
            assert!(
                overlap.size.width <= px(0.5) || overlap.size.height <= px(0.5),
                "{id} {cell:?} overlaps {peer} by {overlap:?} in {outer:?}"
            );
        }
    }
}

/// A long name or refusal must not push an action past the edge, including at 2x content zoom.
#[test]
fn narrow_strip_and_library_keep_both_sides_usable_in_every_language() {
    run(
        concat!(
            module_path!(),
            "::narrow_strip_and_library_keep_both_sides_usable_in_every_language"
        ),
        |t| {
            let ed = attach(t, PresetMode::Auto, copies::row(&["Orders"]));
            ed.update(&mut t.cx, |e, cx| {
                e.apply(EditOp::RailWidth(560.), cx).unwrap();
            });
            let mut v = view(t);
            ed.update(&mut t.cx, |e, cx| {
                e.issue = Some(Issue::Blocked(
                    rust_i18n::t!("presets.finish_edit").to_string().into(),
                ));
                cx.notify();
            });
            t.settle();
            let bar = rect(&mut v, "editor-strip");
            separate(
                &mut v,
                bar,
                &[
                    "editor-chip",
                    "editor-trouble",
                    "editor-retry",
                    "editor-done",
                ],
            );
            for (zoom, theme) in [(1., UiThemeMode::Light), (2., UiThemeMode::Dark)] {
                v.simulate_resize(size(px(1094.), px(606.)));
                v.update(|w, app| {
                    moon_ui::MoonTheme::install_config(
                        crate::startup::moon_theme_config_for_presentation(theme, zoom),
                        app,
                    );
                    w.set_content_zoom(zoom, app);
                });
                for lang in Language::ALL {
                    rust_i18n::set_locale(lang.code());
                    ed.update(&mut t.cx, |e, cx| {
                        e.issue = Some(Issue::Write);
                        cx.notify();
                    });
                    t.settle();
                    let viewport =
                        v.update(|w, _| Bounds::new(Point::default(), w.viewport_size()));
                    assert_eq!(viewport.size.width, px(1094. / zoom));
                    separate(
                        &mut v,
                        viewport,
                        &["editor-strip", "editor-pane", "editor-scene", "editor-rail"],
                    );
                    let strip = rect(&mut v, "editor-strip");
                    separate(
                        &mut v,
                        strip,
                        &[
                            "editor-name",
                            "editor-chip",
                            "editor-undo",
                            "editor-redo",
                            "editor-reset",
                            "editor-save-as",
                            "editor-cancel",
                            "editor-done",
                            "editor-trouble",
                            "editor-retry",
                        ],
                    );
                    let chip = rect(&mut v, "editor-chip");
                    assert!(
                        chip.size.height <= px(22.),
                        "chip wrapped in {lang:?}: {chip:?}"
                    );
                    let issue = rect(&mut v, "editor-trouble");
                    assert!(
                        issue.size.height <= px(36.),
                        "refusal taller than two lines: {issue:?}"
                    );
                    let scene = rect(&mut v, "editor-scene");
                    assert!(
                        scene.size.width >= px(220.) && scene.size.height >= px(80.),
                        "{scene:?}"
                    );
                    let pane = rect(&mut v, "editor-pane");
                    assert!((260.0..=480.).contains(&pane.size.width.as_f32()));
                    let search = rect(&mut v, "editor-search");
                    inside(pane, search);
                    let a = rect(&mut v, "editor-card-ExchangeBooks");
                    let b = rect(&mut v, "editor-card-BtcMini");
                    assert_eq!(a.top(), b.top());
                    assert!(a.right() + px(7.) <= b.left() && b.right() <= pane.right());
                    assert!(a.size.width >= px(104.) && b.size.width >= px(104.));
                    ed.update(&mut t.cx, |e, cx| {
                        e.apply(EditOp::Remove("Orders".into()), cx).unwrap();
                    });
                    t.settle();
                    let empty = rect(&mut v, "editor-empty");
                    inside(empty, rect(&mut v, "editor-empty-label"));
                    ed.update(&mut t.cx, Editor::undo);
                    t.settle();
                }
            }
        },
    );
}

/// Catch a bypass of the draft, a doubled gutter or a highlight computed before source removal.
#[test]
fn moving_a_block_projects_the_final_rect_and_preserves_the_live_dock() {
    run(
        concat!(
            module_path!(),
            "::moving_a_block_projects_the_final_rect_and_preserves_the_live_dock"
        ),
        |t| {
            let ed = attach(
                t,
                PresetMode::Manual,
                copies::row(&["Orders", "Log", "Assets"]),
            );
            let before =
                t.with_shell(|s, _, cx| (s.dock.entity_id(), s.dock_extent.get(), cx.entity_id()));
            let mut v = view(t);
            let source = rect(&mut v, "editor-block-Log");
            let target = rect(&mut v, "editor-block-Orders");
            let gap = rect(&mut v, "editor-gap-0");
            assert_eq!(target.right(), gap.left());
            assert_eq!(source.left(), gap.right());
            assert_eq!(gap.size.width, px(8.));
            assert_eq!(source, rect(&mut v, "editor-outline-Log"));
            let drop = point(target.center().x, target.bottom() - px(32.));
            drag(&mut v, source.center(), drop);
            let predicted = rect(&mut v, "editor-highlight");
            assert!(
                predicted.size.height < target.size.height
                    && predicted.size.width > target.size.width
            );
            let flyer = rect(&mut v, "editor-flyer");
            assert_eq!(flyer.size.width, px(240.));
            assert_eq!(flyer.size.height, px(170.));
            assert!(flyer.bottom() < drop.y);
            assert!(
                flyer
                    .intersect(&rect(&mut v, "editor-drop-label"))
                    .is_empty()
            );
            v.simulate_mouse_up(drop, LEFT, Modifiers::none());
            t.settle();
            assert_eq!(rect(&mut v, "editor-block-Log"), predicted);
            assert_eq!(rect(&mut v, "editor-outline-Log"), predicted);
            v.simulate_keystrokes("ctrl-z");
            t.settle();
            assert_eq!(rect(&mut v, "editor-block-Log"), source);
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
            assert_eq!(
                before,
                t.with_shell(|s, _, cx| (s.dock.entity_id(), s.dock_extent.get(), cx.entity_id()))
            );
        },
    );
}

/// Cancelling a drag, typing and deleting a block have disjoint keyboard owners.
#[test]
fn empty_card_drag_search_delete_undo_redo_and_escape() {
    run(
        concat!(
            module_path!(),
            "::empty_card_drag_search_delete_undo_redo_and_escape"
        ),
        |t| {
            let ed = attach(t, PresetMode::Manual, copies::row(&[]));
            let mut v = view(t);
            let empty = rect(&mut v, "editor-empty");
            let chart = rect(&mut v, "editor-card-ChartTabs");
            drag(&mut v, chart.center(), empty.center());
            assert_eq!(
                rect(&mut v, "editor-highlight"),
                rect(&mut v, "editor-scene")
            );
            v.simulate_keystrokes("escape");
            v.simulate_mouse_up(empty.center(), LEFT, Modifiers::none());
            t.settle();
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
            click(&mut v, "editor-search");
            v.simulate_input("BTC");
            t.settle();
            assert!(v.debug_bounds("editor-card-ChartTabs").is_none());
            click(&mut v, "editor-card-BtcMini");
            t.settle();
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.selected.clone()).as_deref(),
                Some("BtcMini")
            );
            click(&mut v, "editor-duplicate");
            t.settle();
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.record.draft.view().dock.panel_names())
                    .len(),
                2
            );
            v.simulate_keystrokes("delete");
            t.settle();
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.record.draft.view().dock.panel_names()),
                ["BtcMini"]
            );
            for redo in ["ctrl-y", "ctrl-shift-z"] {
                v.simulate_keystrokes("ctrl-z");
                assert_eq!(
                    ed.read_with(&t.cx, |e, _| e.record.draft.view().dock.panel_names())
                        .len(),
                    2
                );
                v.simulate_keystrokes(redo);
                assert_eq!(
                    ed.read_with(&t.cx, |e, _| e.record.draft.view().dock.panel_names()),
                    ["BtcMini"]
                );
            }
            click(&mut v, "editor-block-BtcMini");
            t.settle();
            rect(&mut v, "editor-back");
            v.simulate_keystrokes("escape");
            t.settle();
            assert!(ed.read_with(&t.cx, |e, _| e.selected.is_none()));
            assert!(v.debug_bounds("editor-back").is_none());
        },
    );
}

/// A divider uses its press geometry for the entire drag. A window resize adds no history.
#[test]
fn resize_samples_form_one_step_and_escape_restores_the_redo_branch() {
    run(
        concat!(
            module_path!(),
            "::resize_samples_form_one_step_and_escape_restores_the_redo_branch"
        ),
        |t| {
            let ed = attach(t, PresetMode::Manual, copies::row(&["Orders", "Assets"]));
            let mut v = view(t);
            let initial = rect(&mut v, "editor-block-Orders");
            let from = rect(&mut v, "editor-gap-0").center();
            let beyond = point(initial.left() + px(50.), from.y);
            drag(&mut v, from, from + point(px(65.), px(0.)));
            rect(&mut v, "editor-readout");
            v.simulate_mouse_move(beyond, LEFT, Modifiers::none());
            t.settle();
            rect(&mut v, "editor-limit");
            v.simulate_mouse_up(beyond, LEFT, Modifiers::none());
            t.settle();
            let clamped = rect(&mut v, "editor-block-Orders");
            assert_eq!(clamped.size.width, px(220.));
            click(&mut v, "editor-undo");
            t.settle();
            assert_eq!(rect(&mut v, "editor-block-Orders"), initial);
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
            drag(&mut v, from, beyond);
            v.simulate_keystrokes("escape");
            v.simulate_mouse_up(beyond, LEFT, Modifiers::none());
            t.settle();
            assert_eq!(rect(&mut v, "editor-block-Orders"), initial);
            v.simulate_resize(size(px(1200.), px(720.)));
            t.settle();
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
            assert!(ed.read_with(&t.cx, |e, _| e.record.draft.can_redo()));
        },
    );
}

/// Only a released pane width survives closure. Moving the AUTO rail belongs to draft history.
#[test]
fn auto_rail_and_pane_have_independent_lifetimes() {
    run(
        concat!(
            module_path!(),
            "::auto_rail_and_pane_have_independent_lifetimes"
        ),
        |t| {
            let ed = attach(t, PresetMode::Auto, copies::row(&["Orders"]));
            let mut v = view(t);
            let previous = t
                .backend
                .read_with(&t.cx, |b, _| b.layout.auto_workspace_rail_width);
            let rail = rect(&mut v, "editor-rail");
            assert_eq!(rail.size.width, px(340.));
            let from = rect(&mut v, "editor-rail-grip").center();
            let to = point(px(6.), from.y);
            drag(&mut v, from, to);
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            assert_eq!(rect(&mut v, "editor-rail").size.width, px(52.));
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.record.draft.view().dock.rail_width),
                Some(52.)
            );
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.layout.auto_workspace_rail_width),
                previous
            );
            v.simulate_keystrokes("ctrl-z");
            t.settle();
            assert_eq!(rect(&mut v, "editor-rail"), rail);
            let grip = rect(&mut v, "editor-pane-grip").center();
            let to = grip - point(px(260.), px(0.));
            drag(&mut v, grip, to);
            t.settle();
            assert_eq!(rect(&mut v, "editor-pane").size.width, px(480.));
            assert!(
                t.backend
                    .read_with(&t.cx, |b, _| b.layout.editor_pane_width)
                    .is_none()
            );
            v.simulate_keystrokes("escape");
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            assert_eq!(rect(&mut v, "editor-pane-grip").center(), grip);
            assert!(
                t.backend
                    .read_with(&t.cx, |b, _| b.layout.editor_pane_width)
                    .is_none()
            );
            drag(&mut v, grip, to);
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            assert_eq!(rect(&mut v, "editor-pane").size.width, px(480.));
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.layout.editor_pane_width),
                Some(480.)
            );
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
            gpui::AnyWindowHandle::from(t.window)
                .update(&mut t.cx, |_, w, cx| {
                    t.shell.update(cx, |s, cx| {
                        s.editing = None;
                        cx.notify();
                    });
                    ed.update(cx, |_, cx| cx.emit(EditorEvent::Closed));
                    gate::end(&t.backend, w, cx);
                })
                .unwrap();
            t.settle();
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.layout.editor_pane_width),
                Some(480.)
            );
            assert!(v.debug_bounds("editor-pane").is_none());
        },
    );
}

/// A full-window drop spans every column. Even the centre of a 26px strip accepts a tab.
#[test]
fn auto_chart_window_edge_and_the_centre_of_a_one_line_strip() {
    use moon_core::config::presets::edit::{Side, Source, Target};
    run(
        concat!(
            module_path!(),
            "::auto_chart_window_edge_and_the_centre_of_a_one_line_strip"
        ),
        |t| {
            let ed = attach(
                t,
                PresetMode::Auto,
                copies::row(&["ChartTabs", "Orders", "Log"]),
            );
            let mut v = view(t);
            let workspace = rect(&mut v, "editor-scene");
            let chart = rect(&mut v, "editor-block-ChartTabs");
            let drop = point(
                rect(&mut v, "editor-block-Log").center().x,
                workspace.bottom() - px(3.),
            );
            drag(&mut v, chart.center(), drop);
            let proposed = rect(&mut v, "editor-highlight");
            assert_eq!(proposed.size.width, workspace.size.width);
            assert_eq!(proposed.bottom(), workspace.bottom());
            v.simulate_mouse_up(drop, LEFT, Modifiers::none());
            t.settle();
            assert_eq!(rect(&mut v, "editor-block-ChartTabs"), proposed);
            click(&mut v, "editor-undo");
            t.settle();
            ed.update(&mut t.cx, |e, cx| {
                e.select(None, cx);
                e.apply(
                    EditOp::Place {
                        source: Source::New(BlockKind::DetectsStrip),
                        target: Target::Window { side: Side::Bottom },
                    },
                    cx,
                )
                .unwrap();
            });
            t.settle();
            let tiny = rect(&mut v, "editor-block-DetectsStrip");
            assert_eq!(tiny.size.height, px(26.));
            let from = rect(&mut v, "editor-card-BtcMini").center();
            drag(&mut v, from, tiny.center());
            let target = rect(&mut v, "editor-highlight");
            v.simulate_mouse_up(tiny.center(), LEFT, Modifiers::none());
            t.settle();
            assert_eq!(rect(&mut v, "editor-block-BtcMini"), target);
            assert!(ed.read_with(&t.cx, |e, _| {
                e.record
                    .draft
                    .view()
                    .dock
                    .panel_names()
                    .contains(&"DetectsStrip".to_string())
            }));
            assert_eq!(rect(&mut v, "editor-rail").size.width, px(340.));
        },
    );
}

/// Middle drops and tab insertion are different operations even on a short strip.
#[test]
fn tab_drop_then_insert_before_first_and_refuse_a_new_section() {
    run(
        concat!(
            module_path!(),
            "::tab_drop_then_insert_before_first_and_refuse_a_new_section"
        ),
        |t| {
            let ed = attach(t, PresetMode::Manual, copies::row(&["Orders"]));
            let mut v = view(t);
            let target = rect(&mut v, "editor-block-Orders").center();
            let card = rect(&mut v, "editor-card-BtcMini").center();
            drag(&mut v, card, target);
            let highlight = rect(&mut v, "editor-highlight");
            let label = rect(&mut v, "editor-drop-label");
            assert!(label.top() < highlight.top() + px(30.));
            v.simulate_mouse_up(target, LEFT, Modifiers::none());
            t.settle();
            assert_eq!(rect(&mut v, "editor-block-BtcMini"), highlight);
            let tab = rect(&mut v, "editor-tab-BtcMini").center();
            let first = rect(&mut v, "editor-tab-Orders");
            let to = point(first.left() + px(2.), first.center().y);
            drag(&mut v, tab, to);
            rect(&mut v, "editor-caret");
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            assert!(
                matches!(&ed.read_with(&t.cx, |e,_| e.record.draft.view().dock.center.clone()), PresetNode::Tabs { panels,.. } if panels==&["BtcMini","Orders"])
            );
            ed.update(&mut t.cx, |e, cx| e.select(None, cx));
            v.simulate_resize(size(px(1094.), px(606.)));
            t.settle();
            ed.update(&mut t.cx, |e, cx| {
                e.apply(EditOp::Add(BlockKind::Chart), cx).unwrap();
            });
            t.settle();
            let at = rect(&mut v, "editor-block-ChartTabs");
            let to = point(at.left() + px(20.), at.center().y);
            let card = rect(&mut v, "editor-card-ChartTabs").center();
            let before = ed.read_with(&t.cx, |e, _| e.record.draft.view().clone());
            drag(&mut v, card, to);
            rect(&mut v, "editor-no-room");
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.record.draft.view().clone()),
                before
            );
        },
    );
}
