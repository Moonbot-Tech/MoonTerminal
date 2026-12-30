//! Reversible section deltas. Only the two endpoints own complete snapshots.

use super::super::{MAX_PRESET_BYTES, Preset, PresetTopology, Sections, ids::kind_of, to_json};
use super::{Drawn, EditError, EditView, view};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub(super) const HISTORY: usize = 64;

/// Names, placement generations and copy sources travel with the affected undo step.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Identity {
    /// Absence follows the original definition, including a suffix assigned on delete undo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub added: BTreeMap<String, u64>,
    pub copies: Vec<(u32, u32)>,
}

/// Lengths belong to this window and disappear on restart.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Frame {
    pub sections: Sections,
    pub identity: Identity,
    #[serde(skip)]
    pub drawn: Drawn,
}

/// Absence is distinct from a JSON null in an opaque section.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Delta {
    pub put: Sections,
    pub remove: BTreeSet<String>,
    identity: Option<Identity>,
    #[serde(skip)]
    drawn: Drawn,
}

impl Delta {
    /// Store the destination's changed values only.
    pub fn between(from: &Frame, to: &Frame) -> Self {
        Self {
            put: to
                .sections
                .iter()
                .filter(|(k, v)| from.sections.get(*k) != Some(*v))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            remove: from
                .sections
                .keys()
                .filter(|k| !to.sections.contains_key(*k))
                .cloned()
                .collect(),
            identity: (from.identity != to.identity).then(|| to.identity.clone()),
            drawn: to.drawn.clone(),
        }
    }

    /// Replay without reissuing a name or set number.
    pub fn apply(&self, to: &mut Frame) {
        for key in &self.remove {
            to.sections.remove(key);
        }
        to.sections.extend(self.put.clone());
        if let Some(identity) = &self.identity {
            to.identity.clone_from(identity);
        }
        to.drawn.clone_from(&self.drawn);
    }

    /// Skip one intermediate frame without losing the route to the original.
    fn prepend(&mut self, earlier: &Self) {
        for (k, v) in &earlier.put {
            if !self.remove.contains(k) {
                self.put.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        self.remove.extend(
            earlier
                .remove
                .iter()
                .filter(|k| !self.put.contains_key(*k))
                .cloned(),
        );
        if self.identity.is_none() {
            self.identity.clone_from(&earlier.identity);
        }
    }
}

/// Persist only the admitted state, never an in-progress pointer gesture.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Journal {
    pub start: Preset,
    pub detached: Vec<String>,
    pub seed: u64,
    pub numbers: super::TabNumbers,
    pub generation: u64,
    pub current: Frame,
    pub undo: VecDeque<Delta>,
    pub redo: Vec<Delta>,
}

/// Validate names independently of whether a detached panel has a known home.
pub(super) fn check_detached(detached: &[String]) -> Result<(), EditError> {
    if detached.len() > 64
        || detached
            .iter()
            .enumerate()
            .any(|(i, n)| kind_of(n).is_none() || detached[..i].contains(n))
    {
        return Err(EditError::InvalidDetached);
    }
    Ok(())
}

impl Journal {
    /// Coalesce keystrokes without copying the section payload. A suggested suffix can
    /// refine the latest typed label, but never absorb an intervening layout gesture.
    pub fn rename(&mut self, name: Option<String>, continuing: bool) -> bool {
        let current = &self.current.identity;
        if current.name == name {
            return continuing;
        }
        let previous = self
            .undo
            .back()
            .filter(|d| d.put.is_empty() && d.remove.is_empty())
            .and_then(|d| d.identity.as_ref())
            .filter(|old| {
                old.added == current.added
                    && old.copies == current.copies
                    && old.name != current.name
            });
        if let Some(old) = previous.filter(|_| continuing) {
            if old.name == name {
                self.current.identity.name = name;
                self.undo.pop_back();
                return false;
            }
        } else {
            self.undo.push_back(Delta {
                put: Sections::new(),
                remove: BTreeSet::new(),
                identity: Some(current.clone()),
                drawn: self.current.drawn.clone(),
            });
            self.bound();
            self.redo.clear();
        }
        self.current.identity.name = name;
        true
    }

