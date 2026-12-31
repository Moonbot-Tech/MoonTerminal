//! Dock instance names own the panel rows, including panels behind inactive tabs.

use std::collections::BTreeSet;

use serde::Deserialize;

use super::{AUTO_BARS, BARS, BarId, BarsSection, MAX_PANELS, Refusal, derived, for_mode, ids};
use crate::config::presets::{PresetMode, SectionCodec, Sections, sections::windows};

/// Unrelated dock blocks and malformed copy names never create a button row.
pub(in crate::config::presets) fn panel_name(name: &str) -> bool {
    ids::kind_of(name) == Some(ids::BlockKind::Buttons)
}

/// A history delta can hold panel rows without repeating the dock section.
pub(in crate::config::presets) fn reserved_panels(
    sections: &Sections,
) -> impl Iterator<Item = &String> {
    [&BARS, &AUTO_BARS]
        .into_iter()
        .filter_map(move |codec| sections.get(codec.key())?.as_object())
        .flat_map(|rows| rows.keys())
        .filter(|name| panel_name(name))
}

/// Keep surviving placements intact. Check capacity before removing even a single old row.
pub fn reconcile(section: &mut BarsSection, panels: &[String]) -> Result<bool, Refusal> {
    let desired: BTreeSet<_> = panels.iter().filter(|name| panel_name(name)).collect();
    if desired.len() > MAX_PANELS {
        return Err(Refusal::PanelLimit);
    }
    let old_len = section.0.len();
    section.0.retain(|id, _| match id {
        BarId::Panel(name) => desired.contains(name),
        _ => true,
    });
    let retained = section.0.len();
    for name in desired {
        section.0.entry(BarId::Panel(name.clone())).or_default();
    }
    Ok(old_len != retained || section.0.len() != retained)
}

/// A button row survives a move into another dock or a window that is currently off.
pub(in crate::config::presets) fn dock_panels(
    sections: &Sections,
    mode: PresetMode,
) -> Result<Vec<String>, String> {
    #[cfg(test)]
    super::PANEL_READS.set(super::PANEL_READS.get() + 1);
    let workspace = windows::WorkspaceDocks::read(sections, mode)?;
    Ok(workspace
        .iter()
        .flat_map(|d| d.tree.panel_names())
        .collect())
}

/// Keep opaque settings byte-identical if no rows were added or removed.
pub(in crate::config::presets) fn reconcile_value(
    value: &mut serde_json::Value,
    panels: &[String],
) -> Result<(), String> {
    let mut rows = BarsSection::deserialize(&*value).map_err(|error| error.to_string())?;
    if reconcile(&mut rows, panels).map_err(|error| error.to_string())? {
        *value = serde_json::json!(rows);
    }
    Ok(())
}

/// Reading or editing a dock must never materialize inherited rows or upgrade an old file.
/// Apply row operations first, then reconcile against the final dock. Reconciling first would
/// reserve an empty row at the very name that CreatePanel or DuplicatePanel needs to fill.
pub(in crate::config::presets) fn reconcile_stored(
    sections: &mut Sections,
    mode: PresetMode,
) -> Result<(), String> {
    let key = for_mode(mode).key();
    if sections.get(key).is_none_or(derived) {
        return Ok(());
    }
    let panels = dock_panels(sections, mode)?;
    if let Some(value) = sections.get_mut(key) {
        reconcile_value(value, &panels)?;
    }
    Ok(())
}
