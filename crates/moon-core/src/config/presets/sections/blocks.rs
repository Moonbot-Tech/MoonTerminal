//! Instance settings for a group and the default layer shared by AUTO windows.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::chart_tabs::TabKind;
use super::chart_view::KindView;
use super::columns::{TableColumns, table_keys};
use crate::config::layout::{MiniCoin, VenueKey};
use crate::config::presets::ids::{BlockKind, kind_of};
use crate::config::presets::library::LibraryId;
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
    Tile { library: LibraryId },
    Button { library: LibraryId },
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

/// An explicit selection is local to the profile. Empty means All only in the picker.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableCores {
    Active,
    #[default]
    All,
    Uids(Vec<u64>),
}

impl TableCores {
    /// Bound both the picker and an untrusted preset before intersecting with the group.
    pub const MAX_SELECTION: usize = 1024;

    /// Write a stable list regardless of the order in which the user selected its members.
    pub fn from_selection(selection: &HashSet<u64>) -> Option<Self> {
        if selection.len() > Self::MAX_SELECTION {
            return None;
        }
        if selection.is_empty() {
            return Some(Self::All);
        }
        let mut ids: Vec<_> = selection.iter().copied().collect();
        ids.sort_unstable();
        Some(Self::Uids(ids))
    }

    /// Duplicate and empty sets have no unambiguous picker representation.
    pub(in crate::config::presets) fn validate(&self) -> Result<(), String> {
        let Self::Uids(ids) = self else { return Ok(()) };
        if ids.is_empty()
            || ids.len() > Self::MAX_SELECTION
            || ids.iter().collect::<HashSet<_>>().len() != ids.len()
        {
            return Err("invalid table core selection".into());
        }
        Ok(())
    }
}

/// An explicit All overrides a host that normally shows only real trades.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableKind {
    Real,
    Emu,
    All,
}

/// Common table choices with optional column preferences.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableBlock {
    pub cores: TableCores,
    pub real: Option<TableKind>,
    pub filter_row: Option<bool>,
    pub columns: Option<TableColumns>,
}

/// Report owns an additional set of filters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportBlock {
    pub table: TableBlock,
    pub filters: Option<ReportFilterPrefs>,
    #[serde(default)]
    pub show_comment: Option<bool>,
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
    /// A placement or its shown tab may be the only reference in a window-local layer.
    pub(in crate::config::presets) fn uses_library(&self) -> bool {
        self.entries
            .keys()
            .chain(&self.shown)
            .any(|name| kind_of(name).is_some_and(BlockKind::is_own))
    }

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
            entry.clear_navigation();
            let mut inherited = shared
                .and_then(|s| s.entries.get(name))
                .cloned()
                .unwrap_or_default();
            inherited.clear_navigation();
            *entry != inherited
        });
        self
    }
}

impl BlockEntry {
    /// Settings of an own block live in the library. Only its placement belongs here.
    pub fn library_id(&self) -> Option<LibraryId> {
        match self.settings.as_ref()? {
            BlockSettings::Tile { library } | BlockSettings::Button { library } => Some(*library),
            _ => None,
        }
    }

    /// Keep a placement's independent header choice when assigning an imported or copied id.
    pub(in crate::config::presets) fn link(
        &mut self,
        kind: BlockKind,
        id: LibraryId,
    ) -> Result<(), String> {
        self.settings = Some(match kind {
            BlockKind::Tile => BlockSettings::Tile { library: id },
            BlockKind::Button => BlockSettings::Button { library: id },
            _ => return Err("not a library block".into()),
        });
        Ok(())
    }

    /// Navigation changes neither the local settings nor their shared baseline.
    fn clear_navigation(&mut self) {
        if let Some(BlockSettings::Chart(chart)) = &mut self.settings {
            chart.shown = None;
        }
    }

