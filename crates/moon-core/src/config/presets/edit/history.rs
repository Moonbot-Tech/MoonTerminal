//! Reversible section deltas. Only the two endpoints own complete snapshots.

use super::super::{
    DockId, MAX_PRESET_BYTES, Preset, PresetTopology, SectionCodec, Sections, WindowsSection,
    ids::kind_of,
    sections::{
        bars,
        windows::{AUTO_WINDOWS, WINDOWS, WorkspaceDocks},
    },
    to_json,
};
use super::{Drawn, EditError, EditView, view};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

pub(super) const HISTORY: usize = 64;

/// Names, placement generations and copy sources travel with the affected undo step.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Identity {
    /// Sparse library edits belong to the same step as the placement that created them.
    #[serde(
        default,
        skip_serializing_if = "crate::config::presets::library::Edits::is_empty"
    )]
    pub library: super::super::library::Edits,
    /// Absence follows the original definition, including a suffix assigned on delete undo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub added: BTreeMap<String, u64>,
    pub copies: Vec<(u32, u32)>,
    /// Only a deliberate map move can position a running terminal on Done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_drag: Option<MainDrag>,
}

/// Returning the terminal to its real position also restores an absent or stale saved hint.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MainDrag {
    pub previous: Option<crate::config::layout::GeomRect>,
}

/// Keep return reservations past the undo bound without duplicating them in every delta.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WindowHome {
    pub taken: BTreeSet<String>,
    pub sections: Sections,
}

impl WindowHome {
    /// Old drafts and edits without captured panels keep their exact journal shape.
    fn is_empty(&self) -> bool {
        self.taken.is_empty() && self.sections.is_empty()
    }
}

/// Lengths belong to this window and disappear on restart.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Frame {
    pub sections: Sections,
    pub identity: Identity,
    #[serde(default, skip_serializing_if = "WindowHome::is_empty")]
    pub home: Arc<WindowHome>,
    #[serde(skip)]
    pub drawn: Drawn,
    #[serde(skip)]
    pub window_drawn: BTreeMap<uuid::Uuid, Drawn>,
}

impl Frame {
    /// Divider paths start at zero in every dock. Release lengths never cross that boundary.
    pub fn lengths(&self, target: DockId) -> &Drawn {
        static EMPTY: Drawn = Drawn::new();
        match target {
            DockId::Main => &self.drawn,
            DockId::Window(id) => self.window_drawn.get(&id).unwrap_or(&EMPTY),
        }
    }

    /// Keep a divider release with its dock until that split changes.
    pub fn lengths_mut(&mut self, target: DockId) -> &mut Drawn {
        match target {
            DockId::Main => &mut self.drawn,
            DockId::Window(id) => self.window_drawn.entry(id).or_default(),
        }
    }

    /// A cross-window move can collapse splits at both ends.
    pub fn retain_drawn(&mut self, before: &EditView, after: &EditView) {
        super::ops::retain_drawn(&mut self.drawn, &before.dock.center, &after.dock.center);
        self.window_drawn.retain(|id, held| {
            let target = DockId::Window(*id);
            if let (Some(a), Some(b)) = (before.dock_for(target), after.dock_for(target)) {
                super::ops::retain_drawn(held, &a.center, &b.center);
                return !held.is_empty();
            }
            false
        });
    }
}

/// Absence is distinct from a JSON null in an opaque section.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Delta {
    pub put: Sections,
    pub remove: BTreeSet<String>,
    identity: Option<Identity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    home: Option<Arc<WindowHome>>,
    #[serde(skip)]
    drawn: Drawn,
    #[serde(skip)]
    window_drawn: BTreeMap<uuid::Uuid, Drawn>,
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
            home: (from.home != to.home).then(|| to.home.clone()),
            drawn: to.drawn.clone(),
            window_drawn: to.window_drawn.clone(),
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
        if let Some(home) = &self.home {
            to.home.clone_from(home);
        }
        to.drawn.clone_from(&self.drawn);
        to.window_drawn.clone_from(&self.window_drawn);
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
        if self.home.is_none() {
            self.home.clone_from(&earlier.home);
        }
    }
}

/// Persist only the admitted state, never an in-progress pointer gesture.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Journal {
    /// A projection against this computer's library. Keep the actual deltas intact so
    /// undoing a shared deletion can immediately restore the original positions.
    #[serde(skip)]
    pub missing: BTreeSet<super::super::library::LibraryId>,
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
        || detached.iter().enumerate().any(|(i, n)| {
            (kind_of(n).is_none() && !bars::panel_name(n)) || detached[..i].contains(n)
        })
    {
        return Err(EditError::InvalidDetached);
    }
    Ok(())
}

