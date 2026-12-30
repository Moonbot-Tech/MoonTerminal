//! Only the visible front tab can offer space, including after a narrow resize.
use super::{Axis, Node, space};
use crate::{
    shell::presets::tests::{copies, terminal::Terminal},
    test_support::fixtures,
};
use gpui::{VisualTestContext, px};

const GROUP: &str = "UNIT_01";

/// Measure real notices in a window with independent synthetic chart settings.
fn run(test: &str, check: fn(&mut Terminal, &mut VisualTestContext)) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            let _en = crate::test_locale::force("en");
            let mut cx = Terminal::app();
            let backend = cx.update(|app| fixtures::backend_with_cores(3, app));
            backend.update(&mut cx, |b, _| {
                copies::seed(b);
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), moon_core::config::WorkspaceMode::Classic);
                b.presets.group_mut(GROUP);
                b.presets_writable = true;
                b.persist_allowed = true;
            });
            let mut t = Terminal::open(cx, backend, GROUP, [1400., 900.], None);
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            check(&mut t, &mut v);
        })
    });
}

/// A name with internal spaces must remain distinct in both the notice and its full tooltip.
#[test]
fn notice_keeps_spaces_between_the_words_of_a_name() {
    run(
        concat!(
            module_path!(),
            "::notice_keeps_spaces_between_the_words_of_a_name"
        ),
        |t, v| {
            t.act(|s, _, c| s.inform("Alpha Beta".into(), c));
            let short = v.debug_bounds("preset-info").unwrap();
            t.act(|s, _, c| s.inform("Alpha    Beta".into(), c));
            let spaced = v.debug_bounds("preset-info").unwrap();
            assert!(spaced.size.width > short.size.width);
            assert_eq!(spaced.size.height, short.size.height);
        },
    );
}

/// Keep the same dock and message throughout. Only the displayed Add's band changes.
#[test]
fn notice_tracks_the_visible_add_volume_without_a_dock_change() {
    use moon_core::config::presets::{
        PresetMode,
        sections::{blocks::BlockSettings, chart_tabs::TabKind},
    };
    run(
        concat!(
            module_path!(),
            "::notice_tracks_the_visible_add_volume_without_a_dock_change"
        ),
        |t, v| {
            let mode = PresetMode::Manual;
            let mut blocks = copies::charts(mode);
            blocks.entries.remove("ChartTabs~copy");
            let Some(BlockSettings::Chart(chart)) =
                &mut blocks.entries.get_mut("ChartTabs").unwrap().settings
            else {
                panic!()
            };
            let mut add = chart.tabs[0].clone();
            add.id = "add".into();
            add.kind = TabKind::Add;
            chart.shown = Some(add.id.clone());
            chart.tabs.push(add);
            copies::choose(t, mode, &copies::row(&["ChartTabs"]), blocks);
            let panel = t.backend.read_with(&t.cx, |b, _| {
                let host = &b.preset_charts[GROUP].by_name["ChartTabs"];
                assert!(host.numbered);
                host.panes
                    .first()
                    .expect("visible Add")
                    .pane
                    .upgrade()
                    .unwrap()
            });
            t.act(|s, _, c| s.inform("Information".into(), c));
            let mut bottom = |fraction| {
                panel.update(&mut t.cx, |p, c| {
                    let mut graphics = p.effective_chart_graphics(c);
                    graphics.candle_volume_height = fraction;
                    graphics.candle_volume_sides = true;
                    p.set_chart_graphics(Some(graphics), c);
                });
                t.settle();
                v.debug_bounds("preset-info").unwrap().bottom()
            };
            let low = bottom(0.10);
            let high = bottom(0.45);
            assert!(high + px(100.) < low, "{high:?}, {low:?}");
            assert_eq!(bottom(0.10), low);
        },
    );
}

#[test]
fn two_notices_avoid_hidden_charts_narrow_columns_and_volume_bands() {
    let hidden = Node::Tabs {
        panels: vec!["ChartTabs".into(), "Orders".into()],
        active: Some("Orders".into()),
    };
    let copy = Node::Panel {
        name: "ChartTabs~copy".into(),
        fixed_px: None,
        bare: false,
    };
    let area = [112., 48., 800., 420.];
    let need = [250., 100.];
    assert!(space(&hidden, area, 6., need, 0.25).is_none());
    let root = Node::Split {
        axis: Axis::Horizontal,
        fixed_px: None,
        children: vec![(hidden, Some(300.)), (copy, None)],
    };
    let [x, bottom, width] = space(&root, area, 6., need, 0.25).expect("chart");
    assert!(x >= 412. && width >= 250. && x + width <= 912.);
    assert!(bottom <= 363. && bottom > 148.);
    assert!(space(&root, [112., 48., 478., 420.], 6., need, 0.25).is_none());
    assert_eq!(
        space(&Node::Empty, area, 6., need, 0.25),
        Some([112., 468., 800.])
    );
}

/// A miss is cached too. Resizing, changing the requested footprint or switching tabs
/// invalidates that decision without involving any unrelated picker revision.
#[test]
fn notice_anchor_is_measured_once_per_geometry_and_dock_change() {
    let notices = super::Notices::default();
    let extent = [0., 40., 800., 540.];
    let need = [240., 96.];
    let point = [10., 480., 440.];
    assert_eq!(
        notices.anchor(extent, need, 0.25, || Some(point)),
        Some(point)
    );
    assert_eq!(
        notices.anchor(extent, need, 0.25, || panic!("duplicate dump")),
        Some(point)
    );
    let narrow = [0., 40., 210., 540.];
    assert_eq!(notices.anchor(narrow, need, 0.25, || None), None);
    assert_eq!(
        notices.anchor(narrow, need, 0.25, || panic!("duplicate miss")),
        None
    );
    let smaller = [180., 96.];
    assert_eq!(
        notices.anchor(narrow, smaller, 0.25, || Some(point)),
        Some(point)
    );
    assert_eq!(notices.anchor(narrow, smaller, 0.5, || None), None);
    notices.dock_changed();
    assert_eq!(
        notices.anchor(narrow, smaller, 0.5, || Some(point)),
        Some(point)
    );
}
