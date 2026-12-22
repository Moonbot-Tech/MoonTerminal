//! The line over a cell's chart: whose it is on the left, where its price stands on the right, and
//! the buttons of the two tools ([`super::super::armed`]), the ruler and the bell.
//!
//! In a narrow cell something has to give way, and it is decided here rather than by whatever is
//! cut off: on the right the distance in ATR, on the left the exchange's name, where there is no logo
//! for it, and then the timeframe. The coin, its change and the distance in percent stay. Both halves are rows that wrap inside the height of one line, so what does not fit
//! falls whole onto a second line that is not shown, and never stands cut in half.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::config::RulerDrag;
use moon_core::util::fmt;
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonSize, MoonButtonVariant, MoonPalette, MoonSize,
    h_flex,
};
use rust_i18n::t;

use super::{CellPlace, LevelCell, Shown};
use crate::chartdx::auto_figures_sync::caption::tf_key;
use crate::design;
use crate::panels::common::text_tooltip;
use crate::screener::level::armed::Tool;

/// The most of the line the coin and its timeframe take: what is left holds a change and a distance
/// in the narrowest cell of the grid.
const COIN_SHARE: f32 = 0.42;

impl LevelCell {
    pub(super) fn header(
        &self,
        shown: &Shown,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let gap = design::ui_px(cx, 6.0);
        let now_ms = moon_core::util::time::now_unix_ms_i64();
        let price = self.loaded.price.map(f64::from).filter(|p| *p > 0.0);
        let change = price
            .zip(self.loaded.price_a_day_ago(now_ms))
            .and_then(|(price, before)| fmt::signed_pct((price / before - 1.0) * 100.0, 2));
        let distance = price
            .zip(self.near)
            .and_then(|(price, near)| near.distance(price, now_ms as f64))
            .and_then(distance_text);
        let distance_tip = t!("screener.level.distance_tip").to_string();
        h_flex()
            .flex_none()
            .w_full()
            .h(design::fit_h_px(cx, 20.0, 14.0, 3.0))
            .px(gap)
            .gap(gap)
            .items_center()
            .child(self.whose(shown, p, cx))
            .child(
                one_line()
                    .flex_1()
                    .min_w_0()
                    .justify_end()
                    .gap_x(gap)
                    .children(change.map(|(text, sign)| {
                        part("level-cell-change")
                            .text_color(design::moon(design::delta_tone(sign).color(p)))
                            .tooltip(text_tooltip(t!("screener.level.change_tip").to_string()))
                            .child(text)
                    }))
                    .map(|line| match distance {
                        Some((pct, atr)) => line
                            .child(
                                part("level-cell-distance")
                                    .tooltip(text_tooltip(distance_tip.clone()))
                                    .child(pct),
                            )
                            .children(atr.map(|atr| {
                                part("level-cell-atr")
                                    .tooltip(text_tooltip(distance_tip))
                                    .child(atr)
                            })),
                        None => line,
                    }),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .child(self.ruler_button(cx))
                    .child(self.bell(p, cx)),
            )
    }

