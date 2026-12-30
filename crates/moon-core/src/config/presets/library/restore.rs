//! Post-save Undo compares the exact published rows before touching the current library.

use super::{Library, LibraryId, PresetError, Record, invalid, links::links};
use crate::config::presets::{PresetState, Sections};

impl Library {
    /// Restore only the named definitions. Concurrent edits and additions keep their own identity.
    pub fn revert(
        &self,
        before: &Self,
        after: &Self,
        ids: &[LibraryId],
    ) -> Result<Self, PresetError> {
        let mut result = self.clone();
        let mut changes = Vec::new();
        let mut additions = std::collections::HashSet::new();
        for &id in ids {
            if self.get(id) != after.get(id)
                || before.get(id) == after.get(id)
                || self.skipped_ids.contains(&id)
            {
                return Err(invalid("stale library undo"));
            }
            if let Some(index) = before.position(id) {
                changes.push((index, id));
            } else {
                additions.insert(id);
            }
        }
        changes.sort_unstable();
        result.edit(|draft| {
            draft.deleted.extend(additions.iter().copied());
            let rows = &mut draft.records;
            rows.retain(|row| {
                row.entry()
                    .is_none_or(|entry| !additions.contains(&entry.id))
            });
            for (index, id) in changes {
                draft.deleted.remove(&id);
                if let Some(record) = rows
                    .iter_mut()
                    .find(|row| row.entry().is_some_and(|entry| entry.id == id))
                {
                    record.clone_from(&before.records[index]);
                } else if let Some(Record::Entry(entry)) = before.records.get(index) {
                    let position = before.restore_position(index, &after.deleted);
                    rows.insert(position.min(rows.len()), Record::Entry(entry.clone()));
                }
            }
        })?;
        Ok(result)
    }
}

impl PresetState {
    /// Only restored placements require a dock install. Caption edits repaint the existing panels.
    pub fn refresh_restored_blocks(&mut self, ids: &[LibraryId]) {
        if ids.is_empty() {
            return;
        }
        let has = |s: &Sections| links(s).any(|(_, _, id)| ids.contains(&id));
        let definition = |id: &super::super::PresetId| {
            self.users.iter().any(|p| &p.id == id && has(&p.sections))
        };
        for (group, state) in &mut self.groups {
            let active = &state.active_manual;
            if state.memory.get(active).is_some_and(has)
                || self
                    .baselines
                    .get(group)
                    .and_then(|b| b.get(active))
                    .is_some_and(has)
                || definition(active)
            {
                state.pending_manual_apply = true;
            }
        }
        let auto = &self.active_auto;
        if definition(auto)
            || self.auto_baselines.get(auto).is_some_and(has)
            || self.auto_memory.get(auto).is_some_and(has)
            || self
                .groups
                .values()
                .any(|g| g.memory.get(auto).is_some_and(has))
        {
            self.pending_auto_apply = true;
        }
    }
}
