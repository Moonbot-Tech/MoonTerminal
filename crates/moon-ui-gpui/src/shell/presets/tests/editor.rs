//! Editor docks use the same live windows and divider positions as ordinary presets.

use moon_core::config::WorkspaceMode;
use moon_core::config::presets::{
    Axis, DockEngine, PresetMode, PresetNode, PresetTopology, Sections, allocate::allocate,
};
use serde_json::json;

use super::{panel, strip::Stage, terminal::Terminal};
use crate::test_support::fixtures;

const GROUP: &str = "UNIT_01";
const PEER: &str = "UNIT_02";
const NAMES: [&str; 6] = [
    "ChartTabs",
    "Orders",
    "ExchangeBooks",
    "ChartTabs~copy",
    "Orders~copy",
    "ExchangeBooks~copy",
];

/// Two rows with independent charts, tables and books.
fn pairs() -> PresetTopology {
    let rows = NAMES.chunks_exact(3).map(|row| {
        let children = row.iter().map(|name| (panel(name), None)).collect();
        (
            PresetNode::Split {
                axis: Axis::Horizontal,
                children,
                fixed_px: None,
            },
            None,
        )
    });
    PresetTopology {
        engine: Some(DockEngine::Editor),
        center: PresetNode::Split {
            axis: Axis::Vertical,
            children: rows.collect(),
            fixed_px: None,
        },
        ..Default::default()
    }
}

/// A wrong flexible slot changes the painted edge even when the dump looks correct.
#[gpui::test]
fn painted_rectangles_match_the_allocation(cx: &mut gpui::TestAppContext) {
    let tree = pairs();
    let mut largest = 0_f32;
    for host in [[1094., 606.], [1600., 900.], [2560., 1440.]] {
        let mut stage = Stage::open(cx, &tree, host);
        let slots = allocate(&tree.center, host, 6.);
        for (name, slot) in NAMES
            .into_iter()
            .zip(slots.iter().filter(|s| s.path.len() == 2))
        {
            let b = stage.visual.debug_bounds(name).expect(name);
            // debug_bounds measures the headerless content inside MoonUI's 1 px panel border.
            // The allocator owns the outer slot, including both edges.
            let drawn = [
                f32::from(b.origin.x) - 1.,
                f32::from(b.origin.y) - 1.,
                f32::from(b.size.width) + 2.,
                f32::from(b.size.height) + 2.,
            ];
            for (a, b) in drawn.into_iter().zip(slot.rect) {
                largest = largest.max((a - b).abs());
            }
            assert!(
                largest <= 1.,
                "{name} {host:?}: {drawn:?} vs {:?}",
                slot.rect
            );
        }
    }
    println!("maximum rectangle error: {largest} px");
}

/// Start with an ordinary Classic group whose mode changes run through the backend.
fn terminal() -> Terminal {
    let mut cx = Terminal::app();
    let backend = cx.update(|app| fixtures::backend_with_cores(2, app));
    backend.update(&mut cx, |b, _| {
        b.layout
            .workspace_mode_by_group
            .insert(GROUP.into(), WorkspaceMode::Classic);
        b.presets.group_mut(GROUP);
        b.presets_writable = true;
        b.auto_dock_automatic_persistence_allowed = true;
    });
    Terminal::open(cx, backend, GROUP, [1600., 900.], None)
}

