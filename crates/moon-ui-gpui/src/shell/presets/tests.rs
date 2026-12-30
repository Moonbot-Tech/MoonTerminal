//! Workspace transitions against the real MoonUI dock and isolated startup authorities.

use std::rc::Rc;

use gpui::{AppContext, IntoElement, div, px, size};
use moon_core::config::presets::sections::columns::ColumnsSection;
use moon_core::config::presets::{
    Axis, LoadResult, MINE_AUTO, MINE_MANUAL, PresetId, PresetMode, PresetNode, PresetState,
    PresetTopology, Sections,
};
use moon_core::config::{DetectViewFile, LiteCfg, ProfileAge, WindowLayout};
use moon_ui::{
    DockArea, DockAreaState, DockTopologyByName, DockTopologyNode, MoonDockPanel, PanelInfo,
    PanelState, PanelView,
};
use serde_json::json;

use super::sections::{columns, manual_dock};
use super::{OrderGuards, boot_state, topology};
use crate::persistence::{dock_persist::DOCK_VERSION, table_persist};

mod bench;
pub(in crate::shell) mod copies;
mod detached;
mod drags;
mod editor;
mod editor_sync;
mod folded;
mod golden;
mod keep_choice;
mod live_bars;
mod profile_golden;
mod restart;
mod row_edits;
mod strip;
mod switch_golden;
pub(crate) mod terminal;
mod upgrade;
pub(crate) mod windows;

impl super::Shell {
    /// Apply a sibling's AUTO switch through the same pending-tab decision as the picker.
    pub(crate) fn check_pending_add(
        &mut self,
        group: &str,
        w: &mut gpui::Window,
        c: &mut gpui::Context<Self>,
    ) {
        use moon_core::config::presets::{Preset, PresetName};
        let id = PresetId::user("tabs");
        let mut state = PresetState::default();
        state.users.push(Preset {
            id: id.clone(),
            name: PresetName::Text("Tabs".into()),
            description: PresetName::default(),
            mode: PresetMode::Auto,
            sections: Sections::from([("chart_tabs".into(), json!(["main", "add"]))]),
        });
        let mut lease = self.lease(PresetMode::Auto, w, c);
        lease.apply_auto_groups(
            &mut state,
            &id,
            vec![group.to_owned(), "UNIT_ABSENT".into()],
        );
        assert!(state.groups["UNIT_ABSENT"].pending_auto_add);
        assert!(!state.groups[group].pending_auto_add);
    }
}

/// A retired built-in cannot leave the picker without an active row after restart.
#[test]
fn live5_missing_builtin_reopens_the_mode_default() {
    let mut state = PresetState::default();
    state.group_mut("GROUP_A").active_manual = PresetId::builtin("full");
    state.group_mut("GROUP_B").active_manual = PresetId::builtin("scalping");
    let (state, dirty, _) = boot_state(
        LoadResult::Loaded(Box::new(state)),
        ProfileAge::FirstRun,
        &["GROUP_A".into(), "GROUP_B".into()],
        &WindowLayout::default(),
        &Default::default(),
        None,
        &DetectViewFile::default(),
    );
    assert_eq!(
        state.active("GROUP_A", PresetMode::Manual),
        PresetId::builtin("style_moonbot")
    );
    assert!(dirty && state.groups["GROUP_A"].pending_manual_apply);
    assert_eq!(
        state.active("GROUP_B", PresetMode::Manual),
        PresetId::builtin("scalping")
    );
}

/// A pre-upgrade journal stored visibility separately and only the report's live schema.
/// Reading the same dock through the smaller host must not turn either personal row dirty.
#[test]
fn legacy_personal_picker_ignores_absent_report_keys_but_tracks_real_edits() {
    let group = "GROUP_A";
    let mut layout = WindowLayout::default();
    layout.groups.insert(
        group.into(),
        serde_json::from_value(json!({
            "x": 0, "y": 0, "w": 1600, "h": 1200
        }))
        .expect("window"),
    );
    let extent = [1500., 1080.];
    let columns = json!({
        "orders": {"order":["core", "side"], "visible":["core"]},
        "report": {"order":["buydate", "id", "coin"], "visible":["buydate", "coin"]}
    });
    let mut live = columns.clone();
    live["orders"]["visible"] = json!([]);
    live["report"]["visible"] = json!([]);
    live["report"]["order"] = json!(["buydate", "coin"]);
    let dock = |active: Option<&str>, height: f32| {
        json!({"center":{
            "kind":"split", "axis":"vertical", "children":[
                [{"kind":"tabs", "panels":["ChartTabs","Report"], "active":active},null],
                [{"kind":"panel","name":"Orders"}, 240.0_f32 / height]
            ]
        }})
    };
    let journal = json!({
        "active_auto": MINE_AUTO,
        "auto_baselines": {(MINE_AUTO): {"auto_dock":dock(None, 1200.)}},
        "auto_memory": {(MINE_AUTO): {"auto_dock":dock(Some("Report"), extent[1])}},
        "groups": {(group): {"personal_auto_tab":"Report", "memory":{
            (MINE_AUTO): {"columns":live}, (MINE_MANUAL): {"columns":live}
        }}},
        "baselines": {(group): {
            (MINE_AUTO): {"columns":columns}, (MINE_MANUAL): {"columns":columns}
        }}
    });
    let (mut state, _, _) = boot_state(
        LoadResult::Loaded(serde_json::from_value(journal).expect("old profile")),
        ProfileAge::Established,
        &[group.into()],
        &layout,
        &Default::default(),
        None,
        &DetectViewFile::default(),
    );
    super::migration::measure_personal(&mut state, group, PresetMode::Auto, extent);
    for mode in [PresetMode::Auto, PresetMode::Manual] {
        let id = state.active(group, mode);
        let edited = |s: &PresetState| {
            s.edited_with(
                group,
                &id,
                |_| Sections::new(),
                |key, value| {
                    if key == "auto_dock" {
                        topology::effective(value, extent, &[], true);
                    }
                },
            )
        };
        assert!(!edited(&state), "{mode:?} after reload");
        let mut captured = columns.clone();
        captured["report"]["order"] = live["report"]["order"].clone();
        let remember = |s: &mut PresetState, cols| {
            s.remember(group, &id, Sections::from([("columns".into(), cols)]));
        };
        remember(&mut state, captured.clone());
        assert!(!edited(&state), "{mode:?} after live capture");
        for (field, value) in [
            ("order", json!(["coin", "buydate"])),
            ("visible", json!(["coin"])),
        ] {
            let mut changed = captured.clone();
            changed["report"][field] = value;
            remember(&mut state, changed);
            assert!(edited(&state), "{mode:?} missed {field}");
        }
    }
}

/// Check the delivered dock geometry independently of the preset's representation.
#[test]
fn factory_manual_split_sizes_leave_room_for_the_chart() {
    /// Collect resolved lengths from nested rows as well as root-level splits.
    fn inspect(node: &DockTopologyNode, sizes: &mut Vec<(String, f32)>) {
        if let DockTopologyNode::Split {
            items,
            sizes: lengths,
            ..
        } = node
        {
            for (child, length) in items.iter().zip(lengths) {
                if let Some(length) = length {
                    let name = match child {
                        DockTopologyNode::Panel { name } => name.as_str(),
                        DockTopologyNode::Tabs { names } if names.iter().any(|n| n == "Orders") => {
                            "Orders"
                        }
                        DockTopologyNode::Split { items, .. } if matches!(items.first(), Some(DockTopologyNode::Panel { name }) if name == "Coins") => {
                            "Coins"
                        }
                        _ => "",
                    };
                    sizes.push((name.to_owned(), *length));
                }
                inspect(child, sizes);
            }
        }
    }
    for preset in crate::presets::builtin::BUILTINS
        .iter()
        .filter(|p| p.mode == PresetMode::Manual)
    {
        let tree: PresetTopology =
            serde_json::from_value(preset.sections["manual_dock"].clone()).expect("dock");
        let mut layout = topology::pixels(tree.clone(), [2090., 1300.]);
        let original = layout.clone();
        let mut fit = super::DockFit::default();
        fit.fit(&mut layout, [2090., 1300.]);
        fit.remember_preset(&tree);
        for extent in [[1100., 760.], [2576., 1408.], [2090., 1300.]] {
            fit.fit(&mut layout, extent);
            let mut slots = Vec::new();
            inspect(&layout.center, &mut slots);
            let orders = slots
                .iter()
                .find(|(name, _)| name == "Orders")
                .expect("Orders");
            assert!(
                (orders.1 / extent[1] - 0.2).abs() < 0.0001,
                "{} {extent:?} {orders:?}",
                preset.id.0
            );
            assert_eq!(fit.preferred_topology(layout.clone()), original);
        }
        let mut sizes = Vec::new();
        inspect(&layout.center, &mut sizes);
        let dimension = |name: &str| {
            sizes
                .iter()
                .find(|(key, _)| key == name)
                .expect("sized slot")
                .1
        };
        if layout.panel_names().iter().any(|n| n == "Coins") {
            assert!((dimension("Coins") - 340.).abs() <= 2.);
            assert_eq!(dimension("BtcMini"), 205.);
        }
    }
}

/// Migration sees a window rectangle, but both live hosts exclude the chrome.
#[test]
fn picker_upgrade_preserves_unmoved_splits() {
    let group = "GROUP_A";
    let mut layout = WindowLayout::default();
    layout.groups.insert(
        group.into(),
        serde_json::from_value(json!({"x":0,"y":0,"w":1800,"h":1200})).expect("window"),
    );
    let mut changed = Vec::new();
    for (mode, key, height) in [
        (PresetMode::Manual, "manual_dock", 300.),
        (PresetMode::Auto, "auto_dock", 240.),
    ] {
        let dump = |h| DockAreaState {
            version: Some(DOCK_VERSION),
            center: PanelState::new("stack")
                .info(PanelInfo::Stack {
                    axis: 1,
                    sizes: vec![0., h],
                })
                .child(
                    PanelState::new("tabs")
                        .info(PanelInfo::tabs(1))
                        .child(PanelState::new("ChartTabs"))
                        .child(PanelState::new("Report")),
                )
                .child(PanelState::new("Orders")),
            ..Default::default()
        };
        let docks =
            crate::persistence::dock_persist::DockMap::from([(group.into(), dump(height).into())]);
        let auto = DockTopologyByName {
            center: DockTopologyNode::Split {
                horizontal: false,
                items: vec![
                    DockTopologyNode::Tabs {
                        names: vec!["ChartTabs".into(), "Report".into()],
                    },
                    DockTopologyNode::Panel {
                        name: "Orders".into(),
                    },
                ],
                sizes: vec![None, Some(height)],
            },
            left: None,
            right: None,
            bottom: None,
        };
        let (state, _, _) = boot_state(
            LoadResult::Absent,
            ProfileAge::Established,
            &[group.into()],
            &layout,
            &docks,
            Some(&auto),
            &DetectViewFile::default(),
        );
        // Reload the pre-upgrade journal, which stored fractions without their coordinate basis.
        let mut journal = json!(state);
        journal
            .as_object_mut()
            .expect("profile")
            .remove("auto_basis");
        journal["groups"][group]
            .as_object_mut()
            .expect("group")
            .remove("manual_basis");
        let (mut state, dirty, _) = boot_state(
            LoadResult::Loaded(serde_json::from_value(journal).expect("old profile")),
            ProfileAge::Established,
            &[group.into()],
            &layout,
            &docks,
            Some(&auto),
            &DetectViewFile::default(),
        );
        assert!(dirty);
        let id = state.active(group, mode);
        let extent = [1500., 1080.];
        assert!(super::migration::measure_personal(
            &mut state, group, mode, extent
        ));
        assert!(!super::migration::measure_personal(
            &mut state, group, mode, extent
        ));
        for h in [height, height + 5.] {
            let live = topology::snapshot(&dump(h), extent, &state, group, mode, &[], None);
            state.remember(group, &id, Sections::from([(key.into(), json!(live))]));
            let edited = state.edited_with(
                group,
                &id,
                |_| Sections::new(),
                |section, value| {
                    if section == key {
                        topology::effective(value, extent, &[], mode == PresetMode::Auto);
                    }
                },
            );
            if h == height && edited {
                changed.push(key);
            } else if h != height {
                assert!(edited, "missed a real resize in {mode:?}");
            }
        }
    }
    assert!(changed.is_empty(), "false edits in {changed:?}");
}

