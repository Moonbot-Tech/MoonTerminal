//! Resolve placements by their stable library ids, never by copied captions or instance suffixes.

use super::{Button, Library, LibraryId, OwnBlock};
use crate::config::presets::{
    Draft, LiveWorkspace, PresetId, PresetMode, PresetState, PresetTopology, Sections,
    WindowsSection,
    ids::{BlockKind, kind_of},
    sections::blocks::{BlockEntry, BlocksSection},
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;

/// Both layers may contain references, including a local AUTO override.
pub(super) const LAYERS: [&str; 2] = ["blocks", "auto_blocks"];

/// Row names are intrinsic to each mode. They can exist even without a marked dock.
pub(super) const ROWS: [&str; 2] = ["bars", "auto_bars"];

/// Each validated own button in a section contributes one link, including a folded one.
/// Unknown control keys can never grant access to a command.
pub(in crate::config::presets) fn row_links(
    value: &Value,
) -> impl Iterator<Item = (&str, BlockKind, LibraryId)> {
    value
        .as_object()
        .into_iter()
        .flat_map(|rows| rows.values())
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|item| {
            if item.get("kind")?.as_str()? != "button" {
                return None;
            }
            let id = LibraryId::deserialize(item.get("library")?).ok()?;
            Some((item.get("place")?.as_str()?, BlockKind::Button, id))
        })
}

/// Stored links need neither a complete dock nor a library decode.
pub(in crate::config::presets) fn links(
    sections: &Sections,
) -> impl Iterator<Item = (&str, BlockKind, LibraryId)> {
    block_links(sections).chain(
        ROWS.iter()
            .filter_map(move |key| sections.get(*key))
            .flat_map(row_links),
    )
}

/// Avoid decoding unrelated tables and charts in every preset while counting uses.
pub(super) fn block_links(
    sections: &Sections,
) -> impl Iterator<Item = (&str, BlockKind, LibraryId)> {
    LAYERS
        .into_iter()
        .filter_map(|key| sections.get(key)?.get("entries")?.as_object())
        .flatten()
        .filter_map(|(name, raw)| {
            let kind = kind_of(name).filter(|k| k.is_own())?;
            let entry = BlockEntry::deserialize(raw).ok()?;
            Some((name.as_str(), kind, entry.library_id()?))
        })
}

impl Library {
    /// Only the record of an explicit removal can hide a saved placement. A missing
    /// file loads as a writable empty library in both normal and read-only recovery.
    pub(in crate::config::presets) fn removed(&self, id: LibraryId) -> bool {
        self.deleted.contains(&id)
    }

    /// Drop confirmed removals from the projection. Keep the saved source intact for undo.
    pub fn prune(&self, sections: &mut Sections) {
        if !self.deleted.is_empty() {
            Self::remove_links(sections, |_, id| self.removed(id));
        }
    }

    /// A sparse dock inherits its links before both sides of the Reset comparison are
    /// projected. Avoid copying any other definition settings into the user's memory.
    pub(in crate::config::presets) fn prune_comparison(
        &self,
        defaults: &mut Sections,
        memory: &mut Sections,
    ) {
        if self.deleted.is_empty() {
            return;
        }
        for key in LAYERS.into_iter().chain(ROWS) {
            if let Some(value) = defaults.get(key) {
                memory.entry(key.into()).or_insert_with(|| value.clone());
            }
        }
        self.prune(defaults);
        self.prune(memory);
    }

    /// Remove entries, tab selections and empty layout branches together, without rewriting legacy docks.
    pub(in crate::config::presets) fn remove_links(
        sections: &mut Sections,
        remove: impl Fn(BlockKind, LibraryId) -> bool,
    ) {
        let names: HashSet<_> = links(sections)
            .filter(|&(_, kind, id)| remove(kind, id))
            .map(|(name, _, _)| name.to_owned())
            .collect();
        Self::remove_names(sections, &names);
    }

