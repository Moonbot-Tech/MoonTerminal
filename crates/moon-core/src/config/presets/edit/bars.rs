//! Atomic button gestures. The caller supplies the same seed for a preview and its drop.

use super::super::sections::bars::{
    BarId, BarsSection, ControlKey, Item, OWN_BUTTON, PlaceId,
    controls::{PINNED, REQUIRED, SELLS, SIZES, home},
    panel_name,
};
use crate::config::lite::{SELL_BUTTONS_MAX, SIZE_BUTTONS_MAX};

pub use super::super::sections::bars::Refusal;

/// Only duplication allocates a different id for an existing placement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Move(PlaceId),
    Duplicate(PlaceId),
    /// Restore a removed placement with its own count.
    Return(Item),
    /// A control absent from the preset, selected in the spare list.
    Add(ControlKey),
    /// A checked link, never a command copied into a preset.
    Button(super::super::library::LibraryId),
}

/// One step for a future EditOp. Indices address the result after removing a moved source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BarOp {
    Place {
        source: Source,
        row: BarId,
        index: usize,
    },
    Remove(PlaceId),
    SetCount {
        place: PlaceId,
        count: usize,
    },
    /// The draft issues the destination name once for both the dock and the row.
    CreatePanel {
        name: String,
        source: Option<Source>,
    },
    DuplicatePanel {
        source: String,
        name: String,
    },
    RemovePanel(String),
}

/// The previous value is the undo step. The selected placement may have a new id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub undo: BarsSection,
    pub place: Option<PlaceId>,
}

/// Locate the exact placement before mutating any row, even when two neighbours share a key.
fn position(section: &BarsSection, id: &PlaceId) -> Result<(BarId, usize), Refusal> {
    section
        .0
        .iter()
        .find_map(|(row, items)| {
            items
                .iter()
                .position(|item| item.place() == id)
                .map(|i| (row.clone(), i))
        })
        .ok_or(Refusal::MissingPlace)
}

/// Resolve the place again in the working copy. A stale selection never acts on a neighbour.
fn take(section: &mut BarsSection, id: &PlaceId) -> Result<Item, Refusal> {
    let (row, index) = position(section, id)?;
    let items = section.0.get_mut(&row).ok_or(Refusal::MissingRow)?;
    Ok(items.remove(index))
}

/// Copy the count but never the placement address.
fn copy(section: &BarsSection, item: &Item, seed: u64) -> Result<Item, Refusal> {
    let mut copy = item.clone();
    let (Item::Control { place, .. } | Item::Button { place, .. }) = &mut copy;
    *place = section.issue(item.key(), seed)?;
    Ok(copy)
}

/// Resolve a shelf entry, moved place or copy without reading the live layout.
fn materialize(
    section: &mut BarsSection,
    source: &Source,
    target: &BarId,
    seed: u64,
) -> Result<Item, Refusal> {
    let mut item = match source {
        Source::Move(id) => take(section, id)?,
        Source::Duplicate(id) => {
            let (_, original) = section.find(id).ok_or(Refusal::MissingPlace)?;
            copy(section, original, seed)?
        }
        Source::Return(item) => item.clone(),
        Source::Button(library) => Item::Button {
            place: section.issue(OWN_BUTTON, seed)?,
            library: *library,
        },
        Source::Add(key) => Item::Control {
            place: section.issue(key, seed)?,
            key: (*key).into(),
            count: match *key {
                SIZES => Some(SIZE_BUTTONS_MAX),
                SELLS => Some(SELL_BUTTONS_MAX),
                _ => None,
            },
        },
    };
    let key = item.key();
    if item.library_id().is_none() && home(key).is_none() {
        return Err(Refusal::UnknownControl);
    }
    if (PINNED.contains(&key) || REQUIRED.contains(&key))
        && !matches!(target, BarId::Header | BarId::Trading)
    {
        return Err(Refusal::HeaderOrTradingOnly);
    }
    if PINNED.contains(&key) {
        return Err(Refusal::Pinned);
    }
    // Dropping a disabled sell strip back onto a row restores all six slots.
    // Copying a placement preserves its own count, including zero.
    if key == SELLS && item.count() == Some(0) && !matches!(source, Source::Duplicate(_)) {
        if let Item::Control { count, .. } = &mut item {
            *count = Some(SELL_BUTTONS_MAX);
        }
    }
    Ok(item)
}

