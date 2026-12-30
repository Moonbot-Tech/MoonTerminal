//! Prepare a complete, replayable choice without mutating any of the live authorities.

use std::{collections::BTreeMap, sync::Arc};

use anyhow::{Context as _, Result, ensure};
use gpui::{Context, Window};
use moon_core::config::{
    ChartBucket, WorkspaceMode,
    presets::{
        DockId, Preset, PresetId, PresetMode, PresetName, PresetState, PresetTopology, Sections,
        WindowsSection, codec,
        drafts::KeptDraft,
        edit::Changes,
        parse_local_preset,
        sections::{
            blocks::{BlockSettings, BlocksSection},
            chart_tabs::TabKind,
            look::LookSection,
        },
        to_json,
    },
};

use super::{Shell, capture};
use crate::{
    Backend,
    chart_tabs::{blocks::numbered, hosts::SetNumbers},
    persistence::{
        chart_persist::ChartTabSpec,
        preset_commit::{Commit, Desktop, ManualPeer},
    },
    shell::presets::{factory, other_auto_groups, stored_manual},
};

/// A plain picker copy adopts the current live dock. A saved edit installs its changed sections.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Effect {
    Adopt,
    Apply,
    Navigate,
    Close,
}

/// Frozen for just one write. A subsequent attempt captures current windows and chart lists.
pub(super) struct Plan {
    pub(super) commit: Arc<Commit>,
    pub(super) id: PresetId,
    pub(super) effect: Effect,
    /// Only Done on a map edit may reposition an existing terminal.
    pub(super) place_owner: bool,
    /// Compare live window controls against submission, before splitting shared visibility.
    peer_sections: BTreeMap<String, Sections>,
    /// Only a new click may replace the editor's choice in the initiating legacy window.
    legacy_owner_tabs: Option<Vec<String>>,
}

/// Read each live strip before the shared layout replaces it. Only a closed peer
/// has to rely on the single top tab stored by a legacy AUTO layout.
fn legacy_tabs(
    b: &Backend,
    group: &str,
    names: &[String],
    cx: &gpui::App,
    current: Option<&Shell>,
) -> Vec<String> {
    use moon_core::config::presets::PresetNode;

    /// An independent split can hold another tab strip at any depth.
    fn collect(node: &PresetNode, shown: &mut Vec<String>) {
        match node {
            PresetNode::Tabs {
                active: Some(name), ..
            } => shown.push(name.clone()),
            PresetNode::Split { children, .. } => {
                for (child, _) in children {
                    collect(child, shown);
                }
            }
            _ => {}
        }
    }

    // Any AUTO window can finish a postponed installation, including this peer.
    // Never lease the current window or its Shell a second time.
    let tree = if let Some(shell) = current.filter(|shell| shell.group == group) {
        Some(shell.preset_pixels(cx).0)
    } else {
        b.group_windows
            .get(group)
            .and_then(|handle| handle.read(cx).ok())
            .and_then(|root| root.view().clone().downcast::<Shell>().ok())
            .map(|peer| peer.read(cx).preset_pixels(cx).0)
    };
    let mut shown = Vec::new();
    if let Some(tree) = tree {
        collect(&tree.center, &mut shown);
        for (node, _) in [&tree.left, &tree.right, &tree.bottom]
            .into_iter()
            .flatten()
        {
            collect(node, &mut shown);
        }
    } else if let Some(name) = b.auto_workspace_tab(group) {
        shown.push(name.to_owned());
    }
    shown.retain(|name| names.contains(name));
    shown
}

/// Keep unedited overrides and migrate the peer's legacy selections before staging.
fn clear_local(changes: &Changes, sections: &mut Sections, legacy: Vec<String>) -> Result<()> {
    if let Some(value) = sections.get_mut("blocks") {
        let mut blocks: BlocksSection = serde_json::from_value(value.clone())?;
        if blocks.shown.is_empty() {
            blocks.shown = legacy;
        }
        changes.clear_local(&mut blocks);
        *value = serde_json::json!(blocks);
    }
    Ok(())
}

