//! Lite control visibility and button counts.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{default_value, validate_settings};
use crate::config::LiteCfg;
use crate::config::presets::{PresetMode, SectionCodec};

/// Only keys exposed by the UI registry can cross a profile boundary.
pub const CONTROL_KEYS: &[&str] = &[
    "header.workspace_mode",
    "header.market_badge",
    "header.core_gear",
    "header.balance",
    "header.manual_strategy",
    "header.ticker",
    "header.quiet",
    "header.clock",
    "toolbar.own_trade",
    "toolbar.size_buttons",
    "toolbar.leverage",
    "toolbar.take_profit",
    "toolbar.sell_buttons",
    "toolbar.live",
    "toolbar.profit_monitor",
    "toolbar.screener",
    "toolbar.strategies",
    "toolbar.analytics",
    "toolbar.settings",
    "chart.fig_tools",
    "chart.coin_search",
    "chart.history_all_cores",
    "chart.scale",
    "chart.gather_windows",
    "chart.candles",
    "chart.graphics",
    "chart.history",
    "chart.labels",
    "chart.auto_figures",
    "chart.volumes",
    "chart.layout",
    "panels.detects_gear",
];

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

    /// Local settings may retain future controls. Portable files must not leak arbitrary keys.
    fn sanitize(&self, value: &mut Value) {
        if let Some(keys) = value
            .get_mut("cfg")
            .and_then(|cfg| cfg.get_mut("controls"))
            .and_then(Value::as_object_mut)
        {
            keys.retain(|key, _| CONTROL_KEYS.contains(&key.as_str()));
        }
    }

    /// Use the same defaults as the live configuration.
    fn factory(&self, _mode: PresetMode) -> Value {
        default_value::<LiteSectionPayload>()
    }
}
