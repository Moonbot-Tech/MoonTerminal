//! The bottom row keeps its part of the window through the saved files of both docks.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::TestAppContext;
use moon_core::config::presets::{
    BUILTIN_FULL_AUTO, PresetId, PresetMode, PresetState, PresetTopology, Sections,
};
use moon_ui::{DockTopologyNode, register_panel};

use super::strip::{Stage, shipped, stand_ins};
use crate::persistence::auto_dock_persist::{self, AutoDockLoad, StoredAutoDock};
use crate::persistence::dock_persist::{self, DockMap, StoredDock};
use crate::shell::presets::{DockFit, PresetCx, factory, topology};

/// Every built-in Manual preset has an Orders row of the same share.
const PRESETS: [&str; 3] = ["style_moonbot", "arbitrage", "scalping"];
/// That share.
const SHARE: f32 = 0.2;
/// The new profile's first window, before the user maximizes it.
const INSTALLED: [f32; 2] = [1800., 650.];
/// The window at the moment of the save.
const RESIZED: [f32; 2] = [1800., 930.];
/// The same window after the restart, then a smaller and a larger one.
const REOPENED: [[f32; 2]; 3] = [RESIZED, [1500., 700.], [2300., 1300.]];

/// A file of this test process only.
pub(super) fn temp_file(name: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    std::env::temp_dir().join(format!(
        "moonterminal-row-share-{name}-{}-{}.json",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Basis of the vertical slot that holds Orders, alone or in its tab strip.
pub(super) fn row(node: &DockTopologyNode) -> Option<f32> {
    let DockTopologyNode::Split {
        horizontal,
        items,
        sizes,
    } = node
    else {
        return None;
    };
    items.iter().zip(sizes).find_map(|(item, size)| match item {
        DockTopologyNode::Split { .. } => row(item),
        DockTopologyNode::Panel { name } if name == "Orders" && !horizontal => *size,
        DockTopologyNode::Tabs { names } if !horizontal && names.iter().any(|n| n == "Orders") => {
            *size
        }
        _ => None,
    })
}

/// The picker's own comparison of a captured dock with its preset, without the localized rows.
fn edited(mode: PresetMode, id: &PresetId, dock: serde_json::Value, host: [f32; 2]) -> bool {
    let auto = mode == PresetMode::Auto;
    let key = if auto { "auto_dock" } else { "manual_dock" };
    let mut state = PresetState::default();
    state.group_mut("GROUP_A").active_manual = id.clone();
    state.active_auto = id.clone();
    let project = |value: &mut serde_json::Value| topology::effective(value, host, &[], auto);
    let mut dock = dock;
    project(&mut dock);
    state.remember("GROUP_A", id, Sections::from([(key.into(), dock)]));
    state.edited_with(
        "GROUP_A",
        id,
        |id| factory(mode, id),
        |name, value| {
            if name == key {
                project(value);
            }
        },
    )
}

/// Save the live dock as the Backend does and read it back from the file.
fn saved(stage: &mut Stage) -> StoredDock {
    let area = stage.area.clone();
    let dump = stage.visual.update(|_, app| area.read(app).dump(app));
    let mut stored = StoredDock::default();
    stored.store(dump, Some(&stage.fit));
    let path = temp_file("docks");
    assert!(dock_persist::save_all_to_path(
        &DockMap::from([("GROUP_A".into(), stored)]),
        &path
    ));
    let mut read = dock_persist::load_all_from_path(&path);
    std::fs::remove_file(&path).expect("own file");
    read.remove("GROUP_A").expect("saved group")
}

/// Open a new window and restore the saved dock through the panel registry, as the Shell does.
pub(super) fn reopened(
    cx: &mut TestAppContext,
    name: &str,
    stored: &StoredDock,
    host: [f32; 2],
) -> Stage {
    reopened_tree(cx, &shipped(name), stored, host)
}

/// Restore the saved dock of a layout that no preset ships.
pub(super) fn reopened_tree(
    cx: &mut TestAppContext,
    tree: &PresetTopology,
    stored: &StoredDock,
    host: [f32; 2],
) -> Stage {
    let mut stage = Stage::open(cx, tree, host);
    let area = stage.area.clone();
    stage.visual.update(|window, app| {
        for panel in tree.panel_names() {
            let key = panel.clone();
            register_panel(app, &key, move |_, _, _, _| {
                stand_ins(vec![panel.clone()]).remove(0)
            });
        }
        area.update(app, |dock, cx| {
            dock.load(stored.dock.clone(), window, cx).expect("load");
        });
        let _ = window.draw(app);
    });
    stage.fit = DockFit::restored(&stored.shares);
    stage.refit();
    stage
}

/// Check the row's height and the Edited mark of a Manual window.
fn assert_manual(stage: &mut Stage, name: &str, height: f32, is_edited: bool, at: &str) {
    let center = stage.topology().center;
    let live = row(&center).expect("sized row");
    assert!(
        (live - height).abs() < 0.01,
        "{name} {at}: {live}, expected {height}"
    );
    let dock = serde_json::json!(stage.capture(name));
    assert_eq!(
        edited(
            PresetMode::Manual,
            &PresetId::builtin(name),
            dock,
            stage.host
        ),
        is_edited,
        "{name} {at}: edited"
    );
}

/// An untouched row takes the preset's share of whatever window it is reopened in.
#[gpui::test]
fn an_untouched_row_keeps_its_share_after_a_restart(cx: &mut TestAppContext) {
    for name in PRESETS {
        let mut stage = Stage::open(cx, &shipped(name), INSTALLED);
        stage.resize(RESIZED);
        assert_manual(&mut stage, name, SHARE * RESIZED[1], false, "resized");
        let stored = saved(&mut stage);
        for host in REOPENED {
            let mut next = reopened(cx, name, &stored, host);
            let at = format!("reopened in {host:?}");
            assert_manual(&mut next, name, SHARE * host[1], false, &at);
            // The second restart and a later resize start from the first restart's own save.
            let stored = saved(&mut next);
            let mut last = reopened(cx, name, &stored, RESIZED);
            assert_manual(&mut last, name, SHARE * RESIZED[1], false, "second restart");
            last.resize(INSTALLED);
            assert_manual(&mut last, name, SHARE * INSTALLED[1], false, "resized back");
        }
    }
}

/// A dragged row belongs to the user: its pixels and the Edited mark outlive the restart.
#[gpui::test]
fn a_dragged_row_keeps_its_pixels_after_a_restart(cx: &mut TestAppContext) {
    for name in PRESETS {
        let mut stage = Stage::open(cx, &shipped(name), INSTALLED);
        stage.resize(RESIZED);
        stage.drag_below("ChartTabs", -70.);
        let center = stage.topology().center;
        let height = row(&center).expect("sized row");
        assert!((height - SHARE * RESIZED[1] - 70.).abs() <= 6., "{height}");
        assert_manual(&mut stage, name, height, true, "dragged");
        let stored = saved(&mut stage);
        for host in REOPENED {
            // What the same window does without a restart is the expected result.
            stage.resize(host);
            assert_manual(&mut stage, name, height, true, "dragged and resized");
            let mut next = reopened(cx, name, &stored, host);
            assert_manual(&mut next, name, height, true, "dragged and reopened");
        }
    }
}

/// Files written before the shares existed still open at their saved pixels.
#[test]
fn a_dock_file_without_shares_still_loads() {
    let docks: DockMap = serde_json::from_value(serde_json::json!({"GROUP_A": {
        "version": 8,
        "center": {"panel_name": "ChartTabs", "children": [], "info": {"panel": null}}
    }}))
    .expect("old docks.json");
    assert!(docks["GROUP_A"].shares.is_empty());
    let auto: StoredAutoDock = serde_json::from_value(serde_json::json!({
        "center": {"kind": "panel", "name": "ChartTabs"}
    }))
    .expect("old auto_dock.json");
    assert!(auto.shares.is_empty());
}

/// Write the shared Auto layout and read it back from the file.
fn saved_auto(stage: &mut Stage) -> StoredAutoDock {
    let live = stage.topology();
    let stored = StoredAutoDock {
        topology: stage.fit.preferred_topology(live),
        shares: stage.fit.shares(),
    };
    let path = temp_file("auto");
    std::fs::write(
        &path,
        auto_dock_persist::serialize(&stored).expect("serialize"),
    )
    .expect("own file");
    let read = auto_dock_persist::load_from_path(&path);
    std::fs::remove_file(&path).expect("own file");
    let AutoDockLoad::Loaded(read) = read else {
        panic!("{read:?}")
    };
    read
}

/// Install a shared layout in one window, as entering Auto and every later sync do.
fn sync_auto(stage: &mut Stage, stored: &StoredAutoDock) {
    let mut tree = stored.topology.clone();
    stage.fit.fit_shared(&mut tree, stage.host);
    let area = stage.area.clone();
    stage.visual.update(|window, app| {
        area.update(app, |dock, cx| {
            dock.apply_topology_by_name(&tree, Vec::new(), window, cx);
        });
        let _ = window.draw(app);
    });
}

/// Check the row's height and the Edited mark of an Auto window.
fn assert_auto(stage: &mut Stage, height: f32, is_edited: bool, at: &str) {
    let live = row(&stage.topology().center).expect("sized row");
    assert!(
        (live - height).abs() < 0.01,
        "{at}: {live}, expected {height}"
    );
    let id = PresetId::from(BUILTIN_FULL_AUTO);
    let state = PresetState {
        active_auto: id.clone(),
        ..Default::default()
    };
    let area = stage.area.clone();
    let dump = stage.visual.update(|window, app| {
        area.update(app, |dock, cx| {
            dock.activate_panel_by_name("Report", window, cx);
        });
        area.read(app).dump(app)
    });
    let dock = PresetCx::capture_dock(
        dump,
        Some(&stage.fit),
        stage.host,
        &state,
        "GROUP_A",
        PresetMode::Auto,
        &[],
    )
    .expect("capture");
    assert_eq!(
        edited(PresetMode::Auto, &id, dock, stage.host),
        is_edited,
        "{at}: edited"
    );
}

/// The shared Auto dock has its own file and its own first fit.
#[gpui::test]
fn the_auto_row_survives_a_restart_like_the_manual_one(cx: &mut TestAppContext) {
    let sections = factory(PresetMode::Auto, &BUILTIN_FULL_AUTO.into());
    let tree: PresetTopology = serde_json::from_value(sections["auto_dock"].clone()).expect("dock");
    for drag in [false, true] {
        // The Auto adapter publishes preferred pixels, then every window remembers the preset.
        let mut stage = Stage::open(cx, &tree, INSTALLED);
        stage.fit = DockFit::default();
        let applied = topology::pixels(tree.clone(), INSTALLED).into();
        sync_auto(&mut stage, &applied);
        stage.fit.remember_preset(&tree);
        stage.resize(RESIZED);
        let mut height = SHARE * RESIZED[1];
        assert_auto(&mut stage, height, false, "resized");
        if drag {
            stage.drag_below("Report", -70.);
            height = row(&stage.topology().center).expect("sized row");
            assert_auto(&mut stage, height, true, "dragged");
        }
        let stored = saved_auto(&mut stage);
        for host in REOPENED {
            let mut next = Stage::open(cx, &tree, host);
            next.fit = DockFit::restored(&stored.shares);
            sync_auto(&mut next, &stored);
            next.refit();
            let height = if drag { height } else { SHARE * host[1] };
            assert_auto(&mut next, height, drag, &format!("reopened in {host:?}"));
        }
    }
}

/// A window that sat in Classic while a preset was applied elsewhere must not save its old fit.
#[gpui::test]
fn a_window_entering_auto_later_keeps_the_shared_row_untouched(cx: &mut TestAppContext) {
    let sections = factory(PresetMode::Auto, &BUILTIN_FULL_AUTO.into());
    let tree: PresetTopology = serde_json::from_value(sections["auto_dock"].clone()).expect("dock");
    let mut first = Stage::open(cx, &tree, INSTALLED);
    let applied = topology::pixels(tree.clone(), INSTALLED).into();
    sync_auto(&mut first, &applied);
    first.fit.remember_preset(&tree);
    let shared = saved_auto(&mut first);

    // The second window last saw a layout applied from a taller one.
    let mut second = Stage::open(cx, &tree, RESIZED);
    second.fit = DockFit::default();
    let older = topology::pixels(tree.clone(), RESIZED).into();
    sync_auto(&mut second, &older);
    second.fit.adopt(&shared.shares);
    sync_auto(&mut second, &shared);
    assert_auto(&mut second, SHARE * RESIZED[1], false, "entered later");

    // Its own next save carries the share on.
    let stored = saved_auto(&mut second);
    let mut next = Stage::open(cx, &tree, INSTALLED);
    next.fit = DockFit::restored(&stored.shares);
    sync_auto(&mut next, &stored);
    assert_auto(&mut next, SHARE * INSTALLED[1], false, "restarted");
}

/// The Shell and the Backend cannot be built in a test, so pin where they use the shares.
#[test]
fn both_docks_seed_and_save_their_shares() {
    let init = include_str!("../../init.rs");
    let load = init.find("DockFit::restored(&s.shares)").expect("Manual");
    assert!(load < init.find("area.load(state").expect("load"));
    assert!(init.contains("b.manual_fits.insert(group.clone(), fit)"));
    let after = |source: &str, step: &str| {
        let tail = source.split_once(step).expect("step").1;
        let save = tail.find("this.save_auto_shares(cx);").expect("save");
        assert!(save < 200, "{step}");
    };
    after(init, "this.auto_fit.remember_preset(&event.0);");
    after(
        init,
        "backend.set_auto_dock_topology(topology, backend_cx);",
    );
    let workspace = include_str!("../../workspace.rs");
    assert_eq!(workspace.matches("self.save_auto_shares(cx);").count(), 2);
    let entry = workspace
        .split_once("fn apply_workspace_mode(")
        .expect("entry")
        .1;
    let adopt = entry.find("self.auto_fit.adopt(&shares)").expect("adopt");
    assert!(
        adopt
            < entry
                .find("self.fit_auto_topology(")
                .expect("first Auto fit")
    );
}
