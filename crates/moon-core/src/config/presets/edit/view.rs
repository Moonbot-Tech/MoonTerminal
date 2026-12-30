//! Typed boundaries between a portable preset and its editable docks.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

use super::super::{
    PresetMode, PresetNode as Node, PresetTopology, SectionCodec, Sections, WindowsSection, codec,
    ids::BlockKind,
    sections::{
        auto_dock::AUTO_DOCK,
        bars,
        blocks::{
            AUTO_BLOCKS, BLOCKS, BlockEntry, BlockSettings, BlocksSection, ChartBlock, ChartTab,
            CoinRef, CoreRef,
        },
        chart_tabs::{self, TabKind},
        chart_view::ChartViews,
        columns::{COLUMNS, ColumnsSection},
        manual_dock::MANUAL_DOCK,
        windows,
    },
};
use super::{Area, fold};

/// Structural failures on entry remain separate from refused user gestures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditError {
    InvalidSection(String),
    InvalidDetached,
    Limit,
}

/// One workspace, with local entries overlaid on shared settings in AUTO.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditView {
    pub mode: PresetMode,
    pub dock: PresetTopology,
    pub blocks: BlocksSection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<WindowsSection>,
}

/// Select the two sections the editor owns in this mode.
pub(super) fn keys(mode: PresetMode) -> (&'static str, &'static str) {
    match mode {
        PresetMode::Manual => (MANUAL_DOCK.key(), BLOCKS.key()),
        PresetMode::Auto => (AUTO_DOCK.key(), AUTO_BLOCKS.key()),
    }
}

/// A missing section in a partial preset has no overrides.
pub(super) fn decode<T: serde::de::DeserializeOwned + Default>(
    sections: &Sections,
    key: &str,
) -> Result<T, EditError> {
    sections
        .get(key)
        .map(T::deserialize)
        .transpose()
        .map(|v| v.unwrap_or_default())
        .map_err(|_| EditError::InvalidSection(key.into()))
}

/// Keep obsolete or future sections opaque, but check every registered codec at a journal boundary.
pub(super) fn validate(mode: PresetMode, sections: &Sections) -> Result<(), EditError> {
    validate_changes(mode, &Sections::new(), sections)
}

/// Already admitted inputs need no repeat codec work while the pointer moves.
pub(super) fn validate_changes(
    mode: PresetMode,
    base: &Sections,
    sections: &Sections,
) -> Result<(), EditError> {
    for (key, value) in sections {
        if base.get(key) == Some(value) {
            continue;
        }
        if let Some(c) = codec(key) {
            c.validate(value, mode)
                .map_err(|_| EditError::InvalidSection(key.clone()))?;
        }
    }
    // A deletion matters as much as an insertion. Other sections cannot affect dock membership
    // or the number of Main tabs and should not decode every window on each pointer sample.
    let (dock, blocks) = keys(mode);
    if [
        dock,
        blocks,
        BLOCKS.key(),
        windows::WINDOWS.key(),
        windows::for_mode(mode).key(),
        "chart_tabs",
    ]
    .iter()
    .any(|&key| base.get(key) != sections.get(key))
    {
        windows::validate_workspace(sections, mode)
            .map_err(|(key, _)| EditError::InvalidSection(key.into()))?;
    }
    Ok(())
}

/// A promoted host keeps the original Main defaults.
pub(super) fn main_tab() -> ChartTab {
    ChartTab {
        id: "main".into(),
        kind: TabKind::Main,
        set: None,
        coin: CoinRef::Stack,
        core: CoreRef::Active,
        view: None,
        main_detects: None,
    }
}

/// Expose an old strip to the settings form without adding a persistent entry on read.
pub(super) fn legacy_chart(sections: &Sections) -> Option<ChartBlock> {
    let (kinds, _) = chart_tabs::split(sections.get("chart_tabs")?).ok()?;
    if kinds.is_empty() {
        return None;
    }
    let views: ChartViews = decode(sections, "chart_view").ok()?;
    let tabs = kinds
        .into_iter()
        .map(|kind| {
            let (id, view) = match kind {
                TabKind::Main => ("main", views.main.clone()),
                TabKind::Add => ("add", views.add_to.clone()),
                TabKind::Custom => ("set", views.compare.clone()),
            };
            ChartTab {
                id: id.into(),
                kind,
                view,
                main_detects: if kind == TabKind::Main {
                    views.main_detects
                } else {
                    None
                },
                ..main_tab()
            }
        })
        .collect();
    Some(ChartBlock {
        tabs,
        shown: None,
        strip: None,
    })
}

