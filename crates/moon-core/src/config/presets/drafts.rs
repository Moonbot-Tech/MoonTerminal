//! Unfinished work belongs to the local journal, never to a live section or portable preset.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{MINE_MANUAL, Preset, PresetId, PresetMode, edit::DraftRecord, to_json};

/// A pre-editor reader seals this journal even if every live workspace still uses format one.
pub(super) const JOURNAL_FORMAT: u32 = 3;

/// A personal definition starts as measured f32 values, later as generic JSON numbers.
/// Rebuild its typed layout and chart preferences so both reads use the original precision.
pub fn definition_hash(preset: &Preset) -> String {
    let mut definition = std::borrow::Cow::Borrowed(preset);
    if matches!(preset.id.0.as_str(), super::MINE_MANUAL | super::MINE_AUTO) {
        for (key, value) in &mut definition.to_mut().sections {
            let typed = match key.as_str() {
                "manual_dock" | "auto_dock" => super::PresetTopology::deserialize(&*value)
                    .ok()
                    .map(|tree| serde_json::json!(tree)),
                "chart_view" => super::sections::chart_view::ChartViews::deserialize(&*value)
                    .ok()
                    .map(|views| serde_json::json!(views)),
                _ => None,
            };
            if let Some(typed) = typed {
                *value = typed;
            }
        }
    }
    format!("{:x}", Sha256::digest(to_json(&definition).as_bytes()))
}

/// A provisional capture can outlive its native handle before the first desktop switch.
/// These local addresses stay with undo history and never enter a portable definition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CapturedWindow {
    Panel {
        group: String,
        panel: String,
    },
    Chart {
        group: String,
        address: super::sections::windows::session::ChartOrigin,
    },
}

/// One provisional or saved identity, with the most recently typed name and full history.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeptDraft {
    /// MANUAL returns to the originating window. AUTO can continue in any group.
    pub group: Option<String>,
    /// A new preset has no definition. Its live source remains selected until commit.
    pub previous: Option<PresetId>,
    pub name: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub captured: BTreeMap<uuid::Uuid, CapturedWindow>,
    /// Cloning the journal for a picker or autosave must not copy every undo frame.
    pub record: Arc<DraftRecord>,
    /// Only the open strip consults this comparison. It has no wire representation.
    #[serde(skip)]
    reset: Mutex<Option<(u64, bool)>>,
}

impl Clone for KeptDraft {
    /// Persistence snapshots share history but never the strip's cached comparison.
    fn clone(&self) -> Self {
        Self {
            group: self.group.clone(),
            previous: self.previous.clone(),
            name: self.name.clone(),
            captured: self.captured.clone(),
            record: self.record.clone(),
            reset: Default::default(),
        }
    }
}

impl KeptDraft {
    /// Open a journal-compatible history while keeping the original file's identity hash.
    pub fn new(
        group: Option<String>,
        previous: Option<PresetId>,
        name: String,
        mut record: DraftRecord,
    ) -> Self {
        record.draft.prepare_for_journal();
        Self {
            group,
            previous,
            name,
            captured: BTreeMap::new(),
            record: Arc::new(record),
            reset: Default::default(),
        }
    }

    /// Frames can reuse the comparison until this history is replaced or the catalogue changes.
    pub fn cached_reset(&self, revision: u64, compute: impl FnOnce() -> bool) -> bool {
        let mut cached = self
            .reset
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((_, enabled)) = cached.filter(|(old, _)| *old == revision) {
            return enabled;
        }
        let enabled = compute();
        *cached = Some((revision, enabled));
        enabled
    }

    /// Use the identity inside the admitted history rather than a second mutable key.
    pub fn preset(&self) -> &Preset {
        self.record.draft.preset()
    }

    /// Reject a provisional identity reused by an import, or a stale history for an old file.
    pub fn applies_to(&self, definition: Option<&Preset>) -> bool {
        match (self.previous.as_ref(), definition) {
            // A provisional capture has no external file. Its serialized pixel fractions can
            // round differently on load without any change of identity.
            (Some(_), None) => true,
            (None, Some(p)) => self.record.matches(&p.id, p.mode, &definition_hash(p)),
            _ => false,
        }
    }

    /// Undo can change both the stored identity and the suffix without replacing a typed rename.
    pub(super) fn restore(&mut self, definition: &Preset) {
        if let super::PresetName::Text(name) = &definition.name {
            if self.preset().name == super::PresetName::Text(self.name.clone()) {
                self.name.clone_from(name);
            }
        }
        let record = Arc::make_mut(&mut self.record);
        record.draft.remap(definition);
        record.definition_hash = definition_hash(definition);
    }
}

impl PartialEq for KeptDraft {
    /// Compare persisted state only. Window-local divider holds disappear on restart.
    fn eq(&self, other: &Self) -> bool {
        self.group == other.group
            && self.previous == other.previous
            && self.name == other.name
            && self.captured == other.captured
            && (Arc::ptr_eq(&self.record, &other.record)
                || serde_json::to_value(&self.record).ok()
                    == serde_json::to_value(&other.record).ok())
    }
}

