//! Detection feed display settings for a group.

use serde_json::Value;

use super::{default_value, validate_settings};
use crate::config::DetectViewCfg;
use crate::config::presets::{PresetMode, SectionCodec};

/// Detection feed display settings for a group.
pub struct DetectsSection;

pub static DETECTS: DetectsSection = DetectsSection;

impl SectionCodec for DetectsSection {
    /// Identify the payload in a preset file.
    fn key(&self) -> &'static str {
        "detects"
    }

    /// Require a compatible workspace and a valid DetectViewCfg payload.
    fn validate(&self, v: &Value, mode: PresetMode) -> Result<(), String> {
        validate_settings::<DetectViewCfg>(self, v, mode).map(|_| ())
    }

    /// Use the same defaults as the live configuration.
    fn factory(&self, _mode: PresetMode) -> Value {
        default_value::<DetectViewCfg>()
    }
}
