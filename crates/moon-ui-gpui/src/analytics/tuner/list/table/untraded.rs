//! The lines the strategies with no trade take under the others ("Backtest" only).

use gpui::*;
use moon_ui::{MoonButton, MoonButtonVariant, MoonPalette, h_flex};
use rust_i18n::t;

use super::super::super::super::AnalyticsView;
use super::{strat_row_h, strategy_row};
use crate::design;

impl AnalyticsView {
    /// How many lines the list has for them as it was laid out last.
    pub(super) fn untraded_lines(&self) -> usize {
        (self.strat_visible.as_ref()).map_or(0, |visible| visible.untraded.lines())
    }

    /// One of those lines: a strategy, or behind the last of them the word on the ones that "Enabled
    /// only" keeps out. A strategy made for a trial is not enabled yet, and the list would have
    /// nothing to say of it.
    ///
    /// Args:
    ///     ix: The line, counted from the first strategy with no trade.
    pub(super) fn untraded_line(
        &self,
        weak: &WeakEntity<Self>,
        ix: usize,
        p: MoonPalette,
        core_w: f32,
        metric_widths: &[f32],
        cx: &App,
    ) -> Option<AnyElement> {
        let untraded = &self.strat_visible.as_ref()?.untraded;
        if let Some(&at) = untraded.drawn().get(ix) {
            let row = self.untraded_source().get(at)?;
            return Some(strategy_row(
                self,
                weak,
                row,
                false,
                p,
                core_w,
                metric_widths,
                cx,
            ));
        }
        Some(disabled_el(untraded.disabled, weak.clone(), cx))
    }
}

/// How many strategies with no trade are kept out for not being enabled, and the way to them.
fn disabled_el(n: usize, weak: WeakEntity<AnalyticsView>, cx: &App) -> AnyElement {
    h_flex()
        .debug_selector(|| "an-strat-untraded-disabled".to_string())
        .w_full()
        .h(px(strat_row_h(cx)))
        .items_center()
        .justify_center()
        .font_family(design::ui_font())
        .child(
            MoonButton::new("an-strat-untraded-disabled")
                .variant(MoonButtonVariant::Soft)
                .label(t!("analytics.strat.untraded_disabled", n = n).to_string())
                .tooltip(
                    t!(
                        "analytics.strat.untraded_disabled_tip",
                        filter = t!("analytics.strat.active_only")
                    )
                    .to_string(),
                )
                .on_click(move |_, _, app| {
                    // The view may already be gone; a dropped window is not an error here.
                    let _ = weak.update(app, |this, cx| {
                        this.strat_active_only = false;
                        cx.notify();
                    });
                })
                .render(),
        )
        .into_any_element()
}