/// Only a panel still at its former shared address follows the owner to another window.
fn moved_sources(
    start: &Sections,
    shared: Option<&WindowsSection>,
) -> Result<BTreeMap<String, DockId>> {
    /// Disabled windows reserve their addresses just like visible ones.
    fn addresses(set: &WindowsSection) -> BTreeMap<String, DockId> {
        moon_core::config::presets::sections::windows::docks(None, Some(set))
            .flat_map(|d| {
                d.tree
                    .panel_names()
                    .into_iter()
                    .map(move |name| (name, d.id))
            })
            .collect()
    }
    let (Some(next), Some(value)) = (shared, start.get("auto_windows").filter(|v| !v.is_null()))
    else {
        return Ok(BTreeMap::new());
    };
    let destinations = addresses(next);
    let mut previous = addresses(&serde_json::from_value(value.clone())?);
    previous.retain(|name, from| destinations.get(name).is_some_and(|to| to != from));
    Ok(previous)
}

/// Apply shared moves in both directions. Preserve each peer's window geometry,
/// disabled state and any local panel not involved in the shared change.
fn reconcile_peer_windows(
    local: &mut Sections,
    main: &[String],
    shared: Option<&WindowsSection>,
    moved: &BTreeMap<String, DockId>,
) -> Result<()> {
    let Some(value) = local.get_mut("windows").filter(|v| !v.is_null()) else {
        return Ok(());
    };
    let mut set: moon_core::config::presets::WindowsSection =
        serde_json::from_value(value.clone())?;
    for window in &mut set.windows {
        let here = DockId::Window(window.id);
        window.dock.retain_panels(|name| {
            !main.iter().any(|panel| panel == name) && moved.get(name) != Some(&here)
        });
    }
    let held = set.panel_names().collect::<Vec<_>>();
    for source in shared.into_iter().flat_map(|s| &s.windows) {
        let missing = source
            .dock
            .panel_names()
            .into_iter()
            .filter(|name| !held.contains(name) && !main.contains(name))
            .collect::<Vec<_>>();
        if missing.is_empty() {
            continue;
        }
        if let Some(dest) = set.windows.iter_mut().find(|w| w.id == source.id) {
            let present = dest.dock.panel_names();
            let mut merged = source.dock.clone();
            merged.retain_panels(|name| present.iter().chain(&missing).any(|n| n == name));
            dest.dock = crate::shell::presets::slots::keep(
                std::mem::take(&mut dest.dock),
                merged,
                &missing,
                [dest.rect.w as f32, dest.rect.h as f32],
            );
        } else {
            let mut added = source.clone();
            added
                .dock
                .retain_panels(|name| missing.iter().any(|n| n == name));
            set.windows.push(added);
        }
    }
    *value = serde_json::to_value(set)?;
    Ok(())
}

/// A new empty scene has no outgoing panel membership, even before its first accepted drop.
fn empty(item: &KeptDraft) -> bool {
    let key = match item.preset().mode {
        PresetMode::Manual => "manual_dock",
        PresetMode::Auto => "auto_dock",
    };
    item.previous.is_some()
        && item
            .preset()
            .sections
            .get(key)
            .and_then(|v| serde_json::from_value::<PresetTopology>(v.clone()).ok())
            .is_some_and(|tree| tree.panel_names().is_empty())
}

/// A provisional capture gave native charts new panel names. They have no matching
/// entry in the still-live dock. Restore those defaults before applying explicit edits.
fn preserve_capture(item: &KeptDraft, merged: &mut Sections) -> Result<()> {
    if item.captured.is_empty() {
        return Ok(());
    }
    let start = item.record.draft.start();
    let mode = item.preset().mode;
    let Some(windows) = moon_core::config::presets::sections::windows::effective(start, mode)
        .map_err(anyhow::Error::msg)?
    else {
        return Ok(());
    };
    let key = if mode == PresetMode::Auto {
        "auto_blocks"
    } else {
        "blocks"
    };
    let Some(saved) = start.get(key) else {
        return Ok(());
    };
    let mut saved: BlocksSection = serde_json::from_value(saved.clone())?;
    let mut blocks: BlocksSection = merged
        .get(key)
        .cloned()
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    for window in windows
        .windows
        .iter()
        .filter(|w| item.captured.contains_key(&w.id))
    {
        for name in window.dock.panel_names() {
            if let Some(entry) = saved.entries.remove(&name) {
                blocks.entries.entry(name).or_insert(entry);
            }
        }
    }
    merged.insert(key.into(), serde_json::to_value(blocks)?);
    Ok(())
}

