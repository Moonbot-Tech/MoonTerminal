//! Active presets and remembered edits, separate from the live workspace stores.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::drafts::{Drafts, JOURNAL_FORMAT};
use super::sections::bars::{self, BarsSection};
use super::sections::blocks::{AUTO_BLOCKS, BLOCKS, BlocksSection};
use super::sections::look::{LOOK_FORMAT, LookSection};
use super::sections::windows::{self, AUTO_WINDOWS, WINDOWS};
use super::sections::{auto_dock::AUTO_DOCK, manual_dock::MANUAL_DOCK, mode::MODE};
use super::{CODECS, DockEngine, SectionCodec, format_of};
use super::{
    MINE_AUTO, MINE_MANUAL, PRESET_FORMAT_VERSION, PresetError, PresetId, PresetMode, SectionScope,
    Sections, codec,
};
use crate::config::{paths, toml_io};

/// Built-ins and personal snapshots have no user file to tell us their mode.
fn auto_preset(defaults: &Sections, id: &PresetId, user: Option<&super::Preset>) -> bool {
    defaults.contains_key(AUTO_DOCK.key())
        || id.0 == MINE_AUTO
        || defaults.get(MODE.key()).and_then(serde_json::Value::as_str) == Some("auto")
        || user.is_some_and(|p| p.mode == PresetMode::Auto)
}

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

/// Facts that the native dock dump cannot represent, retained even on a mode flip.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveWorkspace {
    /// Only managed desktops need a recovery image. A legacy group keeps its old encoding.
    #[serde(
        skip_serializing_if = "windows::session::is_empty",
        deserialize_with = "windows::session::read_live"
    )]
    pub window_session: Option<windows::session::WindowSession>,
    #[serde(deserialize_with = "live_engine")]
    pub engine: Option<DockEngine>,
    #[serde(deserialize_with = "live_blocks")]
    pub blocks: BlocksSection,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "live_bars"
    )]
    pub bars: Option<BarsSection>,
    pub pending_add: BTreeSet<String>,
}

/// A broken live row cannot discard the group's other choices or select a different preset.
fn live_bars<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<BarsSection>, D::Error> {
    let raw = serde_json::Value::deserialize(de)?;
    Ok(Option::<BarsSection>::deserialize(raw).unwrap_or_else(|_| {
        log::warn!("ignoring invalid live button rows");
        None
    }))
}

/// Ignore an unsupported layout engine without abandoning the group's selection.
fn live_engine<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<DockEngine>, D::Error> {
    let raw = serde_json::Value::deserialize(de)?;
    Ok(Option::<DockEngine>::deserialize(raw).unwrap_or_else(|_| {
        log::warn!("ignoring invalid live dock engine");
        None
    }))
}

/// A live journal recovers valid siblings even when a panel has an unknown setting.
fn live_blocks<'de, D: serde::Deserializer<'de>>(de: D) -> Result<BlocksSection, D::Error> {
    use super::ids::kind_of;
    use super::sections::blocks::BlockEntry;
    use serde_json::Value;
    let raw = Value::deserialize(de)?;
    let mut blocks = BlocksSection::default();
    if let Some(entries) = raw.get("entries").and_then(Value::as_object) {
        for (name, value) in entries {
            match BlockEntry::decode_checked(name, value) {
                Ok(entry) if blocks.entries.len() < 64 => {
                    blocks.entries.insert(name.clone(), entry);
                }
                _ => log::warn!("ignoring invalid or excess live block"),
            }
        }
    } else if raw.get("entries").is_some() || !raw.is_object() {
        log::warn!("ignoring invalid live block collection");
    }
    if let Some(shown) = raw.get("shown").and_then(Value::as_array) {
        for item in shown {
            if let Some(name) = item
                .as_str()
                .filter(|n| kind_of(n).is_some() && blocks.shown.len() < 64)
            {
                blocks.shown.push(name.to_owned());
            } else {
                log::warn!("ignoring invalid or excess open panel");
            }
        }
    } else if raw.get("shown").is_some() {
        log::warn!("ignoring invalid open panel list");
    }
    Ok(blocks)
}

