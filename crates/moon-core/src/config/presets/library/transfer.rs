//! Transfer-only definitions. Local preset files always resolve against the profile library.

use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

use super::{
    Library, LibraryId, PortableBlock, PresetError, invalid,
    links::{LAYERS, links},
    user,
};
use crate::config::presets::{
    Preset, PresetTopology, Sections,
    format::{OWN_BLOCKS as CARDS, export_preset},
    ids::{BlockKind, kind_of},
};

type Cards = BTreeMap<LibraryId, PortableBlock>;

/// Count actual exported placements and distinct shared cards after all omissions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Transfer {
    pub blocks: usize,
    pub own: usize,
}

/// Only marked docks can host linked placements. Unknown v1 panels keep their original treatment.
fn layout(sections: &Sections) -> Option<PresetTopology> {
    PresetTopology::deserialize(
        sections
            .get("manual_dock")
            .or_else(|| sections.get("auto_dock"))?,
    )
    .ok()
}

/// A copy is another placement, while a second use of its library id needs no extra definition.
fn names(sections: &Sections) -> HashSet<String> {
    layout(sections)
        .filter(|dock| dock.engine.is_some())
        .into_iter()
        .flat_map(|dock| dock.panel_names())
        .filter(|name| kind_of(name).is_some_and(BlockKind::is_own))
        .collect()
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
            let old = LibraryId::deserialize(&*value).map_err(invalid)?;
            let id = map
                .get(&old)
                .ok_or_else(|| invalid("missing library definition"))?;
            *value = serde_json::json!(id);
        }
    }
    Ok(())
}

/// Reject unbound, unplaced and wrong-kind records before importing even the first command.
fn checked(sections: &Sections) -> Result<Cards, PresetError> {
    let cards = Cards::deserialize(
        sections
            .get(CARDS)
            .ok_or_else(|| invalid("missing own blocks"))?,
    )
    .map_err(invalid)?;
    let placed = names(sections);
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
            || !names(&preset.sections).is_empty()
    }

    /// Keep a symbolic notice for each widened scope while discarding all incoming uids.
    pub(in crate::config::presets) fn check_import(
        preset: &mut Preset,
        widened: &mut Vec<String>,
    ) -> Result<(), PresetError> {
        let cards = checked(&preset.sections)?;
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
        let mut missing = names(sections);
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
        let facts = Transfer {
            blocks: layout(sections).map_or(0, |dock| dock.panel_names().len()),
            own: cards.len(),
        };
        if !cards.is_empty() {
            sections.insert(CARDS.into(), serde_json::json!(cards));
            checked(sections)?;
        }
        Ok((copy, facts))
    }

    /// Apply to a detached copy so a size limit or late file error leaves both authorities unchanged.
    pub(in crate::config::presets) fn import_links(
        &self,
        preset: &mut Preset,
    ) -> Result<(Self, Transfer), PresetError> {
        let cards = checked(&preset.sections)?;
        let mut local = self.clone();
        let mut map = BTreeMap::new();
        for (id, card) in cards {
            map.insert(id, local.import(card)?.id);
        }
        preset.sections.remove(CARDS);
        remap(&mut preset.sections, &map)?;
        Ok((
            local,
            Transfer {
                blocks: layout(&preset.sections).map_or(0, |dock| dock.panel_names().len()),
                own: map.len(),
            },
        ))
    }
}