/// A peer can acquire the proposed address during the edit. Reassign only the new
/// tab in the staged definition and write all its coin lists to the same address.
fn copies(
    b: &Backend,
    item: &KeptDraft,
    changes: &Changes,
    groups: &[String],
    merged: &mut Sections,
) -> Result<Option<Vec<ChartTabSpec>>> {
    if changes.copy_sets.is_empty() {
        return Ok(None);
    }
    let mut numbers = SetNumbers::for_editor(b, Some(item));
    let collisions: Vec<_> = changes
        .copy_sets
        .iter()
        .map(|(_, to)| numbers.taken(*to))
        .collect();
    let key = if item.preset().mode == PresetMode::Auto {
        "auto_blocks"
    } else {
        "blocks"
    };
    let mut blocks: BlocksSection =
        serde_json::from_value(merged.get(key).context("missing copied block")?.clone())?;
    let mut list = b.chart_specs.clone();
    for (&(from, proposed), occupied) in changes.copy_sets.iter().zip(collisions) {
        let (host, tab) = item
            .record
            .draft
            .view()
            .blocks
            .entries
            .iter()
            .find_map(|(host, entry)| {
                let BlockSettings::Chart(chart) = entry.settings.as_ref()? else {
                    return None;
                };
                let (tab, _) =
                    numbered(chart).find(|(t, n)| t.kind == TabKind::Custom && *n == proposed)?;
                Some((host, &tab.id))
            })
            .context("copied tab has no host")?;
        let to = if occupied {
            let fresh = numbers
                .issue(item.record.draft.declared_sets())
                .context("no free comparison number")?;
            let Some(BlockSettings::Chart(chart)) = blocks
                .entries
                .get_mut(host)
                .and_then(|entry| entry.settings.as_mut())
            else {
                anyhow::bail!("missing copied chart");
            };
            let saved = chart
                .tabs
                .iter_mut()
                .find(|t| t.id == *tab && t.kind == TabKind::Custom)
                .context("missing copied tab")?;
            saved.set = Some(fresh);
            fresh
        } else {
            proposed
        };
        for group in groups {
            let Some(source) = b
                .chart_specs
                .iter()
                .find(|s| s.group == *group && s.num == from && s.custom_coins.is_some())
            else {
                // A missing set has a declaration but no coins on this machine.
                continue;
            };
            let mut spec = ChartTabSpec::new(group.clone(), to, ChartBucket::Shared);
            spec.host.clone_from(host);
            spec.tab.clone_from(tab);
            spec.custom_coins.clone_from(&source.custom_coins);
            spec.compare_anchor.clone_from(&source.compare_anchor);
            spec.compare_orderbook_only = source.compare_orderbook_only;
            list.push(spec);
        }
    }
    merged.insert(key.into(), serde_json::json!(blocks));
    Ok((list.len() != b.chart_specs.len()).then_some(list))
}

/// Capture the last manual movement even if the general autosave has not observed it yet.
fn manual_peers(
    shell: &Shell,
    state: &mut PresetState,
    target: &PresetId,
    watched: &mut BTreeMap<String, ManualPeer>,
    cx: &mut Context<Shell>,
) -> Vec<String> {
    let mode = PresetMode::Manual;
    let peers = state
        .groups
        .iter()
        .filter(|(g, entry)| **g != shell.group && entry.active_manual == *target)
        .map(|(g, _)| g.clone())
        .collect::<Vec<_>>();
    let mut follow = Vec::new();
    for group in peers {
        let b = shell.backend.read(cx);
        if state.pending_first_apply.contains(&group) {
            continue;
        }
        let handle = b
            .group_windows
            .get(&group)
            .copied()
            .filter(|_| b.workspace_mode(&group) == WorkspaceMode::Classic);
        let captured = if let Some(handle) = handle {
            let live = handle
                .update(cx, |root, w, app| {
                    let view = root.view().clone().downcast::<Shell>().ok()?;
                    view.update(app, |peer, c| {
                        let captured = capture::live(peer, mode, w, c).ok()?;
                        let edited = peer.picker_edited(&captured, target, w, c);
                        Some((captured, edited))
                    })
                })
                .ok()
                .flatten();
            let Some(live) = live else { continue };
            Some(live)
        } else {
            stored_manual(b, state, &group, target)
        };
        let edited = if let Some((captured, edited)) = captured {
            if edited {
                state.remember(&group, target, captured);
            }
            edited
        } else {
            state.is_edited(&group, target, |id| factory(mode, id))
        };
        watched.insert(
            group.clone(),
            ManualPeer::capture(shell.backend.read(cx), &group, !edited),
        );
        if !edited {
            follow.push(group);
        }
    }
    follow
}

