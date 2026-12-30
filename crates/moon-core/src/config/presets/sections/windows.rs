//! Separate preset docks and their restore rectangles, independent of the windowing toolkit.

pub mod controls;
pub mod placement;
pub mod session;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::{
    auto_dock::AUTO_DOCK,
    blocks::{AUTO_BLOCKS, BLOCKS, BlockEntry, BlockSettings, BlocksSection},
    chart_tabs::{self, TabKind},
    manual_dock::MANUAL_DOCK,
};
use crate::config::layout::GeomRect;
use crate::config::presets::{
    PresetMode, PresetNode, PresetTopology, SectionCodec, SectionScope, Sections,
    ids::{BlockKind, kind_of},
};

/// A reader that ignores window ownership could duplicate a live panel.
pub(in crate::config::presets) const FORMAT: u32 = 5;

/// The editor and block settings share one instance budget across the whole preset.
pub(in crate::config::presets) const MAX_BLOCKS: usize = 64;

/// Use the stable window identity for every gesture, including drags across docks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum DockId {
    #[default]
    Main,
    Window(Uuid),
}

/// The display UUID is the system identity. Origins are relative to its work area in logical
/// pixels, so a change of monitor order does not change the stored offset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetWindow {
    pub id: Uuid,
    /// Only a user-entered title persists. Otherwise the host follows the visible blocks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub enabled: bool,
    pub rect: GeomRect,
    pub dock: PresetTopology,
}

/// Button panels retain their distinct title category across window restores.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowBlock {
    Panel(BlockKind),
    Buttons,
}

impl PresetWindow {
    /// Generate the same opaque identity for a native detachment or an editor-created dock.
    pub fn new_id() -> Result<Uuid, getrandom::Error> {
        let mut bytes = [0; 16];
        getrandom::getrandom(&mut bytes)?;
        Ok(Uuid::from_bytes(bytes))
    }

    /// Return distinct visible kinds in layout order. The UI supplies localized titles and
    /// the wording for an empty dock or additional kinds beyond the first two.
    pub fn visible_kinds(&self) -> Vec<WindowBlock> {
        let dock = &self.dock;
        let mut kinds = Vec::new();
        visible_kinds(&dock.center, &mut kinds);
        for (side, closed) in [
            (&dock.left, dock.left_closed),
            (&dock.right, dock.right_closed),
            (&dock.bottom, dock.bottom_closed),
        ] {
            if let (Some((node, _)), false) = (side, closed) {
                visible_kinds(node, &mut kinds);
            }
        }
        kinds
    }
}

/// Presence owns the window set, even when it is empty. The main dock keeps its own section.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowsSection {
    /// Main window restore bounds in logical pixels relative to its display's work area.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main: Option<GeomRect>,
    pub windows: Vec<PresetWindow>,
}

impl WindowsSection {
    /// Detaching a chart creates a panel while the lending strip stays in place. Count
    /// disabled docks, but charge a shared AUTO reservation only once in the owner's view.
    pub fn can_add_panel(&self, main: &PresetTopology) -> bool {
        docks(Some(main), Some(self))
            .flat_map(|d| d.tree.panel_names())
            .collect::<BTreeSet<_>>()
            .len()
            < MAX_BLOCKS
    }

    /// Reserve typed titles first, then disambiguate localized captions without persisting them.
    pub fn titles(&self, localize: impl FnMut(&[WindowBlock]) -> String) -> Vec<(Uuid, String)> {
        Self::titles_for(self.windows.iter(), localize)
    }

