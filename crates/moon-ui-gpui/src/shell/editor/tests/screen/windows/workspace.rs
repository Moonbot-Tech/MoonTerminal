//! Exercise the two painted surfaces through the window's real input dispatcher.

use super::*;

/// A release can be delivered without a final motion on a platform that coalesces input.
fn drop_at(t: &mut Terminal, v: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    drag(v, from, to);
    v.simulate_mouse_up(to, LEFT, Modifiers::none());
    t.settle();
}

/// Open the window for block edits while the current desktop stays untouched.
fn open(t: &mut Terminal, item: PresetWindow) -> (Entity<Editor>, VisualTestContext) {
    let ed = desk(t, item);
    let mut v = view(t);
    click(&mut v, "moon-tab:1");
    click(&mut v, "editor-win-open-1");
    t.settle();
    (ed, v)
}

/// Pressing the frame title should make the next library card belong to this window.
#[test]
fn the_title_refocuses_the_floating_workspace_before_adding_a_card() {
    run(
        concat!(
            module_path!(),
            "::the_title_refocuses_the_floating_workspace_before_adding_a_card"
        ),
        |t| {
            let (ed, mut v) = open(t, child());
            click(&mut v, "editor-block-Log");
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.record.draft.focused_window()),
                DockId::Main
            );
            click(&mut v, "editor-float-header");
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.record.draft.focused_window()),
                DockId::Window(child().id)
            );
            click(&mut v, "editor-card-BtcMini");
            t.settle();
            assert!(
                set(t, &ed).windows[0]
                    .dock
                    .panel_names()
                    .contains(&"BtcMini".to_owned())
            );
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.record.draft.view().dock.panel_names()),
                ["Orders", "Log"]
            );
        },
    );
}

/// A tab crossing surfaces keeps its settings and returns to the preceding position on undo.
#[test]
fn drag_between_the_window_and_the_main_dock_in_both_directions() {
    run(
        concat!(
            module_path!(),
            "::drag_between_the_window_and_the_main_dock_in_both_directions"
        ),
        |t| {
            let real = t.cx.update(|c| c.windows());
            let (ed, mut v) = open(t, child());
            let original = set(t, &ed);
            let body = rect(&mut v, "editor-float-body");
            assert_eq!(body.size, size(px(708.), px(454.)));
            inside(body, rect(&mut v, "editor-preview-Report"));
            let report = rect(&mut v, "editor-block-Report").center();
            let log = rect(&mut v, "editor-block-Log").center();
            assert!(!body.contains(&log));
            drop_at(t, &mut v, report, log);
            assert_eq!(set(t, &ed).windows[0].dock.panel_names(), ["News"]);
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.record.draft.view().dock.panel_names()),
                ["Orders", "Log", "Report"]
            );
            let report = rect(&mut v, "editor-tab-Report").center();
            assert!(!body.contains(&report));
            let news = rect(&mut v, "editor-block-News").center();
            drop_at(t, &mut v, report, news);
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.record.draft.view().dock.panel_names()),
                ["Orders", "Log"]
            );
            assert_eq!(
                set(t, &ed).windows[0].dock.panel_names(),
                ["News", "Report"]
            );
            inside(body, rect(&mut v, "editor-tab-News"));
            inside(body, rect(&mut v, "editor-tab-Report"));
            click(&mut v, "editor-tab-News");
            t.settle();
            inside(body, rect(&mut v, "editor-preview-News"));
            rect(&mut v, "editor-back");
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.selected.clone()).as_deref(),
                Some("News")
            );
            click(&mut v, "editor-tab-Report");
            click(&mut v, "editor-undo");
            assert_eq!(set(t, &ed).windows[0].dock.panel_names(), ["News"]);
            click(&mut v, "editor-undo");
            assert_eq!(set(t, &ed), original);
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
            click(&mut v, "editor-float-close");
            assert!(v.debug_bounds("editor-float").is_none());
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.record.draft.focused_window()),
                DockId::Main
            );
            assert_eq!(t.cx.update(|c| c.windows()), real);
        },
    );
}