    /// Resolve actual stack addresses only in the working projection.
    pub fn visible(&self, sections: &Sections, detached: &[String]) -> Result<EditView, EditError> {
        let mut view = EditView::visible(self.start.mode, sections, detached)?;
        view.resolve_numbers(&self.numbers);
        Ok(view)
    }

    /// The caller can supply numbers only for known chart hosts and bounded tabs.
    pub fn check_numbers(&self) -> Result<(), EditError> {
        if self.numbers.len() > 64
            || self.numbers.iter().any(|(host, tabs)| {
                kind_of(host) != Some(super::super::ids::BlockKind::Chart)
                    || tabs.len() > 16
                    || tabs
                        .iter()
                        .any(|(id, n)| id.is_empty() || *n > i32::MAX as u32)
            })
        {
            return Err(EditError::InvalidSection("chart_tabs".into()));
        }
        Ok(())
    }

    /// Reserve names from both history branches, closed sides and local settings.
    pub fn reserved(&self) -> BTreeSet<String> {
        let j = self;
        let mut names = BTreeSet::new();
        for version in j.versions() {
            let key = view::keys(j.start.mode).0;
            if let Some(dock) = version
                .get(key)
                .and_then(|v| PresetTopology::deserialize(v).ok())
            {
                names.extend(dock.panel_names());
            }
            for k in ["blocks", "auto_blocks"] {
                if let Some(entries) = version
                    .get(k)
                    .and_then(|s| s.get("entries"))
                    .and_then(Value::as_object)
                {
                    names.extend(entries.keys().cloned());
                }
            }
        }
        names
    }

    /// Use the writer's exact envelope, indentation and implicit-section rules.
    pub fn check(&self, sections: &Sections) -> Result<(), EditError> {
        let definition = Preset {
            sections: sections.clone(),
            id: self.start.id.clone(),
            mode: self.start.mode,
            name: self.start.name.clone(),
            description: self.start.description.clone(),
        };
        if to_json(&definition).len() > MAX_PRESET_BYTES {
            return Err(EditError::Limit);
        }
        view::validate(definition.mode, sections)
    }

    /// Reconstruct both branches from the cursor. A malformed future step cannot hide in redo.
    pub fn validate(&self) -> Result<(), EditError> {
        check_detached(&self.detached)?;
        self.check_numbers()?;
        if self.undo.len() + self.redo.len() > HISTORY {
            return Err(EditError::Limit);
        }
        self.check(&self.start.sections)?;
        self.validate_frame(&self.current)?;
        for branch in [
            self.undo.iter().rev().collect::<Vec<_>>(),
            self.redo.iter().rev().collect(),
        ] {
            let mut cursor = self.current.clone();
            for delta in branch {
                if delta.remove.iter().any(|k| delta.put.contains_key(k)) {
                    return Err(EditError::Limit);
                }
                delta.apply(&mut cursor);
                self.validate_frame(&cursor)?;
            }
        }
        Ok(())
    }

    /// Invalid placement generations and conflicting copy destinations cannot be replayed.
    fn validate_frame(&self, frame: &Frame) -> Result<(), EditError> {
        self.check(&frame.sections)?;
        let view = EditView::visible(self.start.mode, &frame.sections, &[])?;
        let names = view.dock.panel_names();

        let mut targets = BTreeSet::new();
        if frame
            .identity
            .added
            .iter()
            .any(|(name, id)| !names.contains(name) || *id == 0 || *id > self.generation)
            || frame
                .identity
                .copies
                .iter()
                .any(|&(from, to)| from == to || !targets.insert(to) || to > i32::MAX as u32)
        {
            return Err(EditError::Limit);
        }
        Ok(())
    }

    /// All versions of each section occur at an endpoint or in a stored delta.
    pub fn versions(&self) -> impl Iterator<Item = &Sections> {
        [&self.start.sections, &self.current.sections]
            .into_iter()
            .chain(self.undo.iter().chain(&self.redo).map(|d| &d.put))
    }

    /// Merge the two oldest deltas so undo can still reach the exact start.
    pub fn bound(&mut self) {
        if self.undo.len() > HISTORY {
            if let Some(expired) = self.undo.remove(1) {
                if let Some(first) = self.undo.front_mut() {
                    first.prepend(&expired);
                }
            }
        }
    }
}