/// Returning from two built-ins must restore both inheritance and explicit Full overrides.
#[test]
fn picker_upgrade_lite_round_trip() {
    // The full Shell needs a live backend. Pin the two handoffs into the tested layout writer.
    let apply = include_str!("../presets.rs")
        .split_once("fn apply(")
        .expect("preset application")
        .1
        .split_once("for glue in GLUES")
        .expect("section dispatch")
        .0;
    assert!(apply.contains("self.inherit_lite =") && apply.contains("sections::lite::inherits("));
    let glue = include_str!("sections/lite.rs")
        .split_once("fn apply(")
        .expect("Lite adapter")
        .1;
    assert!(glue.contains("restore(&mut b.layout, &cx.group, lite, cx.inherit_lite)"));
    let group = "GROUP_A";
    let mode = PresetMode::Manual;
    for (explicit, legacy) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut layout = WindowLayout::default();
        if legacy {
            layout.lite = Some(LiteCfg {
                on: true,
                ..Default::default()
            });
        }
        if explicit {
            layout
                .lite_by_group
                .insert(group.into(), LiteCfg::default());
        }
        let before = layout.lite_by_group.clone();
        let (mut state, _, _) = boot_state(
            LoadResult::Absent,
            ProfileAge::Established,
            &[group.into()],
            &layout,
            &Default::default(),
            None,
            &DetectViewFile::default(),
        );
        let mine = state.active(group, mode);
        let mut fields = state.resolved(group, &mine, |_| Sections::new());
        for id in [
            PresetId::builtin("scalping"),
            PresetId::builtin("style_moonbot"),
            mine,
        ] {
            fields = state.switch_plan(group, mode, &id, fields, |id| super::factory(mode, id));
            let lite = serde_json::from_value(fields["lite"].clone()).expect("lite");
            let inherited = super::sections::lite::inherits(&state, group, &id);
            super::sections::lite::restore(&mut layout, group, lite, inherited);
        }
        assert_eq!(layout.lite_by_group, before);
    }
}

/// A panel slot without a fixed-height or header override.
fn panel(name: &str) -> PresetNode {
    PresetNode::Panel {
        name: name.into(),
        fixed_px: None,
        bare: false,
    }
}

/// The fraction is relative to the parent even after a missing panel collapses.
fn layout(fraction: f32) -> PresetTopology {
    PresetTopology {
        center: PresetNode::Split {
            fixed_px: None,
            axis: Axis::Horizontal,
            children: vec![
                (panel("ChartTabs"), None),
                (panel("Detects"), Some(fraction)),
            ],
        },
        ..Default::default()
    }
}

/// A fixed split pruned to one tab strip is flattened by MoonUI during installation.
#[test]
fn normalized_tab_column_keeps_its_fixed_width() {
    let mut tree = layout(0.);
    let PresetNode::Split { children, .. } = &mut tree.center else {
        panic!("split")
    };
    children[1].0 = PresetNode::Split {
        axis: Axis::Vertical,
        fixed_px: Some(340.),
        children: vec![
            (panel("Coins"), None),
            (
                PresetNode::Tabs {
                    panels: vec!["Orders".into(), "Report".into()],
                    active: Some("Orders".into()),
                },
                None,
            ),
        ],
    };
    let mode = PresetMode::Manual;
    let mut state = PresetState::default();
    let preset = moon_core::config::presets::user::snapshot(
        "Fixed",
        mode,
        Sections::from([("manual_dock".into(), json!(tree))]),
    )
    .expect("preset");
    state.group_mut("GROUP_A").active_manual = preset.id.clone();
    state.users.push(preset);
    tree.retain_panels(|n| n != "Coins");
    let dock = topology::pixels(tree, [1000., 720.]);
    let DockTopologyNode::Split { items, sizes, .. } = dock.center else {
        panic!("root")
    };
    assert!(matches!(items[1], DockTopologyNode::Tabs { .. }));
    let dump = DockAreaState {
        center: PanelState::new("")
            .child(PanelState::new("ChartTabs"))
            .child(
                PanelState::new("")
                    .child(PanelState::new("Orders"))
                    .child(PanelState::new("Report"))
                    .info(PanelInfo::tabs(0)),
            )
            .info(PanelInfo::stack(vec![0., sizes[1].expect("column")], true)),
        ..Default::default()
    };
    let captured = topology::snapshot(
        &dump,
        [1000., 720.],
        &state,
        "GROUP_A",
        mode,
        &["Coins".into()],
        None,
    );
    let DockTopologyNode::Split { sizes, .. } = topology::pixels(captured, [1500., 720.]).center
    else {
        panic!("root")
    };
    assert_eq!(sizes[1], Some(340.));
}

/// A drag below the venue minimum must survive both stages of the narrow fit.
#[test]
fn regression_narrow_fit_never_publishes_the_floor() {
    let sections = super::factory(PresetMode::Manual, &PresetId::builtin("arbitrage"));
    let tree = serde_json::from_value(sections["manual_dock"].clone()).expect("dock");
    let mut dock = topology::pixels(tree, [1280., 720.]);
    let DockTopologyNode::Split { sizes, .. } = &mut dock.center else {
        panic!("root")
    };
    // A user-defined layout can leave the other column flexible.
    sizes[0] = None;
    sizes[1] = Some(112.);
    let original = dock.clone();
    let mut fit = super::DockFit::default();
    for width in [260., 260., 1280.] {
        fit.fit(&mut dock, [width, 720.]);
        let DockTopologyNode::Split { sizes, .. } = &dock.center else {
            panic!("root")
        };
        assert!(sizes[1].expect("chart and book") >= 202.);
        assert_eq!(fit.preferred_topology(dock.clone()), original);
    }
}

/// A real drag changes one basis while the other still has its original share.
#[test]
fn regression_overcommitted_drag_round_trips() {
    use moon_core::config::presets::{format, user};
    let mut tree = layout(0.2);
    let PresetNode::Split { axis, children, .. } = &mut tree.center else {
        panic!("split")
    };
    *axis = Axis::Vertical;
    children[1].0 = panel("Orders");
    children.insert(0, (panel("Report"), Some(0.2)));
    let extent = [1280., 720.];
    let mut live = topology::pixels(tree, extent);
    let mut fit = super::DockFit::default();
    fit.fit(&mut live, extent);
    let DockTopologyNode::Split { sizes, .. } = &mut live.center else {
        panic!("split")
    };
    sizes[0] = Some(600.);
    fit.fit(&mut live, extent);
    let DockTopologyNode::Split { sizes, .. } = live.center else {
        panic!("split")
    };
    let dump = DockAreaState {
        center: PanelState::new("")
            .child(PanelState::new("Report"))
            .child(PanelState::new("ChartTabs"))
            .child(PanelState::new("Orders"))
            .info(PanelInfo::stack(
                sizes.into_iter().map(Option::unwrap_or_default).collect(),
                false,
            )),
        ..Default::default()
    };
    let captured = super::PresetCx::capture_dock(
        dump,
        Some(&fit),
        extent,
        &PresetState::default(),
        "GROUP_A",
        PresetMode::Manual,
        &[],
    )
    .expect("capture");
    let preset = user::snapshot(
        "Dragged",
        PresetMode::Manual,
        Sections::from([("manual_dock".into(), captured.clone())]),
    )
    .expect("save");
    let exported = format::parse_preset(&format::to_export_json(&preset)).expect("export");
    assert_eq!(exported.sections.get("manual_dock"), Some(&captured));
    let local = format::parse_local_preset(&format::to_json(&preset)).expect("local");
    let tree = serde_json::from_value(local.sections["manual_dock"].clone()).expect("dock");
    let DockTopologyNode::Split { sizes, .. } = topology::pixels(tree, extent).center else {
        panic!("split")
    };
    assert!(sizes[0].expect("report") > 500.);
    assert_eq!(sizes[1], None);
    assert!(sizes[2].expect("orders") <= 144.);
}

/// Capture the surviving Orders panel against the original fixed-column policy.
fn capture_orders_column(
    tree: PresetTopology,
    width: f32,
    basis: f32,
    detached: &[String],
) -> PresetTopology {
    let mut state = PresetState::default();
    let preset = moon_core::config::presets::user::snapshot(
        "Fixed",
        PresetMode::Manual,
        Sections::from([("manual_dock".into(), json!(tree))]),
    )
    .expect("preset");
    state.group_mut("GROUP_A").active_manual = preset.id.clone();
    state.users.push(preset);
    let dump = DockAreaState {
        center: PanelState::new("")
            .child(PanelState::new("ChartTabs"))
            .child(PanelState::new("Orders"))
            .info(PanelInfo::stack(vec![0., basis], true)),
        ..Default::default()
    };
    topology::snapshot(
        &dump,
        [width, 720.],
        &state,
        "GROUP_A",
        PresetMode::Manual,
        detached,
        None,
    )
}

/// A wide monitor can exceed the wire format's fixed pixel limit.
#[test]
fn regression_large_fixed_drag_remains_exportable() {
    let mut tree = layout(0.);
    let PresetNode::Split { children, .. } = &mut tree.center else {
        panic!("split")
    };
    children[1].0 = PresetNode::Panel {
        name: "Orders".into(),
        fixed_px: Some(340.),
        bare: false,
    };
    let captured = capture_orders_column(tree, 5000., 4200., &[]);
    moon_core::config::presets::codec("manual_dock")
        .expect("dock")
        .validate(&json!(captured), PresetMode::Manual)
        .expect("valid drag");
    let DockTopologyNode::Split { sizes, .. } = topology::pixels(captured, [5000., 720.]).center
    else {
        panic!("root")
    };
    assert_eq!(sizes[1], Some(4200.));
}

/// Every side has an independent split budget and must recover its preferred bases.
#[test]
fn regression_side_docks_leave_chart_space() {
    let mut side = layout(1.);
    let PresetNode::Split { axis, children, .. } = &mut side.center else {
        panic!("split")
    };
    *axis = Axis::Vertical;
    children[1].0 = panel("Orders");
    for index in 0..3 {
        let mut tree = PresetTopology {
            center: panel("Report"),
            ..Default::default()
        };
        *[&mut tree.left, &mut tree.right, &mut tree.bottom][index] =
            Some((side.center.clone(), 0.6));
        let extent = [1000., 500.];
        let mut dock = topology::pixels(tree, extent);
        let original = dock.clone();
        let mut fit = super::DockFit::default();
        fit.fit_shared(&mut dock, extent);
        let slot = [&dock.left, &dock.right, &dock.bottom][index]
            .as_ref()
            .expect("side");
        let DockTopologyNode::Split { sizes, .. } = &slot.item else {
            panic!("split")
        };
        let height = if index == 2 { slot.size } else { extent[1] };
        assert!(sizes[1].expect("orders") <= height - 118.);
        assert_eq!(fit.preferred_topology(dock), original);
    }
}

/// Mount the same capture hook above a real dock and observe its released basis.
struct DragHost {
    dock: gpui::Entity<DockArea>,
    moving: Rc<std::cell::Cell<bool>>,
}

impl gpui::Render for DragHost {
    /// Keep capture and bubble on one window just like the group Shell.
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        use gpui::{ParentElement, Styled};
        div()
            .size_full()
            .child(self.dock.clone())
            .child(super::super::render::dock_drag_hook(self.moving.clone()))
    }
}

/// Check rendered side geometry and dump restoration against MoonUI's actual flex layout.
#[gpui::test]
fn regression_auto_side_chart_renders_and_restores(cx: &mut gpui::TestAppContext) {
    use gpui::{InteractiveElement, Styled};
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    let extent = [900., 500.];
    let mut tree = layout(1.);
    let PresetNode::Split { axis, children, .. } = &mut tree.center else {
        panic!("split")
    };
    *axis = Axis::Vertical;
    children[1].0 = panel("Orders");
    tree.right = Some((std::mem::replace(&mut tree.center, panel("Report")), 0.4));
    let mut live = topology::pixels(tree, extent);
    let mut fit = super::DockFit::default();
    fit.fit_shared(&mut live, extent);
    let mut area = None;
    let changes = Rc::new(std::cell::RefCell::new(Vec::new()));
    let window = cx.open_window(size(px(900.), px(500.)), |window, cx| {
        let dock = cx.new(|cx| DockArea::new("side", Some(DOCK_VERSION), window, cx));
        area = Some(dock.clone());
        let host = cx.new(|cx: &mut gpui::Context<DragHost>| {
            let changes = changes.clone();
            cx.subscribe(&dock, move |host, dock, event: &moon_ui::DockEvent, cx| {
                if matches!(event, moon_ui::DockEvent::LayoutChanged) && !host.moving.get() {
                    changes
                        .borrow_mut()
                        .push(dock.read(cx).topology_by_name(cx));
                }
            })
            .detach();
            DragHost {
                dock,
                moving: Default::default(),
            }
        });
        moon_ui::Root::new(host, window, cx)
    });
    let area = area.expect("dock");
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    let mut dump = visual.update(|window, app| {
        let panels = ["Report", "ChartTabs", "Orders"]
            .into_iter()
            .map(|name| {
                Rc::new(
                    MoonDockPanel::new(name, name, move |_, _| {
                        div()
                            .size_full()
                            .debug_selector(|| name.into())
                            .into_any_element()
                    })
                    .show_dock_header(false),
                ) as Rc<dyn PanelView>
            })
            .collect();
        area.update(app, |dock, cx| {
            dock.apply_topology_by_name(&live, panels, window, cx);
        });
        let _ = window.draw(app);
        area.read(app).dump(app)
    });
    let chart = visual.debug_bounds("ChartTabs").expect("visible chart");
    assert!(chart.size.height >= px(100.), "{chart:?}");
    let orders = visual.debug_bounds("Orders").expect("orders");
    assert!(chart.bottom() <= orders.top() && orders.bottom() <= px(500.));
    fit.restore(&mut dump);
    let side = dump.right_dock.expect("side");
    let PanelInfo::Stack { sizes, .. } = side.panel.info else {
        panic!("split")
    };
    assert_eq!(sizes[1], 500.);
    changes.borrow_mut().clear();
    let handle = gpui::point(chart.center().x, (chart.bottom() + orders.top()) * 0.5);
    let button = gpui::MouseButton::Left;
    let modifiers = gpui::Modifiers::none();
    visual.simulate_mouse_down(handle, button, modifiers);
    visual.simulate_frame();
    for y in [170., 220., 250.] {
        visual.simulate_mouse_move(gpui::point(handle.x, px(y)), button, modifiers);
        visual.simulate_frame();
        assert!(changes.borrow().is_empty());
    }
    visual.simulate_mouse_up(gpui::point(handle.x, px(250.)), button, modifiers);
    visual.simulate_frame();
    let changes = changes.borrow();
    assert_eq!(changes.len(), 1);
    let DockTopologyNode::Split { sizes, .. } = &changes[0].right.as_ref().expect("right").item
    else {
        panic!("split")
    };
    assert!((sizes[1].expect("orders") - 250.).abs() <= 2.);
}

