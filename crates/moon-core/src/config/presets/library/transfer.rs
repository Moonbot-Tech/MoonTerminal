//! Transfer-only definitions. Local preset files always resolve against the profile library.

use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

use super::{
    Library, LibraryId, PortableBlock, PresetError, invalid,
    links::{LAYERS, ROWS, links, row_links},
    user,
};
use crate::config::presets::{
    DockId, Preset, PresetMode, SectionCodec, Sections,
    edit::EditView,
    format::{OWN_BLOCKS as CARDS, export_preset},
    ids::{BlockKind, kind_of},
    sections::bars::{self, BarsSection, RowState, controls},
    sections::windows::WorkspaceDocks,
};

type Cards = BTreeMap<LibraryId, PortableBlock>;

/// Count actual exported placements and distinct shared cards after all omissions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Transfer {
    pub blocks: usize,
    pub windows: usize,
    pub buttons: usize,
    pub own: usize,
}

impl Transfer {
    /// Count the sanitized file after all omitted definitions have been pruned. An inherited
    /// row belongs to the recipient. A covered tab still owns its buttons, a disabled host does not.
    fn counted(mode: PresetMode, sections: &Sections, own: usize) -> Result<Self, PresetError> {
        let key = bars::for_mode(mode).key();
        let mut buttons = 0;
        if let Some(raw) = sections.get(key).filter(|v| !bars::is_marker(key, v)) {
            let rows = BarsSection::deserialize(raw).map_err(invalid)?;
            let view = EditView::read(mode, sections).map_err(|_| invalid("invalid row hosts"))?;
            for (row, items) in &rows.0 {
                if view.row_state(row) != RowState::Off {
                    buttons += items
                        .iter()
                        .filter(|item| item.shown() && !controls::PINNED.contains(&item.key()))
                        .count();
                }
            }
        }
        let workspace = WorkspaceDocks::read(sections, mode).map_err(invalid)?;
        Ok(Self {
            blocks: workspace.enabled_count(),
            windows: workspace
                .iter()
                .filter(|d| d.enabled && d.id != DockId::Main)
                .count(),
            buttons,
            own,
        })
    }
}

/// A disabled dock still needs every shared definition when it is re-enabled.
fn names(sections: &Sections, mode: PresetMode) -> HashSet<String> {
    let workspace = WorkspaceDocks::read(sections, mode).unwrap_or_default();
    workspace
        .all()
        .filter(|d| d.tree.engine.is_some())
        .flat_map(|d| d.tree.panel_names())
        .filter(|name| kind_of(name).is_some_and(BlockKind::is_own))
        .chain(
            ROWS.iter()
                .filter_map(|key| sections.get(*key))
                .flat_map(row_links)
                .map(|(place, _, _)| place.to_owned()),
        )
        .collect()
}

/// Every placement must resolve through the same file-local table, regardless of its host.
fn remap_id(value: &mut Value, map: &BTreeMap<LibraryId, LibraryId>) -> Result<(), PresetError> {
    let old = LibraryId::deserialize(&*value).map_err(invalid)?;
    let id = map
        .get(&old)
        .ok_or_else(|| invalid("missing library definition"))?;
    *value = serde_json::json!(id);
    Ok(())
}

/// Replace keys only in validated settings so unrelated scope flags remain intact.
fn remap(sections: &mut Sections, map: &BTreeMap<LibraryId, LibraryId>) -> Result<(), PresetError> {
    for key in LAYERS {
        let Some(entries) = sections
            .get_mut(key)
            .and_then(|v| v.get_mut("entries"))
            .and_then(Value::as_object_mut)
        else {
            continue;
        };
        for (name, entry) in entries {
            if !kind_of(name).is_some_and(BlockKind::is_own) {
                continue;
            }
            let value = entry
                .pointer_mut("/settings/library")
                .ok_or_else(|| invalid("missing library id"))?;
            remap_id(value, map)?;
        }
    }
    for key in ROWS {
        let Some(rows) = sections.get_mut(key).and_then(Value::as_object_mut) else {
            continue;
        };
        for item in rows.values_mut().filter_map(Value::as_array_mut).flatten() {
            if item.get("kind").and_then(Value::as_str) == Some("button") {
                let value = item
                    .get_mut("library")
                    .ok_or_else(|| invalid("missing button id"))?;
                remap_id(value, map)?;
            }
        }
    }
    Ok(())
}

