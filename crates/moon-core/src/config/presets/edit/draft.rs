//! A reversible editor over a portable preset and a window-local projection.

mod button_rows;
mod own;

use super::super::{
    DockId, Preset, PresetId, PresetMode, PresetName, PresetTopology, SectionCodec, Sections,
    allocate::Slot,
    codec,
    ids::{BlockKind, kind_of},
    library::Library,
    sections::{
        bars,
        look::LookSection,
        windows::{AUTO_WINDOWS, WINDOWS},
    },
};
use super::{
    Area, Changes, Divider, EditError, EditOp, EditView, Landing, NodePath, Refusal, Source,
    WindowOp, WindowRefusal,
    bars::BarOp,
    changes, fold,
    history::{Delta, Frame, HISTORY, Journal, check_detached},
    ops::{self, Layout},
    place, view,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[cfg(feature = "test-support")]
thread_local! {
    /// Count full section exports on the editor thread, independently of other windows' tests.
    static SECTION_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Lengths in child order, keyed by visible split path. Only matching extents use them.
pub type Drawn = BTreeMap<NodePath, Vec<f32>>;

/// Host name to tab id to actual stack number at entry, for strips without stored addresses.
pub type TabNumbers = BTreeMap<String, BTreeMap<String, u32>>;

/// The window adopts the final projection after applying the portable changes.
#[derive(Clone, Debug)]
pub struct Save {
    pub changes: Changes,
    pub slots: Vec<Slot>,
}

/// Preset identity and import provenance survive a kept editing session.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftRecord {
    pub definition_hash: String,
    pub import_widened: bool,
    pub draft: Draft,
}

impl DraftRecord {
    /// A renamed preset keeps its id. Replacing the definition invalidates the old record.
    pub fn matches(&self, id: &PresetId, mode: PresetMode, hash: &str) -> bool {
        let start = &self.draft.journal.start;
        &start.id == id && start.mode == mode && self.definition_hash == hash
    }
}

/// A reused name does not authorize mounting the original live entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockState {
    Unchanged,
    Changed,
    New(u64),
}

/// The first sample owns the history boundary, even if it did not move.
#[derive(Clone, Debug)]
struct Gesture {
    /// Only a divider has a node address. The workspace scale owns the other gesture.
    split: Option<(NodePath, usize)>,
    press: Frame,
    view: EditView,
    redo: Option<Vec<Delta>>,
    oldest: Option<(Delta, Delta)>,
}

impl Gesture {
    /// Undo even the bounded-history merge when a gesture is rolled back.
    fn restore(&mut self, j: &mut Journal, view: &mut EditView) {
        j.undo.pop_back();
        if let Some((first, second)) = self.oldest.take() {
            j.undo.pop_front();
            j.undo.push_front(second);
            j.undo.push_front(first);
        }
        j.redo = self.redo.take().unwrap_or_default();
        j.current.clone_from(&self.press);
        view.clone_from(&self.view);
    }
}

/// Only consecutive keystrokes in this field may replace the latest history step.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Rename {
    Preset,
    Panel(String),
}

/// A draft belongs to one workspace and never writes through to its preset.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "Journal")]
pub struct Draft {
    #[serde(flatten)]
    journal: Journal,
    #[serde(skip)]
    view: EditView,
    #[serde(skip)]
    original: EditView,
    #[serde(skip)]
    gesture: Option<Gesture>,
    #[serde(skip)]
    renaming: Option<Rename>,
    /// Opening a window is navigation and must neither dirty the preset nor enter undo.
    #[serde(skip)]
    focus: DockId,
    /// Divider gaps can differ between the live main area and a scaled window preview.
    #[serde(skip)]
    main_area: Option<Area>,
    /// The UI owns newcomer defaults and the window fallback. Neither is portable preset data.
    #[serde(skip)]
    bar_defaults: button_rows::Defaults,
}

impl TryFrom<Journal> for Draft {
    type Error = &'static str;
    /// Rebuild both visible endpoints after checking every intermediate state.
    fn try_from(mut j: Journal) -> Result<Self, Self::Error> {
        j.recover_window_lengths();
        j.validate().map_err(|_| "invalid draft history")?;
        let visible = |s| j.visible(s, &j.detached).map_err(|_| "invalid workspace");
        Ok(Self {
            view: visible(&j.current.sections)?,
            original: visible(&j.start.sections)?,
            journal: j,
            gesture: None,
            renaming: None,
            focus: DockId::Main,
            main_area: None,
            bar_defaults: Default::default(),
        })
    }
}

/// A simulated edit has no effect until all boundary checks pass.
struct Step {
    frame: Frame,
    view: EditView,
    landing: Landing,
}

/// One free profile address for each Custom tab. The callback sees all draft reservations.
pub(super) type Issue<'a> = &'a mut dyn FnMut(&BTreeSet<u32>) -> Option<u32>;

impl Draft {
    /// Protect appearance and library references in every frame, including redo-only edits.
    pub(in crate::config::presets) fn wire_format(&self) -> u32 {
        if self.journal.has_library_history() {
            return super::super::format::OWN_FORMAT;
        }
        self.journal
            .versions()
            .map(super::super::format_of)
            .max()
            .unwrap_or(1)
    }

    /// The stable identity and captured workspace used to start this edit.
    pub fn preset(&self) -> &Preset {
        &self.journal.start
    }