/// Auto reentry must reuse the shared pixel basis at its original denominator.
#[test]
fn regression_auto_reentry_preserves_orders_share() {
    let mut tree = layout(0.2);
    let PresetNode::Split { axis, children, .. } = &mut tree.center else {
        panic!("split")
    };
    *axis = Axis::Vertical;
    children[1].0 = panel("Orders");
    let mut fit = super::DockFit::default();
    let mut live = topology::pixels(tree, [1000., 720.]);
    fit.fit_shared(&mut live, [1000., 720.]);
    let source = include_str!("../workspace.rs");
    assert!(!source.contains("self.auto_fit = Default::default()"));
    live = fit.preferred_topology(live);
    fit.fit_shared(&mut live, [1000., 300.]);
    let dump = DockAreaState {
        center: PanelState::new("")
            .child(PanelState::new("ChartTabs"))
            .child(PanelState::new("Orders"))
            .info(PanelInfo::stack(vec![0., 144.], false)),
        ..Default::default()
    };
    let captured = topology::snapshot(
        &dump,
        [1000., 300.],
        &PresetState::default(),
        "GROUP_A",
        PresetMode::Auto,
        &[],
        Some(&fit),
    );
    let DockTopologyNode::Split { sizes, .. } = topology::pixels(captured, [1000., 720.]).center
    else {
        panic!("split")
    };
    assert_eq!(sizes[1], Some(144.));
}

/// A fixed column that loses its last sibling tab normalizes all the way to a panel.
#[test]
fn regression_fixed_column_with_one_surviving_tab() {
    let mut tree = layout(0.);
    let PresetNode::Split { children, .. } = &mut tree.center else {
        panic!("split")
    };
    children[1].0 = PresetNode::Split {
        axis: Axis::Vertical,
        fixed_px: Some(340.),
        children: vec![
            (panel("Coins"), None),
            (
                PresetNode::Tabs {
                    panels: vec!["Orders".into(), "Report".into()],
                    active: Some("Orders".into()),
                },
                None,
            ),
        ],
    };
    let captured = capture_orders_column(tree, 1000., 340., &["Coins".into(), "Report".into()]);
    let DockTopologyNode::Split { sizes, .. } = topology::pixels(captured, [1500., 720.]).center
    else {
        panic!("root")
    };
    assert_eq!(sizes[1], Some(340.));
}

/// A new profile starts on the ready presets of both modes.
#[test]
fn live4_new_profile_uses_factory_selections() {
    let (state, dirty, writable) = boot_state(
        LoadResult::Absent,
        ProfileAge::FirstRun,
        &["GROUP_A".into()],
        &WindowLayout::default(),
        &Default::default(),
        Some(&super::super::workspace::topology::default_auto_workspace_topology()),
        &DetectViewFile::default(),
    );
    assert!(dirty && writable && state.pending_auto_apply);
    for (mode, expected) in [
        (PresetMode::Manual, "builtin.style_moonbot"),
        (PresetMode::Auto, "builtin.full_auto"),
    ] {
        let id = state.active("GROUP_A", mode);
        assert_eq!(id.0, expected);
        assert!(!state.is_edited("GROUP_A", &id, |id| super::factory(mode, id)));
    }
}

/// A split behind an open bottom dock uses the same denominator on capture and apply.
#[test]
fn live4_drag_with_bottom_dock_keeps_basis() {
    let mut tree = layout(0.2);
    let PresetNode::Split { axis, children, .. } = &mut tree.center else {
        panic!("split")
    };
    *axis = Axis::Vertical;
    children[1].0 = panel("Orders");
    tree.bottom = Some((panel("Report"), 200. / 700.));
    let extent = [1280., 700.];
    let mut live = topology::pixels(tree, extent);
    let DockTopologyNode::Split { sizes, .. } = &mut live.center else {
        panic!("root")
    };
    sizes[1] = Some(144.);
    let mut fit = super::DockFit::default();
    fit.fit(&mut live, extent);
    let dump = PanelState::new("")
        .child(PanelState::new("ChartTabs"))
        .child(PanelState::new("Orders"))
        .info(PanelInfo::stack(vec![0., 144.], false));
    let mut portable = topology::capture(&live, extent);
    fit.restore_fractions(
        &mut portable,
        &DockAreaState {
            center: dump,
            ..Default::default()
        },
    );
    let DockTopologyNode::Split { sizes, .. } = topology::pixels(portable, extent).center else {
        panic!("root")
    };
    assert!((sizes[1].expect("orders") - 144.).abs() < 0.01);
}

/// A flank must yield before it can crowd the chart and its book out of the center.
#[test]
fn live4_side_width_protects_the_chart_pair() {
    let mut tree = layout(0.3);
    let PresetNode::Split { children, .. } = &mut tree.center else {
        panic!("split")
    };
    children[1].0 = panel("ExchangeBooks");
    tree.left = Some((panel("Report"), 0.4));
    tree.right = Some((panel("Orders"), 0.4));
    let mut live = topology::pixels(tree, [1000., 720.]);
    let preferred = live.clone();
    let mut fit = super::DockFit::default();
    fit.fit(&mut live, [1000., 720.]);
    let free =
        988. - live.left.as_ref().expect("left").size - live.right.as_ref().expect("right").size;
    assert!(free >= 660., "{free}");
    assert_eq!(fit.preferred_topology(live), preferred);
}

/// A left-hand book folds behind the chart and resumes its own side after expansion.
#[test]
fn live4_reversed_book_recovers_split_order_and_width() {
    let mut tree = layout(0.3);
    let PresetNode::Split { children, .. } = &mut tree.center else {
        panic!("root")
    };
    children[1].0 = panel("ExchangeBooks");
    children.swap(0, 1);
    let mut live = topology::pixels(tree, [1200., 720.]);
    let original = live.clone();
    let mut fit = super::DockFit::default();
    fit.fit(&mut live, [500., 720.]);
    assert!(
        matches!(&live.center,DockTopologyNode::Tabs {names} if names == &["ChartTabs","ExchangeBooks"])
    );
    assert_eq!(fit.preferred_topology(live.clone()), original);
    let mut dump = DockAreaState {
        center: PanelState::new("tabs")
            .child(PanelState::new("ChartTabs"))
            .child(PanelState::new("ExchangeBooks"))
            .info(PanelInfo::tabs(0)),
        ..Default::default()
    };
    fit.restore(&mut dump);
    assert_eq!(dump.center.children[0].panel_name, "ExchangeBooks");
    assert_eq!(dump.center.info, PanelInfo::stack(vec![360., 0.], true));
    fit.fit(&mut live, [1200., 720.]);
    assert_eq!(live, original);
}

/// A group created after the journal cannot inherit a synthetic personal snapshot.
#[test]
fn live4_late_group_keeps_shared_selection_and_starts_classic() {
    let shared = PresetId::builtin("full_auto");
    let mut before = PresetState {
        active_auto: shared.clone(),
        ..Default::default()
    };
    before.group_mut("GROUP_A").active_manual = PresetId::builtin("arbitrage");
    let (state, dirty, _) = boot_state(
        LoadResult::Loaded(Box::new(before)),
        ProfileAge::FirstRun,
        &["GROUP_A".into(), "GROUP_B".into()],
        &WindowLayout::default(),
        &Default::default(),
        None,
        &DetectViewFile::default(),
    );
    assert!(dirty && state.groups["GROUP_B"].pending_manual_apply);
    assert_eq!(
        state.active("GROUP_B", PresetMode::Manual).0,
        "builtin.style_moonbot"
    );
    assert!(!state.baselines.contains_key("GROUP_B"));
    assert_eq!(
        state.active("GROUP_A", PresetMode::Manual).0,
        "builtin.arbitrage"
    );
    assert_eq!(state.active_auto, shared);
    assert!(!state.pending_auto_apply);
}

/// A shared Auto column cannot take the entire height from a flexible chart.
#[test]
fn auto_budget_protects_the_chart() {
    let mut tree = layout(1.);
    let PresetNode::Split { axis, children, .. } = &mut tree.center else {
        panic!("root")
    };
    *axis = Axis::Vertical;
    children[1].0 = panel("Orders");
    let original = topology::pixels(tree, [800., 500.]);
    let mut dock = original.clone();
    let mut fit = super::DockFit::default();
    for height in [500., 300., 850.] {
        fit.fit_shared(&mut dock, [800., height]);
        let DockTopologyNode::Split { sizes, .. } = &dock.center else {
            panic!("root")
        };
        assert!(sizes[1].expect("orders") <= height - 118.);
        dock = fit.preferred_topology(dock);
        assert_eq!(dock, original);
    }
    let source = include_str!("../workspace.rs");
    assert_eq!(
        source
            .matches("self.fit_auto_topology(&mut topology, window)")
            .count(),
        2
    );
}

/// MoonUI emits LayoutChanged on every drag move and again after release.
/// Both publication paths must wait for that final event.
#[test]
fn regression_divider_moves_skip_publication_and_refit() {
    let listener = include_str!("../init.rs")
        .split_once("DockEvent::LayoutChanged =>")
        .expect("layout")
        .1;
    let guard = listener
        .find("this.dock_dragging.get() && !cx.has_active_drag()")
        .expect("move guard");
    for action in [
        "store_manual_edit(",
        "set_auto_dock_topology(",
        "refit_dock(",
    ] {
        assert!(guard < listener.find(action).expect("commit final geometry"));
    }
    let input = include_str!("../render.rs");
    assert!(input.contains("moving.set(event.dragging())"));
    assert!(input.contains("dragging.set(false)"));
}

/// A queued layout event from refitting cannot masquerade as a manual edit.
#[test]
fn programmatic_refits_are_guarded_and_user_drags_refit() {
    let listener = include_str!("../init.rs")
        .split_once("DockEvent::LayoutChanged =>")
        .expect("layout")
        .1
        .split_once("cx.observe_window_bounds")
        .expect("end")
        .0;
    let write = listener.find("store_manual_edit").expect("manual edit");
    assert!(listener[..write].contains("if this.applying_auto_topology"));
    assert!(listener.contains("refit_dock("));
    let workspace = include_str!("../workspace.rs");
    let body = workspace
        .split_once("fn refit_dock(")
        .expect("refit")
        .1
        .split_once("\n    }")
        .expect("end")
        .0;
    assert!(
        body.find("begin_auto_topology_application()")
            .expect("guard")
            < body.find("refit(").expect("fit")
    );
    assert!(
        body.find("refit(").expect("fit")
            < body
                .find("finish_auto_topology_application(")
                .expect("release")
    );
}

/// A missing panel is reported once. A detached one disappears quietly with its whole slot.
#[test]
fn unavailable_slots_do_not_leave_holes() {
    let mut tree = layout(0.25);
    tree.left = Some((panel("FuturePanel"), 0.1));
    tree.bottom = Some((panel("Orders"), 0.2));
    let report = manual_dock::available(&mut tree, &["Orders".into()], false);
    assert_eq!(report.skipped, ["FuturePanel"]);
    assert_eq!(tree, layout(0.25));
}

/// A saved owner is authoritative in the interval before its window reopens.
#[test]
fn restored_manual_dock_respects_pending_owners() {
    use crate::window::detached::DetachedSpec;
    let saved = [
        DetachedSpec::new("A".into(), "BtcMini".into()),
        DetachedSpec::new("A".into(), "Coins".into()),
        DetachedSpec::new("B".into(), "Orders".into()),
    ];
    let names = super::detached_names("A", &["Coins".into()], &saved, std::iter::empty());
    assert_eq!(names, ["BtcMini"]);
    let mut tree: PresetTopology = serde_json::from_value(
        super::factory(PresetMode::Manual, &PresetId::builtin("style_moonbot"))["manual_dock"]
            .clone(),
    )
    .expect("Classic");
    manual_dock::available(&mut tree, &names, false);
    assert!(!tree.panel_names().contains(&"BtcMini".to_owned()));
    let DockTopologyNode::Split { sizes, .. } = topology::pixels(tree, [1280., 720.]).center else {
        panic!("columns")
    };
    assert_eq!(sizes, [Some(340.), None]);
}