    /// Resolve a live set or map without copying its potentially large panel trees.
    pub fn titles_for<'a>(
        windows: impl Iterator<Item = &'a PresetWindow> + Clone,
        mut localize: impl FnMut(&[WindowBlock]) -> String,
    ) -> Vec<(Uuid, String)> {
        let mut names = WindowNames::reserved(windows.clone());
        windows
            .map(|w| {
                let title = w
                    .name
                    .clone()
                    .unwrap_or_else(|| names.issue(&localize(&w.visible_kinds())));
                (w.id, title)
            })
            .collect()
    }

    /// Include closed windows and closed sides when checking identities or retaining settings.
    pub fn panel_names(&self) -> impl Iterator<Item = String> + '_ {
        docks(None, Some(self)).flat_map(|d| d.tree.panel_names())
    }

    /// The map may change a name, a display or a rectangle, but never the window's identity.
    pub fn get(&self, id: Uuid) -> Option<&PresetWindow> {
        self.windows.iter().find(|w| w.id == id)
    }

    /// Selecting a different dock tab is navigation even inside a closed window.
    pub(in crate::config::presets) fn same_layout(&self, other: &Self) -> bool {
        self.main == other.main
            && self.windows.len() == other.windows.len()
            && self.windows.iter().zip(&other.windows).all(|(a, b)| {
                a.id == b.id
                    && a.name == b.name
                    && a.enabled == b.enabled
                    && a.rect == b.rect
                    && a.dock.clone().same_layout(b.dock.clone())
            })
    }

    /// Validate identities across all separate docks, including dormant reservations.
    pub(in crate::config::presets) fn check(&self) -> Result<(), String> {
        let mut inventory = WindowInventory::default();
        let mut names = BTreeSet::new();
        for window in &self.windows {
            if window
                .name
                .as_deref()
                .is_some_and(|name| !valid_name(name) || !names.insert(name.trim()))
            {
                return Err("invalid or duplicate window name".into());
            }
            inventory.admit(window)?;
        }
        if self.main.is_some_and(|r| r.w == 0 || r.h == 0) {
            return Err("invalid window size".into());
        }
        Ok(())
    }
}

/// A damaged journal record must neither reserve a name nor charge the next good record's budget.
#[derive(Default)]
struct WindowInventory {
    ids: BTreeSet<Uuid>,
    panels: BTreeSet<String>,
}

impl WindowInventory {
    /// Portable files and live recovery share membership rules. Only the main AUTO dock has a rail.
    fn admit(&mut self, w: &PresetWindow) -> Result<(), String> {
        if self.ids.contains(&w.id) {
            return Err("duplicate window id".into());
        }
        if w.rect.w == 0 || w.rect.h == 0 {
            return Err("invalid window size".into());
        }
        super::validate_topology(&w.dock, PresetMode::Manual)?;
        let names = w.dock.panel_names();
        if names.len() + self.panels.len() > MAX_BLOCKS {
            return Err("too many window panels".into());
        }
        if names.iter().any(|name| self.panels.contains(name)) {
            return Err("duplicate window panel".into());
        }
        self.ids.insert(w.id);
        self.panels.extend(names);
        Ok(())
    }
}

/// One name per visible leaf, omitting copied instance suffixes and private block labels.
fn visible_kinds(node: &PresetNode, titles: &mut Vec<WindowBlock>) {
    let panel = match node {
        PresetNode::Panel { name, .. } => Some(name),
        PresetNode::Tabs { panels, active } => active.as_ref().or_else(|| panels.first()),
        PresetNode::Empty => None,
        PresetNode::Split { children, .. } => {
            for (child, _) in children {
                visible_kinds(child, titles);
            }
            None
        }
    };
    let Some(name) = panel else { return };
    let title = kind_of(name).map(|kind| match kind {
        BlockKind::Buttons => WindowBlock::Buttons,
        other => WindowBlock::Panel(other),
    });
    if let Some(title) = title.filter(|title| !titles.contains(title)) {
        titles.push(title);
    }
}

/// Reserve typed names first. Track the next suffix per base so a long list needs one pass.
#[derive(Default)]
struct WindowNames {
    taken: BTreeSet<String>,
    next: BTreeMap<String, usize>,
}

