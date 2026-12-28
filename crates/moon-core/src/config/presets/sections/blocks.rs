//! Instance settings for a group and the default layer shared by AUTO windows.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::chart_tabs::TabKind;
use super::chart_view::KindView;
use super::columns::{ORDER_KEYS, TableColumns};
use crate::config::layout::{MiniCoin, VenueKey};
use crate::config::presets::ids::{BlockKind, kind_of};
use crate::config::presets::{PresetMode, SectionCodec, SectionScope, Sections};
use crate::config::{BookKind, DetectViewCfg, ReportFilterPrefs};

/// A window remembers open tabs independently of its saved settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BlocksSection {
    pub entries: BTreeMap<String, BlockEntry>,
    pub shown: Vec<String>,
}

/// Display overrides and, optionally, settings for the specific panel kind.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BlockEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub header: Option<bool>,
    pub settings: Option<BlockSettings>,
}

/// Settings travel with an instance even when it moves between strips.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BlockSettings {
    Chart(ChartBlock),
    Books(BooksBlock),
    Table(TableBlock),
    Report(ReportBlock),
    BtcMini(BtcBlock),
    Detects(DetectsBlock),
}

/// Tab membership and the current selection inside a chart host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChartBlock {
    pub tabs: Vec<ChartTab>,
    pub shown: Option<String>,
    pub strip: Option<bool>,
}

/// Tab identity is local to the host. A set number belongs to this profile only.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChartTab {
    pub id: String,
    pub kind: TabKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set: Option<u32>,
    pub coin: CoinRef,
    pub core: CoreRef,
    pub view: Option<KindView>,
    pub main_detects: Option<bool>,
}

/// Choose where the displayed market follows selection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoinRef {
    Stack,
    Shared,
    Fixed(String),
}

/// Only symbolic core choices can travel between profiles.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoreRef {
    Active,
    All,
    Uid(u64),
}

/// Independent market and venue preferences for one book.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BooksBlock {
    pub style: Option<BookKind>,
    pub coin: CoinRef,
    pub venues: Option<Vec<VenueChoice>>,
}

/// Preserve explicit disabled venues as well as their order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VenueChoice {
    pub venue: VenueKey,
    pub core: CoreRef,
    pub on: bool,
}

/// Common table choices with optional column preferences.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableBlock {
    pub cores: CoreRef,
    pub real: Option<bool>,
    pub filter_row: Option<bool>,
    pub columns: Option<TableColumns>,
}

/// Report owns an additional set of filters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportBlock {
    pub table: TableBlock,
    pub filters: Option<ReportFilterPrefs>,
}

/// The mini chart selects its own asset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BtcBlock {
    pub coin: MiniCoin,
}

/// A strip and a full detects panel use the same display vocabulary.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetectsBlock {
    pub view: Box<DetectViewCfg>,
}

/// Local overrides replace a whole instance, never individual fields within one.
pub fn effective<'a>(
    shared: Option<&'a BlocksSection>,
    local: &'a BlocksSection,
    name: &str,
) -> Option<&'a BlockEntry> {
    local
        .entries
        .get(name)
        .or_else(|| shared?.entries.get(name))
}

impl BlocksSection {
    /// An empty section requires no new wire capabilities.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.shown.is_empty()
    }

    /// Only a local AUTO entry can hide a non-empty inherited choice.
    pub(in crate::config::presets) fn equivalent_over(
        base: &Value,
        captured: &Value,
        shared: Option<&Value>,
    ) -> bool {
        if base == captured {
            return true;
        }
        let shared = shared.and_then(|v| Self::deserialize(v).ok());
        Self::deserialize(base)
            .ok()
            .zip(Self::deserialize(captured).ok())
            .is_some_and(|(a, b)| a.edits(shared.as_ref()) == b.edits(shared.as_ref()))
    }

    /// Navigation is neutral. An empty entry matters only when removing it would
    /// reveal settings from the shared layer.
    fn edits(mut self, shared: Option<&Self>) -> Self {
        self.shown.clear();
        self.entries.retain(|name, entry| {
            if let Some(BlockSettings::Chart(chart)) = &mut entry.settings {
                chart.shown = None;
            }
            *entry != BlockEntry::default()
                || shared
                    .and_then(|s| s.entries.get(name))
                    .is_some_and(|e| *e != BlockEntry::default())
        });
        self
    }
}

impl ChartBlock {
    /// Each selected tab must resolve unambiguously in this host.
    fn validate(&self) -> Result<(), String> {
        let mut ids = HashSet::new();
        if self.tabs.len() > 16
            || self.tabs.iter().any(|tab| {
                !super::valid_identifier(&tab.id)
                    || !ids.insert(&tab.id)
                    || tab
                        .view
                        .as_ref()
                        .is_some_and(|v| v.candle_view.carried_lines.is_some())
            })
            || self.shown.as_ref().is_some_and(|id| !ids.contains(id))
        {
            return Err("invalid chart tabs or selection".into());
        }
        Ok(())
    }
}

