//! Resolve a window's designated Main chart while the registry still has one host.

use gpui::{App, WeakEntity, WindowId};
use moon_core::config::presets::ids::BlockKind;
use moon_core::session::CoreId;

use crate::Backend;
use crate::panels::ChartPanel;

/// The live pane and its market must come from the same host.
#[derive(Clone)]
pub(crate) struct ActiveChart {
    pub host: String,
    pub pane: WeakEntity<ChartPanel>,
    pub market: (CoreId, String),
}

/// Closed windows, expired hosts and covered or stale markets have no active Main pane.
pub(crate) fn active_chart(b: &Backend, window: WindowId, cx: &App) -> Option<ActiveChart> {
    let (group, _) = b
        .group_windows
        .iter()
        .find(|(_, h)| h.window_id() == window)?;
    let host = b.preset_charts.get(group)?.upgrade()?;
    let main = host.read(cx).main.read(cx);
    let market = b.main_chart_target(group)?;
    if main.active_target(cx).as_ref() != Some(&market) {
        return None;
    }
    Some(ActiveChart {
        host: BlockKind::Chart.panel_name().into(),
        pane: main.active_panel()?.downgrade(),
        market,
    })
}