/// Ignore navigation at both levels and compare a default rail with an absent preference.
fn neutral(mut dock: PresetTopology) -> PresetTopology {
    /// Forget active strip members without changing their order.
    fn clear(node: &mut Node) {
        match node {
            Node::Tabs { active, .. } => *active = None,
            Node::Split { children, .. } => children.iter_mut().for_each(|(n, _)| clear(n)),
            _ => {}
        }
    }
    clear(&mut dock.center);
    for (n, _) in [&mut dock.left, &mut dock.right, &mut dock.bottom]
        .into_iter()
        .flatten()
    {
        clear(n);
    }
    if dock.rail_width == Some(crate::config::AUTO_WORKSPACE_RAIL_WIDTH_DEFAULT) {
        dock.rail_width = None;
    }
    dock
}

impl EditView {
    /// Validate the preset and fold visible docks only in the working copy.
    pub fn read(mode: PresetMode, sections: &Sections) -> Result<Self, EditError> {
        validate(mode, sections)?;
        Self::project(mode, sections)
    }

    /// Build a projection from an already admitted snapshot.
    fn project(mode: PresetMode, sections: &Sections) -> Result<Self, EditError> {
        let (layout, entries) = keys(mode);
        let mut dock: PresetTopology = decode(sections, layout)?;
        fold::fold(&mut dock);
        if !dock.valid_fractions() {
            return Err(EditError::InvalidSection(layout.into()));
        }
        let mut blocks: BlocksSection = decode(sections, entries)?;
        if mode == PresetMode::Auto {
            let local: BlocksSection = decode(sections, BLOCKS.key())?;
            blocks.entries.extend(local.entries);
            blocks.shown = local.shown;
        }
        let mut windows = windows::effective(sections, mode)
            .map_err(|_| EditError::InvalidSection(windows::for_mode(mode).key().into()))?;
        for w in windows.iter_mut().flat_map(|set| &mut set.windows) {
            fold::fold(&mut w.dock);
            for name in &blocks.shown {
                w.dock.select_tab(name);
            }
        }
        let chart = BlockKind::Chart.panel_name();
        let has_chart = fold::contains(&dock.center, chart)
            || windows
                .iter()
                .flat_map(|set| &set.windows)
                .any(|w| fold::contains(&w.dock.center, chart));
        if let Some(chart_block) = (has_chart && !blocks.entries.contains_key(chart))
            .then(|| legacy_chart(sections))
            .flatten()
        {
            blocks.entries.insert(
                chart.into(),
                BlockEntry {
                    settings: Some(BlockSettings::Chart(chart_block)),
                    ..Default::default()
                },
            );
        }
        for p in &blocks.shown {
            dock.select_tab(p);
        }
        Ok(Self {
            mode,
            dock,
            blocks,
            windows,
        })
    }

    /// Only changed sections are replaced. Opening an old dock alone keeps its original encoding.
    pub fn write(&self, sections: &mut Sections) {
        let Ok(before) = Self::project(self.mode, sections) else {
            return;
        };
        self.write_changes(sections, &before, None);
    }

    /// Apply only the entries whose effective values changed. Local overrides for
    /// other names stay local, including when the draft is a shared AUTO layout.
    fn write_changes(&self, sections: &mut Sections, before: &Self, issued: Option<&str>) {
        let (layout, entries) = keys(self.mode);
        self.write_windows(sections, before);
        let mut local: BlocksSection = decode(sections, BLOCKS.key()).unwrap_or_default();
        let mut shared: BlocksSection = decode(sections, entries).unwrap_or_default();
        let old_local = local.clone();
        let old_shared = shared.clone();
        let changed: BTreeSet<_> = before
            .blocks
            .entries
            .keys()
            .chain(self.blocks.entries.keys())
            .filter(|p| before.blocks.entries.get(*p) != self.blocks.entries.get(*p))
            .map(String::as_str)
            .chain(issued)
            .collect();
        for name in changed {
            local.entries.remove(name);
            let dest = if self.mode == PresetMode::Manual {
                &mut local
            } else {
                &mut shared
            };
            if let Some(entry) = self.blocks.entries.get(name) {
                dest.entries.insert(name.into(), entry.clone());
            } else {
                dest.entries.remove(name);
            }
        }
        local.shown.clone_from(&self.blocks.shown);
        if self.dock != before.dock
            || (self.blocks != before.blocks
                && sections.get(layout).and_then(|v| v.get("engine")).is_none())
        {
            sections.insert(layout.into(), serde_json::json!(self.dock));
        }
        if local != old_local {
            sections.insert(BLOCKS.key().into(), serde_json::json!(local));
        }
        if self.mode == PresetMode::Auto && shared != old_shared {
            sections.insert(entries.into(), serde_json::json!(shared));
        }
    }

