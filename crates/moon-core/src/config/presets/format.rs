//! Validate an entire preset before any workspace state can change.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::{PRESET_FORMAT_VERSION, Preset, PresetName, codec};

/// Bound the work and allocation of parsing an imported file.
pub const MAX_PRESET_BYTES: usize = 1 << 20;

/// Own the preset on read and borrow it on write to avoid copying section trees.
#[derive(Serialize, Deserialize)]
struct PresetFile<T = Preset> {
    format: u32,
    #[serde(flatten)]
    preset: T,
}

/// Import failures distinguish envelope errors from invalid section payloads.
#[derive(Debug, PartialEq, Eq)]
pub enum PresetError {
    Malformed(String),
    UnsupportedFormat(u32),
    InvalidSection { key: String, reason: String },
}

impl fmt::Display for PresetError {
    /// Include the offending version or section in diagnostic output.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(reason) => write!(f, "malformed preset: {reason}"),
            Self::UnsupportedFormat(version) => write!(f, "unsupported preset format {version}"),
            Self::InvalidSection { key, reason } => write!(f, "invalid section {key}: {reason}"),
        }
    }
}

impl std::error::Error for PresetError {}

/// External files may supply user text, never a reserved identity or a translation key.
pub fn parse_preset(text: &str) -> Result<Preset, PresetError> {
    let preset = parse_local_preset(text)?;
    if preset
        .id
        .0
        .strip_prefix("user.")
        .is_none_or(|id| id.trim().is_empty())
        || matches!(preset.name, PresetName::Key(_))
        || matches!(preset.description, PresetName::Key(_))
    {
        return Err(PresetError::Malformed(
            "expected a user preset with plain text".into(),
        ));
    }
    Ok(preset)
}

/// Local definitions may also reference shipped names and translations.
pub fn parse_local_preset(text: &str) -> Result<Preset, PresetError> {
    if text.len() > MAX_PRESET_BYTES {
        return Err(PresetError::Malformed("preset exceeds 1 MiB".into()));
    }
    // A later format may replace the entire payload, including the mode enum.
    #[derive(Deserialize)]
    struct Version {
        format: u32,
    }
    let version: Version =
        serde_json::from_str(text).map_err(|e| PresetError::Malformed(e.to_string()))?;
    if version.format != PRESET_FORMAT_VERSION {
        return Err(PresetError::UnsupportedFormat(version.format));
    }
    let file: PresetFile =
        serde_json::from_str(text).map_err(|e| PresetError::Malformed(e.to_string()))?;
    let (PresetName::Text(name) | PresetName::Key(name)) = &file.preset.name;
    if name.chars().count() > 64 {
        return Err(PresetError::Malformed("name exceeds 64 characters".into()));
    }
    for (key, value) in &file.preset.sections {
        if let Some(section) = codec(key) {
            section
                .validate(value, file.preset.mode)
                .map_err(|reason| PresetError::InvalidSection {
                    key: key.clone(),
                    reason,
                })?;
        }
    }
    Ok(file.preset)
}

/// Write all sections, including unknown ones, for local storage.
pub fn to_json(preset: &Preset) -> String {
    serde_json::to_string_pretty(&PresetFile {
        format: PRESET_FORMAT_VERSION,
        preset,
    })
    .expect("preset fields are JSON values with string keys")
}

/// Remove machine-specific data from a copy so export preserves local edits.
pub fn to_export_json(preset: &Preset) -> String {
    let mut portable = preset.clone();
    portable.sections.retain(|key, value| {
        let Some(section) = codec(key) else {
            return false;
        };
        section.sanitize(value);
        section.validate(value, preset.mode).is_ok()
    });
    to_json(&portable)
}