    /// Check the original JSON as live configuration decoders may replace invalid values.
    pub(in crate::config::presets) fn decode_checked(
        name: &str,
        raw: &Value,
    ) -> Result<Self, String> {
        use BlockKind as K;
        use BlockSettings as S;
        let kind = kind_of(name).ok_or("invalid block name")?;
        let entry = Self::deserialize(raw).map_err(|e| e.to_string())?;
        let mut output = serde_json::json!(&entry);
        // Only these two optional fields are omitted on serialization. Their owning
        // types deny unknown fields, so accepting null cannot hide a misspelling.
        if let Some(object) = output.as_object_mut() {
            object.entry("label").or_insert(Value::Null);
        }
        let settings = raw.get("settings").unwrap_or(&Value::Null);
        match (kind, &entry.settings) {
            (_, None) if !kind.is_own() => {}
            (K::Tile, Some(S::Tile { library })) | (K::Button, Some(S::Button { library }))
                if library.valid() => {}
            (K::Chart, Some(S::Chart(chart))) => {
                chart.validate()?;
                if let Some(tabs) = output
                    .pointer_mut("/settings/tabs")
                    .and_then(Value::as_array_mut)
                {
                    for tab in tabs.iter_mut().filter_map(Value::as_object_mut) {
                        tab.entry("set").or_insert(Value::Null);
                    }
                }
                for tab in settings
                    .get("tabs")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if let Some(view) = tab.get("view").filter(|v| !v.is_null()) {
                        super::chart_view::CHART_VIEW
                            .validate(&serde_json::json!({"main":view}), PresetMode::Manual)?;
                    }
                }
            }
            (K::Books, Some(S::Books(book))) if book.coin.valid() => {}
            (K::Detects | K::DetectsStrip, Some(S::Detects(_))) => {
                super::detects::DETECTS.validate(
                    settings.get("view").ok_or("missing view")?,
                    PresetMode::Manual,
                )?;
            }
            (
                K::Orders | K::Assets | K::CoreStatus | K::Coins | K::News | K::Figures | K::Log,
                Some(S::Table(table)),
            ) => table.cores.validate()?,
            (K::Report, Some(S::Report(report))) => report.table.cores.validate()?,
            (K::BtcMini, Some(S::BtcMini(_))) => {}
            _ => return Err(format!("settings do not match {name}")),
        }
        // ReportFilterPrefs tolerates corrupt primitives in layout.toml. A journal
        // entry losing one of these would silently query a different set of trades.
        if settings
            .get("filters")
            .and_then(Value::as_object)
            .is_some_and(|fields| {
                let saved = output.pointer("/settings/filters");
                fields
                    .iter()
                    .any(|(key, value)| saved.and_then(|s| s.get(key)) != Some(value))
            })
        {
            return Err("unsupported report filter value".into());
        }
        super::check_keys(raw, &output)?;
        Ok(entry)
    }
}

impl CoinRef {
    /// A fixed market can be displayed on one line.
    fn valid(&self) -> bool {
        !matches!(self, Self::Fixed(name) if !super::valid_identifier(name))
    }
}

