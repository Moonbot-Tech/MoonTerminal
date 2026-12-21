//! Shipped presets are ordinary versioned files parsed through the trusted local codec.

use include_dir::{Dir, include_dir};
use moon_core::config::presets::{
    BUILTIN_DETECTS, BUILTIN_FULL, BUILTIN_FULL_AUTO, BUILTIN_LITE, Preset, PresetId, PresetMode,
    parse_local_preset,
};
use std::sync::LazyLock;

pub(crate) static FILES: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/../../assets/presets");

/// The picker filters by mode, so each family keeps its order across file and label changes.
const PICKER_ORDER: &[&str] = &[
    BUILTIN_FULL,
    BUILTIN_LITE,
    BUILTIN_DETECTS,
    "builtin.scalping",
    "builtin.style_moonbot",
    BUILTIN_FULL_AUTO,
];

/// Validate and order the catalogue once. Invalid definitions must never apply partial layouts.
pub(crate) static BUILTINS: LazyLock<Vec<Preset>> = LazyLock::new(|| {
    let mut presets: Vec<_> = FILES
        .files()
        .filter_map(|file| {
            let parsed = file
                .contents_utf8()
                .and_then(|text| parse_local_preset(text).ok());
            if parsed.is_none() {
                log::error!("invalid built-in preset {:?}", file.path());
            }
            parsed
        })
        .collect();
    presets.sort_by_key(|preset| {
        PICKER_ORDER
            .iter()
            .position(|id| *id == preset.id.0)
            .unwrap_or(PICKER_ORDER.len())
    });
    presets
});

/// A selection never crosses workspace families.
pub(crate) fn find(mode: PresetMode, id: &PresetId) -> Option<&'static Preset> {
    BUILTINS
        .iter()
        .find(|preset| preset.mode == mode && preset.id == *id)
}

#[cfg(test)]
mod tests;