/// Strip only section addresses before an obsolete cross-mode key can invalidate a whole history.
pub(super) fn discard_legacy_looks(records: &mut [Value]) {
    use super::sections::look::LookSection;
    let clean = |value: &mut Value| {
        if let Some(fields) = value.as_object_mut() {
            fields.retain(|key, _| !LookSection::is_key(key));
        }
    };
    for history in records
        .iter_mut()
        .filter_map(|r| r.pointer_mut("/record/draft"))
    {
        for path in ["/start/sections", "/current/sections"] {
            if let Some(fields) = history.pointer_mut(path) {
                clean(fields);
            }
        }
        for branch in ["undo", "redo"] {
            if let Some(Value::Array(steps)) = history.get_mut(branch) {
                for step in steps {
                    if let Some(put) = step.get_mut("put") {
                        clean(put);
                    }
                    if let Some(Value::Array(keys)) = step.get_mut("remove") {
                        keys.retain(|key| !key.as_str().is_some_and(LookSection::is_key));
                    }
                }
            }
        }
    }
}

/// Inspect the wire keys before per-record repair can discard an unfamiliar history.
/// Only section maps and removal lists carry keys. Other objects hold arbitrary user data.
fn unknown_history_section(item: &Value) -> bool {
    let Some(history) = item.pointer("/record/draft") else {
        return false;
    };
    let unknown = |map: &Value| {
        map.as_object()
            .is_some_and(|sections| sections.keys().any(|key| super::codec(key).is_none()))
    };
    ["/start/sections", "/current/sections"]
        .into_iter()
        .filter_map(|path| history.pointer(path))
        .any(unknown)
        || ["undo", "redo"]
            .into_iter()
            .filter_map(|key| history.get(key).and_then(Value::as_array))
            .flatten()
            .any(|delta| {
                delta.get("put").is_some_and(unknown)
                    || delta
                        .get("remove")
                        .and_then(Value::as_array)
                        .is_some_and(|keys| {
                            keys.iter()
                                .filter_map(Value::as_str)
                                .any(|key| super::codec(key).is_none())
                        })
            })
}

/// Retain a capability failure independently of malformed and duplicate draft records.
#[derive(Default, Deserialize)]
#[serde(default)]
struct StoredDrafts {
    records: Value,
    widened: HashSet<PresetId>,
}

impl From<StoredDrafts> for Drafts {
    /// One broken history must not discard the user's other unfinished windows.
    fn from(raw: StoredDrafts) -> Self {
        let mut keys = HashSet::new();
        let mut drafts = Self {
            widened: raw.widened,
            ..Self::default()
        };
        for value in raw.records.as_array().into_iter().flatten().rev() {
            drafts.unknown_sections |= unknown_history_section(value);
            if let Ok(item) = KeptDraft::deserialize(value) {
                let preset = item.preset();
                let owner = item.group.clone().filter(|_| preset.id.0 == MINE_MANUAL);
                if (preset.mode == PresetMode::Manual) == item.group.is_some()
                    && keys.insert((preset.id.clone(), preset.mode, owner))
                {
                    drafts.records.push(item);
                    continue;
                }
            }
            log::warn!("ignoring invalid or duplicate preset draft");
        }
        drafts.records.reverse();
        drafts
    }
}

/// A frame can reuse both a match and an empty result. The public window registrations
/// can change independently of the records, and a reload can repair a definition.
#[derive(Debug, Default)]
struct ResumeCache {
    revision: u64,
    open: HashMap<String, (PresetId, PresetMode)>,
    choices: HashMap<PresetMode, HashMap<String, Option<usize>>>,
}

/// The last changed draft is offered first. Sanitization provenance survives a restart and undo.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(from = "StoredDrafts")]
pub struct Drafts {
    /// Live owners are window registrations only. A restart makes every draft resumable.
    #[serde(skip)]
    pub open: HashMap<String, (PresetId, PresetMode)>,
    #[serde(skip)]
    resume: Mutex<ResumeCache>,
    /// The enclosing version decides whether legacy opaque keys are allowed.
    #[serde(skip)]
    pub(super) unknown_sections: bool,
    records: Vec<KeptDraft>,
    #[serde(skip_serializing_if = "HashSet::is_empty")]
    pub widened: HashSet<PresetId>,
}

impl Clone for Drafts {
    /// A snapshot can outlive every window and must make its own eligibility decisions.
    fn clone(&self) -> Self {
        Self {
            open: self.open.clone(),
            unknown_sections: self.unknown_sections,
            records: self.records.clone(),
            widened: self.widened.clone(),
            resume: Default::default(),
        }
    }
}

impl PartialEq for Drafts {
    /// Rendering a notice never dirties the journal.
    fn eq(&self, other: &Self) -> bool {
        self.open == other.open && self.records == other.records && self.widened == other.widened
    }
}