/// Repairing a missing selection is automatic even when its factory dock differs from fallback.
#[test]
fn automatic_restore_keeps_unreadable_auto_dock_locked() {
    use crate::persistence::auto_dock_persist::AutoDockLoad;
    for (load, expected) in [
        (AutoDockLoad::InvalidOrUnreadable, false),
        (AutoDockLoad::Missing, true),
    ] {
        let startup = load.into_startup_state();
        let (state, _, _) = boot_state(
            LoadResult::Absent,
            ProfileAge::FirstRun,
            &["A".into()],
            &WindowLayout::default(),
            &Default::default(),
            startup.topology.as_ref().map(|s| &s.topology),
            &DetectViewFile::default(),
        );
        let restore = |mode, with_dock| {
            super::restored_sections(
                &state,
                "A",
                mode,
                with_dock,
                startup.automatic_persistence_allowed,
            )
        };
        let auto = restore(PresetMode::Auto, true);
        assert!(auto.contains_key("lite") && auto.contains_key("chart_view"));
        assert_eq!(auto.contains_key("auto_dock"), expected);
        assert!(restore(PresetMode::Manual, true).contains_key("manual_dock"));
        assert!(!restore(PresetMode::Auto, false).contains_key("auto_dock"));
    }
}

/// A held line or edit dialog must block the owning group until the last owner is dropped.
#[test]
fn order_lifetimes_guard_switches() {
    let mut guards = OrderGuards::default();
    let drag = guards.hold(Some("GROUP_A".into()));
    assert!(guards.blocked("GROUP_A"));
    assert!(!guards.blocked("GROUP_B"));
    let dialog = guards.hold(None);
    drop(drag);
    assert!(guards.blocked("GROUP_A"));
    drop(dialog);
    assert!(!guards.blocked("GROUP_A"));
}

/// A switch must capture and park opt-in panels, then restore them on return and reset undo.
#[gpui::test]
fn dock_switch_reset_and_undo(cx: &mut gpui::TestAppContext) {
    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(
                moon_core::config::UiThemeMode::Light,
                1.0,
            ),
            app,
        );
    });
    // At 800 the divider and chart leave 154 px. At 880 the full quarter fits.
    for (width, expected) in [(800., 154.), (880., 220.), (1600., 400.)] {
        let mut area = None;
        let window = cx.open_window(size(px(width), px(600.)), |window, cx| {
            let dock = cx.new(|cx| DockArea::new("workspace", Some(DOCK_VERSION), window, cx));
            area = Some(dock.clone());
            moon_ui::Root::new(dock, window, cx)
        });
        let area = area.expect("live dock");
        cx.update_window(window.into(), |_, window, cx| {
            let optional = ["Coins", "BtcMini", "DetectsStrip"];
            let mut hidden: Vec<Rc<dyn PanelView>> = ["ChartTabs", "Detects", "Orders"]
                .into_iter()
                .chain(optional)
                .map(|name| {
                    Rc::new(MoonDockPanel::new(name, name, |_, _| {
                        div().into_any_element()
                    })) as Rc<dyn PanelView>
                })
                .collect();
            let extent = [width, 600.];
            let expanded = PresetId::builtin("arbitrage");
            let minimal = PresetId::user("chart");
            let mut state = PresetState::default();
            let mode = PresetMode::Manual;
            let group = "GROUP_A";
            state.group_mut(group).active_manual = expanded.clone();
            let factory = |id: &PresetId| {
                let tree = if id == &expanded {
                    layout(0.25)
                } else {
                    PresetTopology {
                        center: panel("ChartTabs"),
                        ..Default::default()
                    }
                };
                Sections::from([("manual_dock".into(), json!(tree))])
            };
            let mut apply = |sections: Sections, cx: &mut gpui::App| {
                let mut tree =
                    serde_json::from_value(sections["manual_dock"].clone()).expect("topology");
                assert!(
                    manual_dock::available(&mut tree, &[], false)
                        .skipped
                        .is_empty()
                );
                let installed = area.update(cx, |dock, app| {
                    manual_dock::install(dock, app, window, &tree, extent, &mut hidden, |name| {
                        panic!("lost retained panel {name}")
                    })
                });
                assert!(
                    installed.is_some(),
                    "a live Classic change must queue a synchronous dump"
                );
                area.read(cx).topology_by_name(cx)
            };
            let mut custom = layout(0.5);
            custom.bottom = Some((
                PresetNode::Tabs {
                    panels: optional.map(String::from).into(),
                    active: Some("DetectsStrip".into()),
                },
                0.3,
            ));
            let moved = apply(Sections::from([("manual_dock".into(), json!(custom))]), cx);
            assert_eq!(moved.panel_names(), custom.panel_names());
            let captured = Sections::from([(
                "manual_dock".into(),
                json!(topology::raw(&area.read(cx).dump(cx), extent)),
            )]);
            let lean = state.switch_plan(group, mode, &minimal, captured, factory);
            assert_eq!(apply(lean, cx).panel_names(), ["ChartTabs"]);
            let back = state.switch_plan(group, mode, &expanded, Sections::new(), factory);
            assert_eq!(apply(back, cx), moved);
            let reset = apply(state.reset(group, &expanded, factory), cx);
            let DockTopologyNode::Split { sizes, .. } = reset.center else {
                panic!("split lost")
            };
            assert_eq!(sizes, [None, Some(expected)]);
            state
                .undo_reset(state.reset_generation)
                .expect("prior position");
            assert_eq!(apply(state.resolved(group, &expanded, factory), cx), moved);
        })
        .expect("live window");
    }
}

/// A size-only change must invalidate the view without relying on another detection.
#[test]
fn size_only_change_repaints_once() {
    let mut previous = moon_core::config::DetectViewCfg::default();
    let mut next = previous;
    next.medium.w += 1;
    assert!(crate::panels::DetectsPanel::view_changed(
        &mut previous,
        next
    ));
    assert!(!crate::panels::DetectsPanel::view_changed(
        &mut previous,
        next
    ));
}

/// Shared visibility must not leak a report drag across groups or overwrite window columns.
#[test]
fn report_order_is_local_and_visibility_is_shared() {
    let mut layout = WindowLayout::default();
    layout
        .table_column_order
        .insert("report-table-v2:dock".into(), vec!["buydate".into()]);
    let mut columns = ColumnsSection::default();
    columns.report.order = vec!["closedate".into()];
    columns.report.visible = vec!["core_name".into()];
    assert!(columns::update(&mut layout, "GROUP_A", &columns));
    assert_eq!(table_persist::report_order(&layout, "GROUP_B"), ["buydate"]);
    columns.report.order = vec!["sellsetdate".into()];
    assert!(columns::update(&mut layout, "GROUP_B", &columns));
    assert_eq!(
        table_persist::report_order(&layout, "GROUP_A"),
        ["closedate"]
    );
    assert_eq!(
        columns::saved(&layout, "GROUP_B", None).report.visible,
        ["core_name"]
    );
    assert!(
        !layout
            .table_visible_columns
            .contains_key("report-table-v2:win")
    );
}

/// Migration must precede the destructive version check and ordinary restore must never replay it.
#[test]
fn boot_preserves_upgrade_and_queues_only_fresh_profiles() {
    let groups = ["GROUP_A".to_owned(), "GROUP_B".to_owned()];
    let mut layout = WindowLayout::default();
    layout.lite = Some(LiteCfg {
        on: true,
        ..Default::default()
    });
    layout
        .lite_by_group
        .insert(groups[1].clone(), LiteCfg::default());
    let mut detects = DetectViewFile::default();
    let mut view = detects.group(&groups[0]);
    view.medium.w += 2;
    detects.set_group(&groups[0], view);
    let mut dock = DockAreaState {
        version: Some(7),
        center: PanelState::new("tabs")
            .info(PanelInfo::tabs(1))
            .child(PanelState::new("ChartTabs"))
            .child(PanelState::new("Report")),
        ..Default::default()
    };
    let mut docks = crate::persistence::dock_persist::DockMap::new();
    docks.insert(groups[0].clone(), dock.clone().into());
    dock.version = Some(DOCK_VERSION);
    docks.insert(groups[1].clone(), dock.into());
    let auto_bytes = br#"{ "center": { "kind":"tabs", "names":["ChartTabs","Orders"] } }"#;
    let auto: DockTopologyByName = serde_json::from_slice(auto_bytes).expect("auto fixture");
    let boot =
        |result, age| boot_state(result, age, &groups, &layout, &docks, Some(&auto), &detects);
    let (state, dirty, writable) = boot(LoadResult::Absent, ProfileAge::Established);
    assert!(dirty && writable);
    assert_eq!(DOCK_VERSION, 8);
    assert!(state.pending_first_apply.is_empty());
    assert_eq!(
        state.auto_baselines[&MINE_AUTO.into()]["auto_dock"]["center"]["panels"],
        json!(["ChartTabs", "Orders"])
    );
    for group in &groups {
        assert_eq!(state.active(group, PresetMode::Manual).0, MINE_MANUAL);
        assert_eq!(state.active(group, PresetMode::Auto).0, MINE_AUTO);
        let baseline = &state.baselines[group][&MINE_MANUAL.into()];
        let enabled = group == "GROUP_A";
        assert_eq!(baseline["lite"]["silence_hidden_hotkeys"], enabled);
        assert_eq!(baseline["lite"]["cfg"]["on"], enabled);
        assert_eq!(
            state.baselines[group][&MINE_AUTO.into()]["lite"]["silence_hidden_hotkeys"],
            enabled
        );
        assert_eq!(baseline["manual_dock"]["center"]["active"], "Report");
        assert_eq!(baseline["detects"], json!(detects.group(group)));
    }
    let (extended, changed, _) = boot_state(
        LoadResult::Loaded(Box::new(state.clone())),
        ProfileAge::Established,
        &["GROUP_C".into()],
        &layout,
        &docks,
        Some(&auto),
        &detects,
    );
    // A group younger than the journal is new, however old the profile is.
    assert!(changed && extended.groups["GROUP_C"].pending_manual_apply);
    assert_eq!(
        extended.active("GROUP_C", PresetMode::Manual).0,
        "builtin.style_moonbot"
    );
    assert!(!extended.baselines.contains_key("GROUP_C"));
    let restored = boot(
        LoadResult::Loaded(Box::new(state.clone())),
        ProfileAge::Established,
    );
    assert_eq!(restored, (state, false, true));
    let (fresh, _, _) = boot(LoadResult::Absent, ProfileAge::FirstRun);
    assert_eq!(fresh.pending_first_apply.len(), 2);
    assert_eq!(
        fresh.active(&groups[0], PresetMode::Manual).0,
        "builtin.style_moonbot"
    );
    assert_eq!(fresh.active_auto.0, "builtin.full_auto");
    let (fallback, dirty, writable) = boot(LoadResult::Unreadable, ProfileAge::FirstRun);
    assert!(!dirty && !writable);
    assert_eq!(fallback.active_auto.0, MINE_AUTO);
}

/// Closed sides retain their reopening size without consuming the center while collapsed.
#[test]
fn phase_one_regression_closed_side() {
    let auto: DockTopologyByName = serde_json::from_value(json!({
        "center":{"kind":"split","horizontal":true,"items":[{"kind":"panel","name":"Orders"},{"kind":"panel","name":"Report"}],"sizes":[null,300.0]},
        "right":{"item":{"kind":"panel","name":"Detects"},"size":300.0,"open":false}
    })).expect("collapsed dock");
    let captured = topology::capture(&auto, [1200., 700.]);
    let restored = topology::pixels(captured, [1600., 700.]);
    assert!(!restored.right.expect("side").open);
    let DockTopologyNode::Split { sizes, .. } = restored.center else {
        panic!("split")
    };
    assert_eq!(sizes, [None, Some(400.)]);
}

/// Reset must restore a real initial layout even when neither file has been written.
#[test]
fn phase_one_regression_default_baselines() {
    let (state, _, _) = boot_state(
        LoadResult::Absent,
        ProfileAge::Established,
        &["GROUP_A".into()],
        &WindowLayout::default(),
        &Default::default(),
        None,
        &DetectViewFile::default(),
    );
    for (id, key) in [(MINE_MANUAL, "manual_dock"), (MINE_AUTO, "auto_dock")] {
        let resolved = state.resolved("GROUP_A", &id.into(), |_| Sections::new());
        let dock: PresetTopology =
            serde_json::from_value(resolved.get(key).expect("frozen dock").clone())
                .expect("topology");
        assert!(dock.panel_names().contains(&"ChartTabs".to_owned()));
        assert!(dock.panel_names().contains(&"Orders".to_owned()));
    }
}

