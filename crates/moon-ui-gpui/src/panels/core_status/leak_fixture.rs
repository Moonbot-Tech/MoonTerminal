//! Select chart subjects and populate the private input without dispatching user actions.

use super::CoreStatusView;
use gpui::{App, Window};

/// Freeze only the public time axis between the two privacy fixture draws.
pub(super) struct ChartClock(pub i64);
impl gpui::Global for ChartClock {}

impl CoreStatusView {
    /// Change the core label and a potentially private peer stage independently of the caption.
    pub(crate) fn fault_fixture(suffix: char, cx: &App) -> gpui::AnyElement {
        use gpui::IntoElement as _;
        let facts = [crate::conn_diag::FaultFact {
            label: rust_i18n::t!("core_status.fault.f.stage").to_string(),
            value: format!("STAGE_{suffix}"),
        }];
        super::table::fault_body(
            1,
            format!("CORE_{suffix}"),
            rust_i18n::t!("core_status.fault.short.no_response").to_string(),
            0xdd3322,
            &facts,
            cx,
        )
        .into_any_element()
    }

    /// The rail selects a core first. A server click changes the graph but keeps the pinned chip.
    pub(crate) fn auto_fixture(
        &mut self,
        suffix: char,
        server: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        cx.set_global(ChartClock(1_700_000_000));
        if server {
            self.chart.pick_server(self.cached_groups[0].key);
        }
        self.search_input.update(cx, |input, cx| {
            input.set_value(format!("FIND_{suffix}"), window, cx)
        });
    }
}