    /// Detach only from the editable projection. Closed roots never participate in hit testing.
    pub(super) fn visible(
        mode: PresetMode,
        sections: &Sections,
        detached: &[String],
    ) -> Result<Self, EditError> {
        let mut view = Self::project(mode, sections)?;
        if view.windows.is_none() {
            fold::prune(&mut view.dock.center, detached, None);
        }
        Ok(view)
    }

    /// A legacy tab's ordinal need not match its actual live stack address.
    pub(super) fn resolve_numbers(&mut self, numbers: &super::TabNumbers) {
        for (host, tabs) in numbers {
            let Some(BlockSettings::Chart(chart)) = self
                .blocks
                .entries
                .get_mut(host)
                .and_then(|e| e.settings.as_mut())
            else {
                continue;
            };
            for tab in &mut chart.tabs {
                if tab.kind != TabKind::Main && tab.set.is_none() {
                    tab.set = tabs.get(&tab.id).copied();
                }
            }
        }
    }

    /// Restore hidden names around surviving anchors before persisting a step.
    pub(super) fn store(
        &self,
        sections: &mut Sections,
        detached: &[String],
        resize: Option<Area>,
        numbers: &super::TabNumbers,
        issued: Option<&str>,
    ) -> Result<(), EditError> {
        let mut before = Self::project(self.mode, sections)?;
        before.resolve_numbers(numbers);
        if detached.is_empty() || self.windows.is_some() {
            self.write_changes(sections, &before, issued);
        } else {
            let mut saved = self.clone();
            fold::restore_detached(&mut saved.dock, &before.dock, detached, resize);
            saved.write_changes(sections, &before, issued);
        }
        Ok(())
    }

    /// Compare visible choices at their native precision, independently of undo depth.
    pub(super) fn same_content(&self, other: &Self) -> bool {
        self.mode == other.mode
            && match (&self.windows, &other.windows) {
                (Some(a), Some(b)) => a.same_layout(b),
                (a, b) => a == b,
            }
            && neutral(self.dock.clone()).matches(&neutral(other.dock.clone()))
            && BLOCKS.equivalent(
                &serde_json::json!(self.blocks),
                &serde_json::json!(other.blocks),
            )
    }
}

/// Remember the local selection and distinguish a covered tab from the already visible one.
pub(super) fn select(sections: &mut Sections, root: &Node, name: &str) -> bool {
    let path = fold::enclosing(root, &[name.into()]);
    let Some(Node::Tabs { panels, active }) = fold::at(root, &path) else {
        return false;
    };
    if !panels.iter().any(|p| p == name)
        || active
            .as_ref()
            .or_else(|| panels.first())
            .is_some_and(|p| p == name)
    {
        return false;
    }
    let Ok(mut local) = decode::<BlocksSection>(sections, BLOCKS.key()) else {
        return false;
    };
    local.shown.retain(|p| !panels.contains(p));
    if local.shown.len() >= 64 {
        return false;
    }
    local.shown.push(name.into());
    sections.insert(BLOCKS.key().into(), serde_json::json!(local));
    true
}

/// Change only the selected id in the layer that already owns this chart.
/// A legacy strip must retain its live comparison addresses when it becomes explicit.
pub(super) fn select_chart(sections: &mut Sections, view: &EditView, host: &str, id: &str) -> bool {
    let mut key = BLOCKS.key();
    let Ok(mut blocks) = decode::<BlocksSection>(sections, key) else {
        return false;
    };
    if view.mode == PresetMode::Auto && !blocks.entries.contains_key(host) {
        key = AUTO_BLOCKS.key();
        let Ok(shared) = decode(sections, key) else {
            return false;
        };
        blocks = shared;
    }
    if host == BlockKind::Chart.panel_name() && !blocks.entries.contains_key(host) {
        // The journal has already resolved unnamed legacy tabs to their live set numbers.
        let Some(entry) = view.blocks.entries.get(host) else {
            return false;
        };
        blocks.entries.insert(host.into(), entry.clone());
    }
    let Some(BlockSettings::Chart(chart)) = blocks
        .entries
        .get_mut(host)
        .and_then(|b| b.settings.as_mut())
    else {
        return false;
    };
    let active = chart
        .shown
        .as_deref()
        .or_else(|| chart.tabs.first().map(|t| t.id.as_str()));
    if active == Some(id) || !chart.tabs.iter().any(|t| t.id == id) {
        return false;
    }
    chart.shown = Some(id.to_owned());
    sections.insert(key.into(), serde_json::json!(blocks));
    true
}