    /// Prune only the named placements. An unaffected dock retains its exact wire spelling.
    pub(super) fn remove_names(sections: &mut Sections, names: &HashSet<String>) {
        if names.is_empty() {
            return;
        }
        for key in ROWS {
            if let Some(rows) = sections.get_mut(key).and_then(Value::as_object_mut) {
                for items in rows.values_mut().filter_map(Value::as_array_mut) {
                    items.retain(|item| {
                        item.get("kind").and_then(Value::as_str) != Some("button")
                            || !item
                                .get("place")
                                .and_then(Value::as_str)
                                .is_some_and(|id| names.contains(id))
                    });
                }
            }
        }
        let prune = |dock: &mut PresetTopology| {
            if dock.engine.is_none() || !dock.panel_names().iter().any(|name| names.contains(name))
            {
                return false;
            }
            dock.retain_panels(|name| !names.contains(name));
            true
        };
        for key in ["manual_dock", "auto_dock"] {
            if let Some(value) = sections.get_mut(key) {
                if let Ok(mut dock) = PresetTopology::deserialize(&*value) {
                    if prune(&mut dock) {
                        *value = serde_json::json!(dock);
                    }
                }
            }
        }
        // A sparse AUTO override can mask another placement until the next reset.
        // Prune both layers, retaining the dock identity and the rest of the window.
        for key in ["windows", "auto_windows"] {
            let Some(value) = sections.get_mut(key) else {
                continue;
            };
            let Ok(mut set) = WindowsSection::deserialize(&*value) else {
                continue;
            };
            let mut changed = false;
            for child in &mut set.windows {
                changed |= prune(&mut child.dock);
            }
            if changed {
                *value = serde_json::json!(set);
            }
        }
        for key in LAYERS {
            if let Some(layer) = sections.get_mut(key) {
                if let Some(entries) = layer.get_mut("entries").and_then(Value::as_object_mut) {
                    entries.retain(|name, _| !names.contains(name));
                }
                if let Some(shown) = layer.get_mut("shown").and_then(Value::as_array_mut) {
                    shown.retain(|value| !value.as_str().is_some_and(|name| names.contains(name)));
                }
            }
        }
    }
}

/// A live reference can be held by a row on an otherwise unmarked legacy desktop.
fn live_links(live: &LiveWorkspace) -> impl Iterator<Item = LibraryId> + '_ {
    live.blocks
        .entries
        .values()
        .filter_map(BlockEntry::library_id)
        .chain(live.bars.iter().flat_map(|rows| rows.buttons()))
}

impl PresetState {
    /// Include stored definitions, overrides and personal baselines from all groups and modes.
    fn library_sources(&self) -> impl Iterator<Item = (&PresetId, &Sections)> {
        self.users
            .iter()
            .map(|p| (&p.id, &p.sections))
            .chain(self.groups.values().flat_map(|group| &group.memory))
            .chain(&self.auto_memory)
            .chain(&self.profile_memory)
            .chain(&self.auto_baselines)
            .chain(self.baselines.values().flatten())
    }

    /// A deletion needs a guarded dock update, never a replay of remembered Lite or
    /// other controls. Recompute the request after a cancellation, Undo or cold start.
    pub fn refresh_removed_blocks(&mut self) -> bool {
        let library = &self.library;
        let stale = |blocks: &BlocksSection| {
            !library.deleted.is_empty()
                && blocks
                    .entries
                    .values()
                    .any(|entry| entry.library_id().is_some_and(|id| library.removed(id)))
        };
        let stale_row = |live: &LiveWorkspace| {
            !library.deleted.is_empty()
                && live
                    .bars
                    .iter()
                    .flat_map(|rows| rows.buttons())
                    .any(|id| library.removed(id))
        };
        let mut changed = false;
        let mut auto = stale(&self.live_auto.blocks);
        for group in self.groups.values_mut() {
            auto |= stale(&group.live_auto.blocks);
            let manual = stale_row(&group.live_manual)
                || (group.live_manual.engine.is_some() && stale(&group.live_manual.blocks));
            changed |= group.prune_manual != manual;
            group.prune_manual = manual;
        }
        auto = (auto && self.live_auto.engine.is_some()) || stale_row(&self.live_auto);
        changed |= self.prune_auto != auto;
        self.prune_auto = auto;
        changed
    }

