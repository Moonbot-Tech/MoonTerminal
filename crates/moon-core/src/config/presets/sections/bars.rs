//! Ordered control placements shared by portable presets and the editor.
//! A missing section follows the current Lite choice until an actual edit materializes it.

pub mod controls;
mod panels;

pub use panels::reconcile;
pub(in crate::config::presets) use panels::{
    dock_panels, panel_name, reconcile_stored, reconcile_value, reserved_panels,
};

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::lite::{LITE, LiteSectionPayload};
use crate::config::LiteCfg;
use crate::config::lite::{
    SELL_BUTTONS_MAX, SELL_BUTTONS_MIN, SIZE_BUTTONS_MAX, SIZE_BUTTONS_MIN, lite_limits,
};
use crate::config::presets::{
    PresetMode, SectionCodec, SectionScope, Sections, ids, library::LibraryId,
};

pub use controls::ControlKey;
/// Synthetic painter discriminator only. A plain control key never grants a library link.
pub const OWN_BUTTON: &str = "own.button";
use controls::{
    CANDLES, DETECTS_GEAR, FIGURES, LOGO, MODE, PINNED, PRESET, REQUIRED, SELLS, SIZES, STRATEGY,
    TIMEFRAMES, WINDOW_BUTTONS, catalog, home,
};

/// A reader that understands only Lite cannot restore an edited row.
pub(in crate::config::presets) const FORMAT: u32 = 4;
const DERIVE: &str = "derive";
/// The editor reports the exact same limit enforced by import and every placement gesture.
pub const MAX_PLACEMENTS: usize = 512;
const MAX_PANELS: usize = 64;

/// The caller combines all hosts of a strip. A covered tab is still part of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowState {
    Shown,
    BehindTab,
    Off,
}

/// Shared strips have one list even when several chart or Detects hosts show them.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub enum BarId {
    Header,
    Trading,
    Chart,
    Detects,
    Panel(String),
}

impl BarId {
    /// Only dock hosts can be switched off or covered by another tab.
    pub(in crate::config::presets) fn state(
        &self,
        lookup: &dyn Fn(&BarId) -> RowState,
    ) -> RowState {
        match self {
            Self::Header | Self::Trading => RowState::Shown,
            _ => lookup(self),
        }
    }

    /// Stable row names double as keys in the section object.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Header => "header",
            Self::Trading => "trading",
            Self::Chart => "chart",
            Self::Detects => "detects",
            Self::Panel(name) => name,
        }
    }
}

impl Serialize for BarId {
    /// A button panel uses its complete dock instance name, including any suffix.
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl TryFrom<String> for BarId {
    type Error = &'static str;

    /// A misspelled row must not create an unreachable panel.
    fn try_from(name: String) -> Result<Self, Self::Error> {
        match name.as_str() {
            "header" => Ok(Self::Header),
            "trading" => Ok(Self::Trading),
            "chart" => Ok(Self::Chart),
            "detects" => Ok(Self::Detects),
            _ if panel_name(&name) => Ok(Self::Panel(name)),
            _ => Err("unknown button row"),
        }
    }
}

/// A placement keeps its original identity when moved to another row.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PlaceId(pub String);

impl PlaceId {
    /// A control's original row and short key give it the same name on every legacy read.
    fn base(row: &BarId, key: &str) -> String {
        let short = key.split_once('.').map_or(key, |(_, name)| name);
        format!("{}.{short}", row.as_str())
    }

    /// Borrow the stable id for a view key or popup anchor.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The tag keeps future kinds distinct from controls whose key this reader does not know.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Item {
    Control {
        place: PlaceId,
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<usize>,
    },
    /// The local library alone supplies the action, label and target.
    Button { place: PlaceId, library: LibraryId },
}

impl Item {
    /// The stable instance selected by a gesture, independently of its neighbours.
    pub fn place(&self) -> &PlaceId {
        match self {
            Self::Control { place, .. } | Self::Button { place, .. } => place,
        }
    }

    /// Retain the original spelling even for a control from a newer build.
    pub fn key(&self) -> &str {
        match self {
            Self::Control { key, .. } => key,
            Self::Button { .. } => OWN_BUTTON,
        }
    }

