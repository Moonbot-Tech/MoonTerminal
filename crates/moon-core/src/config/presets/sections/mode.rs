//! Workspace selection matching the envelope mode.

use serde_json::Value;

use super::decode;
use crate::config::presets::{PresetMode, SectionCodec};

/// Workspace selection matching the envelope mode.
pub struct ModeSection;

pub static MODE: ModeSection = ModeSection;

impl SectionCodec for ModeSection {
    /// Identify the payload in a preset file.
    fn key(&self) -> &'static str {
        "mode"
    }

    /// Prevent a section from switching away from the declared workspace.
    fn validate(&self, v: &Value, mode: PresetMode) -> Result<(), String> {
        let selected: PresetMode = decode(self, v, mode)?;
        if selected != mode {
            return Err("mode differs from the preset mode".into());
        }
        Ok(())
    }

    /// Start in the workspace declared by the preset.
    fn factory(&self, mode: PresetMode) -> Value {
        serde_json::to_value(mode).expect("PresetMode is JSON compatible")
    }
}