/// A rejected legacy layout cannot clear the mark of a deliberately empty workspace.
#[test]
fn only_installed_docks_change_the_engine() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::only_installed_docks_change_the_engine"),
        || {
            fixtures::on_visual_stack(|| {
                let mut t = terminal();
                for (mode, key) in [
                    (PresetMode::Manual, "manual_dock"),
                    (PresetMode::Auto, "auto_dock"),
                ] {
                    if mode == PresetMode::Auto {
                        t.backend.update(&mut t.cx, |b, cx| {
                            assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, cx));
                        });
                        t.settle();
                    }
                    for tree in [
                        PresetTopology {
                            engine: Some(DockEngine::Editor),
                            ..Default::default()
                        },
                        PresetTopology {
                            center: panel("Unknown"),
                            ..Default::default()
                        },
                    ] {
                        t.act(|shell, window, cx| {
                            let id = shell.backend.read(cx).presets.active(GROUP, mode);
                            let mut ctx = shell.lease(mode, window, cx);
                            ctx.apply(
                                mode,
                                &id,
                                &Sections::from([(key.into(), json!(tree))]),
                                true,
                            );
                        });
                        t.with_shell(|shell, _, cx| {
                            let state = &shell.backend.read(cx).presets;
                            let live = match mode {
                                PresetMode::Manual => &state.groups[GROUP].live_manual,
                                PresetMode::Auto => &state.live_auto,
                            };
                            assert_eq!(live.engine, Some(DockEngine::Editor));
                            assert!(
                                shell
                                    .dock
                                    .read(cx)
                                    .topology_by_name(cx)
                                    .panel_names()
                                    .is_empty()
                            );
                        });
                    }
                }
            });
        },
    );
}

/// The second group must not overwrite live shared choices with its remembered defaults.
#[test]
fn entering_auto_keeps_shared_blocks() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::entering_auto_keeps_shared_blocks"),
        || {
            fixtures::on_visual_stack(|| {
                let mut t = terminal();
                t.backend.update(&mut t.cx, |b, _| {
                    b.presets.group_mut(PEER);
                    b.layout
                        .workspace_mode_by_group
                        .insert(PEER.into(), WorkspaceMode::AutoTrading);
                });
                t.open_peer(PEER, [1094., 606.]);
                t.backend.update(&mut t.cx, |b, cx| {
                    let shared = &mut b.presets.live_auto.blocks;
                    shared.entries.entry("Orders".into()).or_default().header = Some(false);
                    assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, cx));
                });
                t.settle();
                t.with_shell(|shell, _, cx| {
                    assert_eq!(shell.applied_workspace_mode, WorkspaceMode::AutoTrading);
                    assert_eq!(
                        shell
                            .backend
                            .read(cx)
                            .block(PEER, "Orders")
                            .and_then(|e| e.header),
                        Some(false)
                    );
                });
            });
        },
    );
}

/// Switch via the real picker, so the journal is the source of the portable projection.
fn choose(t: &mut Terminal, mode: PresetMode, tree: &PresetTopology) {
    use moon_core::config::presets::{Preset, PresetId};
    let key = if mode == PresetMode::Auto {
        "auto_dock"
    } else {
        "manual_dock"
    };
    let id = PresetId::user("00000000-0000-4000-8000-000000000022");
    t.backend.update(&mut t.cx, |b, _| {
        b.presets.users.push(Preset {
            id: id.clone(),
            name: Default::default(),
            description: Default::default(),
            mode,
            sections: Sections::from([(key.into(), json!(tree))]),
        });
    });
    t.choose(&id);
}