    /// The discriminator can occur as an unknown control key. Only the typed variant has an id.
    pub fn library_id(&self) -> Option<LibraryId> {
        match self {
            Self::Button { library, .. } => Some(*library),
            Self::Control { .. } => None,
        }
    }

    /// Only order sizes and fixed sells address a prefix of numbered slots.
    pub fn count(&self) -> Option<usize> {
        match self {
            Self::Control { count, .. } => *count,
            Self::Button { .. } => None,
        }
    }

    /// A zero-length sell strip remains selectable in the editor.
    pub fn shown(&self) -> bool {
        self.library_id().is_some() || (home(self.key()).is_some() && self.count() != Some(0))
    }

    /// Use the same rules for a gesture, a restored history and an imported file.
    fn check(&self, bar: &BarId) -> Result<(), Refusal> {
        let key = self.key();
        let place = self.place().as_str();
        if !super::valid_identifier(key) || !super::valid_identifier(place) {
            return Err(Refusal::InvalidPlace);
        }
        if let Self::Button { library, .. } = self {
            if !library.valid() || ids::base_name(place) != Some(OWN_BUTTON) {
                return Err(Refusal::InvalidPlace);
            }
            return if *bar == BarId::Detects {
                Err(Refusal::DetectsGearOnly)
            } else {
                Ok(())
            };
        }
        let Some(origin) = home(key) else {
            // An unknown key is inert. Its count and placement stay opaque until export.
            return Ok(());
        };
        if ids::base_name(place) != Some(PlaceId::base(&origin, key).as_str()) {
            return Err(Refusal::InvalidPlace);
        }
        if PINNED.contains(&key) && bar != &BarId::Header {
            return Err(Refusal::Pinned);
        }
        if REQUIRED.contains(&key) && !matches!(bar, BarId::Header | BarId::Trading) {
            return Err(Refusal::HeaderOrTradingOnly);
        }
        if bar == &BarId::Detects && key != DETECTS_GEAR {
            return Err(Refusal::DetectsGearOnly);
        }
        match (key, self.count()) {
            (SIZES, Some(SIZE_BUTTONS_MIN..=SIZE_BUTTONS_MAX))
            | (SELLS, Some(SELL_BUTTONS_MIN..=SELL_BUTTONS_MAX)) => Ok(()),
            (SIZES, _) => Err(Refusal::SizeCount),
            (SELLS, _) => Err(Refusal::SellCount),
            (_, Some(_)) => Err(Refusal::NotCounted),
            (_, None) => Ok(()),
        }
    }
}

/// Reasons for refusing a broken file or an edit that would produce one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    AlwaysVisible,
    HeaderOrTradingOnly,
    Pinned,
    ModeAndPresetFirst,
    WindowButtonsLast,
    DetectsGearOnly,
    SizeCount,
    SellCount,
    NotCounted,
    UnknownControl,
    MissingRow,
    MissingPlace,
    InvalidPlace,
    DuplicatePlace,
    SamePlace,
    InvalidPanel,
    DuplicatePanel,
    PanelLimit,
    PlacementLimit,
}

impl std::fmt::Display for Refusal {
    /// Diagnostics use the typed reason. Only the UI translates it for a user.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid button rows: {self:?}")
    }
}

type Rows = BTreeMap<BarId, Vec<Item>>;
const STRIPS: [BarId; 4] = [BarId::Header, BarId::Trading, BarId::Chart, BarId::Detects];

/// An explicit row can be empty, but an absent section always means inheritance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BarsSection(pub(in crate::config::presets) Rows);

impl<'de> Deserialize<'de> for BarsSection {
    /// Read the map directly because the settings contract resolves conversion targets as structs.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let rows = Rows::deserialize(deserializer)?;
        Self::try_from(rows).map_err(serde::de::Error::custom)
    }
}

impl TryFrom<Rows> for BarsSection {
    type Error = Refusal;

    /// Validate the complete layout before any consumer can act on its slots.
    fn try_from(rows: Rows) -> Result<Self, Self::Error> {
        let section = Self(rows);
        section.check()?;
        Ok(section)
    }
}

impl BarsSection {
    /// Look up a shared strip or an exact panel instance.
    pub fn row(&self, id: &BarId) -> Option<&[Item]> {
        self.0.get(id).map(Vec::as_slice)
    }

