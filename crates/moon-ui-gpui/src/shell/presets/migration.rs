//! One-time upgrade capture, before Shell can discard an incompatible Classic layout.

use crate::shell::workspace::topology::default_auto_workspace_topology;
use moon_core::config::presets::sections::{chart_view::ChartViews, lite::LiteSectionPayload};
use moon_core::config::presets::state::DockBasis;
use moon_core::config::presets::{LoadResult, PresetMode, PresetState, Sections, init_state};
use moon_core::config::presets::{MINE_AUTO, MINE_MANUAL, PresetTopology};
use moon_core::config::{DetectViewFile, ProfileAge, WindowLayout, lite};
use moon_ui::{DockTopologyByName, DockTopologyNode};
use serde_json::json;

use super::{
    sections::{auto_dock, chart_tabs, chart_view, columns},
    slots, topology,
};
use crate::persistence::dock_persist::DockMap;

/// Return the state, whether it needs its initial write, and whether writes are permitted.
pub(crate) fn boot_state(
    loaded: LoadResult,
    age: ProfileAge,
    groups: &[String],
    layout: &WindowLayout,
    docks: &DockMap,
    auto: Option<&DockTopologyByName>,
    detects: &DetectViewFile,
) -> (PresetState, bool, bool) {
    match loaded {
        LoadResult::Unreadable => return (PresetState::default(), false, false),
        LoadResult::Loaded(mut state) => {
            if let Some(saved) = state.applied_auto {
                state.skip_auto_capture |= auto.map(topology::auto_fingerprint) != Some(saved);
            }
            let mut changed = false;
            for (group, entry) in &mut state.groups {
                // The embedded catalogue is the authority for shipped selections.
                // User presets load later and personal snapshots live in the journal.
                if entry.active_manual.0.starts_with("builtin.")
                    && crate::presets::builtin::find(PresetMode::Manual, &entry.active_manual)
                        .is_none()
                {
                    entry.active_manual =
                        moon_core::config::presets::mode_default(PresetMode::Manual);
                    entry.pending_manual_apply = true;
                    changed = true;
                }
                if let Some(saved) = entry.applied_manual
                    && !entry.skip_manual_capture
                {
                    entry.skip_manual_capture =
                        docks.get(group).map(|d| topology::fingerprint(&d.dock)) != Some(saved);
                }
            }
            // A group missing from the journal is newer than it, whatever the profile's age.
            // It owns a fresh Manual layout and must not reapply or replace the Auto
            // selection shared by existing windows.
            for group in groups {
                if !state.groups.contains_key(group) {
                    let entry = state.group_mut(group);
                    entry.active_manual =
                        moon_core::config::presets::mode_default(PresetMode::Manual);
                    entry.pending_manual_apply = true;
                    changed = true;
                }
            }
            changed |= seed_origins(&mut state, groups, layout);
            return (*state, changed, true);
        }
        LoadResult::Absent => {}
    }
    let fresh = age == ProfileAge::FirstRun;
    // A window switched off during the upgrade is as old as the open ones.
    let mut groups = groups.to_vec();
    if !fresh {
        let mut closed: Vec<_> = docks.keys().filter(|g| !groups.contains(g)).collect();
        closed.sort();
        let closed: Vec<_> = closed.into_iter().cloned().collect();
        groups.extend(closed);
    }
    let mut auto_basis = None;
    let mut manual_bases = Vec::new();
    let mut personal_tabs = Vec::new();
    let mut state = init_state(None, age, &groups, |group, mode| {
        let window = window_size(layout, group);
        let dock = docks
            .get(group)
            .map(|s| &s.dock)
            .filter(|d| d.version.is_some() || !d.center.panel_name.is_empty());
        let mut sections = Sections::from([
            ("mode".into(), json!(mode)),
            (
                "lite".into(),
                json!(LiteSectionPayload {
                    cfg: lite::resolve(layout.lite_for(group)),
                    silence_hidden_hotkeys: migration_policy(layout, group),
                }),
            ),
            ("detects".into(), json!(detects.group(group))),
            (
                "columns".into(),
                json!(columns::saved(layout, group, docks.get(group))),
            ),
        ]);
        match mode {
            PresetMode::Manual => {
                let tree = dock
                    .map(topology::raw_pixels)
                    .unwrap_or_else(default_classic);
                let (tree, basis) = topology::personal(tree, window);
                manual_bases.push((group.to_owned(), basis));
                sections.insert("manual_dock".into(), json!(tree));
            }
            PresetMode::Auto => {
                let name = crate::shell::workspace::resolved_auto_workspace_tab(
                    layout
                        .auto_workspace_tab_by_group
                        .get(group)
                        .map(String::as_str),
                );
                personal_tabs.push((group.to_owned(), name.to_owned()));
                if auto_basis.is_none() {
                    let dock = auto
                        .cloned()
                        .unwrap_or_else(default_auto_workspace_topology);
                    let (tree, basis) = topology::personal(topology::named_pixels(&dock), window);
                    auto_basis = Some(DockBasis::Window(basis));
                    let mut tree = json!(tree);
                    auto_dock::capture_rail(&mut tree, layout.auto_workspace_rail_width());
                    sections.insert("auto_dock".into(), tree);
                }
            }
        }
        sections
    });
    // A surviving shared dock must not bypass the first Auto selection when
    // the first opened group starts in Manual.
    if fresh {
        state.pending_auto_apply = true;
    }
    for (group, name) in personal_tabs {
        state.group_mut(&group).personal_auto_tab = Some(name);
    }
    for (group, basis) in manual_bases {
        state.group_mut(&group).manual_basis = DockBasis::Window(basis);
    }
    if let Some(basis) = auto_basis {
        state.auto_basis = basis;
    }
    seed_origins(&mut state, &groups, layout);
    (state, true, true)
}