/// The stored selection has to be replayable even if the process exits before the first frame.
fn pending(state: &mut PresetState, group: &str, mode: PresetMode) {
    match mode {
        PresetMode::Manual => state.group_mut(group).pending_manual_apply = true,
        PresetMode::Auto => state.pending_auto_apply = true,
    }
}

/// A pending choice restarts from the exact live desktop behind it. The first legacy identities
/// must reach this journal before the UI can retire a panel or chart window.
fn snapshot_desktop(
    b: &Backend,
    journal: &mut PresetState,
    group: &str,
    mode: PresetMode,
    charts: &mut Option<Vec<ChartTabSpec>>,
    cx: &gpui::App,
) -> Result<Option<Desktop>> {
    use crate::shell::presets::windows;
    if !b.preset_windows.files_dirty
        && !Desktop::managed(&b.presets)
        && windows::effective(journal, group, mode).is_none()
    {
        return Ok(None);
    }
    windows::retain_desktop(b, journal, cx)?;
    charts.get_or_insert_with(|| b.chart_specs.clone());
    Ok(Some(Desktop::capture(b)))
}

/// Install precisely the representation a fresh catalogue load will admit.
fn put(state: &mut PresetState, preset: &Preset) -> Result<()> {
    let parsed = parse_local_preset(&to_json(preset))?;
    state.user_formats.remove(&parsed.id.0);
    if let Some(old) = state.users.iter_mut().find(|p| p.id == parsed.id) {
        *old = parsed;
    } else {
        state.users.push(parsed);
    }
    state.invalidate_rows();
    Ok(())
}