    /// Clone a live projection without dormant secondary panels. The persisted rows
    /// and the editor still include every placement, so reopening a window is lossless.
    pub fn for_open_panels(&self, closed: &HashSet<String>) -> Self {
        Self(
            self.0
                .iter()
                .filter(|(row, _)| !matches!(row, BarId::Panel(name) if closed.contains(name)))
                .map(|(row, items)| (row.clone(), items.clone()))
                .collect(),
        )
    }

    /// Traverse in row and placement order, including disabled hosts.
    pub fn items(&self) -> impl Iterator<Item = (&BarId, &Item)> {
        self.0
            .iter()
            .flat_map(|(id, row)| row.iter().map(move |item| (id, item)))
    }

    /// Resolve the exact placement even if it is behind an overflow button.
    pub fn find(&self, id: &PlaceId) -> Option<(&BarId, &Item)> {
        self.items().find(|(_, item)| item.place() == id)
    }

    /// A library can be used exclusively in a folded or temporarily hidden row.
    pub fn buttons(&self) -> impl Iterator<Item = LibraryId> + '_ {
        self.items().filter_map(|(_, item)| item.library_id())
    }

    /// Count all rows together before probing for copy ids or admitting an external file.
    pub(in crate::config::presets) fn check_room(&self, additional: usize) -> Result<(), Refusal> {
        if self.0.values().map(Vec::len).sum::<usize>() + additional > MAX_PLACEMENTS {
            return Err(Refusal::PlacementLimit);
        }
        Ok(())
    }

    /// A copied dock panel consumes one of the topology's 64 instance slots.
    pub(in crate::config::presets) fn check(&self) -> Result<(), Refusal> {
        if STRIPS.iter().any(|bar| !self.0.contains_key(bar)) {
            return Err(Refusal::MissingRow);
        }
        if self.0.len() > STRIPS.len() + MAX_PANELS {
            return Err(Refusal::PanelLimit);
        }
        self.check_room(0)?;
        let mut places = HashSet::new();
        let mut seen = HashSet::new();
        for (row, item) in self.items() {
            item.check(row)?;
            if !places.insert(item.place()) {
                return Err(Refusal::DuplicatePlace);
            }
            if !seen.insert(item.key()) && PINNED.contains(&item.key()) {
                return Err(Refusal::Pinned);
            }
        }
        if PINNED
            .iter()
            .chain(&REQUIRED)
            .any(|&key| !seen.contains(key))
        {
            return Err(Refusal::AlwaysVisible);
        }
        let header = self.row(&BarId::Header).ok_or(Refusal::MissingRow)?;
        if !header
            .iter()
            .take(3)
            .map(Item::key)
            .eq([LOGO, MODE, PRESET])
        {
            return Err(Refusal::ModeAndPresetFirst);
        }
        if header.last().map(Item::key) != Some(WINDOW_BUTTONS) {
            return Err(Refusal::WindowButtonsLast);
        }
        Ok(())
    }

    /// Probe from the draft seed only for another placement of the same control.
    pub(in crate::config::presets) fn issue(
        &self,
        key: &str,
        seed: u64,
    ) -> Result<PlaceId, Refusal> {
        let base = if key == OWN_BUTTON {
            OWN_BUTTON.to_owned()
        } else {
            PlaceId::base(&home(key).ok_or(Refusal::UnknownControl)?, key)
        };
        let duplicate = self.items().any(|(_, item)| item.key() == key);
        Ok(PlaceId(ids::issue_name(&base, seed, &|id| {
            (id == base && duplicate) || self.items().any(|(_, item)| item.place().as_str() == id)
        })))
    }
}

/// Expand the effective visibility before width-dependent folding or temporary tour reveals.
pub fn derive(visible: &dyn Fn(ControlKey) -> bool, sizes: usize, sells: usize) -> BarsSection {
    let mut rows = Rows::from_iter(STRIPS.map(|bar| (bar, Vec::new())));
    let sells = sells.min(SELL_BUTTONS_MAX);
    for key in catalog() {
        let count = match key {
            SIZES => Some(sizes.clamp(SIZE_BUTTONS_MIN, SIZE_BUTTONS_MAX)),
            SELLS if sells == 0 => continue,
            SELLS => Some(sells),
            _ if PINNED.contains(&key) || REQUIRED.contains(&key) => None,
            _ if visible(if key == TIMEFRAMES { CANDLES } else { key }) => None,
            _ => continue,
        };
        if let Some(bar) = home(key) {
            let place = PlaceId(PlaceId::base(&bar, key));
            rows.entry(bar).or_default().push(Item::Control {
                place,
                key: key.into(),
                count,
            });
        }
    }
    BarsSection(rows)
}

