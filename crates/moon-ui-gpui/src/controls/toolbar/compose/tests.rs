//! Observe the values that reach the toolbar builder in visual tests.

use std::cell::Cell;

use super::{Backend, CoreId, MaxCeiling, RowState, core_config_rejection_caption};

/// A synthetic session has no exchange snapshot. Supply its limits for one
/// address and capture only actual toolbar builds, never the cache lookup.
#[derive(Default)]
pub(crate) struct ToolbarProbe {
    pub limits: Cell<Option<(CoreId, &'static str, moon_core::market::MarketLimits)>>,
    pub drawn: Cell<Option<ToolbarDraw>>,
}

impl gpui::Global for ToolbarProbe {}

/// Visible values and command destinations in one build of the trading row.
pub(crate) struct ToolbarDraw {
    pub core: Option<CoreId>,
    pub sizes: [f64; 6],
    pub sell: [f64; 6],
    pub leverage: Option<String>,
    pub max: Option<f64>,
    pub sl: String,
    pub tp: String,
    pub sl_core: Option<CoreId>,
    pub tp_core: Option<CoreId>,
}

impl ToolbarProbe {
    /// Snapshot the resolved row before its values are moved into controls.
    pub(super) fn record(&self, core: Option<CoreId>, row: &RowState, max: MaxCeiling) {
        self.drawn.set(Some(ToolbarDraw {
            core,
            sizes: row.size_values,
            sell: row.sell_pcts,
            leverage: row.lev_value.clone(),
            max: max.value(),
            sl: row.sl_value.clone(),
            tp: row.tp_value.clone(),
            sl_core: row.sl_target.as_ref().and_then(|target| target.core),
            tp_core: row.tp_target.as_ref().and_then(|target| target.core),
        }));
    }
}

/// Use the actual row snapshot, including the displayed core and the marked chart.
pub(crate) fn size_rejection(b: &Backend, group: &str, display: u64) -> Option<String> {
    let row = RowState::read(b, group, Some(display), Some(display));
    assert!(row.size_matches_display);
    core_config_rejection_caption(row.core_config_edit.as_ref()?.mismatches.as_ref())
        .map(|s| s.to_string())
}
