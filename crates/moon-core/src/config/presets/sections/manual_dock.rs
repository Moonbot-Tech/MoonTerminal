//! Fractional dock layout for the manual workspace.

use serde_json::Value;

use super::{default_value, validate_dock};
use crate::config::presets::{PresetMode, PresetTopology, SectionCodec};

/// Fractional dock layout for the manual workspace.
pub struct ManualDockSection;

pub static MANUAL_DOCK: ManualDockSection = ManualDockSection;

impl SectionCodec for ManualDockSection {
    /// Identify the payload in a preset file.
    fn key(&self) -> &'static str {
        "manual_dock"
    }

    /// Keep the two workspace layouts independent.
    fn modes(&self) -> &'static [PresetMode] {
        &[PresetMode::Manual]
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
