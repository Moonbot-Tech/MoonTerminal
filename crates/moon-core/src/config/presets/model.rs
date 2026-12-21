//! Stable preset identities and the shared envelope independent of section schemas.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::WorkspaceMode;

pub const MINE_MANUAL: &str = "mine.manual";
pub const MINE_AUTO: &str = "mine.auto";
pub const BUILTIN_LITE: &str = "builtin.lite";
pub const BUILTIN_FULL_AUTO: &str = "builtin.full_auto";
pub const BUILTIN_FULL: &str = "builtin.full";
pub const BUILTIN_DETECTS: &str = "builtin.detects";

/// Stable across renames and usable as a JSON map key.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PresetId(pub String);

impl PresetId {
    /// Qualify a shipped preset's slug.
    pub fn builtin(slug: &str) -> Self {
        Self(format!("builtin.{slug}"))
    }

    /// Qualify the UUID assigned when a user saves a preset.
    pub fn user(uuid: impl std::fmt::Display) -> Self {
        Self(format!("user.{uuid}"))
    }
}

impl From<&str> for PresetId {
    /// Use a fully qualified identity, including a mode's personal preset.
    fn from(id: &str) -> Self {
        Self(id.to_owned())
    }
}

/// Portable mode codes are independent of the layout file's historical spelling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PresetMode {
    Manual,
    Auto,
}

/// A new profile opens in the familiar Moonbot layout without changing deletion recovery.
pub fn initial_preset(mode: PresetMode) -> PresetId {
    match mode {
        PresetMode::Manual => PresetId::builtin("style_moonbot"),
        PresetMode::Auto => BUILTIN_FULL_AUTO.into(),
    }
}

/// Select the replacement for a deleted or missing user preset.
pub fn mode_default(mode: PresetMode) -> PresetId {
    match mode {
        PresetMode::Manual => BUILTIN_LITE.into(),
        PresetMode::Auto => BUILTIN_FULL_AUTO.into(),
    }
}

impl From<WorkspaceMode> for PresetMode {
    /// Select the preset family for a live workspace.
    fn from(mode: WorkspaceMode) -> Self {
        match mode {
            WorkspaceMode::Classic => Self::Manual,
            WorkspaceMode::AutoTrading => Self::Auto,
        }
    }
}

impl From<PresetMode> for WorkspaceMode {
    /// Resolve the workspace to open for a preset.
    fn from(mode: PresetMode) -> Self {
        match mode {
            PresetMode::Manual => Self::Classic,
            PresetMode::Auto => Self::AutoTrading,
        }
    }
}

/// Localize shipped names and preserve user text verbatim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PresetName {
    Key(String),
    Text(String),
}

impl Default for PresetName {
    /// Older definitions have no second line in the picker.
    fn default() -> Self {
        Self::Text(String::new())
    }
}

/// Opaque payloads preserve sections introduced by newer clients.
pub type Sections = BTreeMap<String, serde_json::Value>;

/// One workspace definition, with a revision separate from the file format.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    pub id: PresetId,
    pub name: PresetName,
    #[serde(default)]
    pub description: PresetName,
    pub mode: PresetMode,
    #[serde(default)]
    pub builtin_version: u32,
    pub sections: Sections,
}
