//! Portable workspace presets and the profile's remembered edits.

pub mod codec;
pub mod format;
pub mod migrate;
pub mod model;
pub mod sections;
pub mod state;
pub mod topology;
pub mod user;

pub use codec::{CODECS, SectionCodec, codec};
pub use format::{
    MAX_PRESET_BYTES, PresetError, parse_local_preset, parse_preset, to_export_json, to_json,
};
pub use migrate::init_state;
pub use model::{
    BUILTIN_DETECTS, BUILTIN_FULL, BUILTIN_FULL_AUTO, BUILTIN_LITE, MINE_AUTO, MINE_MANUAL, Preset,
    PresetId, PresetMode, PresetName, Sections, mode_default,
};
pub use state::{GroupPresets, LoadResult, PresetState, SwitchPlan, UndoEntry};
pub use topology::{Axis, PresetNode, PresetTopology, frac_from_px, px_from_frac};

/// Wire version shared by the preset envelope and saved selections.
pub const PRESET_FORMAT_VERSION: u32 = 1;

/// Where edits to one preset section are remembered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionScope {
    Group,
    Profile,
}

#[cfg(test)]
mod tests;