/// A projected divider must count unscaled pixels in the draft and remain a single undo step.
#[test]
fn the_floating_dock_scales_one_way_and_pointer_input_scales_back() {
    run(
        concat!(
            module_path!(),
            "::the_floating_dock_scales_one_way_and_pointer_input_scales_back"
        ),
        |t| {
            let mut item = child();
            item.rect = GeomRect {
                x: 20,
                y: 30,
                w: 1800,
                h: 940,
                ..item.rect
            };
            let (ed, mut v) = open(t, item);
            let before = set(t, &ed);
            let scene = rect(&mut v, "editor-scene");
            let body = rect(&mut v, "editor-float-body");
            let k = body.size.width.as_f32() / 1798.;
            assert!(k < 0.9 && k > 0.3);
            assert!((body.size.height.as_f32() - 904. * k).abs() < 1.5);
            inside(scene, rect(&mut v, "editor-float"));
            let news = rect(&mut v, "editor-block-News");
            let report = rect(&mut v, "editor-block-Report");
            let gap = rect(&mut v, "editor-win-gap-0");
            assert!((gap.size.width.as_f32() - 8. * k).abs() < 1.1);
            assert!((gap.left() - news.right()).abs() <= px(1.));
            assert!((gap.right() - report.left()).abs() <= px(1.));
            let from = gap.center();
            let to = from + point(px(72.), px(0.));
            drag(&mut v, from, from + point(px(32.), px(0.)));
            v.simulate_mouse_move(to, LEFT, Modifiers::none());
            t.settle();
            rect(&mut v, "editor-readout");
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            assert!(
                (rect(&mut v, "editor-block-News").size.width - news.size.width - px(72.)).abs()
                    <= px(2.)
            );
            assert_eq!(set(t, &ed).windows[0].rect, before.windows[0].rect);
            click(&mut v, "editor-undo");
            assert_eq!(set(t, &ed), before);
            assert_eq!(rect(&mut v, "editor-block-News"), news);
            let corner = rect(&mut v, "editor-float-se").center();
            let to = corner - point(px(96.) * k, px(64.) * k);
            drop_at(t, &mut v, corner, to);
            let r = set(t, &ed).windows[0].rect;
            assert!(r.w.abs_diff(1704) <= 2 && r.h.abs_diff(876) <= 2, "{r:?}");
            click(&mut v, "editor-undo");
            assert_eq!(set(t, &ed), before);
        },
    );
}

/// Moving the editor frame changes no monitor position. Resizing changes only the touched edge.
#[test]
fn moving_an_editor_frame_is_local_but_its_edge_changes_the_saved_size() {
    run(
        concat!(
            module_path!(),
            "::moving_an_editor_frame_is_local_but_its_edge_changes_the_saved_size"
        ),
        |t| {
            let (ed, mut v) = open(t, child());
            let saved = set(t, &ed);
            let scene = rect(&mut v, "editor-scene");
            let initial = rect(&mut v, "editor-float");
            let header = rect(&mut v, "editor-float-header");
            let far = point(scene.right() + px(620.), scene.bottom() + px(410.));
            drop_at(t, &mut v, header.center(), far);
            let moved = rect(&mut v, "editor-float");
            inside(scene, moved);
            assert!(moved.left() > initial.left() && moved.top() > initial.top());
            assert_eq!(set(t, &ed), saved);
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
            for (edge, expected) in [
                ("editor-float-e", (774, 490)),
                ("editor-float-s", (710, 531)),
            ] {
                let from = rect(&mut v, edge).center();
                drop_at(t, &mut v, from, from + point(px(64.), px(41.)));
                let r = set(t, &ed).windows[0].rect;
                assert_eq!((r.w, r.h), expected);
                assert_eq!((r.x, r.y), (1050, 120));
                inside(scene, rect(&mut v, "editor-float"));
                click(&mut v, "editor-undo");
                assert_eq!(set(t, &ed), saved);
            }
        },
    );
}