impl WindowNames {
    /// A closed window still owns its title.
    fn reserved<'a>(windows: impl Iterator<Item = &'a PresetWindow>) -> Self {
        Self {
            taken: windows
                .filter_map(|w| Some(w.name.as_deref()?.trim().to_owned()))
                .collect(),
            ..Self::default()
        }
    }

    /// Reserve suffix space by Unicode characters, including on recovery of a long typed title.
    fn issue(&mut self, base: &str) -> String {
        let base = base.trim();
        if self.taken.insert(base.to_owned()) {
            return base.to_owned();
        }
        let index = self.next.entry(base.to_owned()).or_insert(1);
        loop {
            *index += 1;
            let suffix = format!(" {index}");
            let prefix: String = base.chars().take(MAX_NAME - suffix.len()).collect();
            let name = format!("{}{suffix}", prefix.trim_end());
            if self.taken.insert(name.clone()) {
                return name;
            }
        }
    }

    /// A broken live title falls back to the automatic caption. No display text is needed here.
    fn live(&mut self, title: Option<&str>) -> Option<String> {
        title
            .filter(|name| valid_name(name))
            .map(|name| self.issue(name))
    }
}

const MAX_NAME: usize = 64;

/// Names share the single-line and length limits of the preset picker.
pub(in crate::config::presets) fn valid_name(name: &str) -> bool {
    super::valid_identifier(name) && name.chars().count() <= MAX_NAME
}

/// Both modes have a group layer. An AUTO editor writes the entire shared list.
pub struct WindowsCodec(SectionScope);

pub static WINDOWS: WindowsCodec = WindowsCodec(SectionScope::Group);
pub static AUTO_WINDOWS: WindowsCodec = WindowsCodec(SectionScope::Profile);

/// The group layer of AUTO holds its owner's live edits only.
pub fn for_mode(mode: PresetMode) -> &'static WindowsCodec {
    match mode {
        PresetMode::Manual => &WINDOWS,
        PresetMode::Auto => &AUTO_WINDOWS,
    }
}

/// The catalogue's synthetic default must never take ownership of an old desktop.
pub(in crate::config::presets) fn is_absent(key: &str, value: &Value) -> bool {
    value.is_null() && (key == WINDOWS.key() || key == AUTO_WINDOWS.key())
}

/// An owner's complete override wins even when all windows are off or the list is empty.
pub fn effective(sections: &Sections, mode: PresetMode) -> Result<Option<WindowsSection>, String> {
    sections
        .get(WINDOWS.key())
        .or_else(|| sections.get(for_mode(mode).key()))
        .map(Option::<WindowsSection>::deserialize)
        .transpose()
        .map(Option::flatten)
        .map_err(|error| error.to_string())
}

/// A disabled dock still reserves its names and definitions. Only enabled docks
/// participate in live visibility, gestures and slot publication.
#[derive(Clone, Copy)]
pub struct DockPlacement<'a> {
    pub id: DockId,
    pub enabled: bool,
    pub tree: &'a PresetTopology,
}

/// Traverse the exact same main and secondary addresses in the editor, file codecs and UI.
pub fn docks<'a>(
    main: Option<&'a PresetTopology>,
    windows: Option<&'a WindowsSection>,
) -> impl Iterator<Item = DockPlacement<'a>> {
    placed_docks(main, windows.into_iter().flat_map(|s| &s.windows))
}

/// A live owner supplies only the windows elected for its group. A file supplies the full list.
pub fn placed_docks<'a>(
    main: Option<&'a PresetTopology>,
    windows: impl IntoIterator<Item = &'a PresetWindow> + 'a,
) -> impl Iterator<Item = DockPlacement<'a>> {
    main.into_iter()
        .map(|tree| DockPlacement {
            id: DockId::Main,
            enabled: true,
            tree,
        })
        .chain(windows.into_iter().map(|w| DockPlacement {
            id: DockId::Window(w.id),
            enabled: w.enabled,
            tree: &w.dock,
        }))
}

/// Decode a complete or sparse preset, resolving the owner's override once.
#[derive(Default)]
pub struct WorkspaceDocks {
    pub main: Option<PresetTopology>,
    pub windows: Option<WindowsSection>,
    inherited: Option<WindowsSection>,
}