    /// A normal selection or first install takes precedence over a stale dock.
    pub fn needs_prune(&self, group: &str, mode: PresetMode) -> bool {
        match mode {
            PresetMode::Manual => self.groups.get(group).is_some_and(|g| g.prune_manual),
            PresetMode::Auto => self.prune_auto,
        }
    }

    /// A window-local tab can refer to an id carried only in the shared AUTO layer.
    /// Discard just those overrides while the owning dock still has its original links.
    pub fn prune_auto_overrides(&mut self) {
        let removed = |entry: &BlockEntry| {
            entry
                .library_id()
                .is_some_and(|id| self.library.removed(id))
        };
        let shared = &self.live_auto.blocks.entries;
        for group in self.groups.values_mut() {
            let local = &mut group.live_auto.blocks;
            let gone = |name: &String| {
                shared.get(name).is_some_and(removed)
                    || local.entries.get(name).is_some_and(removed)
            };
            local.shown.retain(|name| !gone(name));
            local
                .entries
                .retain(|name, row| !removed(row) && !shared.get(name).is_some_and(removed));
        }
    }

    /// An unassigned button can only be edited from a placement. At Done the staged
    /// definitions and memories already include the new layout, but windows scheduled
    /// to install it still show the old one.
    pub fn discard_unplaced_buttons(&mut self) {
        let mut unused: HashSet<_> = self
            .library
            .entries()
            .filter_map(|row| {
                matches!(&row.block, OwnBlock::Button(Button { action: None, .. }))
                    .then_some(row.id)
            })
            .collect();
        if unused.is_empty() || self.library.read_only() {
            return;
        }
        for (_, sections) in self.library_sources() {
            for (_, _, id) in links(sections) {
                unused.remove(&id);
            }
        }
        let mut keep = |live: &LiveWorkspace| {
            for id in live_links(live) {
                unused.remove(&id);
            }
        };
        if !self.pending_auto_apply {
            keep(&self.live_auto);
        }
        for group in self.groups.values() {
            if !group.pending_manual_apply {
                keep(&group.live_manual);
            }
            if !self.pending_auto_apply {
                keep(&group.live_auto);
            }
        }
        for item in self.drafts.iter() {
            for id in item.record.draft.placements() {
                unused.remove(&id);
            }
        }
        if !unused.is_empty() {
            let library = std::sync::Arc::make_mut(&mut self.library);
            library.deleted.extend(unused);
            library.reindex();
        }
    }

    /// Count a preset once across its definition, memories and open or kept draft in either mode.
    pub fn library_owners(&self, id: LibraryId) -> HashSet<&PresetId> {
        let mut presets = HashSet::new();
        let contains = |live: &LiveWorkspace| live_links(live).any(|link| link == id);
        for (key, sections) in self.library_sources() {
            if links(sections).any(|(_, _, candidate)| candidate == id) {
                presets.insert(key);
            }
        }
        for group in self.groups.values() {
            if contains(&group.live_manual) {
                presets.insert(&group.active_manual);
            }
            if contains(&group.live_auto) {
                presets.insert(&self.active_auto);
            }
        }
        if contains(&self.live_auto) {
            presets.insert(&self.active_auto);
        }
        for item in self.drafts.iter() {
            if item.record.draft.placements().any(|link| link == id) {
                presets.insert(&item.preset().id);
            }
        }
        presets
    }

    /// A local draft supersedes the earlier contents of its own preset for the usage label.
    pub fn library_uses(&self, id: LibraryId, current: Option<&Draft>) -> usize {
        let mut presets = self.library_owners(id);
        if let Some(draft) = current {
            presets.remove(&draft.preset().id);
            presets.len() + usize::from(draft.placements().any(|link| link == id))
        } else {
            presets.len()
        }
    }
}