impl LiveWorkspace {
    /// A dock dump has no settings, so even a lone live reference needs a capable journal.
    fn wire_format(&self) -> u32 {
        if self.blocks.uses_library()
            || self
                .bars
                .as_ref()
                .is_some_and(|rows| rows.buttons().next().is_some())
        {
            super::format::OWN_FORMAT
        } else if !windows::session::is_empty(&self.window_session) {
            windows::FORMAT
        } else if self.bars.is_some() {
            bars::FORMAT
        } else if self.is_empty() {
            1
        } else {
            2
        }
    }

    /// Omit the entire record for untouched legacy workspaces.
    pub fn is_empty(&self) -> bool {
        windows::session::is_empty(&self.window_session)
            && self.bars.is_none()
            && self.engine.is_none()
            && self.blocks.is_empty()
            && self.pending_add.is_empty()
    }
}

/// Each window owns its manual selection and local edits in either mode.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupPresets {
    #[serde(skip_serializing_if = "LiveWorkspace::is_empty")]
    pub live_manual: LiveWorkspace,
    #[serde(skip_serializing_if = "LiveWorkspace::is_empty")]
    pub live_auto: LiveWorkspace,
    pub active_manual: PresetId,
    pub applied_manual: Option<u64>,
    /// Main and Custom restore from local inputs. An explicit Add request needs a one-shot flag.
    pub pending_auto_add: bool,
    /// Another window deleted this group's selected Manual preset.
    pub pending_manual_apply: bool,
    /// Recomputed from live links on load. A dropped card is not a preset switch.
    #[serde(skip)]
    pub prune_manual: bool,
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
            live_manual: LiveWorkspace::default(),
            live_auto: LiveWorkspace::default(),
            active_manual: MINE_MANUAL.into(),
            applied_manual: None,
            pending_auto_add: false,
            pending_manual_apply: false,
            prune_manual: false,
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
#[derive(Debug, PartialEq)]
pub enum LoadResult {
    Absent,
    Loaded(Box<PresetState>),
    Unreadable,
}

