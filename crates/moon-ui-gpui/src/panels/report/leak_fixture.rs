//! Install an already published report snapshot before the first headless draw.

use super::{LoadState, ReportData, ReportPanel, selection};
use rusqlite::types::Value;

impl ReportPanel {
    /// Publish width identities just like a query so a longer return can widen the live column.
    pub(crate) fn show_return_fixture(&mut self, pct: Option<f64>) {
        let row = vec![
            Value::Integer(1),
            pct.map_or(Value::Null, Value::Real),
            pct.map_or(Value::Null, |v| Value::Real(v * 2.)),
            pct.map_or(Value::Null, |_| Value::Real(12.)),
            Value::Text("XALPHA".into()),
        ];
        self.natural_widths.publish(
            super::widths::row_identities(std::slice::from_ref(&row), &[1]),
            true,
        );
        self.show_report_fixture(
            [
                "id",
                "profitpct",
                "profitabs",
                "valuation_profit_usdt",
                "coin",
            ]
            .map(String::from)
            .into(),
            row,
        );
    }

    /// Exercise the production trigger with an isolated click target in a headless window.
    pub(crate) fn strategy_fixture(&self, cx: &gpui::Context<Self>) -> gpui::AnyElement {
        use gpui::IntoElement;
        self.strategy_combo(false, cx).into_any_element()
    }

    /// Offset the table through its own scroll handle so clipping happens at the real viewport.
    pub(crate) fn scroll_report_fixture(&self, x: f32, cx: &gpui::App) {
        self.table_state
            .read(cx)
            .horizontal_scroll_handle()
            .set_offset(gpui::point(gpui::px(-x), gpui::px(0.)));
    }

    /// Keep a path visible in both the read failure and the banner above readable history.
    pub(crate) fn report_notice_fixture(&mut self, failed: bool) {
        use moon_core::db::{FailCode, FailKind, ReadFail, report_recovery::RecoveryNotice};
        static RECOVERED: std::sync::LazyLock<RecoveryNotice> =
            std::sync::LazyLock::new(|| RecoveryNotice::Recovered {
                snapshot_dir: "PROFILE_SNAPSHOT".into(),
            });
        self.needs_query = false;
        if failed {
            self.data = LoadState::Failed(ReadFail::Failed {
                kind: FailKind::Busy,
                path: "PROFILE_BUSY".into(),
                msg: "DRIVER_DETAIL".into(),
                operation: "read",
                code: FailCode::None,
            });
        } else {
            self.recovery_notice = Some(&RECOVERED);
        }
    }

    /// Select a replicated row through the production selection model so the comment pane renders.
    pub(crate) fn show_report_fixture(&mut self, cols: Vec<String>, row: Vec<Value>) {
        let rows = vec![row];
        let row_keys = selection::row_keys(&cols, &rows, &[1], &[10]);
        self.selection.click(row_keys[0], &row_keys, false, false);
        self.needs_query = false;
        self.show_comment = true;
        self.visible = cols
            .iter()
            .filter(|col| col.as_str() != "id")
            .cloned()
            .collect();
        self.cols = cols.into();
        self.data = LoadState::Ready(
            ReportData {
                filter: Default::default(),
                rows,
                row_keys,
                core_uids: vec![1],
                epochs: Default::default(),
                open: Default::default(),
                totals: Default::default(),
                valuation: Default::default(),
                full_summary: false,
                enabled_filter_bypassed: false,
            }
            .into(),
        );
    }
}