/// A stale or invalid dock name must not replace another panel's row.
fn new_panel(section: &mut BarsSection, name: &str) -> Result<BarId, Refusal> {
    if !panel_name(name) {
        return Err(Refusal::InvalidPanel);
    }
    let row = BarId::Panel(name.into());
    if section.0.contains_key(&row) {
        return Err(Refusal::DuplicatePanel);
    }
    section.0.insert(row.clone(), Vec::new());
    Ok(row)
}

/// Insert a place at its final index, never clamping a stale drop onto a different control.
fn insert(
    section: &mut BarsSection,
    row: &BarId,
    index: usize,
    item: Item,
) -> Result<PlaceId, Refusal> {
    let list = section.0.get_mut(row).ok_or(Refusal::MissingRow)?;
    if index > list.len() {
        return Err(Refusal::InvalidPlace);
    }
    let place = item.place().clone();
    list.insert(index, item);
    Ok(place)
}

/// Simulate one whole gesture before replacing the draft value. Every refusal leaves it intact.
pub fn apply(section: &mut BarsSection, op: &BarOp, seed: u64) -> Result<Change, Refusal> {
    let (next, place) = apply_owned(section.clone(), op, seed)?;
    Ok(Change {
        undo: std::mem::replace(section, next),
        place,
    })
}

/// The draft already decoded a private working copy. A refusal drops it without
/// duplicating the entire map for an undo record the draft never uses.
pub(super) fn apply_owned(
    mut next: BarsSection,
    op: &BarOp,
    seed: u64,
) -> Result<(BarsSection, Option<PlaceId>), Refusal> {
    let mut unchanged = false;
    let place = match op {
        BarOp::Place { source, row, index } => {
            let original = next.row(row).and_then(|items| items.get(*index)).cloned();
            let item = materialize(&mut next, source, row, seed)?;
            unchanged = original.as_ref() == Some(&item);
            Some(insert(&mut next, row, *index, item)?)
        }
        BarOp::Remove(id) => {
            let item = take(&mut next, id)?;
            if PINNED.contains(&item.key()) {
                return Err(Refusal::AlwaysVisible);
            }
            None
        }
        BarOp::SetCount { place, count } => {
            let (row, index) = position(&next, place)?;
            let item = next
                .0
                .get_mut(&row)
                .and_then(|list| list.get_mut(index))
                .ok_or(Refusal::MissingPlace)?;
            if !matches!(item.key(), SIZES | SELLS) {
                return Err(Refusal::NotCounted);
            }
            let Item::Control { count: current, .. } = item else {
                return Err(Refusal::NotCounted);
            };
            unchanged = *current == Some(*count);
            *current = Some(*count);
            Some(place.clone())
        }
        BarOp::CreatePanel { name, source } => {
            let row = new_panel(&mut next, name)?;
            if let Some(source) = source {
                let item = materialize(&mut next, source, &row, seed)?;
                Some(insert(&mut next, &row, 0, item)?)
            } else {
                None
            }
        }
        BarOp::DuplicatePanel { source, name } => {
            let original = next
                .row(&BarId::Panel(source.clone()))
                .ok_or(Refusal::MissingRow)?
                .to_vec();
            let row = new_panel(&mut next, name)?;
            let known = original
                .iter()
                .filter(|item| item.library_id().is_some() || home(item.key()).is_some());
            next.check_room(known.clone().count())?;
            for (index, item) in known.enumerate() {
                let item = copy(&next, item, seed.wrapping_add(index as u64))?;
                insert(&mut next, &row, index, item)?;
            }
            None
        }
        BarOp::RemovePanel(name) => {
            next.0
                .remove(&BarId::Panel(name.clone()))
                .ok_or(Refusal::MissingRow)?;
            None
        }
    };
    next.check()?;
    if unchanged {
        return Err(Refusal::SamePlace);
    }
    Ok((next, place))
}

#[cfg(test)]
mod tests;