/// Per-window selections and edits, with independent migration snapshots.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, remote = "Self")]
pub struct PresetState {
    /// Definitions have a separate protected file. Snapshots share it until a commit changes it.
    #[serde(skip)]
    pub library: std::sync::Arc<super::library::Library>,
    /// Drafts never participate in resolving a live workspace.
    #[serde(skip_serializing_if = "Drafts::is_empty")]
    pub drafts: Drafts,
    #[serde(skip_serializing_if = "LiveWorkspace::is_empty")]
    pub live_auto: LiveWorkspace,
    pub format: u32,
    pub groups: HashMap<String, GroupPresets>,
    /// Definitions are separate files. The journal stores only edits and selections.
    #[serde(skip)]
    pub users: Vec<super::Preset>,
    /// A file may declare a higher number than its sections require. An older reader
    /// would still refuse that file and repair the selection away.
    #[serde(skip)]
    pub user_formats: std::collections::BTreeMap<String, u32>,
    pub imported: HashSet<PresetId>,
    pub highlight_picker: bool,
    /// Rebuild the transient picker projection only when shared authorities change.
    #[serde(skip)]
    pub revision: u64,
    pub active_auto: PresetId,
    /// A missing Auto definition needs one shared layout installation on the next Auto visit.
    pub pending_auto_apply: bool,
    /// A shared card deletion leaves every window's controls in place.
    #[serde(skip)]
    pub prune_auto: bool,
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

impl Serialize for PresetState {
    /// Staged and ordinary journals must retain the same derived field order.
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for PresetState {
    /// Defer draft validation until the outer format is known, including during staged recovery.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        /// A legacy section can occur in either history branch, independently of the live memory.
        #[derive(Deserialize)]
        struct Journal {
            #[serde(default)]
            drafts: serde_json::Map<String, serde_json::Value>,
            #[serde(flatten, deserialize_with = "PresetState::deserialize")]
            state: PresetState,
        }
        let Journal {
            mut state,
            mut drafts,
        } = Journal::deserialize(d)?;
        if state.format < LOOK_FORMAT {
            for sections in state
                .groups
                .values_mut()
                .flat_map(|group| group.memory.values_mut())
                .chain(state.auto_memory.values_mut())
                .chain(state.profile_memory.values_mut())
                .chain(state.auto_baselines.values_mut())
                .chain(
                    state
                        .baselines
                        .values_mut()
                        .flat_map(|items| items.values_mut()),
                )
            {
                sections.retain(|key, _| !LookSection::is_key(key));
            }
            if let Some(serde_json::Value::Array(records)) = drafts.get_mut("records") {
                super::drafts::discard_legacy_looks(records);
            }
        }
        state.drafts = Drafts::deserialize(serde_json::Value::Object(drafts))
            .map_err(serde::de::Error::custom)?;
        Ok(state)
    }
}

impl Default for PresetState {
    /// Unnumbered legacy journals and empty profiles both start at version one.
    fn default() -> Self {
        Self {
            format: 1,
            library: Default::default(),
            drafts: Drafts::default(),
            live_auto: LiveWorkspace::default(),
            groups: HashMap::new(),
            users: Vec::new(),
            user_formats: Default::default(),
            imported: HashSet::new(),
            highlight_picker: false,
            revision: 0,
            active_auto: MINE_AUTO.into(),
            pending_auto_apply: false,
            prune_auto: false,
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

impl PresetState {
    /// Invalidate cached catalogue rows across windows without serializing a UI counter.
    pub fn invalidate_rows(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// Distinguish an absent profile from an unreadable or unsupported one.
    pub fn load() -> LoadResult {
        let path = paths::presets_state_path();
        if toml_io::is_sealed(&path) {
            return LoadResult::Unreadable;
        }
        Self::load_from(&path)
    }

    /// Validate both the declared number and every section before installing a staged journal.
    pub fn supported(&self) -> bool {
        self.supported_with(self.drafts.has_records())
    }

    /// A predecessor in a recovery marker must obey the same rules as the profile on disk.
    pub fn parse_journal(text: &str) -> Result<Self, PresetError> {
        let state: Self = serde_json::from_str(text)
            .map_err(|error| PresetError::Malformed(error.to_string()))?;
        // The last draft can have failed independent recovery. Its enclosing object still
        // identifies a journal, but it does not excuse a section from another reader.
        let drafts = state.drafts.has_records()
            || (state.format == JOURNAL_FORMAT
                && serde_json::from_str::<serde_json::Value>(text)
                    .is_ok_and(|v| v.get("drafts").is_some_and(serde_json::Value::is_object)));
        if !state.supported_with(drafts) {
            return Err(PresetError::UnsupportedFormat(state.format));
        }
        Ok(state)
    }

    /// Recovery may discard a corrupt draft, but never a feature this build cannot understand.
    fn supported_with(&self, has_drafts: bool) -> bool {
        self.format == 1
            || ((super::format::portable_version(self.format)
                || (self.format == JOURNAL_FORMAT && has_drafts))
                && !self.drafts.unknown_sections
                && self
                    .saved_sections()
                    .all(|(_, sections)| sections.keys().all(|key| codec(key).is_some())))
    }

    /// Version negotiation and reader admission must cover exactly the same saved workspaces.
    fn saved_sections(&self) -> impl Iterator<Item = (&PresetId, &Sections)> {
        self.groups
            .values()
            .flat_map(|group| &group.memory)
            .chain(&self.auto_memory)
            .chain(&self.profile_memory)
            .chain(&self.auto_baselines)
            .chain(self.baselines.values().flatten())
    }

    /// Keep a failed read or decode protected against subsequent writes.
    pub(super) fn load_from(path: &std::path::Path) -> LoadResult {
        Self::load_supported(path, PRESET_FORMAT_VERSION)
    }

    /// An older reader must seal the original file instead of saving its partial projection.
    pub(super) fn load_supported(path: &std::path::Path, supported: u32) -> LoadResult {
        let text = match toml_io::read_config_text(path, "presets.json") {
            Ok(Some(text)) => text,
            Ok(None) => return LoadResult::Absent,
            Err(_) => return LoadResult::Unreadable,
        };
        match Self::parse_journal(&text) {
            Ok(state) if state.format <= supported => {
                return LoadResult::Loaded(Box::new(state));
            }
            Ok(state) => log::warn!("unsupported presets.json format {}", state.format),
            Err(error) => log::warn!("invalid presets.json: {error}"),
        }
        toml_io::preserve_unreadable_config(path);
        LoadResult::Unreadable
    }

    /// An older reader must restore every selected definition, live workspace, edit and undo step.
    pub(super) fn wire_format(&self) -> u32 {
        let mut version = self.live_auto.wire_format();
        let mut referenced = HashSet::from([&self.active_auto]);
        for kept in self.drafts.iter() {
            version = version
                .max(JOURNAL_FORMAT)
                .max(kept.record.draft.wire_format());
            referenced.insert(&kept.preset().id);
            referenced.extend(kept.previous.iter());
        }
        for group in self.groups.values() {
            version = version
                .max(group.live_manual.wire_format())
                .max(group.live_auto.wire_format());
            referenced.insert(&group.active_manual);
        }
        for (id, sections) in self.saved_sections() {
            referenced.insert(id);
            version = version.max(format_of(sections));
        }
        for user in &self.users {
            if referenced.contains(&user.id) {
                version = version.max(format_of(&user.sections));
                if let Some(number) = self.user_formats.get(&user.id.0) {
                    version = version.max(*number);
                }
            }
        }
        version
    }

    /// A staged write must hash the same exact bytes as the ordinary persistence worker.
    pub fn journal_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        let mut snapshot = std::borrow::Cow::Borrowed(self);
        let format = self.wire_format();
        if format != self.format {
            snapshot.to_mut().format = format;
        }
        serde_json::to_vec_pretty(snapshot.as_ref())
    }

    /// Atomically persist the snapshot and report failures for deferred retry.
    pub fn save(&self) -> bool {
        let bytes = match self.journal_bytes() {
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

    /// A partial user file can omit its dock. Use the envelope to choose its reset scope.
    pub fn defaults(
        &self,
        group: &str,
        id: &PresetId,
        factory: impl Fn(&PresetId) -> Sections,
    ) -> Sections {
        let mut defaults = self.inherited(group, id, factory);
        self.library.prune(&mut defaults);
        defaults
    }

    /// Keep links until after a sparse override has supplied its dock. An early prune
    /// would leave an inherited tab without the identity needed to remove it.
    fn inherited(
        &self,
        group: &str,
        id: &PresetId,
        factory: impl Fn(&PresetId) -> Sections,
    ) -> Sections {
        let baseline = self.baselines.get(group).and_then(|items| items.get(id));
        let user = self.users.iter().find(|p| &p.id == id);
        let mut defaults = baseline
            .cloned()
            .or_else(|| user.map(|p| p.sections.clone()))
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
        defaults.retain(|key, value| codec(key).is_some() && !windows::is_absent(key, value));
        let mode = if auto_preset(&defaults, id, user) {
            PresetMode::Auto
        } else {
            PresetMode::Manual
        };
        for section in CODECS {
            if section.modes().contains(&mode) && !defaults.contains_key(section.key()) {
                if let Some(value) = section.implicit(&defaults) {
                    defaults.insert(section.key().into(), value);
                }
            }
        }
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
        // A move by an AUTO owner is only an override of a managed set. Rewriting the definition
        // without windows removes that set for peers that still have an old local rectangle.
        if !sections.contains_key(AUTO_WINDOWS.key())
            && !defaults.contains_key(AUTO_WINDOWS.key())
            && !defaults.contains_key(WINDOWS.key())
            && !self
                .groups
                .get(group)
                .and_then(|g| g.live_auto.window_session.as_ref())
                .is_some_and(|s| s.has_panel_change(id))
            && auto_preset(defaults, id, self.users.iter().find(|p| &p.id == id))
        {
            sections.remove(WINDOWS.key());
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
        // A shared disable supersedes every owner's old coordinates. A partial capture that
        // supplies neither key must not clear anything. Null masks even a built-in definition.
        if captured
            .get(AUTO_WINDOWS.key())
            .is_some_and(serde_json::Value::is_null)
        {
            for entry in self.groups.values_mut() {
                if let Some(local) = entry.memory.get_mut(id) {
                    local.remove(WINDOWS.key());
                }
            }
        } else if captured.contains_key(AUTO_WINDOWS.key()) && !captured.contains_key(WINDOWS.key())
        {
            self.forget_section(group, id, WINDOWS.key());
        }
        for (key, mut value) in captured {
            if bars::is_marker(&key, &value) {
                self.forget_section(group, id, &key);
                continue;
            }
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

    /// Consume explicit window removals only after overlaying the defaults. Retain the marker
    /// in memory for future switches and for the comparison with the reset target.
    fn overlay(
        &self,
        group: &str,
        id: &PresetId,
        factory: impl Fn(&PresetId) -> Sections,
    ) -> Sections {
        let mut apply = self.inherited(group, id, factory);
        apply.extend(self.remembered(group, id, &apply));
        if apply
            .get(AUTO_WINDOWS.key())
            .is_some_and(serde_json::Value::is_null)
        {
            apply.remove(WINDOWS.key());
        }
        apply.retain(|key, value| !windows::is_absent(key, value));
        self.library.prune(&mut apply);
        apply
    }

    /// Keep explicit reset requests so an adapter can clear the departing preset's live rows.
    pub fn resolved(
        &self,
        group: &str,
        id: &PresetId,
        factory: impl Fn(&PresetId) -> Sections,
    ) -> Sections {
        let mut apply = self.overlay(group, id, factory);
        for mode in [PresetMode::Manual, PresetMode::Auto] {
            if let Err(error) = bars::reconcile_stored(&mut apply, mode) {
                log::warn!("ignoring invalid remembered button rows: {error}");
                apply.remove(bars::for_mode(mode).key());
            }
        }
        apply
    }

    /// A dock-only reset retains other row edits but retires panels missing from the new layout.
    /// Run after publication so the live records are the ones installed by the dock adapters.
    pub fn reconcile_dock_rows(
        &mut self,
        group: &str,
        mode: PresetMode,
        dock: &Sections,
        factory: impl Fn(&PresetId) -> Sections,
    ) {
        let id = self.active(group, mode);
        // A layout reset replaces just the main dock. The owner may have a local override
        // even in AUTO, so assemble the same layers as a normal switch before retiring rows.
        let mut layout = self.overlay(group, &id, factory);
        layout.extend(dock.clone());
        let (memory, live) = match mode {
            PresetMode::Manual => {
                let Some(entry) = self.groups.get_mut(group) else {
                    return;
                };
                (&mut entry.memory, &mut entry.live_manual)
            }
            PresetMode::Auto => (&mut self.auto_memory, &mut self.live_auto),
        };
        let key = bars::for_mode(mode).key();
        let stored = memory.get_mut(&id).and_then(|s| s.get_mut(key));
        if stored.is_none() && live.bars.is_none() {
            return;
        }
        let Ok(panels) = bars::dock_panels(&layout, mode) else {
            log::warn!("cannot reconcile button rows with invalid dock");
            return;
        };
        if let Some(value) = stored {
            if let Err(error) = bars::reconcile_value(value, &panels) {
                log::warn!("invalid panel rows during dock reset: {error}");
            }
        }
        if let Some(rows) = &mut live.bars {
            if let Err(error) = bars::reconcile(rows, &panels) {
                log::warn!("invalid live panel rows during dock reset: {error}");
            }
        }
    }

    /// Capture only registered sections and overlay remembered values on the destination.
    pub fn switch_plan(
        &mut self,
        group: &str,
        mode: PresetMode,
        to: &PresetId,
        captured: Sections,
        factory: impl Fn(&PresetId) -> Sections,
    ) -> Sections {
        let capture_into = self.active(group, mode);
        if self.undo.as_ref().is_some_and(|undo| {
            undo.group == group || (mode == PresetMode::Auto && undo.preset == capture_into)
        }) {
            self.undo = None;
        }
        if mode == PresetMode::Manual {
            let entry = self.group_mut(group);
            entry.deleted_manual = None;
            windows::session::expire_delete(entry, mode);
            entry.pending_manual_apply = false;
        } else {
            for entry in self.groups.values_mut() {
                windows::session::expire_delete(entry, mode);
            }
            self.pending_auto_apply = false;
        }
        self.remember(group, &capture_into, captured);
        match mode {
            PresetMode::Manual => self.group_mut(group).active_manual = to.clone(),
            PresetMode::Auto => self.active_auto = to.clone(),
        }
        self.resolved(group, to, factory)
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
        let mut defaults = self.inherited(group, id, factory);
        let mut remembered = self.remembered(group, id, &defaults);
        self.library
            .prune_comparison(&mut defaults, &mut remembered);
        for (key, value) in &mut defaults {
            adjust(key, value);
        }
        self.differs(id, &defaults, &remembered)
    }

    /// Compare just one projected capture without cloning unrelated groups or mutating memory.
    pub fn edited_after_capture(
        &self,
        group: &str,
        id: &PresetId,
        factory: impl Fn(&PresetId) -> Sections,
        captured: Sections,
        adjust: impl Fn(&str, &mut serde_json::Value),
    ) -> bool {
        let mut defaults = self.inherited(group, id, factory);
        let mut remembered = self.remembered(group, id, &defaults);
        for (key, value) in captured {
            if codec(&key).is_none()
                || (key == MANUAL_DOCK.key()
                    && self.groups.get(group).is_some_and(|entry| {
                        entry.active_manual == *id && entry.skip_manual_capture
                    }))
                || (key == AUTO_DOCK.key() && self.active_auto == *id && self.skip_auto_capture)
            {
                continue;
            }
            remembered.insert(key, value);
        }
        resolve_book_style(&mut remembered, &defaults);
        self.library
            .prune_comparison(&mut defaults, &mut remembered);
        for (key, value) in defaults.iter_mut().chain(&mut remembered) {
            adjust(key, value);
        }
        self.differs(id, &defaults, &remembered)
    }

    /// The picker and the editor compare identical effective values for the same definition.
    fn differs(&self, id: &PresetId, defaults: &Sections, remembered: &Sections) -> bool {
        let shared = remembered
            .get(AUTO_BLOCKS.key())
            .or_else(|| defaults.get(AUTO_BLOCKS.key()));
        remembered
            .iter()
            .any(|(key, value)| match defaults.get(key) {
                base if key == WINDOWS.key() || key == AUTO_WINDOWS.key() => {
                    let base = base.or_else(|| {
                        (key == WINDOWS.key())
                            .then(|| defaults.get(AUTO_WINDOWS.key()))
                            .flatten()
                    });
                    match base {
                        Some(base) => !WINDOWS.equivalent(base, value),
                        None => !windows::is_absent(key, value),
                    }
                }
                Some(base) if key == BLOCKS.key() => {
                    !BlocksSection::equivalent_over(base, value, shared)
                }
                Some(base) if key == MANUAL_DOCK.key() || key == AUTO_DOCK.key() => {
                    base != value
                        && !super::PresetTopology::deserialize(base)
                            .ok()
                            .zip(super::PresetTopology::deserialize(value).ok())
                            .is_some_and(|(base, live)| base.same_layout(live))
                }
                Some(base) => codec(key).is_some_and(|c| !c.equivalent(base, value)),
                // Every selection resets omitted appearance fields to the application.
                None if LookSection::is_key(key) => {
                    LookSection::read(value) != LookSection::default()
                }
                // Reset cannot change a section omitted by a partial definition.
                None => {
                    !bars::is_marker(key, value)
                        && defaults.is_empty()
                        && !self.users.iter().any(|p| &p.id == id)
                }
            })
    }

    /// Save one undo snapshot and return the full reset plan, including inherited row requests.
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
    pub fn undo_reset(&mut self, generation: u64) -> Option<(String, PresetId)> {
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
        Some((undo.group, undo.preset))
    }
}

#[cfg(test)]
mod tests;
