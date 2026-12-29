//! Draw the same single-trade card as the chart with the pointer over a fill.

use super::{CARD_W, ChartPanel, ChartTradeRecord, ExitFill, card_surface, trade_row};
use gpui::{App, ParentElement, Styled, div};
use moon_core::db::ReportAxis;
use moon_ui::MoonPalette;

impl ChartPanel {
    /// Keep the native card width and padding, including all clipped fill rows.
    pub(crate) fn trade_fixture(
        name: String,
        record: ChartTradeRecord,
        exits: &[ExitFill],
        cx: &App,
    ) -> gpui::Div {
        let p = MoonPalette::active(cx);
        let row = trade_row(
            &record,
            &ReportAxis::identity_core_local(),
            record.close_date * 1000,
            p,
            Some(name),
            exits,
            false,
            false,
            Some(&[0]),
            cx,
        );
        div()
            .w(crate::design::ui_px(cx, CARD_W))
            .child(card_surface(vec![row], 0, p, cx))
    }
}
