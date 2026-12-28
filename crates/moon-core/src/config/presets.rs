//! Portable workspace presets and the profile's remembered edits.

pub mod allocate;
pub mod codec;
pub mod format;
pub mod ids;
pub mod migrate;
pub mod model;
pub mod sections;
pub mod state;
pub mod topology;
pub mod user;

pub use codec::{CODECS, SectionCodec, codec};
pub use format::{
    MAX_PRESET_BYTES, PresetError, format_of, parse_local_preset, parse_preset, to_export_json,
    to_json,
};
pub use migrate::init_state;
pub use model::{
    BUILTIN_FULL_AUTO, MINE_AUTO, MINE_MANUAL, Preset, PresetId, PresetMode, PresetName, Sections,
    mode_default,
};
pub use state::{GroupPresets, LiveWorkspace, LoadResult, PresetState, UndoEntry};
pub use topology::{Axis, DockEngine, PresetNode, PresetTopology, frac_from_px, px_from_frac};

/// Highest format understood by the preset and journal readers.
pub const PRESET_FORMAT_VERSION: u32 = 2;

/// Where edits to one preset section are remembered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionScope {
    Group,
    Profile,
}

#[cfg(test)]
mod tests;