/// Rebuild the last Classic departure for a closed window or one now running AUTO.
/// The panel settings live in the journal even when the last dock dump has no local changes.
pub(in crate::shell) fn stored_manual(
    b: &crate::Backend,
    state: &PresetState,
    group: &str,
    target: &moon_core::config::presets::PresetId,
) -> Option<(Sections, bool)> {
    let entry = state.groups.get(group)?;
    if entry.pending_manual_apply {
        return None;
    }
    let mode = PresetMode::Manual;
    let mut captured = Sections::new();
    if let Some(rows) = &entry.live_manual.bars {
        captured.insert("bars".into(), json!(rows));
    }
    if !entry.live_manual.blocks.is_empty() || entry.live_manual.engine.is_some() {
        captured.insert("blocks".into(), json!(&entry.live_manual.blocks));
    }
    let Some(dump) = b.dock_states.get(group).map(|d| &d.dock).filter(|d| {
        !entry.skip_manual_capture && (d.version.is_some() || !d.center.panel_name.is_empty())
    }) else {
        if captured.is_empty() {
            return None;
        }
        let edited = state.edited_after_capture(
            group,
            target,
            |id| super::factory(mode, id),
            captured.clone(),
            |_, _| {},
        );
        return Some((captured, edited));
    };
    let pixels = topology::raw_pixels(dump);
    let detached = super::detached_names(
        group,
        &pixels.panel_names(),
        &b.detached,
        b.detached_panel_windows.keys(),
    );
    let (_, basis) = topology::personal(pixels, window_size(&b.layout, group));
    let extent = basis.map(|v| v as f32);
    let value = super::PresetCx::capture_dock(
        dump.clone(),
        b.manual_fits.get(group),
        extent,
        state,
        group,
        mode,
        &detached,
    )?;
    captured.insert("manual_dock".into(), value);
    let edited = state.edited_after_capture(
        group,
        target,
        |id| super::factory(mode, id),
        captured.clone(),
        |key, value| {
            if key == "manual_dock" {
                topology::effective(value, extent, &detached, false);
            }
        },
    );
    Some((captured, edited))
}

/// Keep the migration rectangle even if the user resizes before opening the picker.
fn window_size(layout: &WindowLayout, group: &str) -> [u32; 2] {
    layout
        .groups
        .get(group)
        .filter(|g| g.w > 0 && g.h > 0)
        .map(|g| [g.w, g.h])
        .unwrap_or([1280, 720])
}