    /// A v1 file can hold opaque sections, but the newer local journal refuses them
    /// even in Undo and Redo. Keep the portable editor's size and patch checks intact
    /// until this draft becomes a persisted session. Views contain only known fields.
    pub(in crate::config::presets) fn prepare_for_journal(&mut self) {
        let journal = &mut self.journal;
        journal.start.sections.retain(|key, _| codec(key).is_some());
        journal
            .current
            .sections
            .retain(|key, _| codec(key).is_some());
        for delta in journal.undo.iter_mut().chain(&mut journal.redo) {
            delta.put.retain(|key, _| codec(key).is_some());
            delta.remove.retain(|key| codec(key).is_some());
        }
    }

    /// Keep a typed name in local history only. A suggested suffix completes the same edit.
    pub fn rename(&mut self, name: &str, suggestion: bool) {
        let PresetName::Text(original) = &self.journal.start.name else {
            return;
        };
        let value = (original != name).then(|| name.to_owned());
        let continuing = self.renaming == Some(Rename::Preset) || suggestion;
        self.renaming =
            (self.journal.rename(value, continuing) && !suggestion).then_some(Rename::Preset);
    }

    /// Refocusing the input starts another Undo step even when no block changed.
    pub fn finish_rename(&mut self) {
        self.renaming = None;
    }

    /// The original label can be localized, so only a user-provided override lives here.
    pub fn typed_name(&self) -> Option<&str> {
        self.journal.current.identity.name.as_deref()
    }

    /// Restoring a deleted definition may allocate a new identity, leaving both history branches intact.
    pub fn remap(&mut self, restored: &Preset) {
        self.journal.start.id.clone_from(&restored.id);
        self.journal.start.name.clone_from(&restored.name);
    }

    /// Full exports seen by this test thread, for measuring the cost of a pointer gesture.
    #[cfg(feature = "test-support")]
    pub fn section_reads_for_test() -> usize {
        SECTION_READS.get()
    }

    /// Open with the actual file envelope, a per-session random seed and any window-held lengths.
    pub fn open(
        start: Preset,
        detached: &[String],
        seed: u64,
        drawn: Drawn,
        numbers: TabNumbers,
    ) -> Result<Self, EditError> {
        check_detached(detached)?;
        let current = Frame {
            sections: start.sections.clone(),
            drawn,
            ..Default::default()
        };
        let journal = Journal {
            missing: BTreeSet::new(),
            start,
            current,
            detached: detached.to_vec(),
            seed,
            numbers,
            generation: 0,
            undo: VecDeque::new(),
            redo: vec![],
        };
        journal.check(&journal.start.sections)?;
        journal.check_numbers()?;
        let view = journal.visible(&journal.start.sections, detached)?;
        Ok(Self {
            journal,
            original: view.clone(),
            view,
            gesture: None,
            renaming: None,
            focus: DockId::Main,
            main_area: None,
            bar_defaults: Default::default(),
        })
    }

    /// The window can inspect but cannot mutate an admitted view.
    pub fn view(&self) -> &EditView {
        &self.view
    }

    /// Reading a saved position or capturing the current desktop never issues a native move.
    pub fn places_main(&self) -> bool {
        self.journal.current.identity.main_drag.is_some()
            && self.view.windows.as_ref().is_some_and(|s| s.main.is_some())
    }

    /// Cancel consumes the whole session, including history, without publishing any changes.
    pub fn cancel(self) -> Preset {
        self.journal.start
    }

    /// A deleted or disabled window loses focus even when it disappeared through undo.
    pub fn focused_window(&self) -> DockId {
        self.focus
    }

    /// The active topology is the destination of dock gestures and their highlights.
    pub fn active_dock(&self) -> &PresetTopology {
        self.view.dock_for(self.focus).unwrap_or(&self.view.dock)
    }

    /// Finish an outstanding drag in its own dock before navigating to another one.
    pub fn open_window(&mut self, target: DockId) -> Result<(), WindowRefusal> {
        if let DockId::Window(id) = target {
            let window = self
                .view
                .windows
                .as_ref()
                .and_then(|set| set.get(id))
                .ok_or(WindowRefusal::Missing)?;
            if !window.enabled {
                return Err(WindowRefusal::Disabled);
            }
        }
        self.end_resize()?;
        self.focus = target;
        Ok(())
    }

    /// Supply the current measured main dock when a window preview is the drag destination.
    /// This transient measurement is neither a gesture nor a portable layout choice.
    pub fn set_main_area(&mut self, area: Area) -> Result<(), Refusal> {
        if !area.valid() {
            return Err(Refusal::Invalid);
        }
        self.main_area = Some(area);
        Ok(())
    }

    /// Add one map gesture to the existing section history, including any removed block settings.
    pub fn apply_window(&mut self, op: WindowOp, gap: f32, zoom: f32) -> Result<(), WindowRefusal> {
        self.end_resize()?;
        let (mut frame, mut view) = super::windows::change(
            &self.journal,
            &self.view,
            self.original.windows.as_ref(),
            op,
            gap,
            zoom,
        )?;
        if self.main_area.is_none() {
            self.main_area = view
                .windows
                .as_ref()
                .and_then(|set| set.main)
                .map(|rect| Area {
                    size: [rect.w as f32, rect.h as f32],
                    gap,
                });
        }
        self.restore_original(&mut frame, &mut view);
        frame.identity.library.discard_unplaced(&frame.sections);
        self.accept(frame, view);
        Ok(())
    }