/// Without a dock preference, pending Report metadata must remain authoritative.
#[test]
fn phase_one_regression_absent_report_visibility() {
    let captured = columns::saved(&WindowLayout::default(), "GROUP_A", None);
    assert!(captured.report.visible.is_empty());
}

/// A partial write leaves the old dock on disk. It must not replace the target's memory.
#[test]
fn crash_mismatch_skips_only_the_first_departure() {
    let group = "GROUP_A";
    let id = PresetId::from(MINE_MANUAL);
    let mut state = PresetState::default();
    let dock = DockAreaState {
        center: PanelState::new("Report"),
        ..Default::default()
    };
    state.group_mut(group).applied_manual = Some(topology::fingerprint(&dock));
    let target = Sections::from([(
        "manual_dock".into(),
        json!(topology::raw(&dock, [1280., 720.])),
    )]);
    let other = Sections::from([(
        "manual_dock".into(),
        json!({"center":{"kind":"panel","name":"Orders"}}),
    )]);
    state.remember(group, &id, target.clone());
    for matches in [true, false] {
        let mut docks = crate::persistence::dock_persist::DockMap::new();
        if matches {
            docks.insert(group.to_owned(), dock.clone().into());
        }
        let (mut current, _, _) = boot_state(
            LoadResult::Loaded(Box::new(state.clone())),
            ProfileAge::Established,
            &[group.into()],
            &WindowLayout::default(),
            &docks,
            None,
            &DetectViewFile::default(),
        );
        current.remember(group, &id, other.clone());
        assert_eq!(
            &current.groups[group].memory[&id],
            if matches { &other } else { &target }
        );
        current.remember(group, &id, other.clone());
        assert_eq!(current.groups[group].memory[&id], other);
    }
}

/// A missing Report key is resolved by metadata once, including reset and unswitched memory.
#[test]
fn personal_migration_seeds_policy_and_late_report_metadata() {
    let mut layout = WindowLayout::default();
    layout.lite_by_group.insert(
        "B".into(),
        LiteCfg {
            on: true,
            ..Default::default()
        },
    );
    let (mut state, _, _) = boot_state(
        LoadResult::Absent,
        ProfileAge::Established,
        &["A".into(), "B".into()],
        &layout,
        &Default::default(),
        None,
        &DetectViewFile::default(),
    );
    assert!(super::seed_policies(&state, &mut layout));
    assert!(!layout.lite_silences("A"));
    assert!(layout.lite_silences("B"));
    assert!(columns::seed_report(&mut state, &["core_name".into()]));
    assert!(!columns::seed_report(&mut state, &["buydate".into()]));
    for id in [MINE_MANUAL, MINE_AUTO] {
        let id = id.into();
        let initial = state.resolved("A", &id, |_| Sections::new());
        assert_eq!(
            initial["columns"]["report"]["visible"],
            json!(["core_name"])
        );
        assert_eq!(state.reset("A", &id, |_| Sections::new()), initial);
    }
}

/// Hidden payloads survive JSON but never count as a second live docked copy.
#[test]
fn hidden_panel_payload_survives_restart() {
    use crate::persistence::dock_persist::{
        DockMap, StoredDock, docked_panels, panel_state_with_group,
    };
    let dock = DockAreaState {
        version: Some(DOCK_VERSION),
        center: PanelState::new("ChartTabs"),
        ..Default::default()
    };
    let raw = serde_json::to_string(&dock).expect("old dock");
    let mut stored: StoredDock = serde_json::from_str(&raw).expect("legacy dock");
    let orders = PanelState::new("Orders").info(PanelInfo::panel(
        json!({"group":"A","coin":"XALPHA","column_order":["price"]}),
    ));
    stored.hidden.insert("Orders".into(), orders.clone());
    let optional = ["Coins", "BtcMini", "DetectsStrip"];
    for name in optional {
        stored
            .hidden
            .insert(name.into(), panel_state_with_group(name, "A"));
    }
    let json = serde_json::to_string(&DockMap::from([("A".into(), stored)])).expect("saved");
    let read: DockMap = serde_json::from_str(&json).expect("restored");
    assert_eq!(read["A"].hidden["Orders"], orders);
    assert!(!docked_panels(&read).contains(&("A", "Orders")));
    for name in optional {
        assert_eq!(read["A"].hidden[name], panel_state_with_group(name, "A"));
        assert!(!docked_panels(&read).contains(&("A", name)));
    }
    assert!(docked_panels(&read).contains(&("A", "ChartTabs")));
}

/// The cross-window path reads group orders even without an eligible Classic dump.
#[test]
fn auto_order_survives_with_closed_sibling() {
    let layout = WindowLayout::default();
    let mut docks = crate::persistence::dock_persist::DockMap::new();
    let state = DockAreaState {
        version: Some(DOCK_VERSION),
        center: PanelState::new("Orders")
            .info(PanelInfo::panel(json!({"coin":"XALPHA","group":"A"}))),
        ..Default::default()
    };
    docks.insert("A".into(), state.into());
    for (group, key) in [("A", "side"), ("B", "size")] {
        columns::store_order(&mut docks, group, &[key.into()]);
        assert_eq!(
            columns::saved(&layout, group, docks.get(group))
                .orders
                .order,
            [key]
        );
    }
    let PanelInfo::Panel(payload) = &docks["A"].dock.center.info else {
        panic!("orders")
    };
    assert_eq!(payload.get("coin"), Some(&json!("XALPHA")));
    assert_eq!(docks["B"].dock.version, None);
}

/// Navigation must stop before moving Main or activating a window after a refused transition.
#[test]
fn guarded_navigation_stops_before_side_effects() {
    for (source, call, stop, effect) in [
        (
            include_str!("../../backend/trade_sound.rs"),
            "if !self.activate_auto_workspace_core(",
            "return;",
            "self.open_on_main_if_authorized(",
        ),
        (
            include_str!("../workspace/status.rs"),
            "if !backend.activate_auto_workspace_core(",
            "return None;",
            "backend.group_windows.get(",
        ),
    ] {
        let after = source.split_once(call).expect("activation must be gated").1;
        let before = after.split_once(effect).expect("navigation path").0;
        assert!(before.contains(stop));
    }
}

/// Auto must not append the omitted panel, retain zoom, or ignore a tab-only change.
#[gpui::test]
fn auto_replaces_panel_set_and_active_tab(cx: &mut gpui::TestAppContext) {
    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(
                moon_core::config::UiThemeMode::Light,
                1.0,
            ),
            app,
        )
    });
    let mut area = None;
    let window = cx.open_window(size(px(960.), px(600.)), |window, cx| {
        let dock = cx.new(|cx| DockArea::new("auto", Some(DOCK_VERSION), window, cx));
        area = Some(dock.clone());
        moon_ui::Root::new(dock, window, cx)
    });
    let area = area.expect("area");
    cx.update_window(window.into(), |_, window, cx| {
        area.update(cx, |dock, app| {
            let panels: Vec<Rc<dyn PanelView>> = ["ChartTabs", "Orders", "Report"]
                .into_iter()
                .map(|name| {
                    Rc::new(MoonDockPanel::new(name, name, |_, _| {
                        div().into_any_element()
                    })) as Rc<dyn PanelView>
                })
                .collect();
            let tabs = |names: &[&str]| PresetTopology {
                center: PresetNode::Tabs {
                    panels: names.iter().map(|n| n.to_string()).collect(),
                    active: Some("Report".into()),
                },
                ..Default::default()
            };
            let full = topology::pixels(tabs(&["ChartTabs", "Orders", "Report"]), [960., 600.]);
            dock.apply_topology_by_name(&full, panels, window, app);
            let tree = tabs(&["ChartTabs", "Report"]);
            let lean = topology::pixels(tree.clone(), [960., 600.]);
            let mut retained = Vec::new();
            crate::shell::workspace::park_omitted(dock, &lean, &mut retained, window, app);
            dock.apply_topology_by_name(&lean, Vec::new(), window, app);
            assert_eq!(
                dock.topology_by_name(app).panel_names(),
                ["ChartTabs", "Report"]
            );
            assert_eq!(retained.len(), 1);
            assert!(dock.activate_panel_by_name("Report", window, app));
            let expected = dock.named_layout(app);
            dock.activate_panel_by_name("ChartTabs", window, app);
            dock.toggle_zoom_panel("ChartTabs", window, app);
            manual_dock::activate_layout(&tree, dock, window, app);
            assert_eq!(dock.named_layout(app), expected);
        });
    })
    .expect("window");
}

/// A stale Auto topology naming a Classic-only panel must not cost Classic that panel.
#[gpui::test]
fn stale_auto_topology_keeps_classic_only_panel(cx: &mut gpui::TestAppContext) {
    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(
                moon_core::config::UiThemeMode::Light,
                1.0,
            ),
            app,
        )
    });
    let mut area = None;
    let window = cx.open_window(size(px(960.), px(600.)), |window, cx| {
        let dock = cx.new(|cx| DockArea::new("auto", Some(DOCK_VERSION), window, cx));
        area = Some(dock.clone());
        moon_ui::Root::new(dock, window, cx)
    });
    let area = area.expect("area");
    cx.update_window(window.into(), |_, window, cx| {
        area.update(cx, |dock, app| {
            let panels: Vec<Rc<dyn PanelView>> = ["ChartTabs", "Report", "News"]
                .into_iter()
                .map(|name| {
                    Rc::new(MoonDockPanel::new(name, name, |_, _| {
                        div().into_any_element()
                    })) as Rc<dyn PanelView>
                })
                .collect();
            let stale = DockTopologyByName::tab_preset(["ChartTabs", "Report", "News"]);
            dock.apply_topology_by_name(&stale, panels, window, app);
            let classic = dock.named_layout(app);
            // The Auto branch of `Shell::apply_workspace_mode`, in its order.
            let mut retained: Vec<Rc<dyn PanelView>> = dock
                .take_panel_by_name("News", window, app)
                .into_iter()
                .collect();
            // Auto entry, then one shared-topology broadcast while Auto stays active.
            for _ in 0..2 {
                crate::shell::workspace::park_omitted(dock, &stale, &mut retained, window, app);
                dock.apply_topology_by_name(&stale, Vec::new(), window, app);
                assert_eq!(
                    dock.topology_by_name(app).panel_names(),
                    ["ChartTabs", "Report"]
                );
            }
            // The Classic branch.
            dock.apply_named_layout(&classic, retained, window, app);
            assert_eq!(
                dock.topology_by_name(app).panel_names(),
                ["ChartTabs", "Report", "News"]
            );
        });
    })
    .expect("window");
}

/// Switching the shared Auto id reaches an offline group without touching Classic.
#[test]
fn shared_auto_switch_includes_closed_groups() {
    use moon_core::config::WorkspaceMode;
    let mut state = PresetState::default();
    for group in ["A", "B", "C"] {
        state.group_mut(group);
    }
    let others = super::other_auto_groups(&state, "A", |g| {
        if g == "C" {
            WorkspaceMode::Classic
        } else {
            WorkspaceMode::AutoTrading
        }
    });
    assert_eq!(others, ["B"]);
}

/// Both reset and undo share visibility, but B must keep its own Report drag.
#[test]
fn reset_and_undo_broadcast_visibility_without_order() {
    let mut state = PresetState::default();
    let mut layout = WindowLayout::default();
    let id = PresetId::builtin("arbitrage");
    let columns = |visible: &str, order: &str| {
        let mut c = ColumnsSection::default();
        c.report.visible = vec![visible.into()];
        c.report.order = vec![order.into()];
        c
    };
    let section = |v: &str| Sections::from([("columns".into(), json!(columns(v, "buydate")))]);
    columns::update(&mut layout, "B", &columns("core_name", "closedate"));
    state.remember("A", &id, section("core_name"));
    let reset = state.reset("A", &id, |_| section("buydate"));
    state
        .undo_reset(state.reset_generation)
        .expect("current notification");
    let undo = state.resolved("A", &id, |_| section("buydate"));
    for (fields, expected) in [(reset, "buydate"), (undo, "core_name")] {
        let shared = super::shared_fields(&fields);
        let shared: ColumnsSection =
            serde_json::from_value(shared["columns"].clone()).expect("columns");
        columns::update(&mut layout, "B", &shared);
        let current = columns::saved(&layout, "B", None);
        assert_eq!(current.report.visible, [expected]);
        assert_eq!(current.report.order, ["closedate"]);
    }
}