/// Older journals used the first migrating window for the shared Auto dock.
fn seed_origins(state: &mut PresetState, groups: &[String], layout: &WindowLayout) -> bool {
    let mut changed = false;
    for group in groups {
        if !state.baselines.contains_key(group) {
            continue;
        }
        let basis = DockBasis::Window(window_size(layout, group));
        if state.auto_basis == DockBasis::Legacy {
            state.auto_basis = basis;
            changed = true;
        }
        let entry = state.group_mut(group);
        if entry.manual_basis == DockBasis::Legacy {
            entry.manual_basis = basis;
            changed = true;
        }
        if entry.inherited_lite.is_none() {
            entry.inherited_lite = Some(!layout.lite_by_group.contains_key(group));
            changed = true;
        }
    }
    changed
}

/// Re-express only migration data in host coordinates, never a later drag or tab change.
pub(super) fn measure_personal(
    state: &mut PresetState,
    group: &str,
    mode: PresetMode,
    extent: topology::Extent,
) -> bool {
    let Some(entry) = state.groups.get_mut(group) else {
        return false;
    };
    let (basis, baseline, memory, key) = match mode {
        PresetMode::Manual => (
            &mut entry.manual_basis,
            state
                .baselines
                .get_mut(group)
                .and_then(|b| b.get_mut(&MINE_MANUAL.into())),
            entry.memory.get_mut(&MINE_MANUAL.into()),
            "manual_dock",
        ),
        PresetMode::Auto => (
            &mut state.auto_basis,
            state.auto_baselines.get_mut(&MINE_AUTO.into()),
            state.auto_memory.get_mut(&MINE_AUTO.into()),
            "auto_dock",
        ),
    };
    let DockBasis::Window(window) = *basis else {
        return false;
    };
    let Some(value) = baseline.and_then(|sections| sections.get_mut(key)) else {
        return false;
    };
    let Some(measured) = topology::remeasure(value, window.map(|px| px as f32), extent) else {
        return false;
    };
    if let Some(copy) = memory.and_then(|sections| sections.get_mut(key))
        && copy == value
    {
        *copy = measured.clone();
    }
    *value = measured;
    *basis = DockBasis::Host;
    true
}

/// Mirror the Shell's initial split and derive home tabs from the same registry, in pixels.
pub(super) fn default_classic() -> PresetTopology {
    let split = |horizontal, items| DockTopologyNode::Split {
        horizontal,
        items,
        sizes: vec![None, Some(crate::shell::docks::CLASSIC_PANEL_EXTENT)],
    };
    let top = split(
        true,
        vec![
            DockTopologyNode::Panel {
                name: "ChartTabs".into(),
            },
            DockTopologyNode::Panel {
                name: "Detects".into(),
            },
        ],
    );
    let home = DockTopologyNode::Tabs {
        names: crate::panels::registry::home_ordered_names()
            .iter()
            .map(|name| name.to_string())
            .collect(),
    };
    let mut tree = topology::named_pixels(&DockTopologyByName {
        center: split(false, vec![top, home]),
        left: None,
        right: None,
        bottom: None,
    });
    // The Shell opens that strip on its first tab.
    if let Some(name) = crate::panels::registry::home_ordered_names().first() {
        tree.select_tab(name);
    }
    tree
}

/// Preserve explicit choices and infer the old policy only for a newly migrated group.
fn migration_policy(layout: &WindowLayout, group: &str) -> bool {
    layout
        .lite_silence_by_group
        .get(group)
        .copied()
        .unwrap_or_else(|| layout.lite_for(group).is_some_and(|cfg| cfg.on))
}

/// Make the active personal view agree with the captured policy on its very first toggle.
pub(crate) fn seed_policies(state: &PresetState, layout: &mut WindowLayout) -> bool {
    let mut changed = false;
    for group in state.baselines.keys() {
        if !layout.lite_silence_by_group.contains_key(group) {
            let policy = migration_policy(layout, group);
            layout.lite_silence_by_group.insert(group.clone(), policy);
            changed = true;
        }
    }
    changed
}