/// A group joining a shared layout must build missing copies and fit its own smaller host.
/// A revision received mid-drag must leave the unsaved divider where the pointer put it.
#[test]
fn auto_windows_have_independent_projections() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::auto_windows_have_independent_projections"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut t = terminal();
                t.backend.update(&mut t.cx, |b, cx| {
                    assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, cx));
                    b.presets.group_mut(PEER);
                    b.layout
                        .workspace_mode_by_group
                        .insert(PEER.into(), WorkspaceMode::AutoTrading);
                });
                t.settle();
                t.open_peer(PEER, [1094., 606.]);
                let tree = pairs();
                choose(&mut t, PresetMode::Auto, &tree);
                let peer = t.peer.as_ref().expect("second window").0.clone();
                let layouts = [&t.shell, &peer].map(|view| {
                    view.read_with(&t.cx, |shell, cx| {
                        let size = shell.dock_extent.get();
                        let actual = shell.dock.read(cx).topology_by_name(cx);
                        let extent = [size.width.into(), size.height.into()];
                        assert_eq!(actual.panel_names(), NAMES);
                        assert_eq!(actual, super::super::bridge::project(&tree, extent));
                        assert_eq!(
                            shell.chart_hosts.as_deref().expect("published"),
                            ["ChartTabs", "ChartTabs~copy"]
                        );
                        actual
                    })
                });
                assert_ne!(layouts[0], layouts[1]);
                t.with_shell(|shell, window, cx| {
                    shell.dock_dragging.set(true);
                    let mut dragging = layouts[0].clone();
                    let moon_ui::DockTopologyNode::Split { sizes, .. } = &mut dragging.center
                    else {
                        panic!("rows")
                    };
                    sizes[1] = Some(289.);
                    shell.dock.update(cx, |dock, app| {
                        dock.apply_topology_by_name(&dragging, Vec::new(), window, app);
                    });
                    shell.sync_auto_dock_topology(None, window, cx);
                    assert_eq!(shell.dock.read(cx).topology_by_name(cx), dragging);
                    shell.dock_dragging.set(false);
                });
                t.settle();
                let mut old = pairs();
                old.engine = None;
                let report = super::manual_dock::available(&mut old, &[], true);
                assert!(report.skipped.iter().any(|name| name == "ExchangeBooks"));
                assert_eq!(old.panel_names(), ["ChartTabs", "Orders"]);
            });
        },
    );
}

/// A copied table must detach and return by its own name, leaving the original in place.
#[test]
fn detached_copy_returns_to_its_split() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::detached_copy_returns_to_its_split"),
        || {
            fixtures::on_visual_stack(|| {
                let mut t = terminal();
                let tree = pairs();
                choose(&mut t, PresetMode::Manual, &tree);
                let before = t.with_shell(|shell, _, cx| shell.dock.read(cx).topology_by_name(cx));
                assert_eq!(before.panel_names(), NAMES);
                t.act(|shell, _, cx| shell.defer_detach_panel("Orders~copy".into(), false, cx));
                t.with_shell(|shell, _, cx| {
                    let current = shell.dock.read(cx).topology_by_name(cx).panel_names();
                    assert!(current.iter().any(|n| n == "Orders"));
                    assert!(!current.iter().any(|n| n == "Orders~copy"));
                    assert_eq!(
                        shell.chart_hosts.as_deref().expect("hosts"),
                        ["ChartTabs", "ChartTabs~copy"]
                    );
                });
                let handle = t.backend.read_with(&t.cx, |b, _| {
                    assert!(!b.is_detached(GROUP, "Orders"));
                    b.detached_panel_windows[&(GROUP.into(), "Orders~copy".into())]
                });
                assert!(
                    gpui::VisualTestContext::from_window(handle.into(), &t.cx).simulate_close()
                );
                handle
                    .update(&mut t.cx, |_, window, _| window.remove_window())
                    .expect("copy");
                t.settle();
                t.with_shell(|shell, _, cx| {
                    assert_eq!(shell.dock.read(cx).topology_by_name(cx), before);
                    assert!(!shell.backend.read(cx).is_detached(GROUP, "Orders~copy"));
                });
            });
        },
    );
}

/// Covered tabs and closed sides count as hosts, but parked panels do not.
#[test]
fn chart_hosts_track_the_dock_order() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::chart_hosts_track_the_dock_order"),
        || {
            fixtures::on_visual_stack(|| {
                let mut t = terminal();
                t.with_shell(|shell, _, _| {
                    assert_eq!(
                        shell.chart_hosts.as_deref().expect("initial"),
                        ["ChartTabs"]
                    )
                });
                let tree = PresetTopology {
                    engine: Some(DockEngine::Editor),
                    center: PresetNode::Tabs {
                        panels: vec!["Orders".into(), "ChartTabs~copy".into()],
                        active: Some("Orders".into()),
                    },
                    right: Some((panel("ChartTabs"), 0.3)),
                    right_closed: true,
                    ..Default::default()
                };
                choose(&mut t, PresetMode::Manual, &tree);
                t.with_shell(|shell, _, cx| {
                    let hosts = shell.chart_hosts.as_ref().expect("hosts");
                    assert_eq!(hosts.as_slice(), ["ChartTabs~copy", "ChartTabs"]);
                    let previous = hosts.as_ptr();
                    shell.sync_chart_hosts(cx);
                    assert_eq!(
                        shell.chart_hosts.as_ref().expect("unchanged").as_ptr(),
                        previous
                    );
                });
                t.act(|shell, window, cx| {
                    shell.dock.update(cx, |dock, app| {
                        dock.remove_panel_by_name("ChartTabs~copy", window, app);
                    });
                });
                t.with_shell(|shell, _, _| {
                    assert_eq!(
                        shell.chart_hosts.as_deref().expect("remaining"),
                        ["ChartTabs"]
                    )
                });
                t.choose(&moon_core::config::presets::PresetId::builtin("scalping"));
                t.with_shell(|shell, _, _| {
                    assert_eq!(
                        shell.chart_hosts.as_deref().expect("restored"),
                        ["ChartTabs"]
                    )
                });
            });
        },
    );
}