    /// Visible splits and leaves in dock order, including a compressed release.
    pub fn slots(&self, area: Area) -> Vec<Slot> {
        self.slots_for(self.focus, area)
    }

    /// Measuring a background dock must not finish the focused dock's pending gesture.
    pub fn slots_for(&self, target: DockId, area: Area) -> Vec<Slot> {
        let Some(dock) = self.view.dock_for(target) else {
            return Vec::new();
        };
        Layout {
            area,
            held: self.journal.current.lengths(target),
        }
        .slots(&dock.center)
    }

    /// Return every divider, including fixed ones that cannot take a press.
    pub fn dividers(&self, area: Area) -> Vec<Divider> {
        self.dividers_for(self.focus, area)
    }

    /// The main and secondary editor surfaces share the same allocator and history cursor.
    pub fn dividers_for(&self, target: DockId, area: Area) -> Vec<Divider> {
        let Some(dock) = self.view.dock_for(target) else {
            return Vec::new();
        };
        ops::dividers(&dock.center, &self.slots_for(target, area), area.gap)
    }

    /// Decide whether to reuse the live view or create an isolated preview.
    pub fn block_state(&self, name: &str) -> Option<BlockState> {
        let owner = self.view.owner_of(name)?;
        if let Some(id) = self.journal.current.identity.added.get(name) {
            return Some(BlockState::New(*id));
        }
        let changed = self.original.owner_of(name) != Some(owner)
            || view::depends_on_reset(
                name,
                &self.view,
                self.start(),
                &self.journal.current.sections,
            )
            || self.view.blocks.entries.get(name) != self.original.blocks.entries.get(name)
            || (name == BlockKind::Books.panel_name()
                && self.view.dock_for(owner).and_then(|d| d.exchange_books)
                    != self.original.dock_for(owner).and_then(|d| d.exchange_books));
        Some(if changed {
            BlockState::Changed
        } else {
            BlockState::Unchanged
        })
    }

    /// Reproject without adding a user edit when an external window is redocked.
    pub fn update_detached(&mut self, detached: &[String]) -> Result<(), EditError> {
        check_detached(detached)?;
        self.end_resize().map_err(|_| EditError::Limit)?;
        let j = &mut self.journal;
        if j.detached == detached {
            return Ok(());
        }
        let original = j.visible(&j.start.sections, detached)?;
        let view = j.visible(&j.current.sections, detached)?;
        ops::retain_drawn(
            &mut j.current.drawn,
            &self.view.dock.center,
            &view.dock.center,
        );
        j.detached = detached.to_vec();
        self.view = view;
        self.original = original;
        self.gesture = None;
        Ok(())
    }

    /// Borrow an opaque toolbar section without materializing a save patch.
    pub fn section(&self, key: &str) -> Option<&Value> {
        self.journal.current.sections.get(key)
    }

    /// Supply the same reserved name to the dock and the panel row in a single draft step.
    pub fn issue_button_panel(&self) -> String {
        let names = self.journal.reserved();
        super::super::ids::issue(BlockKind::Buttons, self.journal.seed, &|name| {
            names.contains(name)
        })
    }

    /// The scene can read appearance without materializing any live save patch.
    pub fn look(&self) -> LookSection {
        LookSection::from_sections(self.preset().mode, &self.journal.current.sections)
    }

    /// The cancel target is never evicted by the undo limit.
    pub fn start(&self) -> &Sections {
        &self.journal.start.sections
    }

    /// Borrow the current copy addresses without exporting sections for each layout sample.
    /// The scene looks up only visible target tabs. Saving also prunes removed destinations.
    pub fn copy_sets(&self) -> &[(u32, u32)] {
        &self.journal.current.identity.copies
    }

    /// Save only differences from entry, keeping other live edits intact.
    pub fn sections(&self) -> Changes {
        #[cfg(feature = "test-support")]
        SECTION_READS.set(SECTION_READS.get() + 1);
        Changes::between(&self.journal, &self.view)
    }

    /// Finalize any pending gesture before handing both wishes and released lengths to the shell.
    pub fn save(&mut self, area: Area) -> Result<Save, Refusal> {
        if !area.valid() {
            return Err(Refusal::Invalid);
        }
        self.end_resize()?;
        Ok(Save {
            changes: self.saved_changes(),
            slots: Layout {
                area,
                held: &self.journal.current.drawn,
            }
            .slots(&self.view.dock.center),
        })
    }

    /// Addresses are in the live comparison stack namespace, including the ordinal fallback.
    pub fn declared_sets(&self) -> BTreeSet<u32> {
        changes::declared(&self.journal)
    }

    /// Previews never claim a profile address or run checks over unrelated sections.
    pub fn preview(&self, op: &EditOp, area: Area) -> Result<Landing, Refusal> {
        self.preview_block(op, area).map_err(Into::into)
    }

    /// Expose the chart ownership refusal to the window editor without allocating set numbers.
    pub fn preview_block(&self, op: &EditOp, area: Area) -> Result<Landing, WindowRefusal> {
        self.preview_for(self.focus, op, area)
    }