/// Reject unbound, unplaced and wrong-kind records before importing even the first command.
fn checked(sections: &Sections, mode: PresetMode) -> Result<Cards, PresetError> {
    let cards = Cards::deserialize(
        sections
            .get(CARDS)
            .ok_or_else(|| invalid("missing own blocks"))?,
    )
    .map_err(invalid)?;
    let placed = names(sections, mode);
    let mut resolved = HashSet::new();
    let mut used = HashSet::new();
    for (name, kind, id) in links(sections) {
        if !placed.contains(name)
            || !id.valid()
            || cards.get(&id).map(|p| p.block.kind()) != Some(kind)
        {
            return Err(invalid("invalid own block link"));
        }
        resolved.insert(name);
        used.insert(id);
    }
    if resolved.len() != placed.len() || used.len() != cards.len() || used.is_empty() {
        return Err(invalid("unmatched own blocks"));
    }
    Ok(cards)
}

impl Library {
    /// A portable file must never let a bare foreign id point at a local command.
    pub fn has_links(preset: &Preset) -> bool {
        preset.sections.contains_key(CARDS)
            || links(&preset.sections).next().is_some()
            || !names(&preset.sections, preset.mode).is_empty()
    }

    /// Keep a symbolic notice for each widened scope while discarding all incoming uids.
    pub(in crate::config::presets) fn check_import(
        preset: &mut Preset,
        widened: &mut Vec<String>,
    ) -> Result<(), PresetError> {
        let cards = checked(&preset.sections, preset.mode)?;
        for (name, _, id) in links(&preset.sections) {
            if cards.get(&id).is_some_and(|card| card.widened) {
                widened.push(name.to_owned());
            }
        }
        widened.sort_unstable();
        widened.dedup();
        preset
            .sections
            .insert(CARDS.into(), serde_json::json!(cards));
        Ok(())
    }

    /// Only placed cards travel, with fresh file-scoped identities and the most recent content.
    pub(in crate::config::presets) fn for_export(
        &self,
        preset: &Preset,
    ) -> Result<(Preset, Transfer), PresetError> {
        if self.read_only() && Self::has_links(preset) {
            return Err(PresetError::Library(super::LibraryIssue::Protected));
        }
        let mut copy = export_preset(preset);
        let sections = &mut copy.sections;
        sections.remove(CARDS);
        let mut missing = names(sections, preset.mode);
        let mut cards = Cards::new();
        let mut map = BTreeMap::new();
        let mut omit = HashSet::new();
        let placed = missing.clone();
        for (name, kind, id) in links(sections) {
            let Some(block) = self
                .get(id)
                .filter(|block| block.kind() == kind && placed.contains(name))
            else {
                omit.insert(name.to_owned());
                continue;
            };
            missing.remove(name);
            if let std::collections::btree_map::Entry::Vacant(slot) = map.entry(id) {
                let wire = LibraryId(user::new_uuid()?);
                cards.insert(wire, block.portable());
                slot.insert(wire);
            }
        }
        omit.extend(missing);
        Self::remove_names(sections, &omit);
        remap(sections, &map)?;
        let facts = Transfer::counted(copy.mode, sections, cards.len())?;
        if !cards.is_empty() {
            sections.insert(CARDS.into(), serde_json::json!(cards));
            checked(sections, preset.mode)?;
        }
        Ok((copy, facts))
    }

    /// Apply to a detached copy so a size limit or late file error leaves both authorities unchanged.
    pub(in crate::config::presets) fn import_links(
        &self,
        preset: &mut Preset,
    ) -> Result<(Self, Transfer), PresetError> {
        let cards = checked(&preset.sections, preset.mode)?;
        let mut local = self.clone();
        let mut map = BTreeMap::new();
        for (id, card) in cards {
            map.insert(id, local.import(card)?.id);
        }
        preset.sections.remove(CARDS);
        remap(&mut preset.sections, &map)?;
        Ok((
            local,
            Transfer::counted(preset.mode, &preset.sections, map.len())?,
        ))
    }
}
