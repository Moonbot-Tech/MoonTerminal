//! Crowded strips must preserve both navigation and the real insertion index.

use super::*;
use moon_core::config::presets::{
    Axis,
    sections::blocks::{BlockEntry, BlocksSection},
};

/// Root restores the theme zoom on every render. Check the real content size after it settles.
fn minimum(t: &mut Terminal, view: &mut VisualTestContext, zoom: f32) {
    view.simulate_resize(size(px(1094.), px(606.)));
    view.update(|w, app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, zoom),
            app,
        );
        w.set_content_zoom(zoom, app);
    });
    t.settle();
    assert_eq!(
        view.update(|w, _| w.viewport_size()),
        size(px(1094. / zoom), px(606. / zoom)),
    );
}

/// Start with the last member on top, so the first painted tab has a nonzero model index.
fn crowded() -> PresetTopology {
    let mut dock = copies::row(&[]);
    dock.center = PresetNode::Tabs {
        panels: (0..20).map(|i| format!("Orders~{i:04}")).collect(),
        active: Some("Orders~0019".into()),
    };
    dock
}

/// Collapsing twenty faces into unusable slivers must not hide a covered tab or misplace a drop.
#[test]
fn crowded_dock_reveals_its_members_and_inserts_at_the_marker() {
    run(
        concat!(
            module_path!(),
            "::crowded_dock_reveals_its_members_and_inserts_at_the_marker"
        ),
        |t| {
            let ed = attach(t, PresetMode::Manual, crowded());
            let mut v = view(t);
            minimum(t, &mut v, 2.);
            let tab = rect(&mut v, "editor-tab-Orders~0019");
            assert!(tab.size.width > px(32.));
            let more = rect(&mut v, "editor-overflow-Orders~0019");
            assert!(more.left() >= tab.right());
            click(&mut v, "editor-overflow-Orders~0019");
            t.settle();
            let page = rect(&mut v, "editor-page");
            matrix::reach(&mut v, page, "editor-dock-tab-19");
            matrix::reach(&mut v, page, "editor-dock-tab-0");
            click(&mut v, "editor-dock-tab-0");
            t.settle();
            rect(&mut v, "editor-block-Orders~0000");
            ed.update(&mut t.cx, |e, cx| {
                e.select(Some("Orders~0019".into()), cx);
                e.select(None, cx);
            });
            minimum(t, &mut v, 1.);
            let tab = rect(&mut v, "editor-tab-Orders~0019");
            let from = rect(&mut v, "editor-card-BtcMini").center();
            let at = point(tab.left() + px(2.), tab.center().y);
            drag(&mut v, from, at);
            assert!((rect(&mut v, "editor-caret").center().x - tab.left()).abs() <= px(1.));
            v.simulate_mouse_up(at, LEFT, Modifiers::none());
            t.settle();
            ed.read_with(&t.cx, |e, _| {
                let PresetNode::Tabs { panels, .. } = &e.record.draft.view().dock.center else {
                    panic!()
                };
                assert_eq!(&panels[18..], ["Orders~0018", "BtcMini", "Orders~0019"]);
            });
        },
    );
}

/// Ask the actual widget for its intrinsic width independently of the editor's width override.
struct NaturalTab(String);

impl gpui::Render for NaturalTab {
    /// Omit the override so MoonUI lays out its own typeface, active weight and padding.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        moon_ui::MoonTabStrip::new("reference")
            .padding_left(0.)
            .gap(0.)
            .item(moon_ui::MoonTabItem::new(self.0.clone()).selected(true))
    }
}