    /// A hover on another surface has no authority to change selection or end a drag.
    pub fn preview_for(
        &self,
        target: DockId,
        op: &EditOp,
        area: Area,
    ) -> Result<Landing, WindowRefusal> {
        if let EditOp::ButtonToRow { source, row, index } = op {
            return self
                .button_slot(source, row, *index, area)
                .map_err(Into::into);
        }
        // Moving an individual button has no dock projection. Borrow the original
        // sections instead of copying block, window and library history per pointer sample.
        if let EditOp::Bars(
            button @ (BarOp::Place { .. } | BarOp::Remove(_) | BarOp::SetCount { .. }),
        ) = op
        {
            if !area.valid() {
                return Err(Refusal::Invalid.into());
            }
            let selection = self.edit_rows(&self.journal.current.sections, button, None, None)?;
            return Ok(Landing {
                name: selection.map(|p| p.0).unwrap_or_default(),
                rect: [0., 0., area.size[0], area.size[1]],
                tab: None,
            });
        }
        self.simulate(target, op, area, None, None)
            .map(|s| s.landing)
    }

    /// A chart copy with Custom tabs needs the caller's free-number issuer.
    pub fn apply(&mut self, op: EditOp, area: Area) -> Result<Landing, Refusal> {
        self.apply_with_sets(op, area, |_| None)
    }

    /// Accept an edit with free comparison numbers supplied by the owning window.
    pub fn apply_with_sets(
        &mut self,
        op: EditOp,
        area: Area,
        issue: impl FnMut(&BTreeSet<u32>) -> Option<u32>,
    ) -> Result<Landing, Refusal> {
        self.apply_in(&Library::default(), op, area, issue)
    }

    /// Only admission reads the current library and claims new definition or chart identities.
    pub fn apply_in(
        &mut self,
        library: &Library,
        op: EditOp,
        area: Area,
        issue: impl FnMut(&BTreeSet<u32>) -> Option<u32>,
    ) -> Result<Landing, Refusal> {
        self.apply_block_in(library, op, area, issue)
            .map_err(Into::into)
    }

    /// A placement targets the open dock. The unique source name may come from any enabled dock.
    pub fn apply_block(
        &mut self,
        op: EditOp,
        area: Area,
        issue: impl FnMut(&BTreeSet<u32>) -> Option<u32>,
    ) -> Result<Landing, WindowRefusal> {
        self.apply_block_in(&Library::default(), op, area, issue)
    }

    /// Resolve a library entry against the current draft while retaining window-specific refusals.
    pub fn apply_block_in(
        &mut self,
        library: &Library,
        op: EditOp,
        area: Area,
        mut issue: impl FnMut(&BTreeSet<u32>) -> Option<u32>,
    ) -> Result<Landing, WindowRefusal> {
        self.end_resize()?;
        if let EditOp::Resize { path, divider, to } = op {
            self.begin_resize(path.clone(), divider)?;
            return self
                .continue_resize(path, divider, to, area)
                .map_err(Into::into);
        }
        let step = self.simulate(self.focus, &op, area, Some(&mut issue), Some(library))?;
        if self.focus == DockId::Main {
            self.main_area = Some(area);
        }
        let rename = self.panel_rename(op);
        if rename.is_some() && self.renaming == rename {
            // Rebase this keystroke on the first one without consuming another bounded slot.
            if let Some(previous) = self.journal.undo.pop_back() {
                previous.apply(&mut self.journal.current);
                if self.journal.current.sections == step.frame.sections {
                    self.finish_rename();
                    self.install(step.view);
                    return Ok(step.landing);
                }
            }
        }
        self.accept(step.frame, step.view);
        self.renaming = rename;
        Ok(step.landing)
    }

    /// Keep a header toggle or an edit of a different panel independently undoable.
    fn panel_rename(&self, op: EditOp) -> Option<Rename> {
        let EditOp::SetBlock { name, entry } = op else {
            return None;
        };
        let old = self.view.blocks.entries.get(&name);
        (bars::panel_name(&name)
            && old.and_then(|b| b.label.as_ref()) != entry.label.as_ref()
            && old.and_then(|b| b.header) == entry.header
            && old.and_then(|b| b.settings.as_ref()) == entry.settings.as_ref())
        .then_some(Rename::Panel(name))
    }

    /// Only accepted edits consume a generation or discard the old redo branch.
    fn accept(&mut self, frame: Frame, view: EditView) {
        self.finish_rename();
        let j = &mut self.journal;
        j.undo.push_back(Delta::between(&frame, &j.current));
        j.bound();
        j.redo.clear();
        j.generation = j.generation.saturating_add(1);
        j.current = frame;
        self.install(view);
    }

    /// A reset, undo or deletion can remove the destination of the next gesture.
    fn install(&mut self, view: EditView) {
        if view.dock_for(self.focus).is_none() {
            self.focus = DockId::Main;
        }
        self.view = view;
    }

    /// A second press is independent even if its first sample is stationary.
    pub fn begin_resize(&mut self, path: NodePath, divider: usize) -> Result<(), Refusal> {
        self.begin_gesture(Some((path, divider)))
    }

    /// Divider and scale drags share one undo boundary and the same rollback on file limits.
    fn begin_gesture(&mut self, split: Option<(NodePath, usize)>) -> Result<(), Refusal> {
        self.end_resize()?;
        self.finish_rename();
        self.gesture = Some(Gesture {
            split,
            press: self.journal.current.clone(),
            view: self.view.clone(),
            redo: None,
            oldest: None,
        });
        Ok(())
    }