impl WorkspaceDocks {
    /// An absent main section does not erase the other docks in a partial patch.
    pub fn read(sections: &Sections, mode: PresetMode) -> Result<Self, String> {
        let key = match mode {
            PresetMode::Manual => MANUAL_DOCK.key(),
            PresetMode::Auto => AUTO_DOCK.key(),
        };
        let main = sections
            .get(key)
            .map(PresetTopology::deserialize)
            .transpose()
            .map_err(|e| e.to_string())?;
        let inherited = if mode == PresetMode::Auto && sections.contains_key(WINDOWS.key()) {
            sections
                .get(AUTO_WINDOWS.key())
                .map(Option::<WindowsSection>::deserialize)
                .transpose()
                .map_err(|e| e.to_string())?
                .flatten()
        } else {
            None
        };
        Ok(Self {
            main,
            windows: effective(sections, mode)?,
            inherited,
        })
    }

    /// Retain the file's order even if the primary dock is missing.
    pub fn iter(&self) -> impl Iterator<Item = DockPlacement<'_>> {
        docks(self.main.as_ref(), self.windows.as_ref())
    }

    /// Transfer and diagnostics also cover inherited placements hidden by a local AUTO override.
    pub fn all(&self) -> impl Iterator<Item = DockPlacement<'_>> {
        self.iter().chain(docks(None, self.inherited.as_ref()))
    }

    /// Count all placed blocks that can appear when this desktop opens.
    pub fn enabled_count(&self) -> usize {
        self.iter()
            .filter(|d| d.enabled)
            .map(|d| d.tree.panel_names().len())
            .sum()
    }
}

/// GeomRect is intentionally forgiving in layout.toml. Portable data must reject a lossy read.
fn check_rect(raw: &Value, rect: GeomRect) -> Result<(), String> {
    let fields = raw.as_object().ok_or("invalid rectangle")?;
    for (field, value) in fields {
        match field.as_str() {
            "x" | "y" | "w" | "h" => {}
            "display_uuid" if value.is_null() || rect.display_uuid.is_some() => {}
            "maximized" | "fullscreen" if value.is_boolean() => {}
            _ => return Err(format!("invalid rectangle field {field}")),
        }
    }
    Ok(())
}

impl SectionCodec for WindowsCodec {
    /// The key determines the memory scope even when both layers occur in one file.
    fn key(&self) -> &'static str {
        match self.0 {
            SectionScope::Group => "windows",
            SectionScope::Profile => "auto_windows",
        }
    }

    /// Only AUTO definitions have a shared layout.
    fn modes(&self) -> &'static [PresetMode] {
        match self.0 {
            SectionScope::Group => &[PresetMode::Manual, PresetMode::Auto],
            SectionScope::Profile => &[PresetMode::Auto],
        }
    }

    /// Live moves and closes are remembered by the owner.
    fn scope(&self) -> SectionScope {
        self.0
    }

    /// An empty managed list must still close previously open windows.
    fn format(&self, value: &Value) -> u32 {
        if value.is_null() {
            return 1;
        }
        value
            .get("windows")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|window| window.get("dock"))
            .map(super::dock_format)
            .fold(FORMAT, u32::max)
    }

    /// Only the title changes at the sharing boundary. Keep geometry and optional fields intact.
    fn sanitize(&self, value: &mut Value) {
        let Some(items) = value.get_mut("windows").and_then(Value::as_array_mut) else {
            return;
        };
        for item in items {
            if let Some(fields) = item.as_object_mut() {
                fields.remove("name");
            }
        }
    }

    /// Validate the complete list before any window is replaced.
    fn validate(&self, value: &Value, mode: PresetMode) -> Result<(), String> {
        let Some(section) = super::decode::<Option<WindowsSection>>(self, value, mode)? else {
            return Ok(());
        };
        section.check()?;
        if let (Some(raw), Some(rect)) = (value.get("main"), section.main) {
            check_rect(raw, rect)?;
        }
        let items = value
            .get("windows")
            .and_then(Value::as_array)
            .ok_or("missing windows")?;
        for (raw, window) in items.iter().zip(&section.windows) {
            check_rect(raw.get("rect").ok_or("missing rectangle")?, window.rect)?;
        }
        Ok(())
    }

    /// Tab selection in any of the docks is not an edit.
    fn equivalent(&self, base: &Value, captured: &Value) -> bool {
        base == captured
            || WindowsSection::deserialize(base)
                .ok()
                .zip(WindowsSection::deserialize(captured).ok())
                .is_some_and(|(a, b)| a.same_layout(&b))
    }

    /// A fresh workspace leaves detached windows alone. Only an explicit list opts in.
    fn factory(&self, _mode: PresetMode) -> Value {
        Value::Null
    }
}