/// Complete both personal baselines before any new chart can replace the original
/// specs. Existing captures and later edits remain untouched across upgrades.
/// Tabs beside Main each keep settings of their own, which one value per kind cannot hold.
/// "Mine" therefore describes Main alone, as every ready preset does.
pub(crate) fn seed_charts(
    state: &mut PresetState,
    layout: &WindowLayout,
    specs: &[crate::persistence::chart_persist::ChartTabSpec],
) -> bool {
    let mut changed = false;
    for (group, baselines) in &mut state.baselines {
        let view = ChartViews {
            add_to: None,
            compare: None,
            ..chart_view::saved(group, layout, specs)
        };
        for (id, sections) in baselines {
            if sections.contains_key("chart_tabs") && sections.contains_key("chart_view") {
                continue;
            }
            for (key, value) in [
                ("chart_tabs", json!(chart_tabs::saved(group, specs))),
                ("chart_view", json!(view)),
            ] {
                if !sections.contains_key(key) {
                    sections.insert(key.into(), value.clone());
                    if let Some(memory) = state
                        .groups
                        .get_mut(group)
                        .and_then(|g| g.memory.get_mut(id))
                    {
                        memory.entry(key.into()).or_insert(value);
                    }
                    changed = true;
                }
            }
        }
    }
    changed
}

/// Give the panels that stood in their own windows at the upgrade a place in "Mine", whose
/// snapshot was taken from the dock alone. Every older dock held all the home tabs, so one the
/// snapshot lacks can only have been detached. Panels are returned in reverse, each to the
/// neighbours it was taken from.
pub(crate) fn seed_detached(
    state: &mut PresetState,
    layout: &WindowLayout,
    detached: &[crate::window::detached::DetachedSpec],
) -> bool {
    let id = MINE_MANUAL.into();
    let mut changed = false;
    for spec in detached.iter().rev() {
        if !crate::panels::registry::home_ordered_names()
            .contains(&crate::persistence::panel_meta::base(&spec.panel))
        {
            continue;
        }
        let Some(baseline) = state
            .baselines
            .get_mut(&spec.group)
            .and_then(|items| items.get_mut(&id))
        else {
            continue;
        };
        let memory = state
            .groups
            .get_mut(&spec.group)
            .and_then(|group| group.memory.get_mut(&id));
        // The snapshot decides: a panel it holds was taken out of "Mine" by the user.
        for sections in std::iter::once(baseline).chain(memory) {
            let Some(value) = sections.get_mut("manual_dock") else {
                continue;
            };
            let Ok(mut tree) = serde_json::from_value::<PresetTopology>(value.clone()) else {
                break;
            };
            if tree.panel_names().contains(&spec.panel) {
                break;
            }
            slots::from_layout(&mut tree, &spec.group, &spec.panel, layout);
            *value = json!(tree);
            changed = true;
        }
    }
    changed
}

/// A late group must not retire another group's recovery bit before its live files are saved.
pub(in crate::shell) fn migrate_group(b: &mut crate::Backend, group: &str) {
    let loaded = LoadResult::Loaded(Box::new(std::mem::take(&mut b.presets)));
    let (mut state, _, _) = boot_state(
        loaded,
        ProfileAge::FirstRun,
        &[group.to_owned()],
        &b.layout,
        &b.dock_states,
        b.auto_dock_topology(),
        &b.detects_view,
    );
    seed_charts(&mut state, &b.layout, &b.chart_specs);
    b.layout_dirty |= seed_policies(&state, &mut b.layout);
    state.invalidate_rows();
    b.presets = state;
    // Serialize against older in-flight selections before making the migration durable.
    if b.persistence.borrow().committing() {
        b.presets_dirty = true;
    } else if b.persist_allowed {
        let pending = b.persistence.borrow().has_pending_presets();
        if pending {
            let ack = b.persistence.borrow_mut().finish_pending();
            if let Some(ack) = ack {
                crate::startup::apply_persistence_ack(b, ack);
            }
        }
        // Only the serial writer may settle a failed commit left by another window.
        b.presets_dirty = b.preset_switch_pending
            || b.preset_windows.files_dirty
            || crate::persistence::preset_commit::unresolved()
            || !b.presets.save();
    }
}