    /// Validate the complete file once on release. A failed check restores the press snapshot.
    pub fn end_resize(&mut self) -> Result<(), Refusal> {
        let Some(mut gesture) = self.gesture.take() else {
            return Ok(());
        };
        if gesture.redo.is_some() {
            if let Err(error) = self.journal.check(&self.journal.current.sections) {
                gesture.restore(&mut self.journal, &mut self.view);
                return Err(error.into());
            }
        }
        Ok(())
    }

    /// Recompute each sample from the press. Returning to the press restores even an abandoned redo.
    pub fn continue_resize(
        &mut self,
        path: NodePath,
        divider: usize,
        to: f32,
        area: Area,
    ) -> Result<Landing, Refusal> {
        if self.gesture.as_ref().is_none_or(|g| {
            g.split
                .as_ref()
                .is_none_or(|(p, d)| p != &path || *d != divider)
        }) {
            self.begin_resize(path.clone(), divider)?;
        }
        let op = EditOp::Resize { path, divider, to };
        self.sample_gesture(&op, area)
    }

    /// Roll back the complete press, including inheritance and the former redo branch.
    /// No numerical slider tick represents a shared appearance.
    pub fn cancel_scale(&mut self) -> bool {
        let Some(mut gesture) = self.gesture.take_if(|g| g.split.is_none()) else {
            return false;
        };
        if gesture.redo.is_none() {
            return false;
        }
        gesture.restore(&mut self.journal, &mut self.view);
        true
    }

    /// The first accepted tick takes ownership, even at the current shared percentage.
    /// Preview subsequent ticks while keeping just the delta back to the press.
    /// The caller ends the gesture with the same release as a divider.
    pub fn continue_scale(&mut self, percent: u16, area: Area) -> Result<(), Refusal> {
        let current = self.look();
        if !super::scale::valid(percent) {
            return Err(Refusal::Invalid);
        }
        if current.scale() == Some(percent) {
            return Ok(());
        }
        if self.gesture.as_ref().is_none_or(|g| g.split.is_some()) {
            self.begin_gesture(None)?;
        }
        let op = EditOp::Look(LookSection::new(current.theme(), Some(percent)));
        self.sample_gesture(&op, area).map(|_| ())
    }

    /// Returning to the original value removes this entire step, even at the history bound.
    fn sample_gesture(&mut self, op: &EditOp, area: Area) -> Result<Landing, Refusal> {
        let result = self
            .simulate(self.focus, op, area, Some(&mut |_| None), None)
            .map_err(Refusal::from);
        let g = self.gesture.as_mut().ok_or(Refusal::Invalid)?;
        let j = &mut self.journal;
        if matches!(result, Err(Refusal::SamePlace | Refusal::SmallestSize)) && g.redo.is_some() {
            g.restore(j, &mut self.view);
            return Ok(Landing {
                name: String::new(),
                rect: match &g.split {
                    Some((path, _)) => Layout {
                        area,
                        held: g.press.lengths(self.focus),
                    }
                    .rect(
                        &g.view.dock_for(self.focus).ok_or(Refusal::Invalid)?.center,
                        path,
                    )?,
                    None => [0., 0., area.size[0], area.size[1]],
                },
                tab: None,
            });
        }
        let step = result?;
        if g.redo.is_none() {
            if j.undo.len() == HISTORY {
                g.oldest = Some((j.undo[0].clone(), j.undo[1].clone()));
            }
            g.redo = Some(std::mem::take(&mut j.redo));
        } else {
            j.undo.pop_back();
        }
        j.undo.push_back(Delta::between(&step.frame, &g.press));
        j.bound();
        j.current = step.frame;
        self.view = step.view;
        Ok(step.landing)
    }

    /// Returning to the starting layout must restore its exact wire spelling, including omitted fields.
    fn restore_original(&self, frame: &mut Frame, saved: &mut EditView) {
        if *saved == self.original
            && view::same_other(self.journal.start.mode, &frame.sections, self.start())
            && frame.identity.added.is_empty()
        {
            frame.sections.clone_from(self.start());
            saved.clone_from(&self.original);
            frame.identity.copies.clear();
        }
    }