/// Capture from a serialized MoonUI dump, as a second process would after restoring docks.json.
fn capture(stage: &mut Stage, tree: &PresetTopology) -> PresetTopology {
    use moon_core::config::presets::PresetState;
    let mut state = PresetState::default();
    let mode = PresetMode::Manual;
    state.group_mut(GROUP).live_manual.engine = tree.engine;
    let id = state.active(GROUP, mode);
    state.remember(
        GROUP,
        &id,
        Sections::from([("manual_dock".into(), json!(tree))]),
    );
    let area = stage.area.clone();
    let dump = stage.visual.update(|_, app| area.read(app).dump(app));
    let bytes = serde_json::to_vec(&dump).expect("dock");
    let restored = serde_json::from_slice(&bytes).expect("restored");
    let captured =
        super::super::PresetCx::capture_dock(restored, None, stage.host, &state, GROUP, mode, &[])
            .expect("capture");
    serde_json::from_value(captured).expect("portable")
}

/// A resize changes the assigned pixels but not the user's wishes. A single native
/// divider edit must not pin the other row, even across a dump and reload.
#[gpui::test]
fn resize_and_drag_keep_unrelated_slots(cx: &mut gpui::TestAppContext) {
    let mut tree = pairs();
    let PresetNode::Split { children, .. } = &mut tree.center else {
        panic!("rows")
    };
    children[1].1 = Some(0.38);
    let mut stage = Stage::open(cx, &tree, [2560., 1440.]);
    let small = [1094., 606.];
    stage
        .visual
        .simulate_resize(gpui::size(gpui::px(small[0]), gpui::px(small[1])));
    stage.host = small;
    stage.install(&tree);
    assert_eq!(capture(&mut stage, &tree), tree);
    let handle = stage.visual.debug_bounds("ChartTabs").expect("first row");
    let start = gpui::point(handle.center().x, handle.bottom() + gpui::px(3.));
    let end = start + gpui::point(gpui::px(0.), gpui::px(-32.));
    let button = gpui::MouseButton::Left;
    let keys = gpui::Modifiers::none();
    stage.visual.simulate_mouse_down(start, button, keys);
    stage.visual.simulate_frame();
    stage.visual.simulate_mouse_move(end, button, keys);
    stage.visual.simulate_frame();
    stage.visual.simulate_mouse_up(end, button, keys);
    stage.visual.simulate_frame();
    let mut captured = capture(&mut stage, &tree);
    let PresetNode::Split { children, .. } = &mut captured.center else {
        panic!("rows")
    };
    assert!(children[1].1.expect("dragged") > 0.42);
    children[1].1 = Some(0.38);
    assert_eq!(captured, tree);
}

