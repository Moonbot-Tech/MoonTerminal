//! Shared tile and button definitions, independent of placement.

mod edits;
mod links;
mod restore;
mod transfer;

pub(super) use edits::Edits;
pub(super) use links::{links as placements, row_links};
pub use transfer::Transfer;

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::actions::ButtonAction;
use super::sections::blocks::TableCores;
use super::{MAX_PRESET_BYTES, PresetError, sections, user};

/// The library evolves independently of the preset definitions that refer to it.
pub const LIBRARY_FORMAT_VERSION: u32 = 1;

/// A placement can change without changing this profile-local identity.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LibraryId(uuid::Uuid);

impl LibraryId {
    /// Nil is never issued and cannot address a local definition.
    pub(super) fn valid(self) -> bool {
        !self.0.is_nil()
    }
}

/// The Report menu distinguishes rolling days from calendar periods.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TilePeriod {
    Today,
    Yesterday,
    CurWeek,
    CurMonth,
    Days7,
    Days30,
    Days365,
}

/// A change is always a screener series, never a Report period.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoinPeriod {
    Hour1,
    Hours3,
    Hours24,
}

/// All five figures come from one Report read.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportMetric {
    Profit,
    Deals,
    WinRate,
    ProfitFactor,
    AverageOrder,
}

/// Keep period and coin choices with the figures that actually use them.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum Figure {
    Report {
        metric: ReportMetric,
        period: TilePeriod,
    },
    FreeBalance,
    TotalBalance,
    OpenOrders,
    OpenPnl,
    CoinChange {
        coin: String,
        period: CoinPeriod,
    },
    ConnectedCores,
    ExchangePing,
}

/// Only figures with history draw a line, even when requested.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TileView {
    Number,
    #[default]
    NumberAndLine,
}

/// A tile always narrows the effective workspace selection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tile {
    #[serde(default)]
    pub title: Option<String>,
    pub figure: Figure,
    pub cores: TableCores,
    #[serde(default)]
    pub view: TileView,
}

impl Default for Tile {
    /// A new tile starts with today's Report across the visible cores.
    fn default() -> Self {
        Self {
            title: None,
            figure: Figure::Report {
                metric: ReportMetric::Profit,
                period: TilePeriod::Today,
            },
            cores: TableCores::All,
            view: TileView::NumberAndLine,
        }
    }
}

/// Symbolic choices cannot inject an asset path from an imported file.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonIcon {
    ArrowUp,
    ArrowDown,
    Close,
    Copy,
    Replace,
    Play,
    Pause,
    Bell,
    Star,
    ChartPie,
    TrendingUp,
}

/// The renderer resolves these roles against the current window's palette.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonColor {
    #[default]
    Neutral,
    Blue,
    Green,
    Red,
    Amber,
}

/// An unassigned button is an inert editor choice.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Button {
    pub action: Option<ButtonAction>,
    pub label: Option<String>,
    pub icon: Option<ButtonIcon>,
    pub color: ButtonColor,
}

/// Captions retain the joiners used by connected scripts and emoji, unlike venue identifiers.
fn caption_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2066}'..='\u{2069}' | '\u{200b}' | '\u{2060}' | '\u{feff}'
    )
}

/// Strip display overrides before comparing imported definitions or showing a legacy caption.
pub fn clean_caption(value: &str) -> Option<String> {
    let text: String = value.chars().filter(|&ch| !caption_control(ch)).collect();
    (!text.trim().is_empty()).then_some(text)
}

/// The definition alone determines equality for imports, independent of id and placement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OwnBlock {
    Tile(Tile),
    Button(Button),
}

impl OwnBlock {
    /// A new action must not inherit the previous action's caption. An explicitly
    /// supplied replacement caption belongs to the new action and survives the edit.
    fn replacement(&self, mut next: Self) -> Result<Self, PresetError> {
        match (self, &mut next) {
            (Self::Button(old), Self::Button(new)) => {
                if old.action != new.action && old.label == new.label {
                    new.label = None;
                }
            }
            (Self::Tile(_), Self::Tile(_)) => {}
            _ => return Err(invalid("cannot change library entry kind")),
        }
        next.checked()
    }

    /// A placement's kind must agree with the definition it references.
    pub fn kind(&self) -> super::ids::BlockKind {
        match self {
            Self::Tile(_) => super::ids::BlockKind::Tile,
            Self::Button(_) => super::ids::BlockKind::Button,
        }
    }