    /// Resolve targets against the press tree and project the exact accepted result once.
    fn simulate(
        &self,
        focus: DockId,
        op: &EditOp,
        area: Area,
        issue: Option<Issue<'_>>,
        library: Option<&Library>,
    ) -> Result<Step, WindowRefusal> {
        if !area.valid() {
            return Err(Refusal::Invalid.into());
        }
        let j = &self.journal;
        let mode = j.start.mode;
        let commit = issue.is_some();
        #[cfg(test)]
        if !commit {
            super::tests::DOCK_PREVIEWS.set(super::tests::DOCK_PREVIEWS.get() + 1);
        }
        let target = match op {
            EditOp::Place { target, .. } | EditOp::PlaceButton { target, .. } => Some(target),
            _ => None,
        };
        let panel = self.panel_gesture(op);
        let op = panel.as_ref().unwrap_or(op);
        let resize = matches!(op, EditOp::Resize { .. });
        let (base, before) = match &self.gesture {
            Some(g) if commit && (resize || matches!(op, EditOp::Look(_))) => (&g.press, &g.view),
            _ => (&j.current, &self.view),
        };
        let mut view = before.clone();
        let mut frame = Frame {
            drawn: base.drawn.clone(),
            window_drawn: base.window_drawn.clone(),
            identity: base.identity.clone(),
            home: base.home.clone(),
            sections: if commit {
                base.sections.clone()
            } else {
                let (dock, entries) = view::keys(mode);
                base.sections
                    .iter()
                    .filter(|(k, _)| {
                        [
                            dock,
                            entries,
                            "blocks",
                            "chart_tabs",
                            "chart_view",
                            WINDOWS.key(),
                            AUTO_WINDOWS.key(),
                            LookSection::key(mode),
                        ]
                        .contains(&k.as_str())
                            || (matches!(op, EditOp::Bars(_))
                                && k.as_str() == bars::for_mode(mode).key())
                    })
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            },
        };
        let layout = Layout {
            area,
            held: base.lengths(focus),
        };
        let mut rect = [0., 0., area.size[0], area.size[1]];
        let mut removed = String::new();
        let mut placed = false;
        let mut fresh = false;
        let mut lengths = None;
        // A button can cross the dock boundary. Stage both halves on this frame and let the
        // ordinary dock operation handle placement, minimum size and source removal.
        let conversion = match op {
            EditOp::ButtonToRow { source, row, index } => Some(EditOp::Bars(self.button_to_row(
                source,
                row,
                *index,
                &mut frame,
                library.ok_or(Refusal::Invalid)?,
            )?)),
            EditOp::ButtonToBlock { place, target } => {
                Some(self.button_to_block(place, target, &mut frame)?)
            }
            _ => None,
        };
        let pull = match op {
            EditOp::ButtonToRow {
                source: Source::Existing(name),
                ..
            } => Some(EditOp::Remove(name.clone())),
            _ => None,
        };
        let op = conversion.as_ref().unwrap_or(op);
        // Fill a newly issued panel before the dock reconciliation could create an empty
        // row at this same address. Neither part can escape this frame on a refusal.
        let selection = if let EditOp::Bars(button) = op {
            self.edit_rows(&base.sections, button, Some(&mut frame), library)?
        } else {
            None
        };
        let op = pull.as_ref().unwrap_or(op);
        let block = match op {
            EditOp::Bars(
                button @ (BarOp::CreatePanel { name, .. } | BarOp::DuplicatePanel { name, .. }),
            ) => {
                if panel.is_none() && name != &self.issue_button_panel() {
                    return Err(Refusal::Bars(bars::Refusal::InvalidPanel).into());
                }
                view.check_space(&j.detached)?;
                let source = match button {
                    BarOp::DuplicatePanel { source, .. } => {
                        if let Some(entry) = view.blocks.entries.get(source).cloned() {
                            view.blocks.entries.insert(name.clone(), entry);
                        }
                        Some(Source::Copy(source.clone()))
                    }
                    _ => None,
                };
                let name =
                    view.place_issued(focus, name.clone(), source.as_ref(), target, layout)?;
                placed = true;
                fresh = true;
                Some(name)
            }
            EditOp::Place { .. } | EditOp::Duplicate(_) | EditOp::Add(_) | EditOp::Link(..) => {
                let (source, target) = match op {
                    EditOp::Place { source, target } => (source.clone(), Some(target)),
                    EditOp::Duplicate(name) => (Source::Copy(name.clone()), None),
                    EditOp::Add(kind) => (Source::New(*kind), None),
                    EditOp::Link(kind, id) => (Source::Library(*kind, *id), None),
                    _ => return Err(Refusal::Invalid.into()),
                };
                placed = true;
                fresh = !matches!(source, Source::Existing(_));
                let reserved = if fresh { j.reserved() } else { BTreeSet::new() };
                let names = place::Names {
                    reserved: &reserved,
                    seed: j.seed,
                    detached: &j.detached,
                };
                let name = view.place(focus, &source, target, layout, &names)?;
                if fresh {
                    if let (Some(kind), Some(live)) =
                        (kind_of(&name).filter(|k| k.is_own()), library)
                    {
                        frame
                            .identity
                            .library
                            .place(
                                live,
                                kind,
                                &source,
                                view.blocks.entries.entry(name.clone()).or_default(),
                            )
                            .map_err(Refusal::library)?;
                    } else if matches!(source, Source::Library(k, _) if !k.is_own()) {
                        return Err(Refusal::Invalid.into());
                    }
                }
                if let (Source::Copy(_), Some(issue)) = (&source, issue) {
                    changes::copy_sets(
                        j,
                        view.blocks.entries.get_mut(&name),
                        &mut frame.identity.copies,
                        issue,
                    )?;
                }
                Some(name)
            }
            EditOp::SetBlock { name, entry } => {
                view.set(focus, name, entry)?;
                view.resolve_numbers(&j.numbers);
                changes::resolve_sets(j, before, &mut view, name, issue)?;
                Some(name.clone())
            }
            EditOp::Remove(name) | EditOp::Bars(BarOp::RemovePanel(name)) => {
                let origin = if pull.is_some() {
                    view.owner_of(name).ok_or(Refusal::UnknownBlock)?
                } else {
                    focus
                };
                if pull.is_none() {
                    let dock = view.dock_for(origin).ok_or(Refusal::Invalid)?;
                    rect = place::landing(&dock.center, name, layout)?.rect;
                }
                removed.clone_from(name);
                view.remove(origin, name)?;
                frame.identity.added.remove(name);
                None
            }
            EditOp::Bars(_) => {
                // Re-encoding the view would mark a legacy dock as edited merely for
                // changing a button. Validate the row without touching dock geometry.
                if commit {
                    self.restore_original(&mut frame, &mut view);
                    if matches!(op, EditOp::Bars(BarOp::Remove(_))) {
                        frame.identity.library.discard_unplaced(&frame.sections);
                    }
                    j.check(&frame.sections)?;
                } else {
                    view::validate_changes(mode, &base.sections, &frame.sections)?;
                }
                let name = selection.map(|p| p.0).unwrap_or_default();
                return Ok(Step {
                    frame,
                    view,
                    landing: Landing {
                        name,
                        rect,
                        tab: None,
                    },
                });
            }
            EditOp::RailWidth(width) => {
                if focus != DockId::Main {
                    return Err(Refusal::WrongMode.into());
                }
                view.rail(*width)?;
                None
            }
            EditOp::Resize { path, divider, to } => {
                let root = &mut view.dock_mut(focus)?.center;
                let original = self.original.dock_for(focus).map(|dock| &dock.center);
                let (bounds, sizes) = ops::resize(
                    root,
                    path,
                    *divider,
                    *to,
                    layout,
                    original.unwrap_or(&super::super::PresetNode::Empty),
                )?;
                rect = bounds;
                lengths = Some((path.clone(), sizes));
                None
            }
            EditOp::Look(look) => {
                if *look == LookSection::from_sections(mode, &base.sections) {
                    return Err(Refusal::SamePlace.into());
                }
                let key = LookSection::key(mode);
                if *look == LookSection::default() && !self.start().contains_key(key) {
                    frame.sections.remove(key);
                } else {
                    frame.sections.insert(key.into(), serde_json::json!(look));
                }
                None
            }
            // panel_gesture has normalized a targeted button into one CreatePanel.
            EditOp::PlaceButton { .. }
            | EditOp::ButtonToRow { .. }
            | EditOp::ButtonToBlock { .. } => return Err(Refusal::Invalid.into()),
            EditOp::Replace(reset) => {
                frame.sections.clone_from(reset);
                frame.identity = super::history::Identity {
                    library: base.identity.library.clone(),
                    ..Default::default()
                };
                frame.identity.library.prune_deleted(&mut frame.sections);
                frame.home = Default::default();
                None
            }
        };
        if let Some(name) = block.as_ref().filter(|_| fresh) {
            frame.identity.added.insert(
                name.clone(),
                j.generation.checked_add(1).ok_or(Refusal::Limit)?,
            );
        }
        let reset = matches!(op, EditOp::Replace(_));
        let sections_only = reset || matches!(op, EditOp::Look(_));
        if !sections_only {
            if !resize {
                view.ensure_mains(block.as_deref(), matches!(op, EditOp::SetBlock { .. }))?;
            }
            if view.dock != before.dock {
                let main = if focus == DockId::Main {
                    Some(layout)
                } else {
                    self.main_area.map(|area| Layout {
                        area,
                        held: &base.drawn,
                    })
                };
                if let Some(main) = main {
                    fold::encode_sides(&base.sections, before, &mut view.dock.center, main, op);
                }
            }
            if !view.dock.valid_fractions() {
                return Err(Refusal::Limit.into());
            }
            view.store(
                &mut frame.sections,
                &j.detached,
                resize.then_some(area),
                &j.numbers,
                block.as_deref().filter(|_| fresh),
            )
            .map_err(|_| Refusal::Invalid)?;
            if let Some(name) = block.as_deref().filter(|_| placed) {
                let dock = view.dock_for(focus).ok_or(Refusal::Invalid)?;
                view::select(&mut frame.sections, &dock.center, name);
            }
        }
        if commit
            && !resize
            && (reset || view.dock != before.dock || view.windows != before.windows)
        {
            bars::reconcile_stored(&mut frame.sections, mode).map_err(|_| Refusal::Invalid)?;
        }
        let validation = if commit && !resize && self.gesture.is_none() {
            j.check(&frame.sections)
        } else {
            view::validate_changes(mode, &base.sections, &frame.sections)
        };
        validation?;
        if reset {
            view::preserve_capture(mode, &mut frame.sections, self.start());
        }
        if commit
            && (reset || matches!(op, EditOp::Remove(_) | EditOp::Bars(BarOp::RemovePanel(_))))
        {
            frame.identity.library.discard_unplaced(&frame.sections);
        }
        let mut saved = j
            .visible(&frame.sections, &j.detached)
            .map_err(|_| Refusal::Invalid)?;
        if !j.missing.is_empty() && commit {
            let retained = EditView::visible(mode, &frame.sections, &[])
                .map_err(|_| Refusal::Invalid)?
                .panel_names();
            frame
                .identity
                .added
                .retain(|name, _| retained.contains(name));
        }
        if !resize
            && saved.same_content(before)
            && (!reset || base.identity.name.is_none())
            && (!sections_only || view::same_other(mode, &frame.sections, &base.sections))
            && (saved == *before || !matches!(op, EditOp::SetBlock { .. } | EditOp::Replace(_)))
        {
            return Err(Refusal::SamePlace.into());
        }
        if reset {
            let previous = before.panel_names();
            for name in saved.panel_names() {
                if let Some(id) = base.identity.added.get(&name) {
                    frame.identity.added.insert(name, *id);
                } else if !previous.contains(&name) {
                    frame
                        .identity
                        .added
                        .insert(name, j.generation.saturating_add(1));
                }
            }
        }
        if commit {
            self.restore_original(&mut frame, &mut saved);
        }
        frame.retain_drawn(before, &saved);
        if let Some((path, sizes)) = lengths {
            frame.lengths_mut(focus).insert(path, sizes);
        }
        let landing = match block {
            Some(name) => place::landing(
                &saved.dock_for(focus).ok_or(Refusal::Invalid)?.center,
                &name,
                Layout {
                    area,
                    held: frame.lengths(focus),
                },
            )?,
            None if pull.is_some() => Landing {
                name: selection.ok_or(Refusal::Invalid)?.0,
                rect: [0., 0., area.size[0], area.size[1]],
                tab: None,
            },
            None => Landing {
                name: removed,
                rect,
                tab: None,
            },
        };
        Ok(Step {
            frame,
            view: saved,
            landing,
        })
    }