/// A collapsed side keeps its native open flag and takes no pixels from the center.
#[gpui::test]
fn closed_side_stays_out_of_the_row(cx: &mut gpui::TestAppContext) {
    let tree = PresetTopology {
        engine: Some(DockEngine::Editor),
        center: panel("ChartTabs"),
        left: Some((panel("ExchangeBooks~copy"), 0.25)),
        left_closed: true,
        right: Some((panel("Orders~copy"), 0.2)),
        bottom: Some((panel("Log"), 0.2)),
        ..Default::default()
    };
    let mut stage = Stage::open(cx, &tree, [1600., 900.]);
    let layout = stage.topology();
    assert!(!layout.left.expect("closed native root").open);
    let chart = stage.visual.debug_bounds("ChartTabs").expect("visible");
    assert_eq!(f32::from(chart.size.width) + 2., 1600. - 320. - 6.);
    assert_eq!(f32::from(chart.size.height) + 2., 900. - 180. - 6.);
    assert_eq!(capture(&mut stage, &tree), tree);
}

/// A different host after restart must rebuild from the journal, not the last stored pixels.
#[test]
fn restarted_dock_uses_journal_wishes() {
    use crate::persistence::dock_persist;
    use moon_core::config::presets::PresetState;
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::restarted_dock_uses_journal_wishes"),
        || {
            fixtures::on_visual_stack(|| {
                let mut first = terminal();
                let mut tree = pairs();
                let PresetNode::Split { children, .. } = &mut tree.center else {
                    panic!("rows")
                };
                children[1].1 = Some(0.35);
                choose(&mut first, PresetMode::Manual, &tree);
                let (journal, definitions, docks) = first.backend.read_with(&first.cx, |b, _| {
                    (
                        serde_json::to_vec(&b.presets).expect("journal"),
                        b.presets.users.clone(),
                        serde_json::to_vec(&b.dock_states).expect("docks"),
                    )
                });
                drop(first);
                let mut cx = Terminal::app();
                let backend = cx.update(|app| fixtures::backend_with_cores(2, app));
                backend.update(&mut cx, |b, _| {
                    b.layout
                        .workspace_mode_by_group
                        .insert(GROUP.into(), WorkspaceMode::Classic);
                    b.presets = serde_json::from_slice::<PresetState>(&journal).expect("journal");
                    b.presets.users = definitions;
                    b.presets_writable = true;
                    b.dock_states = serde_json::from_slice(&docks).expect("docks");
                });
                cx.update(|app| {
                    let names = dock_persist::instance_names(backend.read(app));
                    dock_persist::register_instances(app, &backend, 0., names);
                });
                let mut second = Terminal::open(cx, backend, GROUP, [1094., 606.], None);
                second.with_shell(|shell, window, cx| {
                    let size = shell.dock_extent.get();
                    let current = shell.dock.read(cx).topology_by_name(cx);
                    assert_eq!(
                        current,
                        super::super::bridge::project(
                            &tree,
                            [size.width.into(), size.height.into()]
                        )
                    );
                    let captured = shell
                        .lease(PresetMode::Manual, window, cx)
                        .capture_live_dock(PresetMode::Manual)
                        .expect("capture");
                    assert_eq!(captured, json!(tree));
                });
            });
        },
    );
}

/// A native divider touching the 112 px floor cannot stretch a fixed 52 px strip.
#[gpui::test]
fn native_minimum_preserves_short_row(cx: &mut gpui::TestAppContext) {
    let tree = PresetTopology {
        engine: Some(DockEngine::Editor),
        center: PresetNode::Split {
            axis: Axis::Vertical,
            fixed_px: None,
            children: vec![
                (panel("ChartTabs"), None),
                (
                    PresetNode::Panel {
                        name: "DetectsStrip".into(),
                        fixed_px: Some(52.),
                        bare: true,
                    },
                    Some(0.),
                ),
            ],
        },
        ..Default::default()
    };
    let mut stage = Stage::open(cx, &tree, [1600., 900.]);
    let area = stage.area.clone();
    stage.visual.update(|window, app| {
        area.update(app, |dock, cx| {
            let mut layout = dock.topology_by_name(cx);
            let moon_ui::DockTopologyNode::Split { sizes, .. } = &mut layout.center else {
                panic!("rows")
            };
            sizes[1] = Some(112.);
            dock.apply_topology_by_name(&layout, Vec::new(), window, cx);
        });
    });
    assert_eq!(capture(&mut stage, &tree), tree);
}