impl Drafts {
    /// Omit the optional journal field only when both the histories and provenance are empty.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty() && self.widened.is_empty()
    }

    /// Older readers can ignore import provenance, but must protect a real undo history.
    pub(super) fn has_records(&self) -> bool {
        !self.records.is_empty()
    }

    /// Walk in last-write order for comparison set reservations and journal reconciliation.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &KeptDraft> {
        self.records.iter()
    }

    /// An undo or resumed copy must not collide with a set issued to a live chart.
    pub fn sets(&self, group: &str) -> impl Iterator<Item = u32> {
        self.records
            .iter()
            .filter(|d| d.group.as_deref().is_none_or(|owner| owner == group))
            .flat_map(|d| d.record.draft.declared_sets())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
    }

    /// Named definitions have a single history. Only personal MANUAL baselines vary by group.
    pub fn same_owner(id: &PresetId, left: &str, right: &str) -> bool {
        id.0 != MINE_MANUAL || left == right
    }

    /// Validate a resume candidate once per catalogue or history change, never on every draw.
    pub fn resumable(
        &self,
        group: &str,
        mode: PresetMode,
        revision: u64,
        valid: impl Fn(&KeptDraft) -> bool,
    ) -> Option<&KeptDraft> {
        if self.records.is_empty() {
            return None;
        }
        let mut cache = self
            .resume
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cache.revision != revision || cache.open != self.open {
            cache.choices.clear();
            cache.open.clone_from(&self.open);
            cache.revision = revision;
        }
        let choices = cache.choices.entry(mode).or_default();
        if let Some(index) = choices.get(group) {
            return index.and_then(|i| self.records.get(i));
        }
        let index = self.records.iter().rposition(|item| {
            item.preset().mode == mode
                && item.group.as_deref().is_none_or(|g| g == group)
                && !self.open.iter().any(|(owner, (id, m))| {
                    *m == mode && *id == item.preset().id && Self::same_owner(id, owner, group)
                })
                && valid(item)
        });
        choices.insert(group.to_owned(), index);
        index.and_then(|i| self.records.get(i))
    }

    /// Locate a group-scoped or shared history without using the display name as a key.
    fn position(&self, id: &PresetId, mode: PresetMode, group: Option<&str>) -> Option<usize> {
        let mut matches = self.records.iter().enumerate().rev().filter(|(_, r)| {
            r.preset().mode == mode
                && &r.preset().id == id
                && group.is_none_or(|group| {
                    Self::same_owner(id, r.group.as_deref().unwrap_or_default(), group)
                })
        });
        let (index, _) = matches.next()?;
        (group.is_some() || id.0 != MINE_MANUAL || matches.next().is_none()).then_some(index)
    }

    /// A lookup without an owner must never guess between personal histories.
    pub fn get(&self, id: &PresetId, mode: PresetMode) -> Option<&KeptDraft> {
        self.records.get(self.position(id, mode, None)?)
    }

    /// A named edit follows its writer. A personal one never leaves its baseline.
    pub fn get_in(&self, id: &PresetId, mode: PresetMode, group: &str) -> Option<&KeptDraft> {
        self.records.get(self.position(id, mode, Some(group))?)
    }

    /// Replace the previous edit of this identity only.
    pub fn put(&mut self, mut item: KeptDraft) {
        self.take_in(
            &item.preset().id,
            item.preset().mode,
            item.group.as_deref().unwrap_or_default(),
        );
        item.reset = Default::default();
        self.resume = Default::default();
        self.records.push(item);
    }

    /// Deleting a user file removes the history of the corresponding shared definition.
    pub fn take(&mut self, id: &PresetId, mode: PresetMode) -> Option<KeptDraft> {
        let index = self.position(id, mode, None)?;
        self.resume = Default::default();
        Some(self.records.remove(index))
    }

    /// Cancel and Save remove only the history reached from this window.
    pub fn take_in(&mut self, id: &PresetId, mode: PresetMode, group: &str) -> Option<KeptDraft> {
        let index = self.position(id, mode, Some(group))?;
        self.resume = Default::default();
        Some(self.records.remove(index))
    }

    /// Only call after pruning invalid records against the pre-migration definitions.
    /// Seeding chart settings or detached slots changes "Mine", never its undo history.
    pub fn refresh_personal_baselines(
        &mut self,
        state: &super::PresetState,
        auto_owner: Option<&str>,
    ) {
        for item in &mut self.records {
            let source = item.preset();
            let group = match source.id.0.as_str() {
                MINE_MANUAL => item.group.as_deref(),
                super::MINE_AUTO => auto_owner,
                _ => continue,
            };
            let Some(group) = group else { continue };
            if !state
                .baselines
                .get(group)
                .is_some_and(|bases| bases.contains_key(&source.id))
            {
                continue;
            }
            let definition = Preset {
                sections: state.defaults(group, &source.id, |_| Default::default()),
                ..source.clone()
            };
            Arc::make_mut(&mut item.record).definition_hash = definition_hash(&definition);
            item.reset = Default::default();
        }
        self.resume = Default::default();
    }

    /// Reconcile after the catalogue is known so provisional and missing presets stay distinct.
    pub fn retain(&mut self, keep: impl Fn(&KeptDraft) -> bool) -> bool {
        let before = self.records.len();
        self.resume = Default::default();
        self.records.retain(keep);
        before != self.records.len()
    }
}

#[cfg(test)]
mod tests;
