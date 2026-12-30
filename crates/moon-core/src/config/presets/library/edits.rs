//! Draft-local changes relative to the definition first touched by this editor.

use super::{
    Button, Library, LibraryEntry, LibraryId, LibraryIssue, OwnBlock, PresetError, Record, Tile,
    invalid, user,
};
use crate::config::presets::{edit::Source, ids::BlockKind, sections::blocks::BlockEntry};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

impl Record {
    /// An unreadable row can carry the same id as a later recovered, authoritative row.
    fn opaque_id(&self) -> Option<LibraryId> {
        let Self::Skipped(raw) = self else {
            return None;
        };
        LibraryId::deserialize(raw.get("id")?).ok()
    }
}

impl Library {
    /// A deletion also retires damaged copies with that id. Leave unrelated opaque rows
    /// in their original order and rebuild the lookup once per transaction, never per paint.
    pub(super) fn reindex(&mut self) {
        self.positions.clear();
        let mut index = 0;
        self.records.retain(|row| {
            if let Some(entry) = row.entry() {
                if self.deleted.contains(&entry.id) {
                    return false;
                }
                self.positions.insert(entry.id, index);
            } else if row.opaque_id().is_some_and(|id| self.deleted.contains(&id)) {
                return false;
            }
            index += 1;
            true
        });
    }

    /// Undo keeps the visible order even if deletion also retired earlier damaged copies.
    pub(super) fn restore_position(
        &self,
        index: usize,
        deleted: &std::collections::BTreeSet<LibraryId>,
    ) -> usize {
        self.records
            .iter()
            .take(index)
            .filter(|row| !row.opaque_id().is_some_and(|id| deleted.contains(&id)))
            .count()
    }
}

/// An absent predecessor means this draft issued the id. Only those ids may be inserted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    id: LibraryId,
    before: Option<OwnBlock>,
    after: Option<OwnBlock>,
}

/// Keep creation order without copying unrelated cards into the journal.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub(in crate::config::presets) struct Edits(Vec<Change>);

impl Edits {
    /// Removing the last placement of an unfinished creation also removes the hidden
    /// picker entry. Published ids and reusable actions have independent lifetimes.
    pub fn discard_unplaced(&mut self, sections: &crate::config::presets::Sections) {
        self.0.retain(|change| {
            change.before.is_some()
                || !matches!(
                    &change.after,
                    Some(OwnBlock::Button(Button { action: None, .. }))
                )
                || super::placements(sections).any(|(_, _, id)| id == change.id)
        });
    }

    /// Keep a local edit on top of the most recently published definition. A missing
    /// predecessor must stay recorded, otherwise a deleted card would become a creation.
    pub fn rebase(&mut self, live: &Library) {
        self.0.retain_mut(|change| {
            if let (Some(before), Some(now)) = (&mut change.before, live.get(change.id)) {
                if before.kind() == now.kind() && before != now {
                    before.clone_from(now);
                }
            }
            change.before != change.after
        });
    }