    /// Canonicalize set order only after checking for ambiguous or empty selections.
    fn checked(mut self) -> Result<Self, PresetError> {
        let single_line = |s: &str| sections::valid_identifier(s) && s.chars().count() <= 64;
        match &mut self {
            Self::Tile(tile) => {
                if tile.title.as_deref().is_some_and(|s| !single_line(s)) {
                    return Err(invalid("invalid tile title"));
                }
                tile.cores.validate().map_err(PresetError::Malformed)?;
                if let TableCores::Uids(ids) = &mut tile.cores {
                    ids.sort_unstable();
                }
                if matches!(&tile.figure, Figure::CoinChange { coin, .. } if !single_line(coin)) {
                    return Err(invalid("invalid tile coin"));
                }
            }
            Self::Button(button) => {
                if button.action.is_some_and(|action| !action.offered())
                    || button.label.as_deref().is_some_and(|s| !single_line(s))
                {
                    return Err(invalid("invalid button action or label"));
                }
            }
        }
        Ok(self)
    }

    /// Compare legacy captions without rewriting saved drafts or widening local tile scopes.
    /// Borrow ordinary cards so an import does not copy the library for each definition.
    fn with_clean_caption(&self) -> std::borrow::Cow<'_, Self> {
        let caption = match self {
            Self::Tile(tile) => tile.title.as_deref(),
            Self::Button(button) => button.label.as_deref(),
        };
        let Some(raw) = caption.filter(|text| text.contains(caption_control)) else {
            return std::borrow::Cow::Borrowed(self);
        };
        let mut block = self.clone();
        match &mut block {
            Self::Tile(tile) => tile.title = clean_caption(raw),
            Self::Button(button) => button.label = clean_caption(raw),
        }
        std::borrow::Cow::Owned(block)
    }

    /// Only the portable copy replaces local core ids with an all-cores selection.
    pub fn portable(&self) -> PortableBlock {
        let mut block = self.with_clean_caption().into_owned();
        let mut widened = false;
        if let Self::Tile(tile) = &mut block {
            if matches!(tile.cores, TableCores::Uids(_)) {
                tile.cores = TableCores::All;
                widened = true;
            }
        }
        PortableBlock { block, widened }
    }
}

/// A definition embedded for another computer has no local library id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "ImportedBlock")]
pub struct PortableBlock {
    block: OwnBlock,
    widened: bool,
}

/// An external file may have skipped the exporter. Recheck it before accepting a definition.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportedBlock {
    block: OwnBlock,
    #[serde(default)]
    widened: bool,
}

impl TryFrom<ImportedBlock> for PortableBlock {
    type Error = PresetError;

    /// A notice is meaningful only for a tile that now addresses all cores.
    fn try_from(raw: ImportedBlock) -> Result<Self, Self::Error> {
        let mut clean = raw.block.checked()?.portable();
        if matches!(
            &clean.block,
            OwnBlock::Tile(Tile {
                cores: TableCores::All,
                ..
            })
        ) {
            clean.widened |= raw.widened;
        }
        Ok(clean)
    }
}

/// The caller remaps foreign references to this id and can explain a change of reach.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Import {
    pub id: LibraryId,
    pub added: bool,
    pub widened: bool,
}

/// Keep unrecognized records in the same list. Edits and undo cannot move them to the end.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
enum Record {
    Entry(LibraryEntry),
    Skipped(Value),
}

impl Record {
    /// An opaque record has no authority in this version of the picker.
    fn entry(&self) -> Option<&LibraryEntry> {
        #[cfg(test)]
        tests::VISITS.set(tests::VISITS.get() + 1);
        match self {
            Self::Entry(entry) => Some(entry),
            Self::Skipped(_) => None,
        }
    }
}

/// The profile stores a definition once, however many presets place it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryEntry {
    pub id: LibraryId,
    pub block: OwnBlock,
}

/// An undo token owns exactly the removed definition and its former picker position.
#[derive(Clone, Debug, PartialEq)]
pub struct Removed {
    id: LibraryId,
    block: OwnBlock,
    index: usize,
}

/// Only a validated envelope yields an editable library.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Library {
    records: Vec<Record>,
    positions: HashMap<LibraryId, usize>,
    read_only: bool,
    /// Only an explicit deletion may hide placements. A lost file or an incomplete
    /// profile copy cannot prove that the user deleted an entry.
    deleted: BTreeSet<LibraryId>,
    /// The matching placements stay in the dock until this reader understands the definition.
    skipped_ids: HashSet<LibraryId>,
}