/// Preserve migration before any destructive version check and retry from window sync only.
#[test]
fn migration_precedes_repair_and_pending_apply_uses_window_sync() {
    let init = include_str!("../init.rs");
    let boot = include_str!("../../startup/boot.rs");
    let presets = include_str!("../presets.rs");
    let sync = include_str!("../workspace/window_sync.rs");
    assert!(
        init.find("presets::migrate_group(").expect("late group")
            < init
                .find("is_compatible_version(s.dock.version)")
                .expect("repair")
    );
    assert!(
        boot.find("presets.save()").expect("sync migration")
            < boot
                .find("let backend = cx.new(")
                .expect("backend creation")
    );
    let flip = presets
        .split_once("fn flip_preset_mode(")
        .expect("mode switch")
        .1;
    assert!(
        flip.find("!backend.presets_writable")
            .expect("unreadable guard")
            < flip.find("state.remember(").expect("capture")
    );
    assert!(sync.contains("self.defer_first_preset(window, cx)"));
    assert!(!flip.contains(".timer("));
}

/// Check the installed pixel heights and the parent-relative fractions independently.
fn assert_preset_extents(node: &PresetNode, live: &DockTopologyNode, extent: [f32; 2]) {
    if let PresetNode::Split { axis, children, .. } = node {
        let DockTopologyNode::Split {
            horizontal,
            items,
            sizes,
        } = live
        else {
            panic!("split lost")
        };
        assert_eq!(*horizontal, *axis == Axis::Horizontal);
        assert_eq!(items.len(), children.len());
        let index = usize::from(!*horizontal);
        let free = children
            .iter()
            .filter(|(_, size)| size.is_none())
            .count()
            .max(1);
        let remaining = (extent[index] - sizes.iter().flatten().sum::<f32>()) / free as f32;
        for ((child, fraction), (item, size)) in children.iter().zip(items.iter().zip(sizes)) {
            let mut slot = extent;
            if let PresetNode::Panel {
                fixed_px: Some(height),
                ..
            }
            | PresetNode::Split {
                fixed_px: Some(height),
                ..
            } = child
            {
                assert_eq!(*size, Some(*height));
                slot[index] = *height;
            } else if let Some(f) = fraction {
                let px = size.expect("fixed extent");
                assert!((px - f * extent[index]).abs() < 1.0, "{px} {f}");
                slot[index] = px;
            } else {
                slot[index] = remaining;
            }
            assert_preset_extents(child, item, slot);
        }
    }
}

/// A 10% lower strip in a 500px host needs the vertical floor. A 30% strip clears it.
#[test]
fn short_order_strip_keeps_a_readable_minimum() {
    for (fraction, expected) in [(0.1, 112.), (0.3, 150.)] {
        let mut tree = layout(fraction);
        let PresetNode::Split { axis, children, .. } = &mut tree.center else {
            panic!("split")
        };
        *axis = Axis::Vertical;
        children[1].0 = panel("Orders");
        let DockTopologyNode::Split { sizes, .. } = topology::pixels(tree, [1280., 500.]).center
        else {
            panic!("orders split");
        };
        assert_eq!(sizes, [None, Some(expected)]);
    }
}

/// Dragging the outer divider gives both sides explicit sizes. The first is then flexible.
#[test]
fn arbitrage_refit_keeps_a_dragged_chart_column_and_restores_it() {
    let sections = super::factory(PresetMode::Manual, &PresetId::builtin("arbitrage"));
    let tree = serde_json::from_value(sections["manual_dock"].clone()).expect("dock");
    let mut dock = topology::pixels(tree, [1280., 720.]);
    let DockTopologyNode::Split { sizes, .. } = &mut dock.center else {
        panic!("root")
    };
    sizes[1] = Some(900.);
    let preferred = dock.clone();
    let mut fit = super::DockFit::default();
    fit.fit(&mut dock, [260., 720.]);
    let DockTopologyNode::Split { sizes, items, .. } = &dock.center else {
        panic!("root")
    };
    let column = sizes[1].expect("chart column");
    assert!(column < 254.);
    let DockTopologyNode::Split { items, .. } = &items[1] else {
        panic!("column")
    };
    assert!(
        matches!(&items[1], DockTopologyNode::Tabs { names } if names == &["ChartTabs","ExchangeBooks"])
    );
    assert!(column >= 200.);
    fit.fit(&mut dock, [1280., 720.]);
    // At 900 px the preferred book must yield to the chart and its controls.
    // The pair is back in a split and the drag must survive the local clamp.
    let DockTopologyNode::Split { items, sizes, .. } = &dock.center else {
        panic!("root")
    };
    assert_eq!(sizes[1], Some(900.));
    let DockTopologyNode::Split { items, .. } = &items[1] else {
        panic!("column")
    };
    let DockTopologyNode::Split { sizes, .. } = &items[1] else {
        panic!("expanded pair")
    };
    assert_eq!(sizes[1], Some(254.));
    assert_eq!(fit.preferred_topology(dock), preferred);
}

/// The outer divider can reach the minimum for a single panel, even with two inside.
#[test]
fn arbitrage_short_host_and_outer_drag_keep_a_whole_venue() {
    let sections = super::factory(PresetMode::Manual, &PresetId::builtin("arbitrage"));
    let tree = serde_json::from_value(sections["manual_dock"].clone()).expect("dock");
    let mut dock = topology::pixels(tree, [1280., 1300.]);
    let DockTopologyNode::Split { sizes, .. } = &mut dock.center else {
        panic!("root")
    };
    sizes[1] = Some(112.);
    let original = dock.clone();
    let mut fit = super::DockFit::default();
    fit.fit(&mut dock, [1280., 300.]);
    let DockTopologyNode::Split { items, sizes, .. } = &dock.center else {
        panic!("root")
    };
    let width = sizes[1].expect("column");
    let DockTopologyNode::Split { items, sizes, .. } = &items[1] else {
        panic!("column")
    };
    assert!(300. - 12. - sizes.iter().flatten().sum::<f32>() >= 155.);
    let DockTopologyNode::Split { sizes, .. } = &items[1] else {
        panic!("pair")
    };
    let books = sizes[1].expect("books");
    assert!(books >= 254. && width - books - 6. >= 640.);
    dock = fit.preferred_topology(dock);
    assert_eq!(dock, original);
}

/// MoonUI flexes the first pane if an imported split gives every child a size.
#[test]
fn explicit_middle_chart_yields_only_above_the_book_minimum() {
    let sections = super::factory(PresetMode::Manual, &PresetId::builtin("arbitrage"));
    let tree = serde_json::from_value(sections["manual_dock"].clone()).expect("dock");
    let mut dock = topology::pixels(tree, [1280., 720.]);
    let DockTopologyNode::Split { items, .. } = &mut dock.center else {
        panic!("root")
    };
    let DockTopologyNode::Split { items, sizes, .. } = &mut items[1] else {
        panic!("column")
    };
    // The detects strip never flexes, so an ordinary panel leads this column.
    items[0] = DockTopologyNode::Panel {
        name: "Alerts".into(),
    };
    *sizes = vec![Some(26.), Some(382.), Some(300.)];
    let preferred = dock.clone();
    let mut fit = super::DockFit::default();
    fit.fit(&mut dock, [1280., 720.]);
    // The width already compresses the books. Only height should change below.
    let fitted = dock.clone();
    assert_eq!(fit.preferred_topology(fitted.clone()), preferred);
    fit.fit(&mut dock, [1280., 300.]);
    let DockTopologyNode::Split { items, .. } = &dock.center else {
        panic!("root")
    };
    let DockTopologyNode::Split { sizes, .. } = &items[1] else {
        panic!("column")
    };
    assert!(sizes[1].expect("chart") >= 156.);
    assert!((sizes.iter().flatten().sum::<f32>() - 288.).abs() < 0.01);
    fit.fit(&mut dock, [1280., 720.]);
    assert_eq!(dock, fitted);
    assert_eq!(fit.preferred_topology(dock), preferred);
}

/// Removing a leaf changes a column's identity but must not convert its fitted width into an edit.
#[test]
fn arbitrage_refit_survives_closing_a_panel_but_respects_a_drag() {
    let sections = super::factory(PresetMode::Manual, &PresetId::builtin("arbitrage"));
    let tree = serde_json::from_value(sections["manual_dock"].clone()).expect("dock");
    let mut dock = topology::pixels(tree, [1280., 720.]);
    let mut fit = super::DockFit::default();
    fit.fit(&mut dock, [520., 720.]);
    let DockTopologyNode::Split { sizes, items, .. } = &mut dock.center else {
        panic!("root")
    };
    items[0] = DockTopologyNode::Panel {
        name: "Coins".into(),
    };
    let fitted = sizes[0].expect("column");
    assert!(fitted < 340.);
    for (basis, expected) in [(fitted, 340.), (fitted + 8., fitted + 8.)] {
        let mut dump = DockAreaState {
            center: PanelState::new("")
                .child(PanelState::new("Coins"))
                .info(PanelInfo::stack(vec![basis], true)),
            ..Default::default()
        };
        fit.restore(&mut dump);
        let PanelInfo::Stack { sizes, .. } = dump.center.info else {
            panic!("column")
        };
        assert_eq!(sizes, [expected]);
    }
    fit.fit(&mut dock, [1280., 720.]);
    let DockTopologyNode::Split { sizes, .. } = &dock.center else {
        panic!("root")
    };
    assert_eq!(sizes[0], Some(340.));
}

/// Exercise every embedded definition with live views, including future optional panels.
#[gpui::test]
fn all_embedded_docks_install_at_reference_extent(cx: &mut gpui::TestAppContext) {
    use crate::presets::builtin::BUILTINS;
    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(
                moon_core::config::UiThemeMode::Light,
                1.0,
            ),
            app,
        )
    });
    let extent = [1440., 720.];
    let mut area = None;
    let window = cx.open_window(size(px(extent[0]), px(extent[1])), |window, cx| {
        let dock = cx.new(|cx| DockArea::new("presets", Some(DOCK_VERSION), window, cx));
        area = Some(dock.clone());
        moon_ui::Root::new(dock, window, cx)
    });
    let area = area.expect("dock");
    cx.update_window(window.into(), |_, window, cx| {
        let mut hidden: Vec<Rc<dyn PanelView>> = Vec::new();
        for preset in BUILTINS.iter() {
            let auto = preset.mode == PresetMode::Auto;
            let key = if auto { "auto_dock" } else { "manual_dock" };
            let mut tree: PresetTopology =
                serde_json::from_value(preset.sections[key].clone()).expect("dock section");
            let requested = tree.panel_names();
            let skipped = manual_dock::available(&mut tree, &[], auto).skipped;
            let expected: Vec<_> = requested
                .into_iter()
                .filter(|name| !skipped.contains(name))
                .collect();
            let live = area.read(cx).topology_by_name(cx).panel_names();
            for name in &expected {
                if !live.contains(name)
                    && !hidden
                        .iter()
                        .any(|panel| panel.panel_name(cx).as_ref() == name)
                {
                    hidden.push(Rc::new(MoonDockPanel::new(
                        name.clone(),
                        name.clone(),
                        |_, _| div().into_any_element(),
                    )));
                }
            }
            if expected.is_empty() {
                assert!(!skipped.is_empty());
                continue;
            }
            area.update(cx, |dock, app| {
                if auto {
                    let target = topology::pixels(tree.clone(), extent);
                    let extra = hidden
                        .iter()
                        .filter(|panel| {
                            expected
                                .iter()
                                .any(|name| name == panel.panel_name(app).as_ref())
                        })
                        .cloned()
                        .collect();
                    crate::shell::workspace::park_omitted(dock, &target, &mut hidden, window, app);
                    dock.apply_topology_by_name(&target, extra, window, app);
                    manual_dock::activate_layout(&tree, dock, window, app);
                } else {
                    assert!(
                        manual_dock::install(
                            dock,
                            app,
                            window,
                            &tree,
                            extent,
                            &mut hidden,
                            |_| panic!("missing stand-in")
                        )
                        .is_some()
                    );
                }
            });
            let actual = area.read(cx).topology_by_name(cx);
            assert_eq!(actual.panel_names(), expected, "{}", preset.id.0);
            let mut center = extent;
            for (saved, side, index, closed) in [
                (&tree.left, &actual.left, 0, tree.left_closed),
                (&tree.right, &actual.right, 0, tree.right_closed),
                (&tree.bottom, &actual.bottom, 1, tree.bottom_closed),
            ] {
                assert_eq!(saved.is_some(), side.is_some());
                if let (Some((_, f)), Some(side)) = (saved, side) {
                    assert_eq!(side.open, !closed);
                    assert!((side.size - f * extent[index]).abs() < 1.);
                    if side.open {
                        center[index] -= side.size;
                    }
                }
            }
            assert_preset_extents(&tree.center, &actual.center, center);
        }
    })
    .expect("window");
}

