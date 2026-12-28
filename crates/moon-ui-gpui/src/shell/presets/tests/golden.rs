//! Frozen v1 workspace observations from real dock frames at three logical sizes.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;
use serde_json::{Value, json};

const FIXTURES: [&str; 9] = [
    "style_moonbot",
    "arbitrage",
    "scalping",
    "full_auto",
    "user_tabs",
    "user_controls",
    "user_sides",
    "user_columns",
    "user_auto",
];
const EXTENTS: [[u32; 2]; 3] = [[1094, 606], [1600, 900], [2560, 1440]];
const ROOT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../moon-core/src/config/presets/fixtures/v1"
);

/// Only the foreground panel has bounds. Closed roots still own their tabs.
#[derive(Serialize)]
struct Observed {
    panels: BTreeMap<String, [i32; 4]>,
    tabs: Vec<Value>,
    closed: Vec<String>,
    controls: Vec<&'static str>,
    size_buttons: usize,
    sell_buttons: usize,
    silence_hidden_hotkeys: bool,
    chart_tabs: Value,
    chart_view: Value,
    columns: Value,
    exchange_books: Value,
    rail_width: Option<f32>,
}

/// Keep the version-specific adapters here so migration can reuse the same observations.
fn observe(fixture: &str, extent: [u32; 2]) -> Observed {
    use std::rc::Rc;

    use gpui::{AppContext, InteractiveElement, IntoElement, Styled, div, px, size};
    use moon_core::config::presets::sections::{
        chart_tabs, chart_view::ChartViews, lite::LiteSectionPayload,
    };
    use moon_core::config::presets::{PresetMode, PresetNode, PresetTopology, parse_local_preset};
    use moon_core::config::{ChartBucket, WindowLayout};
    use moon_ui::{DockArea, MoonDockPanel, PanelView};

    use crate::chrome::lite::{LiteControl, LiteView};
    use crate::persistence::{chart_persist::ChartTabSpec, dock_persist::DOCK_VERSION};
    use crate::shell::presets::{DockFit, sections, topology};

    /// Keep the order and selection from the installed dock, including temporary groups.
    fn groups(node: &PresetNode, tabs: &mut Vec<Value>) {
        match node {
            PresetNode::Tabs { panels, active } => {
                tabs.push(json!({"panels": panels, "active": active}));
            }
            PresetNode::Split { children, .. } => {
                for (child, _) in children {
                    groups(child, tabs);
                }
            }
            PresetNode::Panel { .. } | PresetNode::Empty => {}
        }
    }

    let preset = parse_local_preset(fixture).expect("v1 preset");
    let auto = preset.mode == PresetMode::Auto;
    let key = if auto { "auto_dock" } else { "manual_dock" };
    let mut tree: PresetTopology =
        serde_json::from_value(preset.sections[key].clone()).expect("dock");
    let report = sections::manual_dock::available(&mut tree, &[], auto);
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    let extent = extent.map(|px| px as f32);
    let names: Vec<_> = tree
        .panel_names()
        .iter()
        .map(|name| match name.as_str() {
            "ChartTabs" => "ChartTabs",
            "Detects" => "Detects",
            "DetectsStrip" => "DetectsStrip",
            other => {
                crate::panels::registry::find(other)
                    .expect("registered panel")
                    .name
            }
        })
        .collect();

    crate::test_locale::warm();
    let mut cx = gpui::TestAppContext::single();
    cx.update(moon_ui::init);
    let mut area = None;
    let window = cx.open_window(size(px(extent[0]), px(extent[1])), |window, cx| {
        let dock = cx.new(|cx| DockArea::new("golden", Some(DOCK_VERSION), window, cx));
        area = Some(dock.clone());
        moon_ui::Root::new(dock, window, cx)
    });
    let area = area.expect("dock");
    let mut visual = gpui::VisualTestContext::from_window(window.into(), &cx);
    let (live, exchange_books) = visual.update(|window, app| {
        let mut panels: Vec<Rc<dyn PanelView>> = names
            .iter()
            .map(|&name| {
                Rc::new(
                    MoonDockPanel::new(name, name, move |_, _| {
                        div()
                            .size_full()
                            .debug_selector(|| name.into())
                            .into_any_element()
                    })
                    .show_dock_header(!matches!(name, "ChartTabs" | "DetectsStrip")),
                ) as Rc<dyn PanelView>
            })
            .collect();
        area.update(app, |dock, cx| {
            if auto {
                let mut target = topology::pixels(tree.clone(), extent);
                DockFit::default().fit_shared(&mut target, extent);
                dock.apply_topology_by_name(&target, panels, window, cx);
                dock.set_pinned_leading_panels(vec!["ChartTabs".into()], cx);
                sections::manual_dock::activate_layout(&tree, dock, window, cx);
            } else {
                sections::manual_dock::install(
                    dock,
                    cx,
                    window,
                    &tree,
                    extent,
                    &mut panels,
                    |name| panic!("missing stand-in for {name}"),
                )
                .expect("manual dock");
            }
        });
        let style = app.new(|_| None);
        sections::manual_dock::apply_book(&tree, &style, app);
        window.draw(app).clear();
        (
            topology::raw_pixels(&area.read(app).dump(app)),
            json!(style.read(app)),
        )
    });
    let mut tabs = Vec::new();
    let mut closed = Vec::new();
    groups(&live.center, &mut tabs);
    for (side, shut) in [
        (&live.left, live.left_closed),
        (&live.right, live.right_closed),
        (&live.bottom, live.bottom_closed),
    ] {
        if let Some((node, _)) = side {
            groups(node, &mut tabs);
            if shut {
                closed.extend(
                    PresetTopology {
                        center: node.clone(),
                        ..Default::default()
                    }
                    .panel_names(),
                );
            }
        }
    }
    let panels: BTreeMap<_, _> = names
        .into_iter()
        .filter_map(|name| {
            let b = visual.debug_bounds(name)?;
            let rect = [b.origin.x, b.origin.y, b.size.width, b.size.height];
            Some((name.to_owned(), rect.map(|p| f32::from(p).round() as i32)))
        })
        .collect();
    assert!(!panels.is_empty(), "no panel drawn for {}", preset.id.0);

    const GROUP: &str = "GROUP_A";
    let mut layout = WindowLayout::default();
    let lite: LiteSectionPayload = preset
        .sections
        .get("lite")
        .map(|v| serde_json::from_value(v.clone()).expect("lite"))
        .unwrap_or_default();
    let silence_hidden_hotkeys = lite.silence_hidden_hotkeys;
    sections::lite::restore(&mut layout, GROUP, lite, false);
    let view = LiteView::for_group(&layout, GROUP);
    let controls = LiteControl::ALL
        .into_iter()
        .filter(|control| view.shows(*control))
        .map(LiteControl::key)
        .collect();

    let columns = preset.sections.get("columns").map(|v| {
        let columns = serde_json::from_value(v.clone()).expect("columns");
        sections::columns::update(&mut layout, GROUP, &columns);
        let mut docks = Default::default();
        sections::columns::store_order(&mut docks, GROUP, &columns.orders.order);
        sections::columns::saved(&layout, GROUP, docks.get(GROUP))
    });
    let chart_tabs = preset.sections.get("chart_tabs").map(|v| {
        let (kinds, skipped) = chart_tabs::split(v).expect("chart tabs");
        assert!(skipped.is_empty());
        kinds
    });
    let chart_view = preset.sections.get("chart_view").map(|v| {
        let views: ChartViews = serde_json::from_value(v.clone()).expect("chart view");
        let mut specs = vec![ChartTabSpec::new(GROUP.into(), 0, ChartBucket::Shared)];
        if views.add_to.is_some() {
            specs.push(ChartTabSpec::new(GROUP.into(), 1, ChartBucket::Shared));
        }
        if views.compare.is_some() {
            let mut compare = ChartTabSpec::new(GROUP.into(), 2, ChartBucket::Shared);
            compare.compare_anchor = Some((1, "XALPHAUSDT".into()));
            specs.push(compare);
        }
        crate::chart_tabs::presets::update_closed(&mut specs, GROUP, &views);
        sections::chart_view::saved(GROUP, &layout, &specs)
    });
    Observed {
        panels,
        tabs,
        closed,
        controls,
        size_buttons: view.size_buttons(),
        sell_buttons: view.sell_buttons(),
        silence_hidden_hotkeys,
        chart_tabs: json!(chart_tabs),
        chart_view: json!(chart_view),
        columns: json!(columns),
        exchange_books,
        rail_width: auto.then(|| tree.auto_rail_width()),
    }
}