/// The editor can explain why a library gesture failed without parsing diagnostic text.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum LibraryIssue {
    Protected,
    Full,
    Missing,
    Invalid,
}

/// Zero-based positions of rejected records let the caller report partial recovery.
#[derive(Debug)]
pub struct Decoded {
    pub library: Library,
    pub skipped: Vec<usize>,
    /// Dropped permanently so deleting the first definition cannot revive the second.
    pub duplicates: Vec<usize>,
}

/// A newer reader may change even the shape of the entries collection.
#[derive(Deserialize)]
struct Version {
    format: u32,
}

/// Read values individually so an invalid record survives an unrelated edit.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LibraryFile<T> {
    format: u32,
    entries: T,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    deleted: BTreeSet<LibraryId>,
}

/// Use the same typed validation boundary as a preset, without touching storage.
fn invalid(reason: impl std::fmt::Display) -> PresetError {
    PresetError::Malformed(reason.to_string())
}

/// Validate the entire record before it can claim a local identity.
fn checked_entry(raw: &Value) -> Option<LibraryEntry> {
    let LibraryEntry { id, block } = LibraryEntry::deserialize(raw).ok()?;
    if !id.valid() {
        return None;
    }
    Some(LibraryEntry {
        id,
        block: block.checked().ok()?,
    })
}

impl Library {
    /// Even a temporary failure to read an existing library seals it for the rest of the session.
    pub fn load(path: &std::path::Path) -> Self {
        use crate::config::toml_io;
        if !toml_io::is_sealed(path) {
            match toml_io::read_config_text(path, "blocks.json") {
                Ok(None) => return Self::default(),
                Ok(Some(text)) => match Self::parse(&text) {
                    Ok(decoded) => {
                        if !decoded.skipped.is_empty() || !decoded.duplicates.is_empty() {
                            log::warn!(
                                "ignoring {} damaged or duplicate library records",
                                decoded.skipped.len() + decoded.duplicates.len()
                            );
                        }
                        return decoded.library;
                    }
                    Err(_) => {
                        log::warn!("preserving unreadable block library");
                        toml_io::preserve_unreadable_config(path);
                    }
                },
                Err(_) => {}
            }
        }
        Self {
            read_only: true,
            ..Default::default()
        }
    }

    /// A protected file is different from an empty library on first start.
    pub fn read_only(&self) -> bool {
        self.read_only
    }

    /// Refuse unknown versions and malformed envelopes before inspecting individual entries.
    pub fn parse(text: &str) -> Result<Decoded, PresetError> {
        if text.len() > MAX_PRESET_BYTES {
            return Err(invalid("library exceeds size limit"));
        }
        let version: Version = serde_json::from_str(text).map_err(invalid)?;
        if version.format != LIBRARY_FORMAT_VERSION {
            return Err(PresetError::UnsupportedFormat(version.format));
        }
        let file: LibraryFile<Vec<Value>> = serde_json::from_str(text).map_err(invalid)?;
        let mut records = Vec::with_capacity(file.entries.len());
        let mut positions = HashMap::new();
        let mut skipped = Vec::new();
        let mut skipped_ids = HashSet::new();
        let mut duplicates = Vec::new();
        for (index, raw) in file.entries.into_iter().enumerate() {
            let id = raw.get("id").and_then(|id| LibraryId::deserialize(id).ok());
            if id.is_some_and(|id| positions.contains_key(&id)) {
                duplicates.push(index);
            } else if let Some(entry) = checked_entry(&raw) {
                positions.insert(entry.id, records.len());
                skipped_ids.remove(&entry.id);
                records.push(Record::Entry(entry));
            } else {
                skipped.push(index);
                if let Some(id) = id.filter(|id| id.valid()) {
                    skipped_ids.insert(id);
                }
                records.push(Record::Skipped(raw));
            }
        }
        if file
            .deleted
            .iter()
            .any(|id| !id.valid() || positions.contains_key(id) || skipped_ids.contains(id))
        {
            return Err(invalid("invalid deleted library id"));
        }
        Ok(Decoded {
            library: Self {
                records,
                positions,
                read_only: false,
                skipped_ids,
                deleted: file.deleted,
            },
            skipped,
            duplicates,
        })
    }

    /// A save must never produce a document that this reader cannot reopen.
    pub fn to_json(&self) -> Result<String, PresetError> {
        if self.read_only {
            return Err(PresetError::Library(LibraryIssue::Protected));
        }
        let text = serde_json::to_string(&LibraryFile {
            format: LIBRARY_FORMAT_VERSION,
            entries: &self.records,
            deleted: self.deleted.clone(),
        })
        .map_err(invalid)?;
        if text.len() > MAX_PRESET_BYTES {
            return Err(PresetError::Library(LibraryIssue::Full));
        }
        Ok(text)
    }