    /// Remember a dock tab outside history. Return whether the visible block changed.
    pub fn show(&mut self, name: &str) -> bool {
        let target = self.focus;
        self.navigate(name, |sections, view| {
            view.dock_for(target)
                .is_some_and(|dock| view::select(sections, &dock.center, name))
        })
    }

    /// Keep chart navigation on the same history cursor as dock navigation.
    pub fn show_chart(&mut self, host: &str, tab: &str) -> bool {
        self.navigate(host, |sections, view| {
            view::select_chart(sections, view, host, tab)
        })
    }

    /// A smaller monitor can invalidate a previously admitted zoom, including a restored
    /// history entry. Fit only that entry so Undo and Redo remain user operations.
    pub fn fit_scale(&mut self, limit: u16) -> Result<(), Refusal> {
        if !super::scale::valid(limit) {
            return Err(Refusal::Invalid);
        }
        if self.look().scale().is_none_or(|s| s <= limit) {
            return Ok(());
        }
        self.end_resize()?;
        let key = LookSection::key(self.preset().mode);
        let fitted = LookSection::new(self.look().theme(), Some(limit));
        if !self.revise_current(|sections, _| {
            sections.insert(key.into(), serde_json::json!(fitted));
            true
        }) {
            return Err(Refusal::Limit);
        }
        Ok(())
    }

