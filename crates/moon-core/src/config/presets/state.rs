//! Active presets and remembered edits, separate from the live workspace stores.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::SectionCodec;
use super::sections::{auto_dock::AUTO_DOCK, manual_dock::MANUAL_DOCK};
use super::{
    MINE_AUTO, MINE_MANUAL, PRESET_FORMAT_VERSION, PresetId, PresetMode, SectionScope, Sections,
    codec,
};
use crate::config::{paths, toml_io};

/// A legacy dock inherits an explicit choice in its definition. An absent choice
/// on both sides means follow the chart, including future graphics edits.
fn resolve_book_style(sections: &mut Sections, defaults: &Sections) {
    let key = MANUAL_DOCK.key();
    let Some(style) = defaults
        .get(key)
        .and_then(|dock| dock.get("exchange_books"))
    else {
        return;
    };
    let Some(dock) = sections.get_mut(key) else {
        return;
    };
    if dock["exchange_books"].is_null()
        && super::PresetTopology::deserialize(&*dock).is_ok_and(|tree| {
            tree.panel_names()
                .iter()
                .any(|name| name == "ExchangeBooks")
        })
    {
        dock["exchange_books"] = style.clone();
    }
}

/// Migration runs before the first dock host is measured. Older journals omitted the basis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DockBasis {
    #[default]
    Legacy,
    Window([u32; 2]),
    Host,
}

/// Each window owns its manual selection and local edits in either mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupPresets {
    pub active_manual: PresetId,
    pub applied_manual: Option<u64>,
    /// Main and Custom restore from local inputs. An explicit Add request needs a one-shot flag.
    pub pending_auto_add: bool,
    /// Another window deleted this group's selected Manual preset.
    pub pending_manual_apply: bool,
    /// Preserve the live Manual departure for another window's delete undo, until its next choice.
    #[serde(skip)]
    pub deleted_manual: Option<(PresetId, Option<Sections>)>,
    /// The Auto tree is shared but the upgrade-time top tab belongs to this window.
    pub personal_auto_tab: Option<String>,
    /// Only personal layouts were captured before the dock host existed.
    pub manual_basis: DockBasis,
    /// Preserve the absence of a local Lite override across both personal selections.
    pub inherited_lite: Option<bool>,
    #[serde(skip)]
    pub skip_manual_capture: bool,
    pub memory: HashMap<PresetId, Sections>,
}

impl Default for GroupPresets {
    /// Preserve the live workspace when a group has no saved selection.
    fn default() -> Self {
        Self {
            active_manual: MINE_MANUAL.into(),
            applied_manual: None,
            pending_auto_add: false,
            pending_manual_apply: false,
            deleted_manual: None,
            personal_auto_tab: None,
            manual_basis: DockBasis::Legacy,
            inherited_lite: None,
            skip_manual_capture: false,
            memory: HashMap::new(),
        }
    }
}

/// One reset can be undone while its notification is live.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UndoEntry {
    pub generation: u64,
    pub group: String,
    pub preset: PresetId,
    pub memory: Option<Sections>,
    pub profile_memory: Option<Sections>,
    pub auto_memory: Option<Sections>,
    /// Report preference temporarily overridden by an Autopilot reset.
    pub autopilot_show_open: Option<bool>,
}

/// A protected file must never trigger the first-run preset path.
#[derive(Debug, PartialEq, Eq)]
pub enum LoadResult {
    Absent,
    Loaded(Box<PresetState>),
    Unreadable,
}

/// Per-window selections and edits, with independent migration snapshots.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PresetState {
    pub format: u32,
    pub groups: HashMap<String, GroupPresets>,
    /// Definitions are separate files. The journal stores only edits and selections.
    #[serde(skip)]
    pub users: Vec<super::Preset>,
    pub imported: HashSet<PresetId>,
    pub highlight_picker: bool,
    /// Rebuild the transient picker projection only when shared authorities change.
    #[serde(skip)]
    pub revision: u64,
    pub active_auto: PresetId,
    /// A missing Auto definition needs one shared layout installation on the next Auto visit.
    pub pending_auto_apply: bool,
    pub applied_auto: Option<u64>,
    #[serde(skip)]
    pub skip_auto_capture: bool,
    pub auto_baselines: HashMap<PresetId, Sections>,
    /// The Auto layout shares one migration rectangle across all windows.
    pub auto_basis: DockBasis,
    #[serde(skip)]
    pub reset_generation: u64,
    pub auto_memory: HashMap<PresetId, Sections>,
    pub profile_memory: HashMap<PresetId, Sections>,
    pub baselines: HashMap<String, HashMap<PresetId, Sections>>,
    #[serde(skip)]
    pub undo: Option<UndoEntry>,
    pub pending_first_apply: HashSet<String>,
}

