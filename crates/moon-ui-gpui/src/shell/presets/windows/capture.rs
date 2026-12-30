//! The picker, the draft and the map use the same inventory and never take an unselected desktop.

use super::{legacy, session};
use crate::{Backend, window::preset_window::geometry};
use gpui::{App, Window};
use moon_core::config::presets::{
    DockEngine, PresetMode, PresetTopology, Sections, WindowsSection,
    sections::{blocks::BlocksSection, windows as model},
};

/// The shell installs the destination before it publishes the selection. Only the original
/// detached reservations of an outgoing managed desktop can withhold panels from its successor.
pub(in crate::shell) fn destination(
    b: &Backend,
    group: &str,
    mode: PresetMode,
    sections: &Sections,
) -> Option<Vec<String>> {
    if let Some(set) = model::effective(sections, mode).ok().flatten() {
        return Some(set.panel_names().collect());
    }
    if mode != PresetMode::Manual {
        return None;
    }
    let kept = [mode, super::other_mode(mode)]
        .into_iter()
        .find_map(|mode| session(&b.presets, group, mode)?.kept_windows.as_ref())?;
    Some(
        kept.iter()
            .filter_map(|w| w.slot.as_ref().map(|s| s.panel.clone()))
            .collect(),
    )
}

/// Name the main-dock section of one workspace.
pub(super) fn dock_key(mode: PresetMode) -> &'static str {
    match mode {
        PresetMode::Manual => "manual_dock",
        PresetMode::Auto => "auto_dock",
    }
}

/// Keep navigation and live geometry in the group. No window codec is emitted for a v1 desktop.
pub(in crate::shell) fn active(b: &Backend, group: &str, mode: PresetMode, values: &mut Sections) {
    let Some(image) = session(&b.presets, group, mode) else {
        return;
    };
    let Some(order) = &image.claim else { return };
    if order.preset != b.presets.active(group, mode) {
        return;
    }
    let mut fields = b
        .presets
        .resolved(group, &order.preset, |id| super::super::factory(mode, id));
    if mode == PresetMode::Auto
        && values.contains_key("auto_dock")
        && let Some(shared) = fields.remove("auto_windows")
    {
        values.insert("auto_windows".into(), shared);
    }
    if let Some(saved) = fields.remove("windows") {
        values.insert("windows".into(), saved);
    }
}

/// A draft can take the physically open set in one undoable Enable operation. The caller
/// supplies its primary window, including when a compact editor palette has the focus.
pub(crate) fn open_windows(
    b: &Backend,
    group: &str,
    mode: PresetMode,
    window: &Window,
    cx: &App,
) -> anyhow::Result<(WindowsSection, BlocksSection)> {
    let (image, mut blocks) =
        if let Some(image) = session(&b.presets, group, mode).filter(|s| s.claim.is_some()) {
            let mut image = image.clone();
            let mut blocks = BlocksSection::default();
            // A first local AUTO detachment can coexist with a native chart. A
            // shared desktop instead already owns the complete set of windows.
            if image.kept_windows.is_none() {
                super::charts::capture(b, group, false, &mut image, &mut blocks, cx)?;
            }
            (image, blocks)
        } else {
            legacy::capture(b, group, mode, false, cx)?
        };
    let mut set = image
        .capture(&PresetTopology::default(), None)
        .ok_or_else(|| anyhow::anyhow!("incomplete preset window capture"))?
        .windows;
    set.main = geometry::capture(window, cx);
    for name in set.panel_names() {
        if let Some(entry) = b.block_for_mode(group, &name, mode) {
            blocks.entries.entry(name).or_insert_with(|| entry.clone());
        }
    }
    Ok((set, blocks))
}

/// The shared AUTO dock retains local return slots. A draft or a copy sees
/// the panel in just one place and leaves the shared authority untouched.
pub(in crate::shell) fn project_dock(
    mode: PresetMode,
    fields: &mut Sections,
    set: &WindowsSection,
) -> anyhow::Result<()> {
    let key = dock_key(mode);
    let mut dock = fields
        .get(key)
        .cloned()
        .map(serde_json::from_value::<PresetTopology>)
        .transpose()?
        .unwrap_or_default();
    let taken = set.panel_names().collect::<Vec<_>>();
    dock.retain_panels(|name| !taken.iter().any(|panel| panel == name));
    dock.engine = Some(DockEngine::Editor);
    fields.insert(key.into(), serde_json::to_value(dock)?);
    Ok(())
}

/// New from current and both Save As paths take the same panels. Existing explicit windows
/// include intentional closed entries and are already authoritative after a map edit.
pub(crate) fn take_open(
    b: &Backend,
    group: &str,
    mode: PresetMode,
    fields: &mut Sections,
    window: &Window,
    cx: &App,
) -> anyhow::Result<bool> {
    let existing = model::effective(fields, mode).map_err(anyhow::Error::msg)?;
    let (set, captured, adopt) = if let Some(mut set) = existing {
        let mut captured = BlocksSection::default();
        // A local AUTO panel is an override, not a complete desktop. The picker can
        // still see a native chart beside it. Only supplement the unedited snapshot.
        if mode == PresetMode::Auto
            && !super::replaces_desktop(&b.presets, group, mode)
            && super::effective(&b.presets, group, mode).as_ref() == Some(&set)
        {
            let mut charts = model::session::WindowSession::default();
            super::charts::capture(b, group, false, &mut charts, &mut captured, cx)?;
            set.windows
                .extend(charts.open.into_iter().map(|w| w.window));
        }
        let adopt = !captured.entries.is_empty();
        (set, captured, adopt)
    } else {
        let (set, captured) = super::open_windows(b, group, mode, window, cx)?;
        (set, captured, true)
    };
    if set.windows.is_empty() {
        return Ok(false);
    }
    project_dock(mode, fields, &set)?;
    if !adopt {
        return Ok(false);
    }
    fields.remove("windows");
    let (windows, blocks) = match mode {
        PresetMode::Manual => ("windows", "blocks"),
        PresetMode::Auto => ("auto_windows", "auto_blocks"),
    };
    if !captured.entries.is_empty() {
        let mut settings = fields
            .get(blocks)
            .cloned()
            .map(serde_json::from_value::<BlocksSection>)
            .transpose()?
            .unwrap_or_default();
        settings.entries.extend(captured.entries);
        fields.insert(blocks.into(), serde_json::to_value(settings)?);
    }
    fields.insert(windows.into(), serde_json::to_value(set)?);
    Ok(true)
}