/// Save As in the picker and a new identity in the editor both adopt the owner's
/// complete definition. Existing AUTO peers carry their own controls to the new id.
fn prepare_choice(
    shell: &mut Shell,
    journal: &mut PresetState,
    mode: PresetMode,
    definition: Option<&Preset>,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Result<BTreeMap<String, Sections>> {
    let mut peers = BTreeMap::new();
    let new = definition.filter(|p| !journal.users.iter().any(|old| old.id == p.id));
    if let Some(preset) = definition {
        put(journal, preset)?;
    }
    if mode == PresetMode::Auto {
        let leaving = journal.active_auto.clone();
        let b = shell.backend.read(cx);
        let others = other_auto_groups(journal, &shell.group, |g| b.workspace_mode(g));
        let mut ctx = shell.unmeasured_lease(mode, window, cx);
        for group in others {
            if journal.pending_first_apply.contains(&group) {
                continue;
            }
            let local = ctx.capture_auto_group(&group);
            if let Some(copy) = new {
                journal.remember(&group, &copy.id, local.clone());
            }
            journal.remember(&group, &leaving, local.clone());
            peers.insert(group, local);
        }
    }
    Ok(peers)
}

impl Plan {
    /// The non-editor Save As keeps the original live projection and independent sibling controls.
    pub(super) fn picker(
        shell: &mut Shell,
        mut preset: Preset,
        window: &mut Window,
        cx: &mut Context<Shell>,
    ) -> Result<Self> {
        let mode = preset.mode;
        let group = shell.group.clone();
        shell
            .backend
            .update(cx, crate::shell::presets::windows::flush_moves);
        let b = shell.backend.read(cx);
        let base = Arc::new(b.presets.clone());
        let mut journal = (*base).clone();
        let id = preset.id.clone();
        let departing = preset.sections.clone();
        let takes_windows = crate::shell::presets::windows::take_open(
            b,
            &group,
            mode,
            &mut preset.sections,
            window,
            cx,
        )?;
        let peer_sections = prepare_choice(shell, &mut journal, mode, Some(&preset), window, cx)?;
        journal.switch_plan(&group, mode, &id, departing, |_| Sections::new());
        pending(&mut journal, &group, mode);
        let b = shell.backend.read(cx);
        let mut charts = None;
        let desktop = snapshot_desktop(b, &mut journal, &group, mode, &mut charts, cx)?;
        let commit = Arc::new(Commit {
            base,
            group,
            mode,
            manual_peers: BTreeMap::new(),
            journal,
            definition: Some(preset),
            expected: None,
            charts,
            desktop,
            first_copy: b.chart_specs.len(),
            completed: None,
        });
        Ok(Self {
            commit,
            id,
            effect: if takes_windows {
                Effect::Apply
            } else {
                Effect::Adopt
            },
            peer_sections,
            legacy_owner_tabs: None,
            place_owner: false,
        })
    }

    /// Keep a ready edit in memory. An own edit replaces its definition and drops the old overrides.
    pub(super) fn editor(
        shell: &mut Shell,
        item: KeptDraft,
        changes: Changes,
        name: String,
        copy: Option<Preset>,
        window: &mut Window,
        cx: &mut Context<Shell>,
    ) -> Result<Self> {
        let group = shell.group.clone();
        let original = item.preset();
        let mode = original.mode;
        shell
            .backend
            .update(cx, crate::shell::presets::windows::flush_moves);
        let base = Arc::new(shell.backend.read(cx).presets.clone());
        let mut journal = (*base).clone();
        let mut watched = BTreeMap::new();
        let mut peer_sections = BTreeMap::new();
        let mut legacy_owner_tabs = None;
        let as_copy = copy.is_some();
        ensure!(
            capture::valid(&journal, &item),
            "definition changed during edit"
        );
        if item.record.draft.library_changed() {
            journal.library = item.record.draft.library(&base.library)?.into();
            journal.refresh_removed_blocks();
        }
        let leaving = journal.active(&group, mode);
        let mut effect = Effect::Apply;
        let own = matches!(original.name, PresetName::Text(_));
        let renamed = own && original.name != PresetName::Text(name.clone());
        let is_new = item.previous.is_some();
        let different = is_new || as_copy || leaving != original.id;
        let unchanged = changes.changed.is_empty() && changes.removed.is_empty();
        let mut expected = None;
        let mut definition = None;
        let mut charts = None;
        let mut id = original.id.clone();
        journal.drafts.take_in(&id, mode, &group);
        journal.drafts.open.remove(&group);
        if !different && unchanged && !renamed {
            effect = Effect::Close;
        } else if !different && !renamed && changes.navigation_only() {
            // Navigation belongs to this window even for an editable user file. Use the
            // current dock so a kept click cannot bring a closed panel back with it.
            let mut local =
                capture::live(shell, mode, window, cx).map_err(|e| anyhow::anyhow!("{e:?}"))?;
            peer_sections = prepare_choice(shell, &mut journal, mode, None, window, cx)?;
            peer_sections.insert(group.clone(), local.clone());
            changes
                .merge_into(&mut local)
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            local.retain(|key, _| matches!(key.as_str(), "blocks" | "manual_dock"));
            journal.remember(&group, &id, local);
            pending(&mut journal, &group, mode);
            effect = Effect::Navigate;
        } else {
            let current =
                capture::live(shell, mode, window, cx).map_err(|e| anyhow::anyhow!("{e:?}"))?;
            let mut merged = original.sections.clone();
            // Older unfinished empty drafts had neither Lite nor rows. Their preview
            // derives from the group, so still request a reset without copying its placements.
            if empty(&item) {
                if let Some(policy) = current.get("lite") {
                    merged
                        .entry("lite".into())
                        .or_insert_with(|| policy.clone());
                }
            } else if item.previous.as_ref().unwrap_or(&original.id) == &leaving {
                merged.extend(current.clone());
                if is_new {
                    preserve_capture(&item, &mut merged)?;
                }
            }
            changes
                .merge_into(&mut merged)
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            if (as_copy || (is_new && !empty(&item)))
                && !changes.removed.contains("windows")
                && !changes.removed.contains("auto_windows")
            {
                crate::shell::presets::windows::take_open(
                    shell.backend.read(cx),
                    &group,
                    mode,
                    &mut merged,
                    window,
                    cx,
                )?;
            }
            let mut groups = vec![group.clone()];
            let mut follow = Vec::new();
            if mode == PresetMode::Manual && id.0 != super::MINE_MANUAL && !as_copy && !is_new {
                follow = manual_peers(shell, &mut journal, &id, &mut watched, cx);
                groups.extend(follow.iter().cloned());
            }
            if mode == PresetMode::Auto {
                clear_local(&changes, &mut merged, Vec::new())?;
                groups.extend(journal.groups.keys().filter(|g| **g != group).cloned());
            }
            charts = copies(
                shell.backend.read(cx),
                &item,
                &changes,
                &groups,
                &mut merged,
            )?;
            if let Some(mut copy) = copy {
                copy.sections.clone_from(&merged);
                id = copy.id.clone();
                definition = Some(copy);
            } else if own {
                if !is_new {
                    expected = Some(item.record.definition_hash.clone());
                    if let Some(old) = journal.users.iter().find(|p| p.id == id) {
                        for (key, value) in &old.sections {
                            if codec(key).is_some() && !changes.removed.contains(key) {
                                merged.entry(key.clone()).or_insert_with(|| value.clone());
                            }
                        }
                    }
                }
                definition = Some(Preset {
                    name: PresetName::Text(name),
                    sections: merged.clone(),
                    ..original.clone()
                });
            }
            // A definition rewrite must not turn window-local AUTO choices into defaults.
            let mut local = Sections::new();
            if mode == PresetMode::Auto
                && !as_copy
                && !is_new
                && let Some(preset) = &mut definition
            {
                let original = journal.users.iter().find(|p| p.id == id);
                for key in ["blocks", "windows"] {
                    if let Some(value) = preset.sections.remove(key) {
                        local.insert(key.into(), value);
                    }
                    // A map edit explicitly replaces the shared desktop. Retaining an old
                    // local default then would mask the new auto_windows on the next launch.
                    if key == "windows"
                        && (changes.changed.contains_key("auto_windows")
                            || changes.removed.contains("auto_windows")
                            || changes.removed.contains(key))
                    {
                        local.remove(key);
                        continue;
                    }
                    if let Some(previous) = original.and_then(|p| p.sections.get(key)) {
                        preset.sections.insert(key.into(), previous.clone());
                    }
                }
                clear_local(&changes, &mut preset.sections, Vec::new())?;
            }
            peer_sections =
                prepare_choice(shell, &mut journal, mode, definition.as_ref(), window, cx)?;
            peer_sections.insert(group.clone(), current.clone());
            journal.switch_plan(&group, mode, &id, current, |i| factory(mode, i));
            if definition.is_some() {
                journal.group_mut(&group).memory.remove(&id);
                journal.auto_memory.remove(&id);
                journal.profile_memory.remove(&id);
                if !local.is_empty() {
                    journal.remember(&group, &id, local);
                }
            } else {
                // A common choice only needs a memory entry when it masks an own default.
                // The departure capture above still holds the old choice, even on Reset.
                let key = LookSection::key(mode);
                let cleared = merged
                    .get(key)
                    .is_some_and(|v| LookSection::read(v) == LookSection::default())
                    && journal
                        .section_default(&group, &id, key, |i| factory(mode, i))
                        .is_none();
                if cleared || changes.removed.contains(key) {
                    merged.remove(key);
                    for target in std::iter::once(&group).chain(&follow) {
                        journal.forget_section(target, &id, key);
                    }
                }
                journal.remember(&group, &id, merged.clone());
            }
            for other in follow {
                if definition.is_some() {
                    journal.group_mut(&other).memory.remove(&id);
                } else {
                    journal.remember(&other, &id, merged.clone());
                }
                pending(&mut journal, &other, mode);
            }
            ManualPeer::retain_looks(&base, &mut journal, &group, definition.as_ref());
            if mode == PresetMode::Auto {
                let backend = shell.backend.read(cx);
                let migrated = (base.live_auto.engine.is_none()
                    && merged
                        .get("auto_dock")
                        .and_then(|v| v.get("engine"))
                        .is_some())
                .then(|| item.record.draft.view().dock.panel_names());
                legacy_owner_tabs = migrated
                    .as_ref()
                    .map(|names| legacy_tabs(backend, &group, names, cx, Some(shell)));
                let shared_main = (changes.changed.contains_key("auto_dock")
                    || changes.changed.contains_key("auto_windows"))
                .then(|| item.record.draft.view().dock.panel_names());
                let shared_windows = item
                    .record
                    .draft
                    .view()
                    .windows
                    .as_ref()
                    .filter(|_| changes.changed.contains_key("auto_windows"));
                let moved = moved_sources(item.record.draft.start(), shared_windows)?;
                for (other, entry) in &mut journal.groups {
                    changes.clear_local(&mut entry.live_auto.blocks);
                    if let Some(local) = entry.memory.get_mut(&id) {
                        if merged
                            .get("auto_windows")
                            .is_some_and(serde_json::Value::is_null)
                        {
                            local.remove("windows");
                        } else if other != &group
                            && let Some(main) = &shared_main
                        {
                            reconcile_peer_windows(local, main, shared_windows, &moved)?;
                        }
                        let tabs = migrated
                            .as_ref()
                            .filter(|_| {
                                other != &group
                                    && backend.workspace_mode(other) == WorkspaceMode::AutoTrading
                            })
                            .map(|names| legacy_tabs(backend, other, names, cx, None))
                            .unwrap_or_default();
                        clear_local(&changes, local, tabs)?;
                    }
                }
            }
            pending(&mut journal, &group, mode);
        }
        if effect == Effect::Apply {
            journal.discard_unplaced_buttons();
        }
        if mode == PresetMode::Manual
            && matches!(effect, Effect::Apply | Effect::Navigate)
            && !crate::shell::presets::marked(&base, &group, mode)
        {
            let names = item.record.draft.view().dock.panel_names();
            legacy_owner_tabs = Some(legacy_tabs(
                shell.backend.read(cx),
                &group,
                &names,
                cx,
                Some(shell),
            ));
        }
        let first_copy = shell.backend.read(cx).chart_specs.len();
        let desktop = snapshot_desktop(
            shell.backend.read(cx),
            &mut journal,
            &group,
            mode,
            &mut charts,
            cx,
        )?;
        crate::shell::presets::windows::restore_sources(&mut journal, &group, &item);
        let commit = Arc::new(Commit {
            base,
            group,
            mode,
            manual_peers: watched,
            journal,
            definition,
            expected,
            charts,
            desktop,
            first_copy,
            completed: Some(original.id.clone()),
        });
        Ok(Self {
            commit,
            id,
            effect,
            place_owner: item.record.draft.places_main(),
            peer_sections,
            legacy_owner_tabs,
        })
    }

    /// Snapshot the original owner too. A guard may delay even a single-window installation.
    pub(super) fn take_install(&mut self) -> PendingInstall {
        PendingInstall {
            id: self.id.clone(),
            owner: self.commit.group.clone(),
            mode: self.commit.mode,
            leaving: self
                .commit
                .base
                .active(&self.commit.group, self.commit.mode),
            copy: self.commit.definition.is_some() && self.commit.expected.is_none(),
            legacy_owner_tabs: self.legacy_owner_tabs.take(),
            sections: std::mem::take(&mut self.peer_sections),
        }
    }

    /// Merge against the latest peer positions before any adapter can replace their sessions.
    pub(super) fn publish(&self, b: &mut Backend, cx: &mut Context<Backend>) -> PresetState {
        crate::shell::presets::windows::flush_moves(b, cx);
        b.chart_specs_dirty |= self.commit.append_copies(&mut b.chart_specs);
        let (state, independent) =
            self.commit
                .reconcile(&b.presets, Some(&b.dock_states), Some(&b.layout));
        b.persistence.borrow().release_followers(independent);
        state
    }
}

/// A pending choice outlives the originating window. Keep no entity handles.
pub(in crate::shell) struct PendingInstall {
    pub(in crate::shell) id: PresetId,
    owner: String,
    mode: PresetMode,
    leaving: PresetId,
    copy: bool,
    legacy_owner_tabs: Option<Vec<String>>,
    sections: BTreeMap<String, Sections>,
}

impl PendingInstall {
    /// MANUAL has an independent pending installation for each group. AUTO is shared.
    pub(super) fn postpone(mut self, b: &mut Backend) {
        if self.mode == PresetMode::Auto {
            // Reconciliation has already removed obsolete overrides. Remember that exact
            // state even when the owner closed before receiving the acknowledgement.
            for (name, before) in &mut self.sections {
                if let Some(group) = b.presets.groups.get(name) {
                    before.insert("blocks".into(), serde_json::json!(&group.live_auto.blocks));
                }
            }
            b.preset_guards.deferred = Some(self);
        } else {
            b.preset_guards.manual.insert(self.owner.clone(), self);
        }
    }

    /// Only changed local entries supersede the staged blocks. Toggling a Report header
    /// during the wait must not undo the Orders header just saved by the editor.
    fn remember_controls(
        &self,
        state: &mut PresetState,
        group: &str,
        id: &PresetId,
        before: &Sections,
        mut changes: Sections,
    ) {
        if let Some(value) = changes.get_mut("blocks")
            && let Some(previous) = before
                .get("blocks")
                .and_then(|v| serde_json::from_value::<BlocksSection>(v.clone()).ok())
            && let Ok(now) = serde_json::from_value::<BlocksSection>(value.clone())
        {
            let mut merged = state
                .resolved(group, id, |i| factory(self.mode, i))
                .remove("blocks")
                .and_then(|v| serde_json::from_value::<BlocksSection>(v).ok())
                .unwrap_or_default();
            merged.entries.retain(|name, _| {
                !previous.entries.contains_key(name) || now.entries.contains_key(name)
            });
            merged.entries.extend(
                now.entries
                    .into_iter()
                    .filter(|(name, entry)| previous.entries.get(name) != Some(entry)),
            );
            if previous.shown != now.shown {
                merged.shown = now.shown;
            }
            *value = serde_json::json!(merged);
        }
        state.remember(group, id, changes);
    }

    /// The commit reconciles block overrides at acknowledgement. Compare again against
    /// the acknowledged state if an order guard defers installation.
    pub(in crate::shell) fn refresh_peer_sections(
        &mut self,
        state: &mut PresetState,
        others: &[String],
        ctx: &mut crate::shell::presets::PresetCx<'_, '_>,
        postponed: bool,
    ) {
        for group in others {
            let Some(before) = self.sections.get_mut(group) else {
                continue;
            };
            let latest = if self.mode == PresetMode::Auto {
                ctx.capture_auto_group(group)
            } else {
                ctx.capture(self.mode, false)
            };
            let snapshot = std::mem::replace(before, latest);
            let mut latest = Sections::new();
            for (key, value) in before.iter() {
                if (postponed || *group == self.owner || key != "blocks")
                    && snapshot.get(key) != Some(value)
                {
                    latest.insert(key.clone(), value.clone());
                }
            }
            if latest.is_empty() {
                continue;
            }
            if self.leaving != self.id && self.copy {
                self.remember_controls(state, group, &self.id, &snapshot, latest.clone());
            }
            self.remember_controls(state, group, &self.leaving, &snapshot, latest);
        }
    }

    /// Old docks record a click in their own topology. Carry only the selected names
    /// across the installation, never a stale live layout over a newly saved one.
    pub(in crate::shell) fn refresh_legacy_tabs(
        &self,
        state: &mut PresetState,
        others: &[String],
        destination: &Sections,
        shell: &Shell,
        cx: &gpui::App,
    ) {
        let Some(owner_tabs) = self.legacy_owner_tabs.as_ref() else {
            return;
        };
        let b = shell.backend.read(cx);
        let key = if self.mode == PresetMode::Auto {
            "auto_dock"
        } else {
            "manual_dock"
        };
        let Some(mut tree) = destination
            .get(key)
            .and_then(|v| serde_json::from_value::<PresetTopology>(v.clone()).ok())
            .filter(|tree| self.mode == PresetMode::Manual || tree.engine.is_some())
        else {
            return;
        };
        let names = tree.panel_names();
        for other in others {
            if !self.sections.contains_key(other)
                || (*other != shell.group && !b.group_windows.contains_key(other))
            {
                continue;
            }
            let shown = legacy_tabs(b, other, &names, cx, Some(shell));
            if *other == self.owner && &shown == owner_tabs {
                continue;
            }
            if tree.engine.is_none() {
                for name in &shown {
                    tree.select_tab(name);
                }
                state.remember(
                    other,
                    &self.id,
                    Sections::from([(key.into(), serde_json::json!(&tree))]),
                );
                continue;
            }
            let mut blocks = state
                .resolved(other, &self.id, |id| factory(self.mode, id))
                .remove("blocks")
                .unwrap_or_else(|| serde_json::json!(BlocksSection::default()));
            if let Some(fields) = blocks.as_object_mut() {
                fields.insert("shown".into(), serde_json::json!(shown));
                state.remember(other, &self.id, Sections::from([("blocks".into(), blocks)]));
            }
        }
    }
}
