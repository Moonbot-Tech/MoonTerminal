//! Library edits are not preset edits. Only removing a placement affects the dock.

use super::{Draft, Refusal};
use crate::config::presets::{
    PresetError,
    library::{Library, LibraryId, OwnBlock, placements},
};

impl Draft {
    /// Reproject every history step against the profile on resume and after a peer publishes.
    /// The projection is local. A later Undo in the other window can reveal the same links.
    pub fn refresh_library(&mut self, live: &Library) -> Result<(), super::EditError> {
        self.end_resize().map_err(|_| super::EditError::Limit)?;
        self.journal.rebase_library(live);
        let missing = self
            .journal
            .versions()
            .flat_map(placements)
            .filter(|&(_, _, id)| live.removed(id))
            .map(|(_, _, id)| id)
            .collect();
        if self.journal.missing == missing {
            return Ok(());
        }
        let j = &mut self.journal;
        j.missing = missing;
        let original = j.visible(&j.start.sections, &j.detached)?;
        let view = j.visible(&j.current.sections, &j.detached)?;
        j.current.retain_drawn(&self.view, &view);
        self.original = original;
        self.install(view);
        Ok(())
    }

    /// Count placements in the displayed frame, excluding peer deletions masked until Undo.
    pub(in crate::config::presets) fn placements(&self) -> impl Iterator<Item = LibraryId> + '_ {
        placements(&self.journal.current.sections)
            .map(|(_, _, id)| id)
            .filter(|id| !self.journal.missing.contains(id))
    }

    /// Borrow the effective library in display order, including unplaced and provisional rows.
    pub fn own_entries<'a>(
        &'a self,
        live: &'a Library,
    ) -> impl Iterator<Item = (LibraryId, &'a OwnBlock)> {
        self.journal.current.identity.library.entries(live)
    }

    /// Keep a deletion's underlying placements for notice Undo even if another caption
    /// was edited afterwards. A later explicit layout change takes precedence.
    pub(super) fn saved_changes(&self) -> super::Changes {
        let mut count = self.journal.current.identity.library.deletions();
        if count == 0 {
            return self.sections();
        }
        let mut saved = self.clone();
        while count > 0 {
            let sections = saved.journal.current.sections.clone();
            if !saved.undo() {
                break;
            }
            let previous = saved.journal.current.identity.library.deletions();
            if previous >= count && saved.journal.current.sections != sections {
                saved.redo();
                break;
            }
            count = previous;
        }
        saved.sections()
    }

    /// Resolve a live or provisional card, giving local edits precedence only in the scene.
    pub fn own<'a>(&'a self, live: &'a Library, id: LibraryId) -> Option<&'a OwnBlock> {
        self.journal.current.identity.library.get(live, id)
    }

    /// The save and Cancel paths count library-only changes independently from Reset.
    pub fn library_changed(&self) -> bool {
        !self.journal.current.identity.library.is_empty()
    }

    /// Prepare a detached snapshot for the picker or the serial writer.
    pub fn library(&self, live: &Library) -> Result<Library, PresetError> {
        self.journal.current.identity.library.project(live)
    }

    /// Change all linked placements without writing a label into a preset's block settings.
    pub fn change_own(
        &mut self,
        live: &Library,
        id: LibraryId,
        block: OwnBlock,
    ) -> Result<(), Refusal> {
        self.end_resize()?;
        let mut frame = self.journal.current.clone();
        frame
            .identity
            .library
            .set(live, id, Some(block))
            .map_err(Refusal::library)?;
        if frame.identity.library == self.journal.current.identity.library {
            return Err(Refusal::SamePlace);
        }
        self.accept(frame, self.view.clone());
        Ok(())
    }

    /// Remove every placement of a card, including a closed side or a covered tab, in one step.
    pub fn delete_own(&mut self, live: &Library, id: LibraryId) -> Result<(), Refusal> {
        self.end_resize()?;
        let j = &self.journal;
        let mut frame = j.current.clone();
        frame
            .identity
            .library
            .set(live, id, None)
            .map_err(Refusal::library)?;
        Library::remove_links(&mut frame.sections, |_, key| key == id);
        let view = j
            .visible(&frame.sections, &j.detached)
            .map_err(|_| Refusal::Invalid)?;
        let names = view.panel_names();
        frame.identity.added.retain(|name, _| names.contains(name));
        frame.retain_drawn(&self.view, &view);
        j.check(&frame.sections)?;
        self.accept(frame, view);
        Ok(())
    }
}