impl Journal {
    /// A measured f32 becomes an exact f64 in a JSON value. Reading the journal's decimal
    /// spelling can shift that value by one f64 unit. Recover the native geometry only if
    /// serializing it and parsing it again reproduces the complete input, omissions included.
    pub fn recover_window_lengths(&mut self) {
        if !self
            .versions()
            .any(|s| s.contains_key(WINDOWS.key()) || s.contains_key(AUTO_WINDOWS.key()))
        {
            return;
        }
        let layout = view::keys(self.start.mode).0;
        let recover = |sections: &mut Sections| {
            for key in [layout, WINDOWS.key(), AUTO_WINDOWS.key()] {
                let Some(raw) = sections.get_mut(key) else {
                    continue;
                };
                let typed = if key == layout {
                    PresetTopology::deserialize(&*raw).and_then(serde_json::to_value)
                } else {
                    WindowsSection::deserialize(&*raw).and_then(serde_json::to_value)
                };
                let Ok(native) = typed else { continue };
                if native != *raw
                    && serde_json::from_str::<Value>(&native.to_string()).is_ok_and(|v| v == *raw)
                {
                    *raw = native;
                }
            }
        };
        recover(&mut self.start.sections);
        recover(&mut self.current.sections);
        recover(&mut Arc::make_mut(&mut self.current.home).sections);
        for delta in self.undo.iter_mut().chain(&mut self.redo) {
            recover(&mut delta.put);
            if let Some(home) = &mut delta.home {
                recover(&mut Arc::make_mut(home).sections);
            }
        }
    }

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
                    && old.library == current.library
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
                home: None,
                drawn: self.current.drawn.clone(),
                window_drawn: self.current.window_drawn.clone(),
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
        if !self.missing.is_empty() {
            let missing: BTreeSet<_> = view
                .blocks
                .entries
                .iter()
                .filter(|(_, entry)| {
                    entry
                        .library_id()
                        .is_some_and(|id| self.missing.contains(&id))
                })
                .map(|(name, _)| name.clone())
                .collect();
            view.dock.retain_panels(|name| !missing.contains(name));
            view.blocks
                .entries
                .retain(|name, _| !missing.contains(name));
            view.blocks.shown.retain(|name| !missing.contains(name));
        }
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
        names.extend(j.detached.iter().filter(|n| bars::panel_name(n)).cloned());
        for version in j.versions() {
            names.extend(bars::reserved_panels(version).cloned());
            if let Ok(workspace) = WorkspaceDocks::read(version, j.start.mode) {
                names.extend(workspace.all().flat_map(|d| d.tree.panel_names()));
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
        frame
            .identity
            .library
            .validate()
            .map_err(|_| EditError::InvalidSection("library".into()))?;
        self.check(&frame.sections)?;
        let view = EditView::visible(self.start.mode, &frame.sections, &[])?;
        if !frame.home.is_empty() {
            if view.windows.is_none()
                || frame.home.taken.len() > super::super::sections::windows::MAX_BLOCKS
                || frame
                    .home
                    .taken
                    .iter()
                    .any(|name| !super::super::sections::valid_identifier(name))
                || frame
                    .home
                    .sections
                    .keys()
                    .any(|k| !WindowHome::owns(self.start.mode, k))
            {
                return Err(EditError::InvalidDetached);
            }
            self.check(&frame.home.sections)?;
        }
        let names = view.panel_names();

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

    /// Rebase every stored identity and discard steps that now reproduce their predecessor.
    /// Delta order runs backwards from the cursor on both branches.
    pub fn rebase_library(&mut self, live: &super::super::library::Library) {
        let current = &mut self.current.identity;
        current.library.rebase(live);
        for identity in self
            .undo
            .iter_mut()
            .chain(&mut self.redo)
            .filter_map(|d| d.identity.as_mut())
        {
            identity.library.rebase(live);
        }

        /// A pure identity step can become empty when another window has applied that edit.
        fn redundant<'a>(
            mut from: &'a Identity,
            path: impl ExactSizeIterator<Item = &'a Delta> + DoubleEndedIterator,
        ) -> Vec<usize> {
            let mut drop = Vec::new();
            for (i, delta) in path.enumerate().rev() {
                if let Some(to) = &delta.identity {
                    if to == from && delta.put.is_empty() && delta.remove.is_empty() {
                        drop.push(i);
                    }
                    from = to;
                }
            }
            drop
        }
        for i in redundant(current, self.undo.iter()) {
            self.undo.remove(i);
        }
        for i in redundant(current, self.redo.iter()) {
            self.redo.remove(i);
        }
    }

    /// A library-only edit can survive in redo even when no placement ever changed.
    pub fn has_library_history(&self) -> bool {
        !self.current.identity.library.is_empty()
            || self
                .undo
                .iter()
                .chain(&self.redo)
                .any(|d| d.identity.as_ref().is_some_and(|i| !i.library.is_empty()))
    }

    /// All versions of each section occur at an endpoint or in a stored delta.
    pub fn versions(&self) -> impl Iterator<Item = &Sections> {
        [&self.start.sections, &self.current.sections]
            .into_iter()
            .chain(self.undo.iter().chain(&self.redo).map(|d| &d.put))
            .chain(std::iter::once(&self.current.home.sections))
            .chain(
                self.undo
                    .iter()
                    .chain(&self.redo)
                    .filter_map(|d| Some(&d.home.as_ref()?.sections)),
            )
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