/// Auto Full keeps the operational tabs above Orders, which gets a fifth or its minimum.
#[test]
fn builtins_match_the_shell_defaults() {
    use moon_core::config::presets::BUILTIN_FULL_AUTO;
    let tree = |mode, id: &str, key: &str| {
        let sections = super::factory(mode, &PresetId::from(id));
        let portable: PresetTopology = serde_json::from_value(sections[key].clone()).expect("dock");
        topology::pixels(portable, [1280., 720.])
    };
    let auto = tree(PresetMode::Auto, BUILTIN_FULL_AUTO, "auto_dock");
    let mut expected =
        crate::shell::workspace::topology::default_auto_workspace_topology().normalized();
    let DockTopologyNode::Split { sizes, .. } = &mut expected.center else {
        panic!("missing Auto split")
    };
    sizes[1] = Some(144.);
    assert_eq!(auto, expected);
    let sections = super::factory(PresetMode::Auto, &BUILTIN_FULL_AUTO.into());
    let dock = serde_json::from_value(sections["auto_dock"].clone()).expect("Auto Full");
    let tall = topology::pixels(dock, [1920., 1300.]);
    let DockTopologyNode::Split { sizes, .. } = tall.center else {
        panic!("missing Auto split")
    };
    assert_eq!(sizes, [None, Some(260.)]);
}

/// The strip spans Main and the books, while the coin column spans the bottom tabs too.
#[test]
fn arbitrage_strip_stays_over_main_at_the_dock_minimum() {
    let preset = crate::presets::builtin::find(PresetMode::Manual, &PresetId::builtin("arbitrage"))
        .expect("Arbitrage");
    let mut dock: PresetTopology =
        serde_json::from_value(preset.sections["manual_dock"].clone()).expect("dock");
    assert!(
        manual_dock::available(&mut dock, &[], false)
            .skipped
            .is_empty()
    );
    assert_eq!(
        dock.panel_names(),
        [
            "Coins",
            "BtcMini",
            "DetectsStrip",
            "ChartTabs",
            "ExchangeBooks",
            "Orders",
            "Report",
            "Assets",
            "CoreStatus",
            "Log"
        ]
    );
    /// Keep a misplaced strip from passing just because panel traversal order is unchanged.
    fn split(node: &PresetNode, expected: Axis) -> &[(PresetNode, Option<f32>)] {
        let PresetNode::Split { axis, children, .. } = node else {
            panic!("missing {expected:?} split");
        };
        assert_eq!(*axis, expected);
        children
    }

    let columns = split(&dock.center, Axis::Horizontal);
    assert_eq!(columns.len(), 2);
    let left = split(&columns[0].0, Axis::Vertical);
    assert_eq!(left.len(), 2);
    assert_eq!(
        left[1].0,
        PresetNode::Panel {
            name: "BtcMini".into(),
            fixed_px: Some(205.),
            bare: false
        }
    );
    let rows = split(&columns[1].0, Axis::Vertical);
    assert_eq!(rows.len(), 3);
    let chart = split(&rows[1].0, Axis::Horizontal);
    assert_eq!(chart.len(), 2);
    assert_eq!(chart[0].0, panel("ChartTabs"));
    assert_eq!(
        chart[1].0,
        PresetNode::Panel {
            name: "ExchangeBooks".into(),
            fixed_px: Some(398.),
            bare: false
        }
    );
    assert_eq!(rows[0].1, Some(0.0));
    assert_eq!(
        rows[0].0,
        PresetNode::Panel {
            name: "DetectsStrip".into(),
            fixed_px: Some(26.0),
            bare: true,
        }
    );
}

/// First-run selection and remembered edits live in presets, never an old layout-wide Lite seed.
#[test]
fn first_run_round_trip_preserves_moonbot_edits_and_full_auto_trade_row() {
    use moon_core::config::presets::BUILTIN_FULL_AUTO;
    use moon_core::config::presets::sections::lite::LiteSectionPayload;
    let group = "GROUP_A";
    let (mut state, _, _) = boot_state(
        LoadResult::Absent,
        ProfileAge::FirstRun,
        &[group.into()],
        &WindowLayout::default(),
        &Default::default(),
        None,
        &DetectViewFile::default(),
    );
    assert!(state.pending_first_apply.remove(group));
    let read = |state: &PresetState, mode| {
        let id = state.active(group, mode);
        let sections = state.resolved(group, &id, |id| super::factory(mode, id));
        let lite =
            serde_json::from_value::<LiteSectionPayload>(sections["lite"].clone()).expect("lite");
        (id, lite)
    };
    let (manual, mut lite) = read(&state, PresetMode::Manual);
    assert_eq!(manual.0, "builtin.style_moonbot");
    assert!(!lite.cfg.on && !lite.silence_hidden_hotkeys);
    lite.cfg.on = true;
    lite.cfg.set_size_buttons(5);
    state.remember(
        group,
        &manual,
        Sections::from([("lite".into(), json!(lite))]),
    );
    let (auto, full) = read(&state, PresetMode::Auto);
    assert_eq!(auto.0, BUILTIN_FULL_AUTO);
    assert!(!full.cfg.on && !full.silence_hidden_hotkeys);
    let mut layout = WindowLayout::default();
    layout.lite_by_group.insert(group.into(), full.cfg.clone());
    let row = crate::chrome::lite::LiteView::for_group(&layout, group);
    assert_eq!((row.size_buttons(), row.sell_buttons()), (6, 6));
    state.remember(group, &auto, Sections::from([("lite".into(), json!(full))]));
    assert_eq!(read(&state, PresetMode::Manual), (manual, lite));
}