    /// Restrict navigation to the visible tree and finish any active resize first.
    fn navigate(
        &mut self,
        name: &str,
        select: impl FnOnce(&mut Sections, &EditView) -> bool,
    ) -> bool {
        if super::super::ids::kind_of(name).is_none()
            || self.view.owner_of(name) != Some(self.focus)
            || self.end_resize().is_err()
        {
            return false;
        }
        self.revise_current(select)
    }

    /// Retarget both neighbouring deltas so they still lead to the same admitted edits.
    fn revise_current(&mut self, select: impl FnOnce(&mut Sections, &EditView) -> bool) -> bool {
        let j = &mut self.journal;
        let mut frame = j.current.clone();
        let changed = select(&mut frame.sections, &self.view);
        if frame.sections == j.current.sections || j.check(&frame.sections).is_err() {
            return false;
        }
        let Ok(view) = j.visible(&frame.sections, &j.detached) else {
            return false;
        };
        for delta in j.undo.back_mut().into_iter().chain(j.redo.last_mut()) {
            let mut target = j.current.clone();
            delta.apply(&mut target);
            *delta = Delta::between(&frame, &target);
        }
        self.view = view;
        j.current = frame;
        changed
    }

    /// Travel between admitted states without repeating a gesture.
    fn travel(&mut self, undo: bool) -> bool {
        self.finish_rename();
        if self.end_resize().is_err() {
            return false;
        }
        let j = &mut self.journal;
        let Some(delta) = (if undo { j.undo.back() } else { j.redo.last() }) else {
            return false;
        };
        let mut next = j.current.clone();
        delta.apply(&mut next);
        let Ok(view) = j.visible(&next.sections, &j.detached) else {
            return false;
        };
        let reverse = Delta::between(&next, &j.current);
        if undo {
            j.undo.pop_back();
            j.redo.push(reverse);
        } else {
            j.redo.pop();
            j.undo.push_back(reverse);
        }
        j.current = next;
        self.install(view);
        true
    }

    /// Restore the previous snapshot, including its original spelling.
    pub fn undo(&mut self) -> bool {
        self.travel(true)
    }

    /// Replay one admitted change.
    pub fn redo(&mut self) -> bool {
        self.travel(false)
    }

    /// Whether there is a previous step.
    pub fn can_undo(&self) -> bool {
        !self.journal.undo.is_empty()
    }

    /// Whether there is an undone step.
    pub fn can_redo(&self) -> bool {
        !self.journal.redo.is_empty()
    }

    /// Ignore inactive detached reservations, tab selection and window-only lengths.
    pub fn is_changed(&self) -> bool {
        let j = &self.journal;
        !self.original.same_content(&self.view)
            || !view::same_other(j.start.mode, &j.current.sections, &j.start.sections)
    }
}
