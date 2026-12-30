//! Independent, optional interface theme and zoom choices for one workspace.

use serde::Serialize;
use serde_json::Value;

use super::super::{PresetMode, SectionCodec, SectionScope, Sections, edit::scale};
use crate::config::UiThemeMode;

/// First portable format whose reader installs a workspace appearance.
pub const LOOK_FORMAT: u32 = 6;

/// Only the four stable themes can travel. A common theme can still be experimental.
pub const THEMES: [UiThemeMode; 4] = [
    UiThemeMode::Light,
    UiThemeMode::Graphite,
    UiThemeMode::Dark,
    UiThemeMode::Obsidian,
];

/// Missing fields follow the application independently, including future Settings changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LookSection {
    #[serde(skip_serializing_if = "Option::is_none")]
    theme: Option<UiThemeMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scale: Option<u16>,
}

impl LookSection {
    /// Both names were opaque extensions until the envelope opted into workspace appearance.
    pub(in crate::config::presets) fn is_key(key: &str) -> bool {
        key == Self::key(PresetMode::Manual) || key == Self::key(PresetMode::Auto)
    }

    /// Repair each axis separately so one damaged setting cannot discard the other.
    pub fn new(theme: Option<UiThemeMode>, scale: Option<u16>) -> Self {
        Self {
            theme: theme.filter(|t| THEMES.contains(t)),
            scale: scale.filter(|&s| scale::valid(s)),
        }
    }

    /// The stable wire key is also the memory address of this choice.
    pub fn key(mode: PresetMode) -> &'static str {
        match mode {
            PresetMode::Manual => "look",
            PresetMode::Auto => "auto_look",
        }
    }

    /// A malformed object behaves exactly like a missing one, even in a local journal.
    pub fn read(value: &Value) -> Self {
        let theme = value
            .get("theme")
            .and_then(|v| serde::Deserialize::deserialize(v).ok());
        let scale = value
            .get("scale")
            .and_then(Value::as_u64)
            .and_then(|n| n.try_into().ok());
        Self::new(theme, scale)
    }

    /// Read the active mode without consulting unrelated sections.
    pub fn from_sections(mode: PresetMode, sections: &Sections) -> Self {
        sections
            .get(Self::key(mode))
            .map(Self::read)
            .unwrap_or_default()
    }

    /// A missing choice is not a copy of the current application theme.
    pub fn theme(self) -> Option<UiThemeMode> {
        self.theme
    }

    /// Integer percentages avoid comparing rounded zoom factors in undo and export.
    pub fn scale(self) -> Option<u16> {
        self.scale
    }
}

/// AUTO keeps one selection and one look across the profile. MANUAL is window-local.
pub struct LookCodec(PresetMode);
pub static LOOK: LookCodec = LookCodec(PresetMode::Manual);
pub static AUTO_LOOK: LookCodec = LookCodec(PresetMode::Auto);

impl SectionCodec for LookCodec {
    /// Separate addresses prevent an AUTO capture from writing a MANUAL override.
    fn key(&self) -> &'static str {
        LookSection::key(self.0)
    }

    /// Even a damaged value cannot supply the wrong workspace's section.
    fn modes(&self) -> &'static [PresetMode] {
        match self.0 {
            PresetMode::Manual => &[PresetMode::Manual],
            PresetMode::Auto => &[PresetMode::Auto],
        }
    }

    /// One shared edit follows the AUTO preset into every group.
    fn scope(&self) -> SectionScope {
        match self.0 {
            PresetMode::Manual => SectionScope::Group,
            PresetMode::Auto => SectionScope::Profile,
        }
    }

    /// Omit a common override from definitions without adding any key to legacy snapshots.
    fn implicit(&self, definition: &Sections) -> Option<Value> {
        definition
            .contains_key(self.key())
            .then(|| self.factory(self.0))
    }

    /// An explicit common override in memory can mask a non-common definition.
    fn format(&self, _: &Value) -> u32 {
        LOOK_FORMAT
    }

    /// The envelope must match. Invalid members fall back to common during decoding.
    fn validate(&self, _: &Value, mode: PresetMode) -> Result<(), String> {
        if self.0 == mode {
            Ok(())
        } else {
            Err(format!("{} is unavailable in {mode:?} mode", self.key()))
        }
    }

    /// Compare what the window can actually show after independent repairs.
    fn equivalent(&self, base: &Value, captured: &Value) -> bool {
        LookSection::read(base) == LookSection::read(captured)
    }

    /// Keep imports, exports and recovery on the same canonical representation.
    fn sanitize(&self, value: &mut Value) {
        *value = serde_json::json!(LookSection::read(value));
    }

    /// Following both application settings contributes no portable payload.
    fn factory(&self, _: PresetMode) -> Value {
        super::default_value::<LookSection>()
    }
}

#[cfg(test)]
mod tests;