/// Only stored placements participate in disabled-row handling. Legacy Lite has no such concept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectiveRows {
    pub rows: BarsSection,
    pub stored: bool,
}

/// Use the preset's Lite payload or the caller's effective WindowLayout::lite_for choice.
/// Newcomer defaults stay in the UI registry. A dormant Lite payload never filters Full mode.
pub fn effective(
    sections: &Sections,
    mode: PresetMode,
    fallback: Option<&LiteCfg>,
    lite_default: &dyn Fn(ControlKey) -> bool,
) -> Result<EffectiveRows, String> {
    for_panels(
        sections,
        mode,
        fallback,
        lite_default,
        &dock_panels(sections, mode)?,
    )
}

#[cfg(test)]
thread_local! {
    /// Count actual dock decodes even on previews that create no history frame.
    pub(in crate::config::presets) static PANEL_READS: std::cell::Cell<usize> = const {std::cell::Cell::new(0)};
}

/// A draft already has the admitted dock projection. A pointer sample only needs the
/// selected row section or its Lite fallback, with the same panel reconciliation as a file.
pub(in crate::config::presets) fn for_panels(
    sections: &Sections,
    mode: PresetMode,
    fallback: Option<&LiteCfg>,
    lite_default: &dyn Fn(ControlKey) -> bool,
    panels: &[String],
) -> Result<EffectiveRows, String> {
    let codec = for_mode(mode);
    let (mut rows, stored) = if let Some(rows) = sections.get(codec.key()).filter(|v| !derived(v)) {
        (super::decode(codec, rows, mode)?, true)
    } else {
        let lite = sections
            .get(LITE.key())
            .map(|v| super::decode::<LiteSectionPayload>(&LITE, v, mode))
            .transpose()?;
        let cfg = lite.as_ref().map(|l| &l.cfg).or(fallback);
        (from_lite(cfg, lite_default), false)
    };
    reconcile(&mut rows, panels).map_err(|error| error.to_string())?;
    Ok(EffectiveRows { rows, stored })
}

/// Resolve an already selected window's Lite choice without decoding a preset or a dock.
pub fn from_lite(cfg: Option<&LiteCfg>, lite_default: &dyn Fn(ControlKey) -> bool) -> BarsSection {
    let (sizes, sells) = lite_limits(cfg).unwrap_or((SIZE_BUTTONS_MAX, SELL_BUTTONS_MAX));
    derive(
        &|key| cfg.is_none_or(|cfg| !cfg.on || cfg.shows(key, lite_default(key))),
        sizes,
        sells,
    )
}

/// A disabled strip contributes no slots or shortcuts. A covered tab can be brought forward.
fn enabled<'a>(
    section: &'a EffectiveRows,
    state: &'a dyn Fn(&BarId) -> RowState,
) -> impl Iterator<Item = &'a Item> {
    section
        .rows
        .0
        .iter()
        .filter(move |(row, _)| !section.stored || row.state(state) != RowState::Off)
        .flat_map(|(_, items)| items)
}

/// Keep the largest reachable count across copies, preserving Lite's legacy behavior.
pub fn bounds(section: &EffectiveRows, state: &dyn Fn(&BarId) -> RowState) -> (usize, usize) {
    enabled(section, state).fold(
        (SIZE_BUTTONS_MIN, SELL_BUTTONS_MIN),
        |(sizes, sells), item| match (item.key(), item.count()) {
            (SIZES, Some(n)) => (sizes.max(n), sells),
            (SELLS, Some(n)) => (sizes, sells.max(n)),
            _ => (sizes, sells),
        },
    )
}