/// The toolbar inside a secondary chart edits that chart and its local form, never the main dock.
#[test]
fn the_child_chart_has_real_tabs_and_an_editable_book_setting() {
    use moon_core::config::presets::sections::blocks::BlockSettings;
    run(
        concat!(
            module_path!(),
            "::the_child_chart_has_real_tabs_and_an_editable_book_setting"
        ),
        |t| {
            let live = t.backend.read_with(&t.cx, |b, _| json!(b.chart_specs));
            let mut item = child();
            item.dock = copies::row(&["ChartTabs"]);
            item.rect = GeomRect {
                x: 120,
                w: 1040,
                h: 650,
                ..item.rect
            };
            let (ed, mut v) = open(t, item);
            let before = set(t, &ed);
            inside(
                rect(&mut v, "editor-float-body"),
                rect(&mut v, "editor-chart-plus-ChartTabs"),
            );
            click(&mut v, "editor-chart-plus-ChartTabs");
            t.settle();
            click(&mut v, "editor-chart-add-ChartTabs");
            t.settle();
            let chart = |t: &Terminal| {
                ed.read_with(&t.cx, |e, _| {
                    assert_eq!(e.record.draft.view().dock.panel_names(), ["Orders", "Log"]);
                    let Some(BlockSettings::Chart(block)) =
                        &e.record.draft.view().blocks.entries["ChartTabs"].settings
                    else {
                        panic!("missing chart settings")
                    };
                    block.clone()
                })
            };
            let two = chart(t);
            assert_eq!(two.tabs.len(), 2);
            click(&mut v, "editor-chart-tab-ChartTabs-1");
            t.settle();
            let field = rect(&mut v, "editor-field-book");
            let p = point(field.left() + px(12.), field.center().y);
            v.simulate_mouse_move(p, None, Modifiers::none());
            v.simulate_click(p, Modifiers::none());
            t.settle();
            let edited = chart(t);
            assert_eq!(edited.tabs[0], two.tabs[0]);
            assert_ne!(edited.tabs[1].view, two.tabs[1].view);
            click(&mut v, "editor-undo");
            assert_eq!(chart(t).tabs, two.tabs);
            click(&mut v, "editor-undo");
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.is_changed()));
            assert_eq!(set(t, &ed), before);
            assert_eq!(
                live,
                t.backend.read_with(&t.cx, |b, _| json!(b.chart_specs))
            );
        },
    );
}

/// Open a remote workspace on a large display at the smallest supported local viewport.
fn projected(
    t: &mut Terminal,
    mut child: PresetWindow,
    width: u32,
    height: u32,
) -> (Entity<Editor>, VisualTestContext) {
    use crate::shell::editor::tests::TestMonitors;
    use moon_core::config::presets::sections::windows::placement::Monitor;
    let monitor = Monitor {
        id: Uuid::from_u128(840),
        work: (0, 0, 3840, 3000),
        primary: true,
    };
    t.cx.set_global(TestMonitors(vec![monitor]));
    t.backend
        .update(&mut t.cx, |b, _| b.layout.editor_pane_width = Some(260.));
    let mut v = view(t);
    v.simulate_resize(size(px(1094.), px(606.)));
    v.update(|w, c| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 2.),
            c,
        );
        w.set_content_zoom(2., c);
    });
    t.settle();
    child.rect = GeomRect {
        x: 0,
        y: 0,
        w: width,
        h: height,
        display_uuid: Some(monitor.id),
        ..child.rect
    };
    let ed = desk(t, child);
    click(&mut v, "moon-tab:1");
    let page = rect(&mut v, "editor-page");
    matrix::reach(&mut v, page, "editor-win-open-1");
    click(&mut v, "editor-win-open-1");
    t.settle();
    (ed, v)
}

/// A portrait preview leaves an independent move strip and a centred size readout over Blocks.
#[test]
fn a_portrait_frame_keeps_close_drag_and_live_dimensions_separate() {
    run(
        concat!(
            module_path!(),
            "::a_portrait_frame_keeps_close_drag_and_live_dimensions_separate"
        ),
        |t| {
            let mut item = child();
            item.dock = copies::row(&[]);
            let (ed, mut v) = projected(t, item, 320, 2560);
            let before = set(t, &ed);
            let header = rect(&mut v, "editor-float-header");
            let close = rect(&mut v, "editor-float-close");
            inside(header, close);
            assert!(close.left() - header.left() >= px(40.));
            let from = point(header.left() + px(12.), header.center().y).map(|p| p * 2.);
            let to = from + point(px(40.), px(0.));
            drop_at(t, &mut v, from, to);
            assert!(rect(&mut v, "editor-float-header").left() > header.left());
            assert_eq!(set(t, &ed), before);
            let corner = rect(&mut v, "editor-float-se").center().map(|p| p * 2.);
            let end = corner + point(px(12.), px(-10.));
            drag(&mut v, corner, end);
            t.settle();
            let badge = rect(&mut v, "editor-float-readout");
            let frame = rect(&mut v, "editor-float");
            inside(frame, badge);
            assert!(
                badge.size.width >= px(75.) && (badge.center().x - frame.center().x).abs() < px(2.)
            );
            assert_eq!(set(t, &ed), before);
            v.simulate_mouse_up(end, LEFT, Modifiers::none());
            t.settle();
            assert!(v.debug_bounds("editor-float-readout").is_none());
            assert_ne!(set(t, &ed).windows[0].rect, before.windows[0].rect);
            click(&mut v, "editor-float-close");
            assert!(v.debug_bounds("editor-float").is_none());
        },
    );
}