/// Dock and block comparisons use their projected values, including the local AUTO layer.
fn projected(mode: PresetMode, key: &str) -> bool {
    let (dock, entries) = keys(mode);
    key == dock
        || key == entries
        || key == BLOCKS.key()
        || key == windows::WINDOWS.key()
        || key == windows::for_mode(mode).key()
}

/// Codec comparisons are directional. An additive reset requests tabs without closing extras.
fn same_setting(key: &str, target: &Value, captured: &Value) -> bool {
    if target == captured {
        return true;
    }
    if !codec(key).is_some_and(|c| c.equivalent(target, captured)) {
        return false;
    }
    if key != COLUMNS.key() {
        return true;
    }
    // The picker tolerates an unseeded table. A reset must still deliver its first explicit list.
    let (Ok(wanted), Ok(live)) = (
        ColumnsSection::deserialize(target),
        ColumnsSection::deserialize(captured),
    ) else {
        return false;
    };
    [(wanted.orders, live.orders), (wanted.report, live.report)]
        .into_iter()
        .all(|(want, have)| {
            (want.visible.is_empty() || !have.visible.is_empty())
                && (want.order.is_empty() || !have.order.is_empty())
        })
}

/// Preserve the live encoding of equivalent settings before projecting a reset into chart blocks.
pub(super) fn preserve_capture(mode: PresetMode, reset: &mut Sections, start: &Sections) {
    for (key, target) in reset {
        let Some(captured) = start.get(key) else {
            continue;
        };
        if !projected(mode, key) && target != captured && same_setting(key, target, captured) {
            target.clone_from(captured);
        }
    }
}

/// Compare requested settings outside the projected view without losing a first explicit choice.
pub(super) fn same_other(mode: PresetMode, target: &Sections, captured: &Sections) -> bool {
    target.keys().chain(captured.keys()).all(|key| {
        projected(mode, key)
            || match (target.get(key), captured.get(key)) {
                (Some(wanted), Some(live)) => same_setting(key, wanted, live),
                (wanted, live) => bars::same(key, wanted, live),
            }
    })
}

/// Live glues use legacy per-window values only without an instance override.
pub(super) fn depends_on_reset(
    name: &str,
    view: &EditView,
    start: &Sections,
    current: &Sections,
) -> bool {
    let settings = view
        .blocks
        .entries
        .get(name)
        .and_then(|e| e.settings.as_ref());
    match super::super::ids::kind_of(name) {
        Some(kind @ (BlockKind::Orders | BlockKind::Report)) => {
            let key = if kind == BlockKind::Orders {
                "orders"
            } else {
                "report"
            };
            let columns = |s: &Sections| {
                s.get("columns")
                    .and_then(|v| v.get(key))
                    .and_then(|v| {
                        super::super::sections::columns::TableColumns::deserialize(v).ok()
                    })
                    .unwrap_or_default()
            };
            let own = match settings {
                Some(BlockSettings::Table(t)) => t.columns.as_ref(),
                Some(BlockSettings::Report(r)) => r.table.columns.as_ref(),
                _ => None,
            };
            let (before, after) = (columns(start), columns(current));
            (before.visible != after.visible && own.is_none_or(|c| c.visible.is_empty()))
                || (before.order != after.order && own.is_none_or(|c| c.order.is_empty()))
        }
        _ if settings.is_some() => false,
        Some(BlockKind::Detects | BlockKind::DetectsStrip) => {
            start.get("detects") != current.get("detects")
        }
        Some(BlockKind::Chart) if name == BlockKind::Chart.panel_name() => {
            ["chart_view", "chart_tabs"]
                .iter()
                .any(|k| start.get(*k) != current.get(*k))
        }
        _ => false,
    }
}