/// An unconfigured chart opens its own Main. An explicit strip owns exactly the tabs it names.
pub(in crate::config::presets) fn main_count(entry: Option<&BlockEntry>) -> usize {
    match entry.and_then(|b| b.settings.as_ref()) {
        Some(BlockSettings::Chart(chart)) => chart
            .tabs
            .iter()
            .filter(|t| t.kind == TabKind::Main)
            .count(),
        _ => 1,
    }
}

/// Check the invariants that no individual dock or instance codec can see.
fn check_workspace(
    sections: &Sections,
    mode: PresetMode,
    windows: &WindowsSection,
) -> Result<(), String> {
    let dock = match mode {
        PresetMode::Manual => MANUAL_DOCK.key(),
        PresetMode::Auto => AUTO_DOCK.key(),
    };
    let main = sections
        .get(dock)
        .map(PresetTopology::deserialize)
        .transpose()
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    let mut blocks = BlocksSection::default();
    for codec in [&AUTO_BLOCKS, &BLOCKS] {
        if let Some(raw) = sections.get(codec.key()) {
            blocks.entries.extend(
                BlocksSection::deserialize(raw)
                    .map_err(|e| e.to_string())?
                    .entries,
            );
        }
    }
    let mut names = BTreeSet::new();
    for placement in docks(Some(&main), Some(windows)) {
        let mut mains = 0;
        let mut charts = false;
        for name in placement.tree.panel_names() {
            if kind_of(&name) == Some(BlockKind::Chart) {
                charts = true;
                let entry = blocks.entries.get(&name);
                if matches!(entry.and_then(|e| e.settings.as_ref()), Some(BlockSettings::Chart(c)) if c.tabs.is_empty())
                {
                    return Err("empty window chart".into());
                }
                mains += if name == BlockKind::Chart.panel_name() && entry.is_none() {
                    sections
                        .get("chart_tabs")
                        .map(chart_tabs::split)
                        .transpose()?
                        .filter(|(kinds, _)| !kinds.is_empty())
                        .map_or(1, |(kinds, _)| usize::from(kinds.contains(&TabKind::Main)))
                } else {
                    main_count(entry)
                };
            }
            if !names.insert(name) || names.len() > MAX_BLOCKS {
                return Err("duplicate or excess panel across windows".into());
            }
        }
        if charts && mains != 1 {
            return Err("a window with charts needs one Main".into());
        }
    }
    Ok(())
}

/// Cross-check both the profile layout and the owner's effective layout on file and draft reads.
pub(in crate::config::presets) fn validate_workspace(
    sections: &Sections,
    mode: PresetMode,
) -> Result<(), (&'static str, String)> {
    for codec in [&AUTO_WINDOWS, &WINDOWS] {
        let Some(raw) = sections.get(codec.key()) else {
            continue;
        };
        if raw.is_null() {
            continue;
        }
        WindowsSection::deserialize(raw)
            .map_err(|e| e.to_string())
            .and_then(|windows| check_workspace(sections, mode, &windows))
            .map_err(|reason| (codec.key(), reason))?;
    }
    Ok(())
}