/// Apply the existing shortcut policy to a control and a zero-based slot.
/// The strategy index and drawing tool are immaterial when their whole control is hidden.
pub fn hotkey_silenced(
    section: &EffectiveRows,
    silence: bool,
    key: &str,
    slot: usize,
    state: &dyn Fn(&BarId) -> RowState,
) -> bool {
    silence
        && match key {
            SIZES => slot >= bounds(section, state).0,
            SELLS => slot >= bounds(section, state).1,
            STRATEGY | FIGURES => !enabled(section, state).any(|item| item.key() == key),
            _ => false,
        }
}

/// MANUAL rows belong to a group and AUTO rows to the profile.
/// Apply plans retain `"derive"` to clear stored live rows and follow the current Lite choice.
/// A missing key leaves the live rows alone. Neither form is an explicit row override.
pub struct BarsCodec(PresetMode);
pub static BARS: BarsCodec = BarsCodec(PresetMode::Manual);
pub static AUTO_BARS: BarsCodec = BarsCodec(PresetMode::Auto);

/// Resolve the codec before looking up an optional section.
pub fn for_mode(mode: PresetMode) -> &'static BarsCodec {
    match mode {
        PresetMode::Manual => &BARS,
        PresetMode::Auto => &AUTO_BARS,
    }
}

/// The reset marker is a request to derive, never a stored copy of visible controls.
fn derived(value: &Value) -> bool {
    value.as_str() == Some(DERIVE)
}

/// Store only deliberate departures from the caller's effective Lite projection.
pub fn collapse(section: &BarsSection, derived: &BarsSection) -> Value {
    if section == derived {
        Value::from(DERIVE)
    } else {
        serde_json::json!(section)
    }
}

/// Other sections can legitimately contain the same string as data.
pub fn is_marker(key: &str, value: &Value) -> bool {
    (key == BARS.key() || key == AUTO_BARS.key()) && derived(value)
}

/// A synthetic reset target and a missing override describe the same saved state.
pub(in crate::config::presets) fn same(
    key: &str,
    left: Option<&Value>,
    right: Option<&Value>,
) -> bool {
    left.filter(|v| !is_marker(key, v)) == right.filter(|v| !is_marker(key, v))
}

impl SectionCodec for BarsCodec {
    /// Each mode writes to its own control list.
    fn key(&self) -> &'static str {
        match self.0 {
            PresetMode::Manual => "bars",
            PresetMode::Auto => "auto_bars",
        }
    }

    /// A shared list is meaningless in a single-window definition.
    fn modes(&self) -> &'static [PresetMode] {
        match self.0 {
            PresetMode::Manual => &[PresetMode::Manual],
            PresetMode::Auto => &[PresetMode::Auto],
        }
    }

    /// Route an AUTO edit to all windows using that preset.
    fn scope(&self) -> SectionScope {
        match self.0 {
            PresetMode::Manual => SectionScope::Group,
            PresetMode::Auto => SectionScope::Profile,
        }
    }

    /// Resetting controls has an effect only when the definition owns the Lite settings.
    fn implicit(&self, definition: &Sections) -> Option<Value> {
        definition
            .contains_key(LITE.key())
            .then(|| self.factory(self.0))
    }

    /// A synthetic reset target never forces an upgrade.
    fn format(&self, value: &Value) -> u32 {
        if derived(value) {
            1
        } else if crate::config::presets::library::row_links(value)
            .next()
            .is_some()
        {
            crate::config::presets::format::OWN_FORMAT
        } else {
            FORMAT
        }
    }

    /// Reject a malformed row atomically, before the window changes its selection.
    fn validate(&self, value: &Value, mode: PresetMode) -> Result<(), String> {
        if mode == self.0 && derived(value) {
            return Ok(());
        }
        super::decode::<BarsSection>(self, value, mode).map(|_| ())
    }

    /// Keep unknown controls only in local files, including their original placement ids.
    fn sanitize(&self, value: &mut Value) {
        if let Some(rows) = value.as_object_mut() {
            for items in rows.values_mut().filter_map(Value::as_array_mut) {
                items.retain(|item| {
                    item.get("kind").and_then(Value::as_str) != Some("control")
                        || item
                            .get("key")
                            .and_then(Value::as_str)
                            .is_none_or(|key| home(key).is_some())
                });
            }
        }
    }

    /// The default follows the window rather than freezing today's terminal-wide fallback.
    fn factory(&self, _mode: PresetMode) -> Value {
        Value::from(DERIVE)
    }
}

#[cfg(test)]
mod tests;