    /// Keep persisted order, followed by new cards, without reserializing the library
    /// every time the pointer passes over a search result.
    pub fn entries<'a>(
        &'a self,
        live: &'a Library,
    ) -> impl Iterator<Item = (LibraryId, &'a OwnBlock)> {
        let changed: std::collections::HashMap<_, _> = self.0.iter().map(|c| (c.id, c)).collect();
        live.entries()
            .filter_map(move |row| {
                let block = match changed.get(&row.id) {
                    Some(edit) => edit.after.as_ref()?,
                    None => &row.block,
                };
                Some((row.id, block))
            })
            .chain(
                self.0
                    .iter()
                    .filter(|c| {
                        c.before.is_none()
                            && live.get(c.id).is_none()
                            && !live.removed(c.id)
                            && !live.skipped_ids.contains(&c.id)
                    })
                    .filter_map(|c| Some((c.id, c.after.as_ref()?))),
            )
    }

    /// Only deleting a previously published item can trigger Undo after Done.
    pub fn deletions(&self) -> usize {
        self.0
            .iter()
            .filter(|change| change.after.is_none())
            .count()
    }

    /// Reset may reintroduce a placement but cannot undo a deletion in the shared library.
    pub fn prune_deleted(&self, sections: &mut crate::config::presets::Sections) {
        if self.0.iter().any(|change| change.after.is_none()) {
            Library::remove_links(sections, |_, id| {
                self.0
                    .iter()
                    .any(|change| change.id == id && change.after.is_none())
            });
        }
    }

    /// Omit the field from histories that need only the original editor reader.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Check all values before accepting a resumed history, including its deleted originals.
    pub fn validate(&self) -> Result<(), PresetError> {
        let mut ids = HashSet::new();
        for change in &self.0 {
            if !change.id.valid()
                || !ids.insert(change.id)
                || change.before == change.after
                || change
                    .before
                    .as_ref()
                    .zip(change.after.as_ref())
                    .is_some_and(|(a, b)| a.kind() != b.kind())
            {
                return Err(invalid("invalid library change"));
            }
            for item in change.before.iter().chain(&change.after) {
                if item.clone().checked()? != *item {
                    return Err(invalid("invalid library selection"));
                }
            }
        }
        Ok(())
    }

    /// A stale change is never authority to resurrect a peer's missing definition.
    pub fn get<'a>(&'a self, live: &'a Library, id: LibraryId) -> Option<&'a OwnBlock> {
        if live.removed(id) || live.skipped_ids.contains(&id) {
            return None;
        }
        let Some(change) = self.0.iter().find(|c| c.id == id) else {
            return live.get(id);
        };
        if change.before.is_some() {
            live.get(id)?;
        }
        change.after.as_ref()
    }

    /// Only edits rebased against this snapshot may be saved. A missing predecessor
    /// cannot authorize a creation, even if a stale draft still has the old caption.
    pub fn project(&self, live: &Library) -> Result<Library, PresetError> {
        if self.is_empty() {
            return Ok(live.clone());
        }
        if live.read_only {
            return Err(PresetError::Library(LibraryIssue::Protected));
        }
        let mut result = live.clone();
        for change in &self.0 {
            let id = change.id;
            // A kept draft may predate a format change or a peer's deletion. Retain the
            // opaque record verbatim and still publish the rest of the transaction.
            if live.skipped_ids.contains(&id) || live.removed(id) {
                continue;
            }
            let position = live.position(id);
            if change.before.is_some() && position.is_none() {
                continue;
            }
            if live.get(id) != change.before.as_ref() && live.get(id) != change.after.as_ref() {
                return Err(PresetError::Library(LibraryIssue::Missing));
            }
            if let Some(after) = &change.after {
                let row = Record::Entry(LibraryEntry {
                    id,
                    block: after.clone(),
                });
                if let Some(index) = position {
                    result.records[index] = row;
                } else {
                    result.records.push(row);
                }
            } else if position.is_some() {
                result.deleted.insert(id);
            }
        }
        result.reindex();
        result.to_json()?;
        Ok(result)
    }

    /// Returning to the original value removes the edit, including an add followed by delete.
    pub fn set(
        &mut self,
        live: &Library,
        id: LibraryId,
        after: Option<OwnBlock>,
    ) -> Result<(), PresetError> {
        if live.read_only || live.skipped_ids.contains(&id) {
            return Err(PresetError::Library(LibraryIssue::Protected));
        }
        let previous = self
            .get(live, id)
            .ok_or(PresetError::Library(LibraryIssue::Missing))?;
        let after = after.map(|block| previous.replacement(block)).transpose()?;
        if let Some(index) = self.0.iter().position(|c| c.id == id) {
            if self.0[index].before == after {
                self.0.remove(index);
            } else {
                self.0[index].after = after;
            }
        } else if after.as_ref() != Some(previous) {
            self.0.push(Change {
                id,
                before: Some(previous.clone()),
                after,
            });
        }
        self.project(live)?;
        Ok(())
    }

    /// Issue only on admission. A drag preview must not reserve an id or copy a library.
    pub fn place(
        &mut self,
        live: &Library,
        kind: BlockKind,
        source: &Source,
        entry: &mut BlockEntry,
    ) -> Result<(), PresetError> {
        if live.read_only {
            return Err(PresetError::Library(LibraryIssue::Protected));
        }
        let id = if let Source::Library(_, id) = source {
            if self.get(live, *id).map(OwnBlock::kind) != Some(kind) {
                return Err(PresetError::Library(LibraryIssue::Missing));
            }
            *id
        } else {
            let block = match source {
                Source::Copy(_) => entry
                    .library_id()
                    .and_then(|id| self.get(live, id))
                    .filter(|b| b.kind() == kind)
                    .cloned()
                    .ok_or(PresetError::Library(LibraryIssue::Missing))?,
                Source::New(BlockKind::Tile) => OwnBlock::Tile(Tile::default()),
                Source::New(BlockKind::Button) => OwnBlock::Button(Button::default()),
                _ => return Err(invalid("not a new library block")),
            };
            let id = LibraryId(user::new_uuid()?);
            self.0.push(Change {
                id,
                before: None,
                after: Some(block),
            });
            self.project(live)?;
            id
        };
        entry.header.get_or_insert(false);
        entry.link(kind, id).map_err(invalid)?;
        Ok(())
    }
}
