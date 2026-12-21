//! Shipped presets are ordinary versioned files parsed through the trusted local codec.

use include_dir::{Dir, include_dir};
use moon_core::config::presets::{Preset, PresetId, PresetMode, parse_local_preset};
use std::sync::LazyLock;

pub(crate) static FILES: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/../../assets/presets");

/// Validate once. An invalid definition must never apply a partial layout.
pub(crate) static BUILTINS: LazyLock<Vec<Preset>> = LazyLock::new(|| {
    FILES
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
        .collect()
});

/// A selection never crosses workspace families.
pub(crate) fn find(mode: PresetMode, id: &PresetId) -> Option<&'static Preset> {
    BUILTINS
        .iter()
        .find(|preset| preset.mode == mode && preset.id == *id)
}

#[cfg(test)]
mod tests;
