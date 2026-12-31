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
        panels: MEMBERS.iter().map(|m| m.name.clone()).collect(),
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

/// Stable selector strings let the test look up exactly what the current frame painted.
struct DockMember {
    name: String,
    tab: String,
    more: String,
    choice: String,
    caption: String,
    panel: String,
}

/// Equal panel kinds force disambiguating ordinals, including the longer two-digit ones.
static MEMBERS: std::sync::LazyLock<Vec<DockMember>> = std::sync::LazyLock::new(|| {
    (0..20)
        .map(|i| {
            let name = format!("Orders~{i:04}");
            DockMember {
                tab: format!("editor-tab-{name}"),
                more: format!("editor-overflow-{name}"),
                choice: format!("editor-dock-tab-{i}"),
                caption: format!("editor-option-dock-tab-{i}"),
                panel: format!("editor-block-{name}"),
                name,
            }
        })
        .collect()
});

/// A fixed-height parent can hide a wrapped label, so compare the tab with an
/// unconstrained MoonUI strip and inspect the actual text child of each menu item.
#[test]
fn every_crowded_dock_tab_is_reachable_at_double_zoom_in_every_language() {
    run(
        concat!(
            module_path!(),
            "::every_crowded_dock_tab_is_reachable_at_double_zoom_in_every_language"
        ),
        |t| {
            let ed = attach(t, PresetMode::Manual, crowded());
            let mut v = view(t);
            minimum(t, &mut v, 2.);
            let window = Bounds::new(Point::default(), size(px(547.), px(303.)));
            let reference = t.cx.add_window(|_, _| NaturalTab(String::new()));
            let mut sample = VisualTestContext::from_window(reference.into(), &t.cx);
            let mut current = MEMBERS.last().unwrap();
            for language in Language::ALL {
                rust_i18n::set_locale(language.code());
                v.update(|w, _| w.refresh());
                v.simulate_frame();
                for (i, member) in MEMBERS.iter().enumerate() {
                    click(&mut v, &current.more);
                    t.settle();
                    let page = rect(&mut v, "editor-page");
                    inside(window, page);
                    matrix::reach(&mut v, page, &member.choice);
                    let item = rect(&mut v, &member.choice);
                    let caption = rect(&mut v, &member.caption);
                    inside(item, caption);
                    assert!(
                        caption.size.height <= px(24.),
                        "{} {} {caption:?}",
                        language.code(),
                        member.name
                    );
                    if let Some(next) = MEMBERS.get(i + 1)
                        && let Some(sibling) = v.debug_bounds(&next.choice)
                    {
                        assert!(item.bottom() <= sibling.top() + px(0.5));
                    }
                    click(&mut v, &member.choice);
                    t.settle();
                    let panel = rect(&mut v, &member.panel);
                    inside(window, panel);
                    let tab = rect(&mut v, &member.tab);
                    let mut visible: Vec<_> = MEMBERS
                        .iter()
                        .filter(|m| v.debug_bounds(&m.tab).is_some())
                        .map(|m| m.tab.as_str())
                        .collect();
                    visible.push(&member.more);
                    if v.debug_bounds("editor-quick").is_some() {
                        visible.push("editor-quick");
                    }
                    separate(&mut v, panel, &visible);
                    let label = ed.read_with(&t.cx, |e, cx| {
                        let names = e.record.draft.view().dock.panel_names();
                        crate::shell::editor::scene::title(e, &member.name, &names, cx).to_string()
                    });
                    assert!(!label.is_empty() && !label.contains(['\n', '\r']));
                    reference
                        .update(&mut t.cx, |view, _, cx| {
                            view.0.clone_from(&label);
                            cx.notify();
                        })
                        .unwrap();
                    sample.simulate_frame();
                    let natural = rect(&mut sample, "moon-tab:0");
                    assert!(
                        natural.size.width <= tab.size.width + px(2.),
                        "{} {label:?} needs {natural:?}, painted {tab:?}",
                        language.code()
                    );
                    current = member;
                }
            }
        },
    );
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