impl Default for PresetState {
    /// Initialize an empty profile at the current wire version.
    fn default() -> Self {
        Self {
            format: PRESET_FORMAT_VERSION,
            groups: HashMap::new(),
            users: Vec::new(),
            imported: HashSet::new(),
            highlight_picker: false,
            revision: 0,
            active_auto: MINE_AUTO.into(),
            pending_auto_apply: false,
            applied_auto: None,
            skip_auto_capture: false,
            auto_memory: HashMap::new(),
            auto_baselines: HashMap::new(),
            auto_basis: DockBasis::Legacy,
            reset_generation: 0,
            profile_memory: HashMap::new(),
            baselines: HashMap::new(),
            undo: None,
            pending_first_apply: HashSet::new(),
        }
    }
}

/// Instructions for the UI after the departing preset has been captured.
#[derive(Debug, PartialEq, Eq)]
pub struct SwitchPlan {
    pub capture_into: PresetId,
    pub apply: Sections,
    /// No remembered section overrode a default.
    pub apply_is_factory: bool,
}

impl PresetState {
    /// Invalidate cached catalogue rows across windows without serializing a UI counter.
    pub fn invalidate_rows(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// Distinguish an absent profile from an unreadable or unsupported one.
    pub fn load() -> LoadResult {
        Self::load_from(&paths::presets_state_path())
    }

    /// Keep a failed read or decode protected against subsequent writes.
    pub(super) fn load_from(path: &std::path::Path) -> LoadResult {
        let text = match toml_io::read_config_text(path, "presets.json") {
            Ok(Some(text)) => text,
            Ok(None) => return LoadResult::Absent,
            Err(_) => return LoadResult::Unreadable,
        };
        match serde_json::from_str::<Self>(&text) {
            Ok(state) if state.format == PRESET_FORMAT_VERSION => {
                return LoadResult::Loaded(Box::new(state));
            }
            Ok(state) => log::warn!("unsupported presets.json format {}", state.format),
            Err(error) => log::warn!("invalid presets.json: {error}"),
        }
        toml_io::preserve_unreadable_config(path);
        LoadResult::Unreadable
    }

    /// Atomically persist the snapshot and report failures for deferred retry.
    pub fn save(&self) -> bool {
        let bytes = match serde_json::to_vec_pretty(self) {
            Ok(bytes) => bytes,
            Err(error) => {
                log::warn!("could not serialize presets.json: {error}");
                return false;
            }
        };
        if let Err(error) =
            toml_io::write_atomic(&paths::presets_state_path(), &bytes, "presets.json")
        {
            log::warn!("could not write presets.json: {error:#}");
            return false;
        }
        true
    }

    /// Read a group's current selection without creating a record on lookup.
    pub fn active(&self, group: &str, mode: PresetMode) -> PresetId {
        match mode {
            PresetMode::Auto => self.active_auto.clone(),
            PresetMode::Manual => self
                .groups
                .get(group)
                .map(|entry| entry.active_manual.clone())
                .unwrap_or_else(|| MINE_MANUAL.into()),
        }
    }

    /// Create a personal workspace for a group added after migration.
    pub fn group_mut(&mut self, group: &str) -> &mut GroupPresets {
        self.groups.entry(group.to_owned()).or_default()
    }

    /// Resolve legacy display defaults without modifying the original migration snapshot.
    fn defaults(
        &self,
        group: &str,
        id: &PresetId,
        factory: impl Fn(&PresetId) -> Sections,
    ) -> Sections {
        let baseline = self.baselines.get(group).and_then(|items| items.get(id));
        let mut defaults = baseline
            .cloned()
            .or_else(|| {
                self.users
                    .iter()
                    .find(|p| &p.id == id)
                    .map(|p| p.sections.clone())
            })
            .unwrap_or_else(|| factory(id));
        if let Some(shared) = self.auto_baselines.get(id) {
            defaults.extend(shared.clone());
            if id.0 == MINE_AUTO {
                let name = self
                    .groups
                    .get(group)
                    .and_then(|g| g.personal_auto_tab.as_deref());
                if let (Some(name), Some(value)) = (name, defaults.get_mut(AUTO_DOCK.key())) {
                    if let Ok(mut tree) =
                        serde_json::from_value::<super::PresetTopology>(value.clone())
                    {
                        tree.select_tab(name);
                        *value = serde_json::json!(tree);
                    }
                }
            }
        }
        defaults.retain(|key, _| codec(key).is_some());
        defaults
    }

    /// Merge shared visibility and inherited display settings before comparison or application.
    fn remembered(&self, group: &str, id: &PresetId, defaults: &Sections) -> Sections {
        let mut sections = self
            .groups
            .get(group)
            .and_then(|entry| entry.memory.get(id))
            .cloned()
            .unwrap_or_default();
        sections.retain(|key, _| codec(key).is_some_and(|c| c.scope() == SectionScope::Group));
        if let Some(shared) = self.auto_memory.get(id) {
            sections.extend(
                shared
                    .iter()
                    .filter(|(k, _)| codec(k).is_some_and(|c| c.scope() == SectionScope::Profile))
                    .map(|(k, v)| (k.clone(), v.clone())),
            );
        }
        if let Some(profile) = self.profile_memory.get(id) {
            for (key, shared) in profile {
                let Some(section) = codec(key) else { continue };
                let local = sections.entry(key.clone()).or_insert_with(|| {
                    defaults.get(key).cloned().unwrap_or_else(|| shared.clone())
                });
                section.merge_shared(local, shared);
            }
        }
        resolve_book_style(&mut sections, defaults);
        sections
    }

    /// Repairs can originate in a stale boot dump. A deliberate drag supersedes that dump.
    pub fn refresh_auto_signature(&mut self, hash: u64, user_edit: bool) -> bool {
        if self.applied_auto.is_none() || (self.skip_auto_capture && !user_edit) {
            return false;
        }
        let changed = self.applied_auto != Some(hash) || self.skip_auto_capture;
        self.skip_auto_capture = false;
        self.applied_auto = Some(hash);
        changed
    }

    /// Save a departing view without changing the selection during a mode flip.
    pub fn remember(&mut self, group: &str, id: &PresetId, captured: Sections) {
        for (key, mut value) in captured {
            // A partial flush can strand the old dock under the new selection.
            // A mode flip carries no dock and must leave this guard armed.
            if key == MANUAL_DOCK.key()
                && self.groups.get_mut(group).is_some_and(|entry| {
                    entry.active_manual == *id && std::mem::take(&mut entry.skip_manual_capture)
                })
            {
                continue;
            }
            if key == AUTO_DOCK.key()
                && self.active_auto == *id
                && std::mem::take(&mut self.skip_auto_capture)
            {
                continue;
            }
            let Some(section) = codec(&key) else { continue };
            if let Some(shared) = section.split_shared(&mut value) {
                self.profile_memory
                    .entry(id.clone())
                    .or_default()
                    .insert(key.clone(), shared);
            }
            let memory = match section.scope() {
                SectionScope::Group => &mut self.group_mut(group).memory,
                SectionScope::Profile => &mut self.auto_memory,
            };
            memory.entry(id.clone()).or_default().insert(key, value);
        }
    }

    /// Resolve a destination without capturing the live view during startup or a mode flip.
    pub fn resolved(
        &self,
        group: &str,
        id: &PresetId,
        factory: impl Fn(&PresetId) -> Sections,
    ) -> Sections {
        let mut apply = self.defaults(group, id, factory);
        apply.extend(self.remembered(group, id, &apply));
        apply
    }

    /// Capture only registered sections and overlay remembered values on the destination.
    pub fn switch_plan(
        &mut self,
        group: &str,
        mode: PresetMode,
        to: &PresetId,
        captured: Sections,
        factory: impl Fn(&PresetId) -> Sections,
    ) -> SwitchPlan {
        let capture_into = self.active(group, mode);
        if self.undo.as_ref().is_some_and(|undo| {
            undo.group == group || (mode == PresetMode::Auto && undo.preset == capture_into)
        }) {
            self.undo = None;
        }
        if mode == PresetMode::Manual {
            let entry = self.group_mut(group);
            entry.deleted_manual = None;
            entry.pending_manual_apply = false;
        } else {
            self.pending_auto_apply = false;
        }
        self.remember(group, &capture_into, captured);
        match mode {
            PresetMode::Manual => self.group_mut(group).active_manual = to.clone(),
            PresetMode::Auto => self.active_auto = to.clone(),
        }
        let mut apply = self.defaults(group, to, factory);
        let overrides = self.remembered(group, to, &apply);
        let apply_is_factory = overrides.is_empty();
        apply.extend(overrides);
        SwitchPlan {
            capture_into,
            apply,
            apply_is_factory,
        }
    }

    /// Show reset only for overrides that would actually change on reset.
    pub fn is_edited(
        &self,
        group: &str,
        id: &PresetId,
        factory: impl Fn(&PresetId) -> Sections,
    ) -> bool {
        self.edited_with(group, id, factory, |_, _| {})
    }

    /// The window can account for detached panels and its actual minimum extents before comparing.
    pub fn edited_with(
        &self,
        group: &str,
        id: &PresetId,
        factory: impl Fn(&PresetId) -> Sections,
        adjust: impl Fn(&str, &mut serde_json::Value),
    ) -> bool {
        let mut defaults = self.defaults(group, id, factory);
        for (key, value) in &mut defaults {
            adjust(key, value);
        }
        self.remembered(group, id, &defaults)
            .iter()
            .any(|(key, value)| match defaults.get(key) {
                Some(base) => codec(key).is_some_and(|c| !c.equivalent(base, value)),
                // Reset cannot change a section omitted by a partial definition.
                None => defaults.is_empty() && !self.users.iter().any(|p| &p.id == id),
            })
    }

    /// Save a single undo snapshot and return the unedited layout for this window.
    pub fn reset(
        &mut self,
        group: &str,
        id: &PresetId,
        factory: impl Fn(&PresetId) -> Sections,
    ) -> Sections {
        self.reset_generation = self.reset_generation.wrapping_add(1);
        self.undo = Some(UndoEntry {
            generation: self.reset_generation,
            group: group.to_owned(),
            preset: id.clone(),
            memory: self.groups.get_mut(group).and_then(|g| g.memory.remove(id)),
            profile_memory: self.profile_memory.remove(id),
            auto_memory: self.auto_memory.remove(id),
            autopilot_show_open: None,
        });
        self.defaults(group, id, factory)
    }

    /// One section of a preset's definition, without the edits made in this window.
    pub fn section_default(
        &self,
        group: &str,
        id: &PresetId,
        key: &str,
        factory: impl Fn(&PresetId) -> Sections,
    ) -> Option<serde_json::Value> {
        self.defaults(group, id, factory).remove(key)
    }

    /// Drop the remembered edits of one section, which has no undo of its own.
    pub fn forget_section(&mut self, group: &str, id: &PresetId, key: &str) {
        let local = self.groups.get_mut(group).map(|entry| &mut entry.memory);
        let stores = [&mut self.profile_memory, &mut self.auto_memory];
        for store in local.into_iter().chain(stores) {
            if let Some(sections) = store.get_mut(id) {
                sections.remove(key);
            }
        }
    }

    /// Consume the notification's snapshot and restore the exact pre-reset overrides.
    pub fn undo_reset(&mut self, generation: u64) -> Option<(String, PresetId, Sections)> {
        if self.undo.as_ref()?.generation != generation {
            return None;
        }
        let undo = self.undo.take()?;
        let local = &mut self.groups.entry(undo.group.clone()).or_default().memory;
        for (store, previous) in [
            (local, undo.memory),
            (&mut self.profile_memory, undo.profile_memory),
            (&mut self.auto_memory, undo.auto_memory),
        ] {
            if let Some(memory) = previous {
                store.insert(undo.preset.clone(), memory);
            } else {
                store.remove(&undo.preset);
            }
        }
        let apply = self.remembered(&undo.group, &undo.preset, &Sections::new());
        Some((undo.group, undo.preset, apply))
    }
}
