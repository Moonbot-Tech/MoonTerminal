//! Stable keys and default positions. The Lite allowlist supplies the managed controls in order.

use super::BarId;
use crate::config::presets::sections::lite::CONTROL_KEYS;

/// The registry and the editor share the persisted Lite spelling.
pub type ControlKey = &'static str;

pub const LOGO: ControlKey = "header.logo";
pub const MODE: ControlKey = "header.workspace_mode";
pub const PRESET: ControlKey = "header.preset";
pub const CORE: ControlKey = "header.core";
pub const MARKET: ControlKey = "header.market_badge";
pub const TRADE_MODE: ControlKey = "header.trade_mode";
pub const GEAR: ControlKey = "header.core_gear";
pub const BALANCE: ControlKey = "header.balance";
pub const STRATEGY: ControlKey = "header.manual_strategy";
pub const UPDATE: ControlKey = "header.update";
pub const WINDOW_BUTTONS: ControlKey = "header.window_buttons";
pub const OWN_TRADE: ControlKey = "toolbar.own_trade";
pub const SIZES: ControlKey = "toolbar.size_buttons";
pub const STOP: ControlKey = "toolbar.stop_loss";
pub const SELLS: ControlKey = "toolbar.sell_buttons";
pub const TIMEFRAMES: ControlKey = "chart.timeframes";
pub const CANDLES: ControlKey = "chart.candles";
pub const FIGURES: ControlKey = "chart.fig_tools";
pub const ALL_CORES: ControlKey = "chart.history_all_cores";
pub const GATHER: ControlKey = "chart.gather_windows";
pub const DETECTS_GEAR: ControlKey = "panels.detects_gear";

/// The frame stays intact even when the update notice has nothing to announce.
pub const PINNED: [ControlKey; 5] = [LOGO, MODE, PRESET, UPDATE, WINDOW_BUTTONS];
/// These controls can move between the two persistent rows.
pub const REQUIRED: [ControlKey; 4] = [CORE, TRADE_MODE, SIZES, STOP];

/// Insert the mandatory faces at their anchors even when Lite hides an adjacent control.
pub fn catalog() -> impl Iterator<Item = ControlKey> {
    CONTROL_KEYS.iter().flat_map(|&key| {
        let before = match key {
            MODE => Some(LOGO),
            FIGURES => Some(TIMEFRAMES),
            _ => None,
        };
        let after: &[ControlKey] = match key {
            MODE => &[PRESET, CORE],
            MARKET => &[TRADE_MODE],
            STRATEGY => &[UPDATE],
            "header.clock" => &[WINDOW_BUTTONS],
            "toolbar.leverage" => &[STOP],
            _ => &[],
        };
        before
            .into_iter()
            .chain(std::iter::once(key))
            .chain(after.iter().copied())
    })
}

/// Resolve only registered keys. A future control can survive locally without becoming actionable.
pub fn home(key: &str) -> Option<BarId> {
    if !CONTROL_KEYS.contains(&key)
        && !REQUIRED.contains(&key)
        && !PINNED.contains(&key)
        && key != TIMEFRAMES
    {
        return None;
    }
    match key.split_once('.')?.0 {
        "header" => Some(BarId::Header),
        "toolbar" => Some(BarId::Trading),
        "chart" => Some(BarId::Chart),
        "panels" => Some(BarId::Detects),
        _ => None,
    }
}