/// A narrow-glyph caption must fit without forcing its neighbour out of the visible strip.
#[test]
fn dock_tab_reserves_the_drawn_monospace_caption() {
    run(
        concat!(
            module_path!(),
            "::dock_tab_reserves_the_drawn_monospace_caption"
        ),
        |t| {
            let text = "i".repeat(30);
            let mut blocks = BlocksSection::default();
            blocks.entries.insert(
                "Orders".into(),
                BlockEntry {
                    label: Some(text.clone()),
                    ..Default::default()
                },
            );
            with_entries(
                t,
                PresetMode::Manual,
                copies::row(&["Orders"]),
                Sections::from([("blocks".into(), json!(blocks))]),
            );
            let mut v = view(t);
            let width = rect(&mut v, "editor-tab-Orders").size.width;
            let needed =
                v.update(|_, cx| crate::design::ui_text_width(cx, &text, 10., 600., true) + 16.);
            assert!(width >= px(needed), "{width:?} < {needed}");
            let reference = t.cx.add_window(move |_, _| NaturalTab(text));
            let mut control = VisualTestContext::from_window(reference.into(), &t.cx);
            control.simulate_frame();
            let natural = rect(&mut control, "moon-tab:0").size.width;
            assert!(
                (width - natural).abs() <= px(2.),
                "editor {width:?}, MoonUI {natural:?}"
            );
        },
    );
}

/// The chart controls must never spill into the toolbar, even when the real strip has no lead.
#[test]
fn chart_actions_share_the_toolbar_row_and_fall_back_to_the_form() {
    run(
        concat!(
            module_path!(),
            "::chart_actions_share_the_toolbar_row_and_fall_back_to_the_form"
        ),
        |t| {
            let ed = with_entries(
                t,
                PresetMode::Manual,
                copies::row(&["ChartTabs"]),
                Sections::from([("chart_tabs".into(), json!(["main", "add", "custom"]))]),
            );
            let mut v = view(t);
            click(&mut v, "editor-block-ChartTabs");
            t.settle();
            let lead = rect(&mut v, "editor-chart-lead-ChartTabs");
            separate(
                &mut v,
                lead,
                &[
                    "editor-chart-tab-ChartTabs-0",
                    "editor-chart-tab-ChartTabs-1",
                    "editor-chart-close-ChartTabs-1",
                    "editor-chart-plus-ChartTabs",
                ],
            );
            minimum(t, &mut v, 2.);
            let page = rect(&mut v, "editor-page");
            matrix::reach(&mut v, page, "editor-field-tab");
            assert!(ed.read_with(&t.cx, |e, _| !e.record.draft.is_changed()));
        },
    );
}

/// Both levels of navigation remain available when even one normal title row is too tall.
#[test]
fn compressed_groups_leave_both_selectors_reachable() {
    run(
        concat!(
            module_path!(),
            "::compressed_groups_leave_both_selectors_reachable"
        ),
        |t| {
            let mut dock = copies::row(&[]);
            let first = PresetNode::Tabs {
                panels: vec!["ChartTabs".into(), "Log".into()],
                active: Some("ChartTabs".into()),
            };
            // The chart's 180 px minimum gets more of the compressed height than a table's 112.
            let rest = (0..19).map(|i| {
                (
                    PresetNode::Panel {
                        name: format!("Orders~{i:04}"),
                        bare: false,
                        fixed_px: None,
                    },
                    None,
                )
            });
            dock.center = PresetNode::Split {
                axis: Axis::Vertical,
                fixed_px: None,
                children: std::iter::once((first, None)).chain(rest).collect(),
            };
            let ed = with_entries(
                t,
                PresetMode::Manual,
                dock,
                Sections::from([("chart_tabs".into(), json!(["main", "add", "custom"]))]),
            );
            let mut v = view(t);
            minimum(t, &mut v, 2.);
            ed.update(&mut t.cx, |e, cx| e.select(Some("ChartTabs".into()), cx));
            t.settle();
            let slot = rect(&mut v, "editor-block-ChartTabs");
            assert!(slot.size.height < px(24.), "toolbar fits in {slot:?}");
            assert!(v.debug_bounds("editor-chart-tab-ChartTabs-0").is_none());
            let page = rect(&mut v, "editor-page");
            for id in [
                "editor-field-tab",
                "editor-fallback-add",
                "editor-fallback-set",
                "editor-field-dock-tab",
            ] {
                matrix::reach(&mut v, page, id);
            }
            click(&mut v, "editor-field-dock-tab");
            t.settle();
            matrix::reach(&mut v, page, "editor-dock-tab-1");
            click(&mut v, "editor-dock-tab-1");
            t.settle();
            rect(&mut v, "editor-block-Log");
        },
    );
}