/// Migration freezes the same projection used by the glues. Even an exported personal
/// snapshot must contain no numbers, buckets, markets, compare anchor or private titles.
#[test]
fn personal_chart_capture_exports_only_generic_kinds_and_display_settings() {
    use crate::persistence::chart_persist::ChartTabSpec;
    use moon_core::config::presets::{Preset, PresetName, parse_preset, to_export_json};
    use moon_core::config::{ChartBucket, ChartLabelsCfg};
    let mut specs = Vec::new();
    let mut main = ChartTabSpec::new("A".into(), 0, ChartBucket::Shared);
    let mut labels = ChartLabelsCfg::default();
    labels.rows[0].name = "Private row".into();
    main.chart_labels = Some(labels);
    main.main_detects = Some(true);
    specs.push(main);
    specs.push(ChartTabSpec::new("A".into(), 7, ChartBucket::Core(420043)));
    let mut custom = ChartTabSpec::new("A".into(), 810023, ChartBucket::Shared);
    custom.custom_coins = Some(vec![(420043, "XALPHA".to_string())]);
    custom.custom_label = Some("Private title".into());
    specs.push(custom);
    let mut compare = ChartTabSpec::new("A".into(), 812324, ChartBucket::Shared);
    compare.compare_anchor = Some((420043, "XBETA".into()));
    specs.push(compare);
    let layout = WindowLayout::default();
    let (mut state, _, _) = boot_state(
        LoadResult::Absent,
        ProfileAge::Established,
        &["A".into()],
        &layout,
        &Default::default(),
        None,
        &DetectViewFile::default(),
    );
    assert!(super::seed_charts(&mut state, &layout, &specs));
    assert!(!super::seed_charts(&mut state, &layout, &[]));
    let sections = state.reset("A", &MINE_MANUAL.into(), |_| Sections::new());
    assert_eq!(sections["chart_tabs"], json!(["main", "custom"]));
    assert!(sections["chart_view"].to_string().contains("Private row"));
    let text = to_export_json(&Preset {
        id: PresetId::user("example"),
        name: PresetName::Text("Sample".into()),
        description: PresetName::default(),
        mode: PresetMode::Manual,
        sections,
    });
    for private in [
        "420043",
        "810023",
        "812324",
        "XALPHA",
        "XBETA",
        "Private",
        "bucket",
        "custom_coins",
        "compare_anchor",
    ] {
        assert!(!text.contains(private), "{private}");
    }
    // A built-in display toggle is a caption field, distinct from the private
    // drawing configuration. Keep the former and reject the latter at any depth.
    assert!(text.contains(r#""act_auto_figures""#));
    assert!(!text.contains(r#""auto_figures""#));
    let parsed = parse_preset(&text).expect("portable preset");
    assert_eq!(parsed.sections["chart_tabs"], json!(["main", "custom"]));
    assert_eq!(parsed.sections["chart_view"]["main_detects"], true);
}

/// Persist the exact FNV-1a 64 signature for the canonical one-panel tree.
#[test]
fn p2_fix_stable_manual_fingerprint() {
    let dock = DockAreaState {
        center: PanelState::new("Report"),
        ..Default::default()
    };
    assert_eq!(topology::fingerprint(&dock), 0x1f2ecbbbe184ba1c);
}

/// Simulate a crash after the destination selection landed but before the Auto dock did.
#[test]
fn p2_fix_unmatched_auto_snapshot_does_not_replace_destination() {
    let saved = json!({"center":{"kind":"panel","name":"Report"}});
    let stale = json!({"center":{"kind":"panel","name":"ChartTabs"}});
    let state:PresetState=serde_json::from_value(json!({"active_auto":"user.sample","groups":{"GROUP_A":{}},"applied_auto":0x1f2ecbbbe184ba1cu64,
        "auto_memory":{"user.sample":{"auto_dock":saved}}})).expect("selection");
    let good: DockTopologyByName =
        serde_json::from_value(saved.clone()).expect("matching topology");
    assert_eq!(topology::auto_fingerprint(&good), 0x1f2ecbbbe184ba1c);
    let (matching, _, _) = boot_state(
        LoadResult::Loaded(Box::new(state.clone())),
        ProfileAge::Established,
        &["GROUP_A".into()],
        &WindowLayout::default(),
        &Default::default(),
        Some(&good),
        &DetectViewFile::default(),
    );
    assert!(!matching.skip_auto_capture);
    let live = serde_json::from_value(stale.clone()).expect("stale topology");
    let (mut current, _, _) = boot_state(
        LoadResult::Loaded(Box::new(state)),
        ProfileAge::Established,
        &["GROUP_A".into()],
        &WindowLayout::default(),
        &Default::default(),
        Some(&live),
        &DetectViewFile::default(),
    );
    let id = current.active_auto.clone();
    current.remember(
        "GROUP_A",
        &id,
        Sections::from([("chart_tabs".into(), json!(["main"]))]),
    );
    current.remember(
        "GROUP_A",
        &id,
        Sections::from([
            ("auto_dock".into(), stale.clone()),
            ("lite".into(), json!({"cfg":{"on":true}})),
        ]),
    );
    assert_eq!(current.auto_memory[&id]["auto_dock"], saved);
    assert_eq!(
        current.groups["GROUP_A"].memory[&id]["lite"]["cfg"]["on"],
        true
    );
    current.remember(
        "GROUP_A",
        &id,
        Sections::from([("auto_dock".into(), stale.clone())]),
    );
    assert_eq!(current.auto_memory[&id]["auto_dock"], stale);
}

/// Retained settings alone never resurrect closed Add tabs on a personal mode flip.
#[test]
fn p2_fix_retained_add_is_not_open_membership() {
    use crate::persistence::chart_persist::ChartTabSpec;
    use moon_core::config::{ChartBucket, presets::sections::chart_tabs::TabKind};
    let spec = ChartTabSpec::new("GROUP_A".into(), 7, ChartBucket::Core(11));
    assert_eq!(
        super::sections::chart_tabs::saved("GROUP_A", &[spec]),
        [TabKind::Main]
    );
}

/// The strip must consume delayed Auto requests after restoring local Custom inputs.
#[test]
fn p2_fix_closed_auto_reopens_pending_tabs() {
    let mut state = PresetState::default();
    let requests = super::sections::chart_tabs::requests_add;
    let destination = Sections::from([("chart_tabs".into(), json!(["main", "add"]))]);
    state.group_mut("GROUP_A").pending_auto_add = requests(&destination);
    let mut restored: PresetState = serde_json::from_value(json!(state)).expect("profile");
    use crate::chart_tabs::presets::take_pending_add;
    use moon_core::config::WorkspaceMode::{AutoTrading, Classic};
    assert!(!take_pending_add(&mut restored, "GROUP_B", AutoTrading));
    assert!(!take_pending_add(&mut restored, "GROUP_A", Classic));
    assert!(take_pending_add(&mut restored, "GROUP_A", AutoTrading));
    assert!(!take_pending_add(&mut restored, "GROUP_A", AutoTrading));
    assert!(!requests(&Sections::new()));
    let source = include_str!("../../chart_tabs/mod.rs");
    let startup = source
        .split_once("this.restore_custom_tabs(cx);")
        .expect("local inputs")
        .1
        .split_once("this.handle_open_request(")
        .expect("market routing")
        .0;
    assert!(startup.contains("this.restore_pending_preset_tabs(cx)"));
}

/// Each group has its own selected top tab even though Auto geometry is shared.
#[test]
fn p2_fix_personal_auto_reset_uses_saved_top_tab() {
    let mut layout = WindowLayout::default();
    layout
        .auto_workspace_tab_by_group
        .insert("GROUP_A".into(), "Assets".into());
    layout
        .auto_workspace_tab_by_group
        .insert("GROUP_B".into(), "Report".into());
    let auto = serde_json::from_value(
        json!({"center":{"kind":"tabs","names":["ChartTabs","Report","Assets"]}}),
    )
    .expect("auto fixture");
    let (mut state, _, _) = boot_state(
        LoadResult::Absent,
        ProfileAge::Established,
        &["GROUP_A".into(), "GROUP_B".into()],
        &layout,
        &Default::default(),
        Some(&auto),
        &DetectViewFile::default(),
    );
    for (group, name) in [("GROUP_A", "Assets"), ("GROUP_B", "Report")] {
        let initial = state.resolved(group, &MINE_AUTO.into(), |_| Sections::new());
        assert_eq!(initial["auto_dock"]["center"]["active"], name);
        let sections = state.reset(group, &MINE_AUTO.into(), |_| Sections::new());
        assert_eq!(sections["auto_dock"]["center"]["active"], name);
    }
}

/// A successful metadata read without a preference freezes the actual Report defaults.
#[test]
fn p2_fix_healthy_report_without_preference_resets_visible_columns() {
    let layout = WindowLayout::default();
    let (mut state, _, _) = boot_state(
        LoadResult::Absent,
        ProfileAge::Established,
        &["GROUP_A".into()],
        &layout,
        &Default::default(),
        None,
        &DetectViewFile::default(),
    );
    columns::seed_report(&mut state, &[]);
    let reset = state.reset("GROUP_A", &MINE_MANUAL.into(), |_| Sections::new());
    let cols: ColumnsSection = serde_json::from_value(reset["columns"].clone()).expect("columns");
    assert!(cols.report.visible.iter().any(|name| name == "buydate"));
}

/// Captures expand compact files and contain settings outside the built-in's remit.
#[test]
fn p2_fix_untouched_builtin_is_not_edited() {
    use moon_core::config::presets::sections::{chart_view::ChartViews, lite::LiteSectionPayload};
    for preset in crate::presets::builtin::BUILTINS.iter() {
        let mut state = PresetState::default();
        let mut captured = preset.sections.clone();
        for key in ["manual_dock", "auto_dock"] {
            if let Some(value) = captured.get_mut(key) {
                *value =
                    json!(serde_json::from_value::<PresetTopology>(value.clone()).expect("dock"));
            }
        }
        captured.insert("chart_tabs".into(), json!(["main", "add"]));
        let mut lite: LiteSectionPayload =
            serde_json::from_value(captured["lite"].clone()).expect("Lite");
        let mut chart: ChartViews =
            serde_json::from_value(captured["chart_view"].clone()).expect("chart");
        captured.insert("lite".into(), json!(lite));
        chart.add_to = Some(Default::default());
        captured.insert("chart_view".into(), json!(chart));
        captured.insert(
            "columns".into(),
            json!(columns::saved(&WindowLayout::default(), "GROUP_A", None)),
        );
        captured.insert(
            "detects".into(),
            json!(DetectViewFile::default().group("GROUP_A")),
        );
        state.remember("GROUP_A", &preset.id, captured);
        let factory = |id: &PresetId| super::factory(preset.mode, id);
        assert!(
            !state.is_edited("GROUP_A", &preset.id, factory),
            "{}",
            preset.id.0
        );
        lite.cfg.on = !lite.cfg.on;
        state.remember(
            "GROUP_A",
            &preset.id,
            Sections::from([("lite".into(), json!(lite))]),
        );
        assert!(state.is_edited("GROUP_A", &preset.id, factory));
    }
}

/// All-unknown future visibility must never suppress every local Report column.
#[test]
fn p2_fix_unknown_report_visibility_uses_local_defaults() {
    let mut layout = WindowLayout::default();
    let mut cols = ColumnsSection::default();
    cols.report.visible = vec!["future_column".into()];
    assert!(columns::update(&mut layout, "GROUP_A", &cols));
    let visible = columns::saved(&layout, "GROUP_A", None).report.visible;
    assert!(visible.iter().any(|name| name == "buydate"));
    cols.report.visible = vec!["future_column".into(), "coin".into()];
    columns::update(&mut layout, "GROUP_A", &cols);
    assert_eq!(
        columns::saved(&layout, "GROUP_A", None).report.visible,
        ["coin"]
    );
}

/// Transient migration switches must not escape into either live or stored captures.
#[test]
fn p2_fix_capture_clears_legacy_candle_lines() {
    let mut layout = WindowLayout::default();
    layout.candle_view.carried_lines = Some(moon_core::market::candles::CarriedLines::SHIPPED);
    let view = super::sections::chart_view::saved("GROUP_A", &layout, &[]);
    assert!(
        view.main
            .as_ref()
            .expect("Main")
            .candle_view
            .carried_lines
            .is_none()
    );
    assert!(
        moon_core::config::presets::codec("chart_view")
            .expect("view")
            .validate(&json!(view), PresetMode::Manual)
            .is_ok()
    );
}

/// With no local stacks the saved view, like the live strip, contains only Main.
#[test]
fn p2_fix_saved_view_omits_absent_kinds() {
    let view = super::sections::chart_view::saved("GROUP_A", &WindowLayout::default(), &[]);
    assert!(view.main.is_some() && view.add_to.is_none() && view.compare.is_none());
    use crate::chart_tabs::presets::kind_view;
    use moon_core::config::{ChartTabKind, presets::sections::chart_view::ChartViews};
    let live = ChartViews {
        main: Some(kind_view(
            &WindowLayout::default(),
            ChartTabKind::Main,
            None,
            None,
            None,
            None,
            None,
        )),
        main_detects: Some(false),
        ..Default::default()
    };
    assert_eq!(view, live);
}

/// A burst of observations before the defer runs must enqueue at most one attempt.
#[test]
fn p2_fix_first_apply_is_coalesced_until_the_callback() {
    let source = include_str!("../presets.rs");
    let body = source
        .split_once("fn defer_first_preset(")
        .expect("deferred apply")
        .1;
    let (queue, callback) = body.split_once("window.defer(").expect("window queue");
    assert!(
        queue.contains("self.first_preset_scheduled")
            && queue.contains("self.first_preset_scheduled = true")
    );
    assert!(
        callback
            .split_once("shell.preset_context(")
            .expect("guard")
            .0
            .contains("shell.first_preset_scheduled = false")
    );
}

/// User-originated LayoutChanged must disarm recovery before storing the new Classic dump.
#[test]
fn p3_fix_manual_drag_refreshes_signature() {
    let init = include_str!("../init.rs");
    let branch = init
        .split_once("DockEvent::LayoutChanged =>")
        .expect("layout event")
        .1
        .split_once("cx.observe_window_bounds")
        .expect("bounds")
        .0;
    assert!(branch.contains("manual_edit"));
}

/// At short heights the lower panel needs its minimum instead of a fifth.
#[test]
fn p3_fix_effective_dock_comparison() {
    let id = PresetId::user("short-host");
    let extent = [1280., 440.];
    let mut tree = layout(0.2);
    let PresetNode::Split { axis, children, .. } = &mut tree.center else {
        panic!("split");
    };
    *axis = Axis::Vertical;
    children[1].0 = panel("Orders");
    let base = Sections::from([("manual_dock".into(), json!(tree))]);
    let installed = topology::pixels(tree.clone(), extent);
    let mut captured = topology::capture(&installed, extent);
    if let (PresetNode::Split { children: a, .. }, PresetNode::Split { children: b, .. }) =
        (&tree.center, &mut captured.center)
    {
        for ((orig, _), (now, _)) in a.iter().zip(b) {
            if matches!(orig, PresetNode::Tabs { .. }) {
                *now = orig.clone();
            }
        }
    }
    let mut state = PresetState::default();
    state.remember(
        "GROUP_A",
        &id,
        Sections::from([("manual_dock".into(), json!(captured))]),
    );
    assert!(state.is_edited("GROUP_A", &id, |_| base.clone()));
    assert!(!state.edited_with(
        "GROUP_A",
        &id,
        |_| base.clone(),
        |key, v| if key == "manual_dock" {
            topology::effective(v, extent, &[], false)
        }
    ));
}

/// Export must follow the actual control and order registries as new options ship.
#[test]
fn p3_fix_portable_keys_track_live_registries() {
    use crate::chrome::lite::LiteControl;
    use moon_core::config::presets::sections::{columns::ORDER_KEYS, lite::CONTROL_KEYS};
    let controls = LiteControl::ALL.map(LiteControl::key);
    assert_eq!(controls.len(), CONTROL_KEYS.len());
    assert!(controls.iter().all(|key| CONTROL_KEYS.contains(key)));
    let orders = crate::panels::OrdersPanel::preset_columns(None).order;
    assert_eq!(orders.len(), ORDER_KEYS.len());
    assert!(orders.iter().all(|key| ORDER_KEYS.contains(&key.as_str())));
}

/// Switch a real Shell so live adapter writes precede the publication of the planned journal.
#[test]
fn tablefix_report_follows_incoming_auto_and_reset() {
    use crate::test_support::fixtures;
    use moon_core::config::WorkspaceMode;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::tablefix_report_follows_incoming_auto_and_reset"
        ),
        || {
            fixtures::on_visual_stack(|| {
                const GROUP: &str = "UNIT_01";
                const KEY: &str = "report-filters:autopilot";
                let mut cx = terminal::Terminal::app();
                let backend = cx.update(|cx| fixtures::backend_with_cores(2, cx));
                let full = PresetId::builtin("full_auto");
                backend.update(&mut cx, |b,_| {
                b.presets_writable = true;
                b.presets.group_mut(GROUP);
                b.layout.workspace_mode_by_group.insert(GROUP.into(),WorkspaceMode::AutoTrading);
                b.presets.auto_memory.entry(full.clone()).or_default().insert("auto_blocks".into(),
                    json!({"entries":{"Report":{"settings":{"kind":"report","table":{"cores":"all"},"filters":{"show_open":false}}}}}));
            });
                let mut t = terminal::Terminal::open(cx, backend, GROUP, [1300., 800.], None);
                t.choose(&full);
                t.backend.read_with(&t.cx, |b, _| {
                    assert!(b.block(GROUP, "Report").is_some());
                    assert!(!b.layout.report_filters.contains_key(KEY));
                });
                assert!(t.act(|s, w, cx| s.reset_preset(PresetMode::Auto, &full, w, cx)));
                t.backend.read_with(&t.cx, |b, _| {
                    assert!(b.block(GROUP, "Report").is_none());
                    assert_eq!(b.layout.report_filters[KEY].show_open, Some(true));
                });
                t.choose(&MINE_AUTO.into());
                t.backend.update(&mut t.cx, |b, _| {
                    b.layout.report_filters.remove(KEY);
                    b.presets.live_auto.blocks.entries.insert(
                        "Report".into(),
                        serde_json::from_value(
                            json!({"settings":{"kind":"report","table":{"cores":"all"}}}),
                        )
                        .expect("leaving report"),
                    );
                });
                t.choose(&full);
                t.backend.read_with(&t.cx, |b, _| {
                    assert!(b.block(GROUP, "Report").is_none());
                    assert_eq!(b.layout.report_filters[KEY].show_open, Some(true));
                });
            });
        },
    );
}

/// A flip changes the backend mode before it captures the departing dock's columns and cards.
#[test]
fn tablefix_flip_retains_manual_preferences() {
    use crate::test_support::fixtures;
    use moon_core::config::WorkspaceMode;
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::tablefix_flip_retains_manual_preferences"),
        || {
            fixtures::on_visual_stack(|| {
                const GROUP: &str = "UNIT_01";
                let mut cx = terminal::Terminal::app();
                let backend = cx.update(|cx| fixtures::backend_with_cores(2, cx));
                backend.update(&mut cx, |b, _| {
                    b.presets_writable = true;
                    b.presets.group_mut(GROUP);
                    b.layout
                        .workspace_mode_by_group
                        .insert(GROUP.into(), WorkspaceMode::Classic);
                });
                let mut t = terminal::Terminal::open(cx, backend, GROUP, [1300., 800.], None);
                t.backend.update(&mut t.cx, |b, cx| {
                    b.layout
                        .table_visible_columns
                        .insert("orders-table:dock".into(), vec!["side".into()]);
                    let mut cards = b.detects_view.group(GROUP);
                    cards.show_add_to_chart = true;
                    b.detects_view.set_group(GROUP, cards);
                    b.presets.live_auto.blocks = serde_json::from_value(json!({"entries":{
                        "Orders":{"settings":{"kind":"table","cores":"all"}},
                        "Detects":{"settings":{"kind":"detects","view":cards}}
                    }}))
                    .expect("auto settings");
                    assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, cx));
                });
                t.settle();
                t.backend.update(&mut t.cx, |b, cx| {
                    b.layout
                        .table_visible_columns
                        .insert("orders-table:dock".into(), vec!["size".into()]);
                    let mut cards = b.detects_view.group(GROUP);
                    cards.show_add_to_chart = false;
                    b.detects_view.set_group(GROUP, cards);
                    assert!(b.set_workspace_mode(GROUP, WorkspaceMode::Classic, cx));
                });
                t.settle();
                t.backend.read_with(&t.cx, |b, _| {
                    assert_eq!(
                        b.layout.table_visible_columns["orders-table:dock"],
                        ["side"]
                    );
                    assert!(b.detects_view.shows_add_to_chart(GROUP));
                });
            });
        },
    );
}