impl ChartBlock {
    /// Each selected tab must resolve unambiguously in this host.
    fn validate(&self) -> Result<(), String> {
        let mut ids = HashSet::new();
        if self.tabs.len() > 16
            || self.tabs.iter().any(|tab| {
                !super::valid_identifier(&tab.id) || !ids.insert(&tab.id) || !tab.coin.valid()
                    // Leave room for new local sets above every imported address.
                    || tab.set.is_some_and(|n| n > i32::MAX as u32)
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
        if matches!(self.cores, TableCores::Uids(_)) {
            self.cores = TableCores::All;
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

impl BlocksCodec {
    /// Only tables can lose a local core selection, including the nested table of a report.
    fn table_scope(entry: &Value) -> Option<&Value> {
        let settings = entry.get("settings")?;
        match settings.get("kind")?.as_str()? {
            "table" => settings.get("cores"),
            "report" => settings.get("table")?.get("cores"),
            _ => None,
        }
    }

    /// The portable flag carries no identity and is absent on tables that already covered all cores.
    pub(in crate::config::presets) fn mark_export(source: &Value, portable: &mut Value) {
        let Some(entries) = portable.get_mut("entries").and_then(Value::as_object_mut) else {
            return;
        };
        let Some(original) = source.get("entries") else {
            return;
        };
        for (name, entry) in entries {
            let Some(fields) = entry.as_object_mut() else {
                continue;
            };
            if original
                .get(name)
                .and_then(Self::table_scope)
                .and_then(|v| v.get("uids"))
                .is_some()
            {
                fields.insert("cores_widened".into(), Value::Bool(true));
            }
        }
    }

    /// Consume transfer metadata before strict validation so it can never enter local settings.
    pub(in crate::config::presets) fn take_widened(
        value: &mut Value,
        names: &mut Vec<String>,
    ) -> Result<(), String> {
        let Some(entries) = value.get_mut("entries").and_then(Value::as_object_mut) else {
            return Ok(());
        };
        for (name, entry) in entries {
            let flag = entry
                .as_object_mut()
                .and_then(|fields| fields.remove("cores_widened"));
            let scope = Self::table_scope(entry);
            match flag {
                Some(Value::Bool(widened)) if scope.and_then(Value::as_str) == Some("all") => {
                    if widened {
                        names.push(name.clone());
                    }
                }
                None => {
                    // A local file may still carry the selection that import will remove.
                    if scope.and_then(|v| v.get("uids")).is_some() {
                        names.push(name.clone());
                    }
                }
                Some(_) => return Err("invalid table scope marker".into()),
            }
        }
        Ok(())
    }

    /// A draft may open an ambiguous strip for repair. A new preset file must
    /// only contain strips the editor can author with its single Main stack.
    pub(in crate::config::presets) fn validate_section(
        &self,
        v: &Value,
        mode: PresetMode,
        preset_file: bool,
    ) -> Result<(), String> {
        let section: BlocksSection = super::decode(self, v, mode)?;
        if section.entries.len() > 64
            || section.shown.len() > 64
            || section.shown.iter().any(|name| kind_of(name).is_none())
        {
            return Err("invalid block count or selection".into());
        }
        if let Some(entries) = v.get("entries").and_then(Value::as_object) {
            for (name, raw) in entries {
                let entry = BlockEntry::decode_checked(name, raw)?;
                if preset_file
                    && matches!(
                        entry.settings, Some(BlockSettings::Chart(chart))
                        if chart.tabs.iter().filter(|tab| tab.kind == TabKind::Main).count() > 1
                    )
                {
                    return Err("multiple Main tabs in one chart block".into());
                }
            }
        }
        Ok(())
    }
}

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

    /// Even a partial capture carrying only a panel caption or tab choice needs its reader.
    fn format(&self, v: &Value) -> u32 {
        let Ok(s) = BlocksSection::deserialize(v) else {
            return 2;
        };
        if s.uses_library() {
            crate::config::presets::format::OWN_FORMAT
        } else if s
            .entries
            .keys()
            .chain(&s.shown)
            .any(|name| super::bars::panel_name(name))
        {
            super::bars::FORMAT
        } else if s.shown.is_empty() && s.entries.values().all(|e| *e == BlockEntry::default()) {
            1
        } else {
            2
        }
    }

    /// Reject mismatched payloads before any panel receives them.
    fn validate(&self, v: &Value, mode: PresetMode) -> Result<(), String> {
        self.validate_section(v, mode, false)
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
                    table.sanitize(table_keys(kind_of(name)));
                }
                Some(BlockSettings::Report(report)) => {
                    report.table.sanitize(crate::db::DISPLAY_COLUMNS);
                    if let Some(filters) = &mut report.filters {
                        let ReportFilterPrefs {
                            side: _,
                            kind: _,
                            deleted_only: _,
                            show_open: _,
                            period_basis: _,
                            period: _,
                            period_overview: _,
                            enabled_strategies_only: _,
                            strategy_name_mask,
                            overview_cores,
                        } = filters;
                        *strategy_name_mask = None;
                        *overview_cores = None;
                    }
                }
                _ => {}
            }
        }
        section
            .entries
            .retain(|_, entry| *entry != BlockEntry::default());
        *value = serde_json::json!(section);
    }

    /// Old layouts inherit no instance overrides.
    fn factory(&self, _mode: PresetMode) -> Value {
        super::default_value::<BlocksSection>()
    }
}

#[cfg(test)]
mod tests;
