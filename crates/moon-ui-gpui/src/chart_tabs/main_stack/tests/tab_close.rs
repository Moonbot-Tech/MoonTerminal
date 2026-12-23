//! A middle click on the coin row above Main's charts closes that coin's chart.

use std::rc::Rc;

use gpui::{Context, IntoElement, Render, Window};
use moon_core::session::CoreId;
use moon_ui::MoonTabStrip;

use super::super::remap_active_index;
use super::super::tabs::{coin_item, on_coin_close};
use crate::chart_tabs::tests::tab_close::{ChartPresses, middle_click, over_chart, with_strip};

/// The coin row over a list of chart identities instead of chart panels.
struct CoinRow {
    charts: Vec<(CoreId, String)>,
    active: Option<usize>,
    presses: ChartPresses,
    /// Where the last closing click landed on the screen.
    mark: Option<(f32, f32)>,
}

impl Render for CoinRow {
    /// Draw the row with the production items and close handler.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self
            .charts
            .iter()
            .enumerate()
            .map(|(ix, (_, market))| coin_item(market.clone().into(), self.active == Some(ix)))
            .collect::<Vec<_>>();
        let view = cx.entity();
        let strip = MoonTabStrip::new("coin-row")
            .items(items)
            .on_close(on_coin_close(
                Rc::new(self.charts.clone()),
                move |key, (_, at), app| {
                    view.update(app, |this, cx| {
                        this.mark = Some(at);
                        let keep = this.active.map(|ix| this.charts[ix].clone());
                        this.charts.retain(|chart| chart != key);
                        this.active = remap_active_index(
                            this.charts.len(),
                            keep.as_ref(),
                            this.active,
                            |ix, key| this.charts[ix] == *key,
                        );
                        cx.notify();
                    });
                },
            ));
        over_chart(strip, &self.presses, window, cx)
    }
}

/// Losing the middle-button listener, or `on_coin_close` answering with another coin, must fail:
/// the wrong chart would close. So must a press that reaches the chart, and a click reported at
/// another place: its repeat would then trade on the chart that moves up when the row goes away.
/// The list and its selection stand in for `MainChartStack::close_at`, sharing only
/// `remap_active_index` with it.
#[test]
fn a_middle_click_closes_the_second_of_three_coins_and_keeps_the_active_chart() {
    with_strip(
        || CoinRow {
            charts: ["XALPHAUSDT", "XBETAUSDT", "XGAMMAUSDT"]
                .map(|market| (1, market.to_string()))
                .into(),
            active: Some(2),
            presses: Default::default(),
            mark: None,
        },
        |view, visual| {
            let tab = visual.debug_bounds("moon-tab:1").expect("the tab").center();
            middle_click(visual, "moon-tab:1");
            visual.update(|window, cx| {
                let row = view.read(cx);
                let left: Vec<_> = row
                    .charts
                    .iter()
                    .map(|(_, market)| market.as_str())
                    .collect();
                assert_eq!(left, ["XALPHAUSDT", "XGAMMAUSDT"]);
                assert_eq!(row.active, Some(1), "XGAMMAUSDT stays active");
                assert_eq!(row.presses.get(), 0, "the click leaked to the chart");
                assert_eq!(
                    row.mark,
                    Some(crate::panels::chart::screen_pos(window, tab))
                );
            });
        },
    );
}