impl TableBlock {
    /// Remove profile references and free text outside the public column registry.
    fn sanitize(&mut self, keys: &[&str]) {
        if matches!(self.cores, CoreRef::Uid(_)) {
            self.cores = CoreRef::All;
        }
        if let Some(columns) = &mut self.columns {
            columns.order.retain(|k| keys.contains(&k.as_str()));
            columns.visible.retain(|k| keys.contains(&k.as_str()));
        }
    }
}

/// Both layers use the same schema and differ only in scope and mode.
pub struct BlocksCodec(SectionScope);

pub static BLOCKS: BlocksCodec = BlocksCodec(SectionScope::Group);
pub static AUTO_BLOCKS: BlocksCodec = BlocksCodec(SectionScope::Profile);

impl SectionCodec for BlocksCodec {
    /// Stable wire keys for independent memories.
    fn key(&self) -> &'static str {
        match self.0 {
            SectionScope::Group => "blocks",
            SectionScope::Profile => "auto_blocks",
        }
    }

    /// Only AUTO has a shared layer.
    fn modes(&self) -> &'static [PresetMode] {
        match self.0 {
            SectionScope::Group => &[PresetMode::Manual, PresetMode::Auto],
            SectionScope::Profile => &[PresetMode::Auto],
        }
    }

    /// Route shared settings to the profile memory.
    fn scope(&self) -> SectionScope {
        self.0
    }

    /// A dock definition resets inherited choices even when it predates blocks.
    fn implicit(&self, definition: &Sections) -> Option<Value> {
        (definition.contains_key("auto_dock")
            || (self.0 == SectionScope::Group && definition.contains_key("manual_dock")))
        .then(super::default_value::<BlocksSection>)
    }

    /// Navigation alone also requires an instance-aware reader.
    fn format(&self, v: &Value) -> u32 {
        if BlocksSection::deserialize(v).is_ok_and(|s| s.is_empty()) {
            1
        } else {
            2
        }
    }

    /// Reject mismatched payloads before any panel receives them.
    fn validate(&self, v: &Value, mode: PresetMode) -> Result<(), String> {
        use BlockKind as K;
        use BlockSettings as S;
        let section: BlocksSection = super::validate_settings(self, v, mode)?;
        if section.entries.len() > 64 {
            return Err("too many block entries".into());
        }
        for (name, entry) in section.entries {
            let kind = kind_of(&name).ok_or("invalid block name")?;
            match (kind, entry.settings) {
                (_, None) => {}
                (K::Chart, Some(S::Chart(chart))) => chart.validate()?,
                (K::Books, Some(S::Books(_)))
                | (
                    K::Orders
                    | K::Assets
                    | K::CoreStatus
                    | K::Coins
                    | K::News
                    | K::Figures
                    | K::Log,
                    Some(S::Table(_)),
                )
                | (K::Report, Some(S::Report(_)))
                | (K::BtcMini, Some(S::BtcMini(_)))
                | (K::Detects | K::DetectsStrip, Some(S::Detects(_))) => {}
                _ => return Err(format!("settings do not match {name}")),
            }
        }
        Ok(())
    }

    /// Changing the shown tab at either level is navigation.
    fn equivalent(&self, base: &Value, captured: &Value) -> bool {
        BlocksSection::equivalent_over(base, captured, None)
    }

    /// Remove machine-local references on both sides of the import boundary.
    fn sanitize(&self, value: &mut Value) {
        let Ok(mut section) = BlocksSection::deserialize(&*value) else {
            return;
        };
        for (name, entry) in &mut section.entries {
            entry.label = None;
            match &mut entry.settings {
                Some(BlockSettings::Chart(chart)) => {
                    for tab in &mut chart.tabs {
                        tab.set = None;
                        if matches!(tab.core, CoreRef::Uid(_)) {
                            tab.core = CoreRef::Active;
                        }
                        if let Some(view) = &mut tab.view {
                            for row in &mut view.chart_labels.rows {
                                row.name.clear();
                            }
                        }
                    }
                }
                Some(BlockSettings::Books(book)) => {
                    for choice in book.venues.iter_mut().flatten() {
                        if matches!(choice.core, CoreRef::Uid(_)) {
                            choice.core = CoreRef::Active;
                        }
                    }
                }
                Some(BlockSettings::Table(table)) => {
                    table.sanitize(if kind_of(name) == Some(BlockKind::Orders) {
                        ORDER_KEYS
                    } else {
                        &[]
                    });
                }
                Some(BlockSettings::Report(report)) => {
                    report.table.sanitize(crate::db::DISPLAY_COLUMNS);
                    if let Some(filters) = &mut report.filters {
                        filters.overview_cores = None;
                    }
                }
                _ => {}
            }
        }
        *value = serde_json::json!(section);
    }

    /// Old layouts inherit no instance overrides.
    fn factory(&self, _mode: PresetMode) -> Value {
        super::default_value::<BlocksSection>()
    }
}

#[cfg(test)]
mod tests;