    /// The coin with its exchange's logo, and the timeframe while there is room for it. In the
    /// preview the timeframe alone: one header names the coin over all of its charts.
    fn whose(&self, shown: &Shown, p: MoonPalette, cx: &Context<Self>) -> impl IntoElement {
        let timeframe = part("level-cell-tf")
            .text_color(design::moon(p.text_muted))
            .child(t!(tf_key(shown.tf)).to_string());
        if self.place == CellPlace::Preview {
            return one_line().flex_none().child(timeframe);
        }
        let logo = self
            .style
            .logos_ready
            .then_some(shown.brand)
            .flatten()
            .and_then(crate::media::exchange_logos::exchange_logo);
        let gap = design::ui_px(cx, 4.0);
        // Until there is a logo the exchange is written out, last: it gives way first of all.
        let named = logo.is_none().then(|| {
            part("level-cell-venue")
                .text_size(design::t_caption(cx))
                .text_color(design::moon(p.text_muted))
                .child(shown.venue.clone())
        });
        one_line()
            .flex_none()
            .max_w(relative(COIN_SHARE))
            .gap_x(gap)
            .child(
                part("level-cell-coin")
                    .max_w_full()
                    .gap(gap)
                    .tooltip(text_tooltip(shown.venue.clone()))
                    .children(logo.map(|logo| img(logo).flex_none().size(design::ui_px(cx, 12.0))))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(shown.coin.clone()),
                    ),
            )
            .child(timeframe)
            .children(named)
    }

    /// The bell: lit in every cell while it waits for a click on a chart, disabled with the reason
    /// while the core of this one is away.
    fn bell(&self, p: MoonPalette, cx: &Context<Self>) -> impl IntoElement {
        let armed = self.armed.read(cx).tool() == Some(Tool::Bell);
        let ready = self.alerts.ready;
        let tip = match (armed, ready) {
            (true, _) => t!("screener.level.alert_armed"),
            (false, true) => t!("screener.level.alert_tip"),
            (false, false) => t!("alerts.arm.offline"),
        };
        let icon = MoonButtonIconSlot::new("icons/bell.svg");
        div()
            .id("level-cell-bell")
            .debug_selector(|| "level-cell-bell".into())
            .flex_none()
            .tooltip(text_tooltip(tip.to_string()))
            .child(
                MoonButton::new("level-cell-bell-button")
                    .variant(lit(armed))
                    .size(MoonButtonSize::Tier(MoonSize::Xs))
                    .leading_icon(match armed {
                        true => icon,
                        false => icon.color(p.text_muted),
                    })
                    .disabled(!armed && !ready)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.armed
                            .update(cx, |armed, cx| armed.press(Tool::Bell, window, cx));
                    })),
            )
    }

    /// The ruler: lit in every cell while it waits for a drag over a chart. Its tip names the way
    /// without the button, where the hotkey settings leave one.
    fn ruler_button(&self, cx: &Context<Self>) -> impl IntoElement {
        let armed = self.armed.read(cx).tool() == Some(Tool::Ruler);
        div()
            .id("level-cell-ruler")
            .debug_selector(|| "level-cell-ruler".into())
            .flex_none()
            .tooltip(text_tooltip(ruler_tip(armed, self.style.ruler_drag)))
            .child(
                MoonButton::new("level-cell-ruler-button")
                    .label("%")
                    .variant(lit(armed))
                    .size(MoonButtonSize::Tier(MoonSize::Xs))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.armed
                            .update(cx, |armed, cx| armed.press(Tool::Ruler, window, cx));
                    })),
            )
    }
}

/// A tool's button is lit while the tool is in the hand.
fn lit(armed: bool) -> MoonButtonVariant {
    match armed {
        true => MoonButtonVariant::Blue,
        false => MoonButtonVariant::Ghost,
    }
}

/// What the ruler's button says under the pointer.
fn ruler_tip(armed: bool, drag: RulerDrag) -> String {
    match (armed, drag) {
        (true, _) => t!("screener.level.ruler_armed").to_string(),
        (false, RulerDrag::None) => t!("screener.level.ruler_tip").to_string(),
        (false, drag) => {
            let drag = t!(format!("hotkeys.ruler.{}", drag.config_value()));
            t!("screener.level.ruler_tip_drag", drag = drag).to_string()
        }
    }
}

/// A row as tall as the header that shows only its first line.
fn one_line() -> Div {
    div().flex().flex_wrap().h_full().overflow_hidden()
}

/// One piece of such a row, a line tall by itself, so the next line begins under the header.
fn part(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex()
        .flex_none()
        .h_full()
        .items_center()
}

/// The distance to a level as the header prints it: `0.42%` and `· 1.30 ATR`, without the sign —
/// which side it is on is on the chart below. ATR is written so in every language.
fn distance_text((pct, atr): (f64, Option<f64>)) -> Option<(String, Option<String>)> {
    let pct = fmt::signed_pct(pct.abs(), 2)?.0;
    let atr = atr.map(f64::abs).filter(|atr| atr.is_finite());
    Some((
        pct.trim_start_matches('+').to_string(),
        atr.map(|atr| format!("· {atr:.2} ATR")),
    ))
}

#[cfg(test)]
mod tests;
