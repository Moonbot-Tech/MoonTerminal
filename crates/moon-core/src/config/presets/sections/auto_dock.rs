//! Fractional dock layout for the automatic workspace.

use serde_json::Value;

use super::{default_value, validate_dock};
use crate::config::presets::{PresetMode, PresetTopology, SectionCodec, SectionScope};

/// Fractional dock layout for the automatic workspace.
pub struct AutoDockSection;

pub static AUTO_DOCK: AutoDockSection = AutoDockSection;

impl SectionCodec for AutoDockSection {
    /// Identify the payload in a preset file.
    fn key(&self) -> &'static str {
        "auto_dock"
    }

    /// One topology is shared by all windows in Auto.
    fn scope(&self) -> SectionScope {
        SectionScope::Profile
    }

    /// Keep the two workspace layouts independent.
    fn modes(&self) -> &'static [PresetMode] {
        &[PresetMode::Auto]
    }

    /// Check the workspace and every fixed size.
    fn validate(&self, v: &Value, mode: PresetMode) -> Result<(), String> {
        validate_dock(self, v, mode)
    }

    /// Marked layouts require a reader that understands instance names.
    fn format(&self, value: &Value) -> u32 {
        super::dock_format(value)
    }

    /// Captures expand the compact defaults in shipped files.
    fn equivalent(&self, base: &Value, captured: &Value) -> bool {
        super::equivalent_dock(base, captured)
    }

    /// Leave placement to the built-in layout definition.
    fn factory(&self, _mode: PresetMode) -> Value {
        default_value::<PresetTopology>()
    }
}
