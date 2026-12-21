//! One-time upgrade capture, before Shell can discard an incompatible Classic layout.

use crate::shell::workspace::topology::default_auto_workspace_topology;
use moon_core::config::presets::sections::lite::LiteSectionPayload;
use moon_core::config::presets::{LoadResult, PresetMode, PresetState, Sections, init_state};
use moon_core::config::{DetectViewFile, ProfileAge, WindowLayout, lite};
use moon_ui::{DockTopologyByName, DockTopologyNode};
use serde_json::json;

use super::{
    sections::{chart_tabs, chart_view, columns},
    topology,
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
    let existing = match loaded {
        LoadResult::Unreadable => return (PresetState::default(), false, false),
        LoadResult::Loaded(mut state) => {
            if let Some(saved) = state.applied_auto {
                state.skip_auto_capture |= auto.map(topology::auto_fingerprint) != Some(saved);
            }
            for (group, entry) in &mut state.groups {
                if let Some(saved) = entry.applied_manual
                    && !entry.skip_manual_capture
                {
                    entry.skip_manual_capture =
                        docks.get(group).map(|d| topology::fingerprint(&d.dock)) != Some(saved);
                }
            }
            if groups.iter().all(|g| state.groups.contains_key(g)) {
                return (*state, false, true);
            }
            Some(*state)
        }
        LoadResult::Absent => None,
    };
    let extent = |group: &str| {
        layout
            .groups
            .get(group)
            .filter(|g| g.w > 0 && g.h > 0)
            .map(|g| [g.w as f32, g.h as f32])
            .unwrap_or([1280., 720.])
    };
    let shared = std::cell::OnceCell::new();
    let mut personal_tabs = Vec::new();
    let mut state = init_state(existing, age, groups, |group, mode| {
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
                    .map(|d| topology::raw(d, extent(group)))
                    .unwrap_or_else(|| topology::capture(&default_classic(), extent(group)));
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
                if shared.set(()).is_ok() {
                    let dock = auto
                        .cloned()
                        .unwrap_or_else(default_auto_workspace_topology);
                    sections.insert(
                        "auto_dock".into(),
                        json!(topology::capture(&dock, extent(group))),
                    );
                }
            }
        }
        sections
    });
    for (group, name) in personal_tabs {
        state.group_mut(&group).personal_auto_tab = Some(name);
    }
    (state, true, true)
}

/// Mirror the Shell's initial split and derive home tabs from the same registry.
pub(super) fn default_classic() -> DockTopologyByName {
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
    DockTopologyByName {
        center: split(false, vec![top, home]),
        left: None,
        right: None,
        bottom: None,
    }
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
pub(crate) fn seed_charts(
    state: &mut PresetState,
    layout: &WindowLayout,
    specs: &[crate::persistence::chart_persist::ChartTabSpec],
) -> bool {
    let mut changed = false;
    for (group, baselines) in &mut state.baselines {
        for (id, sections) in baselines {
            if sections.contains_key("chart_tabs") && sections.contains_key("chart_view") {
                continue;
            }
            for (key, value) in [
                ("chart_tabs", json!(chart_tabs::saved(group, specs))),
                ("chart_view", json!(chart_view::saved(group, layout, specs))),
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

/// A group created after startup still gets an immutable personal baseline before dock repair.
pub(in crate::shell) fn migrate_group(b: &mut crate::Backend, group: &str) {
    let loaded = LoadResult::Loaded(Box::new(std::mem::take(&mut b.presets)));
    let (mut state, _, _) = boot_state(
        loaded,
        ProfileAge::Established,
        &[group.to_owned()],
        &b.layout,
        &b.dock_states,
        b.auto_dock_topology.as_ref(),
        &b.detects_view,
    );
    seed_charts(&mut state, &b.layout, &b.chart_specs);
    b.layout_dirty |= seed_policies(&state, &mut b.layout);
    b.presets = state;
    // Serialize against older in-flight selections before making the migration durable.
    if b.persist_allowed {
        let pending = b.persistence.borrow().has_pending_presets();
        if pending {
            let ack = b.persistence.borrow_mut().finish_pending();
            if let Some(ack) = ack {
                crate::startup::apply_persistence_ack(b, ack);
            }
        }
        b.presets_dirty = !b.presets.save();
    }
}
