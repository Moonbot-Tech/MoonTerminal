//! The figures over the played tapes: the strategies as they stand beside V1, over the same tapes,
//! with the button that counts them. What is to be known of them is behind the card's «?»
//! ([`super::facts`]).

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonSize, MoonButtonVariant, MoonPalette, MoonProgress, h_flex, v_flex,
};
use rust_i18n::t;
use std::sync::Arc;

use super::super::super::kpi::{KpiOpts, KpiRows, VarLabel, kpi_matrix_card_with};
use super::super::axis::TicksAxis;
use super::super::estimate::duration_text;
use super::inks::Side;
use super::state::Column;
use crate::analytics::AnalyticsView;
use crate::design::{self, moon};
use crate::load_state::LoadState;

impl AnalyticsView {
    /// The card with the button over it.
    pub(in crate::analytics::tuner) fn tapes_kpi(
        &mut self,
        p: MoonPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &self.ticks[TicksAxis::Backtest];
        let pale = state.tapes.is_pale(&state.variant_changes());
        v_flex()
            .w_full()
            .flex_none()
            .gap(design::ui_px(cx, 6.0))
            .child(self.count_row(p, cx))
            .child(
                div()
                    .w_full()
                    .when(pale, |el| el.opacity(0.5))
                    .child(self.figures_card(p, cx)),
            )
            .into_any_element()
    }

    /// "Count" with the time it will take, or how far it is with "Stop".
    fn count_row(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let state = &self.ticks[TicksAxis::Backtest];
        let row = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(design::ui_px(cx, 8.0))
            .font_family(design::ui_font())
            .text_size(design::t_caption(cx))
            .text_color(moon(p.text_muted));
        let Some(count) = &state.tapes.count else {
            let changes = state.variant_changes();
            let label = match self
                .count_time()
                .filter(|_| !state.tapes.is_whole(&changes))
            {
                Some(time) => {
                    t!("analytics.backtest.count_est", time = duration_text(time)).to_string()
                }
                None => t!("analytics.backtest.count").to_string(),
            };
            let pressable = self.can_count() && !state.tapes.is_whole(&changes);
            return row
                .child(
                    div()
                        .id("an-tapes-count-box")
                        .flex_none()
                        .tooltip(crate::panels::common::text_tooltip(self.count_tip()))
                        .child(
                            MoonButton::new("an-tapes-count")
                                .variant(MoonButtonVariant::Blue)
                                .size(MoonButtonSize::density(cx))
                                .mono(false)
                                .label(label)
                                .disabled(!pressable)
                                .on_click(cx.listener(|this, _, _, cx| this.start_count(cx)))
                                .render(),
                        ),
                )
                .children(
                    (self.count_note().or_else(|| self.fives_note())).map(|note| {
                        div()
                            .id("an-tapes-count-note")
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .tooltip(crate::panels::common::text_tooltip(note.clone()))
                            .child(note)
                    }),
                )
                .into_any_element();
        };
        let (done, of) = count.progress();
        let permille = (done * 1000).checked_div(of).unwrap_or(0);
        let mut said = t!("analytics.backtest.counting", n = done, m = of).to_string();
        if count.is_stopping() {
            said = t!("analytics.backtest.stopping").to_string();
        } else if let Some(left) = state.tapes.left() {
            let left = t!("analytics.ticks.sum.left", time = duration_text(left));
            said = format!("{said} · {left}");
        }
        row.child(
            MoonButton::new("an-tapes-stop")
                .variant(MoonButtonVariant::Soft)
                .size(MoonButtonSize::density(cx))
                .mono(false)
                .label(t!("analytics.ticks.sum.stop").to_string())
                .disabled(count.is_stopping())
                .on_click(cx.listener(|this, _, _, cx| this.stop_tapes_count(cx)))
                .render(),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(design::ui_px(cx, 3.0))
                .child(said)
                .child(
                    MoonProgress::new("an-tapes-progress")
                        .value(permille as f32 / 10.0)
                        .color(p.blue),
                ),
        )
        .into_any_element()
    }

    /// Why the button is off, or what it does.
    fn count_tip(&self) -> String {
        let state = &self.ticks[TicksAxis::Backtest];
        if let Some(sentence) = TicksAxis::Backtest.engine().sentence() {
            return sentence;
        }
        let tapes = &state.tapes;
        let key = if !state.search_available() {
            "analytics.backtest.count_tip.search"
        } else if !state.sample_ready() {
            "analytics.backtest.loading"
        } else if tapes.shown().runs == 0 {
            "analytics.backtest.no_tape"
        } else if tapes.is_whole(&state.variant_changes()) {
            "analytics.backtest.count_tip.whole"
        } else {
            "analytics.backtest.count_tip"
        };
        t!(key).to_string()
    }

    /// What stands beside the button: figures of other settings or of other tapes say so.
    fn count_note(&self) -> Option<String> {
        let state = &self.ticks[TicksAxis::Backtest];
        let tapes = &state.tapes;
        let counted = tapes.counted.as_ref()?;
        let key = if counted.settings == super::state::OUTDATED {
            "backtest_fives.stale"
        } else if counted.settings != tapes.settings(&state.variant_changes()) {
            "analytics.backtest.stale_settings"
        } else if counted.asked != tapes.shown().sig {
            "analytics.backtest.stale_tapes"
        } else {
            return None;
        };
        Some(t!(key).to_string())
    }

    /// The matrix.
    fn figures_card(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let state = &self.ticks[TicksAxis::Backtest];
        let changes = state.variant_changes();
        let counted = state.tapes.counted.as_ref();
        let label = |side: Side, column: Option<&Column>| {
            let label = VarLabel::new(side.name().to_string()).with_ink(side.ink(p));
            match column {
                None => label.placeholder(),
                Some(_) => label,
            }
        };
        let now = counted.map(|counted| &counted.now);
        let v1 = counted.and_then(|counted| counted.v1.as_ref());
        let base = label(Side::Now, now);
        let mut variant = label(Side::V1, v1);
        if changes.is_empty() && v1.is_none() {
            variant = variant
                .sub_line(t!("analytics.ticks.kpi.v1_none").to_string(), false)
                .with_tip(t!("analytics.backtest.kpi.v1_tip").to_string());
        }
        let columns: Vec<&Column> = now.into_iter().chain(v1).collect();
        let stats = columns.iter().map(|column| column.stats.clone()).collect();
        let open =
            |column: &&Column| (column.open > 0).then_some((column.open, column.open_profit));
        kpi_matrix_card_with(
            &LoadState::Ready(Arc::new(stats)),
            self.scope_label(),
            &base,
            &[variant],
            self.is_kpi_folded(),
            p,
            cx,
            KpiOpts {
                title: Some((
                    t!("analytics.backtest.kpi.title").to_string(),
                    self.facts_line().unwrap_or_else(|| self.scope_label()),
                )),
                help: Some(self.facts_button(p, cx)),
                sample_note: None,
                rows: KpiRows::Plain,
                // Two rows are two rows over the large chart: a third would push it down.
                unclosed: if columns.iter().any(|column| column.open > 0)
                    && !(self.has_big_chart() && self.is_kpi_folded())
                {
                    columns.iter().map(open).collect()
                } else {
                    Vec::new()
                },
                worst: if columns.is_empty() {
                    vec![None]
                } else {
                    columns.iter().map(|column| column.worst).collect()
                },
                without_best: columns.iter().map(|column| column.without_best).collect(),
            },
        )
        .into_any_element()
    }
}
