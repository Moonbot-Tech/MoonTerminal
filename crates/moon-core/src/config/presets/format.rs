//! Validate an entire preset before any workspace state can change.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::sections::look::{LOOK_FORMAT, LookSection};
use super::{
    Preset, PresetName, SectionCodec, Sections, codec,
    sections::{bars, windows},
};

/// The first reader that resolves shared tile and button definitions.
pub(super) const OWN_FORMAT: u32 = 7;

/// Transfer-only library definitions are checked against placements, outside the section registry.
pub(super) const OWN_BLOCKS: &str = "own_blocks";

/// Version three belongs only to drafts. Never silently accept a reserved section format.
pub(super) fn portable_version(version: u32) -> bool {
    matches!(
        version,
        1 | 2 | bars::FORMAT | windows::FORMAT | LOOK_FORMAT | OWN_FORMAT
    )
}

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
    Library(super::library::LibraryIssue),
    UnsupportedFormat(u32),
    InvalidSection { key: String, reason: String },
}

impl fmt::Display for PresetError {
    /// Include the offending version or section in diagnostic output.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(reason) => write!(f, "malformed preset: {reason}"),
            Self::Library(issue) => write!(f, "block library: {issue:?}"),
            Self::UnsupportedFormat(version) => write!(f, "unsupported preset format {version}"),
            Self::InvalidSection { key, reason } => write!(f, "invalid section {key}: {reason}"),
        }
    }
}

impl std::error::Error for PresetError {}

/// External files may supply user text, never a reserved identity or a translation key.
pub fn parse_preset(text: &str) -> Result<Preset, PresetError> {
    let (mut preset, _, _) = parse_user_file(text)?;
    sanitize_import(&mut preset);
    Ok(preset)
}

/// Both external and locally created definitions must have plain user identities.
pub(super) fn parse_user_file(text: &str) -> Result<(Preset, u32, Vec<String>), PresetError> {
    let (preset, version, widened) = parse_envelope(text)?;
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
    Ok((preset, version, widened))
}

/// Local definitions may also reference shipped names and translations.
pub fn parse_local_preset(text: &str) -> Result<Preset, PresetError> {
    parse_envelope(text).map(|(preset, _, _)| preset)
}

/// Apply file-only constraints at the envelope's declared version, leaving
/// legacy definitions and in-memory repair of old drafts independent.
fn parse_envelope(text: &str) -> Result<(Preset, u32, Vec<String>), PresetError> {
    use super::sections::blocks::{AUTO_BLOCKS, BLOCKS};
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
    if !portable_version(version.format) {
        return Err(PresetError::UnsupportedFormat(version.format));
    }
    let mut file: PresetFile =
        serde_json::from_str(text).map_err(|e| PresetError::Malformed(e.to_string()))?;
    if file.format < LOOK_FORMAT {
        file.preset
            .sections
            .retain(|key, _| !LookSection::is_key(key));
    }
    let (PresetName::Text(name) | PresetName::Key(name)) = &file.preset.name;
    if name.chars().count() > 64 {
        return Err(PresetError::Malformed("name exceeds 64 characters".into()));
    }
    let mut widened = Vec::new();
    for (key, value) in &mut file.preset.sections {
        if windows::is_absent(key, value) {
            return Err(PresetError::InvalidSection {
                key: key.clone(),
                reason: "expected a window list".into(),
            });
        }
        if let Some(section) = codec(key) {
            let blocks = [&BLOCKS, &AUTO_BLOCKS].into_iter().find(|c| c.key() == key);
            if let Some(blocks) = blocks.filter(|_| file.format >= 2) {
                super::sections::blocks::BlocksCodec::take_widened(value, &mut widened)
                    .and_then(|()| blocks.validate_section(value, file.preset.mode, true))
            } else {
                section.validate(value, file.preset.mode)
            }
            .map_err(|reason| PresetError::InvalidSection {
                key: key.clone(),
                reason,
            })?;
            if key == LookSection::key(file.preset.mode) {
                section.sanitize(value);
            }
        } else if file.format > 1 && !(file.format >= OWN_FORMAT && key == OWN_BLOCKS) {
            // Version one stored opaque sections. Later numbers can combine features
            // from different readers, so the number alone no longer proves support.
            return Err(PresetError::UnsupportedFormat(file.format));
        }
    }
    if file.format < OWN_FORMAT && format_of(&file.preset.sections) >= OWN_FORMAT {
        return Err(PresetError::Malformed(
            "library references require format seven".into(),
        ));
    }
    widened.sort_unstable();
    widened.dedup();
    let mode = file.preset.mode;
    windows::validate_workspace(&file.preset.sections, mode).map_err(|(key, reason)| {
        PresetError::InvalidSection {
            key: key.into(),
            reason,
        }
    })?;
    bars::reconcile_stored(&mut file.preset.sections, mode).map_err(|reason| {
        PresetError::InvalidSection {
            key: bars::for_mode(mode).key().into(),
            reason,
        }
    })?;
    Ok((file.preset, file.format, widened))
}

