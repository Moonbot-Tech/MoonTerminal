//! The gear's section of the preview beside the coin table: which four timeframes it shows at once, and
//! whether the line of figures stands under its charts.
//!
//! The preview takes both with its next pulse ([`super::super::level::CoinPreview`]).

use gpui::*;
use moon_core::config::auto_figures::{TfId, TfSource};
use moon_ui::{MoonPalette, MoonSegmentItem, MoonSegmentedControl, h_flex};
use rust_i18n::t;

use crate::design;
use crate::panels::common::text_tooltip;
use crate::panels::{popup_group, tf_source_label};
use crate::screener::level::{
    TIMEFRAMES, four_timeframes, set_four_timeframe, set_shows_stats, shows_stats,
};
use crate::screener::window::ScreenerWindow;

impl ScreenerWindow {
    /// A row of timeframes per chart, and the tick under them.
    ///
    /// Not a dropdown per chart: its menu would hang past the popup's edge, and a press out there
    /// closes the popup before the menu hears of it.
    pub(super) fn preview_section(&self, p: MoonPalette, cx: &Context<Self>) -> impl IntoElement {
        let layout = &self.backend.read(cx).layout;
        let (four, stats) = (four_timeframes(layout), shows_stats(layout));
        popup_group(
            "screener-settings-preview",
            t!("screener.settings.preview").to_string(),
        )
        .child(
            div()
                .id("screener-four-tf-tip")
                .tooltip(text_tooltip(t!("screener.settings.four_tip").to_string()))
                .text_color(design::moon(p.text_muted))
                .child(t!("screener.settings.four").to_string()),
        )
        .children((0..four.len()).map(|place| self.four_tf(place, four[place], p, cx)))
        .child(self.tick(
            ("stats", "screener-preview-stats-on"),
            t!("screener.settings.stats").to_string(),
            t!("screener.settings.stats_tip").to_string(),
            stats,
            set_shows_stats,
            cx,
        ))
    }

    /// The timeframe of the chart at `place` of the four.
    fn four_tf(
        &self,
        place: usize,
        tf: TfId,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let view = cx.entity();
        let items = TIMEFRAMES.map(|each| {
            MoonSegmentItem::new("", tf_source_label(TfSource::Fixed(each)))
                .fit_width(cx, 40.0, 90.0)
                .selected(each == tf)
        });
        h_flex()
            .gap(design::ui_px(cx, 8.0))
            .items_center()
            .child(
                div()
                    .flex_none()
                    .w(design::ui_px(cx, 12.0))
                    .font_family(design::mono())
                    .text_color(design::moon(p.text_muted))
                    .child((place + 1).to_string()),
            )
            .child(
                MoonSegmentedControl::new(SharedString::from(format!("screener-four-tf-{place}")))
                    .items(items)
                    .on_click(move |ix, _, _, app| {
                        if let Some(&tf) = TIMEFRAMES.get(ix) {
                            view.update(app, |this, cx| {
                                this.edit_settings(
                                    |layout| set_four_timeframe(layout, place, tf),
                                    cx,
                                );
                            });
                        }
                    })
                    .render(),
            )
    }
}