/// Projected labels need real padding and a reachable alternative to an invisible tab.
#[test]
fn a_projected_strip_counts_only_tabs_that_fit_the_visible_width() {
    run(
        concat!(
            module_path!(),
            "::a_projected_strip_counts_only_tabs_that_fit_the_visible_width"
        ),
        |t| {
            let mut item = child();
            item.dock.center = PresetNode::Tabs {
                panels: vec![
                    "News".into(),
                    "Report".into(),
                    "Assets".into(),
                    "BtcMini".into(),
                ],
                active: Some("News".into()),
            };
            let (_ed, mut v) = projected(t, item, 3840, 2000);
            let active = rect(&mut v, "editor-tab-News");
            let more = rect(&mut v, "editor-overflow-News");
            assert!(active.size.width >= px(32.) && active.size.height >= px(29.));
            assert!(more.left() >= active.right() - px(1.) && more.size.width >= px(23.));
            inside(rect(&mut v, "editor-float-body"), more);
            click(&mut v, "editor-overflow-News");
            t.settle();
            let page = rect(&mut v, "editor-page");
            matrix::reach(&mut v, page, "editor-dock-tab-2");
            click(&mut v, "editor-dock-tab-2");
            t.settle();
            rect(&mut v, "editor-block-Assets");
        },
    );
}

/// The permanent edit cue spans the header and the corner retains its larger input area.
#[test]
fn the_edit_accent_covers_the_header_and_the_corner_has_an_inset_mark() {
    run(
        concat!(
            module_path!(),
            "::the_edit_accent_covers_the_header_and_the_corner_has_an_inset_mark"
        ),
        |t| {
            let (_ed, mut v) = open(t, child());
            let header = rect(&mut v, "editor-float-header");
            let strip = rect(&mut v, "editor-float-accent");
            inside(header, strip);
            assert_eq!(strip.size.height, px(2.));
            assert_eq!(strip.size.width, header.size.width);
            let grip = rect(&mut v, "editor-float-se");
            let mark = rect(&mut v, "editor-float-grip");
            inside(grip, mark);
            assert_eq!(grip.size, size(px(15.), px(15.)));
            assert_eq!(mark.size, size(px(7.), px(7.)));
            assert!(mark.right() < grip.right() && mark.bottom() < grip.bottom());
        },
    );
}

/// A projected child remains inside the work surface even at the narrowest AUTO rail.
#[test]
fn the_floating_editor_cannot_cover_the_auto_rail_or_the_inspector_at_minimum() {
    run(
        concat!(
            module_path!(),
            "::the_floating_editor_cannot_cover_the_auto_rail_or_the_inspector_at_minimum"
        ),
        |t| {
            let mut v = view(t);
            v.simulate_resize(size(px(1094.), px(606.)));
            v.update(|w, c| {
                moon_ui::MoonTheme::install_config(
                    crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 2.),
                    c,
                );
                w.set_content_zoom(2., c);
            });
            t.settle();
            let item = child();
            let expected = item.rect;
            let desktop = WindowsSection {
                windows: vec![item],
                main: None,
            };
            let ed = with_entries(
                t,
                PresetMode::Auto,
                copies::row(&["Orders"]),
                Sections::from([("auto_windows".into(), json!(desktop))]),
            );
            click(&mut v, "moon-tab:1");
            let page = rect(&mut v, "editor-page");
            matrix::reach(&mut v, page, "editor-win-open-1");
            click(&mut v, "editor-win-open-1");
            t.settle();
            let scene = rect(&mut v, "editor-scene");
            let frame = rect(&mut v, "editor-float");
            inside(scene, frame);
            assert!(frame.left() >= rect(&mut v, "editor-rail").right());
            assert!(frame.right() <= rect(&mut v, "editor-pane").left());
            inside(frame, rect(&mut v, "editor-float-close"));
            let body = rect(&mut v, "editor-float-body");
            inside(body, rect(&mut v, "editor-block-News"));
            inside(body, rect(&mut v, "editor-block-Report"));
            assert_eq!(set(t, &ed).windows[0].rect, expected);
            click(&mut v, "editor-float-close");
            assert!(v.debug_bounds("editor-float").is_none());
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
        },
    );
}
