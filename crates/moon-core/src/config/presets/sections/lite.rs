//! Lite control visibility and button counts.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{default_value, validate_settings};
use crate::config::LiteCfg;
use crate::config::presets::{PresetMode, SectionCodec};

/// Visibility and the independent hotkey policy travel together in a preset.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiteSectionPayload {
    pub cfg: LiteCfg,
    #[serde(default)]
    pub silence_hidden_hotkeys: bool,
}

/// Lite control visibility and button counts.
pub struct LiteSection;

pub static LITE: LiteSection = LiteSection;

impl SectionCodec for LiteSection {
    /// Identify the payload in a preset file.
    fn key(&self) -> &'static str {
        "lite"
    }

    /// Require a compatible workspace and a valid visibility and hotkey payload.
    fn validate(&self, v: &Value, mode: PresetMode) -> Result<(), String> {
        let cfg = validate_settings::<LiteSectionPayload>(self, v, mode)?.cfg;
        if cfg.size_buttons != cfg.size_buttons() || cfg.sell_buttons != cfg.sell_buttons() {
            return Err("unsupported Lite button count".into());
        }
        Ok(())
    }

    /// Captures expand the compact defaults in shipped files.
    fn equivalent(&self, base: &Value, captured: &Value) -> bool {
        super::equivalent::<LiteSectionPayload>(base, captured)
    }

    /// Use the same defaults as the live configuration.
    fn factory(&self, _mode: PresetMode) -> Value {
        default_value::<LiteSectionPayload>()
    }
}