/// Read the same files in both paths so a missing fixture cannot silently drop a case.
fn measurements(name: &str) -> Value {
    let text = std::fs::read_to_string(Path::new(ROOT).join(format!("{name}.json")))
        .expect("preset fixture");
    let mut sizes = BTreeMap::new();
    for [w, h] in EXTENTS {
        sizes.insert(format!("{w}x{h}"), observe(&text, [w, h]));
    }
    // Decode both sides at JSON precision, including chart settings stored as f32.
    let bytes = serde_json::to_vec(&sizes).expect("frame values");
    serde_json::from_slice(&bytes).expect("frame JSON")
}

/// Pin the user-visible result even if the new model stores the same data differently.
#[test]
fn v1_workspaces_match_drawn_frames() {
    for name in FIXTURES {
        let path = Path::new(ROOT).join(format!("{name}.expected.json"));
        let expected: Value = serde_json::from_slice(&std::fs::read(path).expect("golden file"))
            .expect("golden JSON");
        let actual = measurements(name);
        for [w, h] in EXTENTS {
            let size = format!("{w}x{h}");
            let frame = &actual[&size];
            let saved = &expected[&size];
            for (panel, bounds) in frame["panels"].as_object().expect("panels") {
                assert_eq!(bounds, &saved["panels"][panel], "{name} {size} {panel}");
            }
            for (key, value) in frame.as_object().expect("frame") {
                assert_eq!(value, &saved[key], "{name} {size} {key}");
            }
        }
        assert_eq!(actual, expected, "{name}");
    }
}

/// Re-record only when deliberately accepting a new reference layout.
#[test]
#[ignore = "writes the frozen v1 comparison files"]
fn write_v1_goldens() {
    for name in FIXTURES {
        let text = serde_json::to_string_pretty(&measurements(name)).expect("golden JSON");
        let path = Path::new(ROOT).join(format!("{name}.expected.json"));
        std::fs::write(path, text + "\n").expect("write golden");
    }
}