    /// Expose the picker order without allowing unchecked mutations.
    pub fn entries(&self) -> impl Iterator<Item = &LibraryEntry> {
        self.records.iter().filter_map(Record::entry)
    }

    /// Skipped entries count toward the file limit even though they are not editable here.
    pub fn skipped_count(&self) -> usize {
        self.records
            .iter()
            .filter(|row| matches!(row, Record::Skipped(_)))
            .count()
    }

    /// Validate the actual serialized size, including escapes and unknown fields. The library
    /// is small and edits are infrequent, so one bounded draft keeps all operations atomic.
    fn edit(&mut self, apply: impl FnOnce(&mut Library)) -> Result<(), PresetError> {
        if self.read_only {
            return Err(PresetError::Library(LibraryIssue::Protected));
        }
        let mut draft = self.clone();
        apply(&mut draft);
        draft.reindex();
        draft.to_json()?;
        *self = draft;
        Ok(())
    }

    /// Undo positions refer to the full file order, including records hidden by this build.
    fn position(&self, id: LibraryId) -> Option<usize> {
        self.positions.get(&id).copied()
    }

    /// A deleted id is absent even if a preset remembers an embedded copy.
    pub fn get(&self, id: LibraryId) -> Option<&OwnBlock> {
        Some(&self.records.get(self.position(id)?)?.entry()?.block)
    }

    /// Add a new independent definition, even when its contents match an existing one.
    pub fn add(&mut self, block: OwnBlock) -> Result<LibraryId, PresetError> {
        let block = block.checked()?;
        let id = LibraryId(user::new_uuid()?);
        if self.get(id).is_some() || self.deleted.contains(&id) || self.skipped_ids.contains(&id) {
            return Err(invalid("duplicate library identity"));
        }
        self.edit(|draft| {
            draft
                .records
                .push(Record::Entry(LibraryEntry { id, block }))
        })?;
        Ok(id)
    }

    /// Edits reach all placements. A new command cannot inherit a misleading caption.
    pub fn change(&mut self, id: LibraryId, block: OwnBlock) -> Result<(), PresetError> {
        let index = self
            .position(id)
            .ok_or_else(|| invalid("missing library entry"))?;
        let Some(Record::Entry(entry)) = self.records.get(index) else {
            return Err(invalid("missing library entry"));
        };
        let block = entry.block.replacement(block)?;
        self.edit(|draft| draft.records[index] = Record::Entry(LibraryEntry { id, block }))
    }

    /// Copy the local definition, including any selection specific to this computer.
    pub fn duplicate(&mut self, id: LibraryId) -> Result<LibraryId, PresetError> {
        let block = self
            .get(id)
            .ok_or_else(|| invalid("missing library entry"))?;
        self.add(block.clone())
    }

    /// Take the sole local authority out of the library, retaining its exact undo payload.
    pub fn delete(&mut self, id: LibraryId) -> Option<Removed> {
        if self.read_only {
            return None;
        }
        let index = self.position(id)?;
        let block = self.get(id)?.clone();
        self.deleted.insert(id);
        let index = self.restore_position(index, &self.deleted);
        self.reindex();
        Some(Removed { id, block, index })
    }

    /// Restore the original id so references resolve again, without clobbering later edits.
    pub fn restore(&mut self, removed: Removed) -> Result<(), PresetError> {
        let Removed { id, block, index } = removed;
        if self.get(id).is_some() || self.skipped_ids.contains(&id) {
            return Err(invalid("library identity already in use"));
        }
        self.edit(|draft| {
            draft.deleted.remove(&id);
            draft.records.insert(
                index.min(draft.records.len()),
                Record::Entry(LibraryEntry { id, block }),
            )
        })
    }

    /// Match sanitized captions on both sides, preserving the original local identity.
    pub fn import(&mut self, portable: PortableBlock) -> Result<Import, PresetError> {
        let PortableBlock { block, widened } = portable;
        let existing = self
            .entries()
            .find(|e| e.block.with_clean_caption().as_ref() == &block);
        let (id, added) = match existing {
            Some(entry) => (entry.id, false),
            None => (self.add(block)?, true),
        };
        Ok(Import { id, added, widened })
    }
}

#[cfg(test)]
mod tests;