/// Strip private block preferences, window titles and unrecognized button keys only on import.
pub(super) fn sanitize_import(preset: &mut Preset) {
    use super::sections::bars::{AUTO_BARS, BARS};
    use super::sections::blocks::{AUTO_BLOCKS, BLOCKS};
    use super::sections::windows::{AUTO_WINDOWS, WINDOWS};
    for section in [
        &BLOCKS as &dyn SectionCodec,
        &AUTO_BLOCKS,
        &BARS,
        &AUTO_BARS,
        &WINDOWS,
        &AUTO_WINDOWS,
    ] {
        if let Some(value) = preset.sections.get_mut(section.key()) {
            section.sanitize(value);
        }
    }
}

/// Compute the oldest compatible reader from the sections actually being saved.
pub fn format_of(sections: &Sections) -> u32 {
    sections
        .iter()
        .filter_map(|(key, value)| Some(codec(key)?.format(value)))
        .max()
        .unwrap_or(1)
}

/// Keep reset targets out of portable definitions when they carry no preferences.
pub(super) fn without_implicit(preset: &Preset) -> std::borrow::Cow<'_, Preset> {
    let mut result = std::borrow::Cow::Borrowed(preset);
    for (key, value) in &preset.sections {
        if bars::is_marker(key, value)
            || windows::is_absent(key, value)
            || codec(key)
                .and_then(|c| c.implicit(&preset.sections))
                .as_ref()
                == Some(value)
        {
            result.to_mut().sections.remove(key);
        }
    }
    result
}

/// Preserve opaque legacy choices without writing synthetic reset targets.
pub fn to_json(preset: &Preset) -> String {
    let definition = without_implicit(preset);
    serde_json::to_string_pretty(&PresetFile {
        format: format_of(&definition.sections),
        preset: definition.as_ref(),
    })
    .expect("preset fields are JSON values with string keys")
}

/// Remove machine-specific data from a copy so export preserves local edits.
pub fn to_export_json(preset: &Preset) -> String {
    let mut portable = export_preset(preset);
    // Callers with no library cannot grant authority to foreign references.
    super::library::Library::remove_links(&mut portable.sections, |_, _| true);
    to_json(&portable)
}

/// Keep table scope notices and block definitions on the same sanitized projection.
pub(super) fn export_preset(preset: &Preset) -> Preset {
    use super::{
        SectionCodec,
        sections::blocks::{AUTO_BLOCKS, BLOCKS, BlocksCodec},
    };
    let mut portable = preset.clone();
    portable.sections.retain(|key, value| {
        let Some(section) = codec(key) else {
            return false;
        };
        section.sanitize(value);
        section.validate(value, preset.mode).is_ok()
    });
    for section in [&BLOCKS, &AUTO_BLOCKS] {
        if let (Some(source), Some(copy)) = (
            preset.sections.get(section.key()),
            portable.sections.get_mut(section.key()),
        ) {
            BlocksCodec::mark_export(source, copy);
        }
    }
    portable
}
