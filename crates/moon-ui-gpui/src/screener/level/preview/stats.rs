//! The line in the corner under the preview's charts: how the coin follows Bitcoin over 24 hours, and
//! its turnover of the last minute.
//!
//! It stands under the charts, once however many there are, so it covers no price and no caption of a
//! line. The turnover is the number of the table's own column, handed over with the coin. The
//! correlation is read off the UI thread from what the core holds anyway
//! (`moon_core::market::BtcCorrelation`): when a coin comes, and once in five minutes.

use gpui::*;
use moon_core::config::WindowLayout;
use moon_core::market::BtcCorrelation;
use moon_core::util::fmt;
use moon_ui::{MoonPalette, h_flex};
use rust_i18n::t;

use super::CoinPreview;
use crate::design;
use crate::panels::common::text_tooltip;
use crate::screener::level::cell::CLOSE_LAG_MS;

/// How long a bar is that the correlation is read from: it is read once in as much.
const BAR_MS: i64 = 300_000;
/// Before a correlation that could not be told is asked for again: right after a start the core is
/// still receiving the day.
const RETRY_MS: i64 = 15_000;
/// What stands where a figure is not known.
const UNKNOWN: &str = "—";

/// Whether the line is shown: the switch in the Screener's gear, on until it is turned off.
pub(in crate::screener) fn shows_stats(layout: &WindowLayout) -> bool {
    let coins = layout.screener_coins.as_deref();
    coins.and_then(|coins| coins.stats).unwrap_or(true)
}

/// Turn the line on or off.
pub(in crate::screener) fn set_shows_stats(layout: &mut WindowLayout, on: bool) {
    layout.screener_coins.get_or_insert_default().stats = Some(on);
}

/// What the line says of the coin on screen.
#[derive(Debug, Default)]
pub(super) struct Stats {
    link: BtcCorrelation,
    /// When the correlation is read next, Unix ms; zero for at once.
    due_ms: i64,
}

impl CoinPreview {
    /// The turnover of the chosen coin's last minute as the table has it now; `None` once the table
    /// has no line for the coin.
    pub(in crate::screener) fn set_volume(&mut self, volume: Option<f64>, cx: &mut Context<Self>) {
        let was = std::mem::replace(&mut self.volume, volume);
        if self.stats_on && volume_text(was) != volume_text(volume) {
            cx.notify();
        }
    }

    /// Read the correlation of the coin on screen when it is due.
    pub(super) fn follow_btc(&mut self, cx: &mut Context<Self>) {
        let Some(coin) = self.coin.as_ref().filter(|_| self.stats_on && self.shown) else {
            return;
        };
        let now_ms = moon_core::util::time::now_unix_ms_i64();
        if self.btc_task.is_some() || now_ms < self.stats.due_ms {
            return;
        }
        let source = self.backend.read(cx).session.market_source();
        let (core, market) = (coin.core, coin.id.market.clone());
        self.btc_task = Some(cx.spawn(async move |this, cx| {
            let link = cx
                .background_spawn(async move { source.btc_correlation(core, &market, now_ms) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.btc_task = None;
                this.stats.due_ms = due_after(link, now_ms);
                if std::mem::replace(&mut this.stats.link, link) != link {
                    cx.notify();
                }
            });
        }));
    }

    /// The line itself. Until the coin just chosen is on screen its turnover is not this chart's.
    pub(super) fn stats_line(&self, p: MoonPalette, cx: &Context<Self>) -> impl IntoElement {
        let volume = self.volume.filter(|_| self.coin == self.chosen);
        let link = link_text(self.stats.link).map(|text| {
            (
                "screener-preview-btc",
                t!("screener.preview.btc"),
                text,
                t!("screener.preview.btc_tip"),
            )
        });
        let volume = (
            "screener-preview-volume",
            t!("screener.preview.volume"),
            volume_text(volume),
            t!("screener.preview.volume_tip"),
        );
        h_flex()
            .id("screener-preview-stats")
            .flex_none()
            .w_full()
            .px(design::ui_px(cx, 8.0))
            .pb(design::ui_px(cx, 4.0))
            .gap(design::ui_px(cx, 12.0))
            .text_size(design::t_caption(cx))
            .children(
                link.into_iter()
                    .chain([volume])
                    .map(|(id, caption, figure, tip)| {
                        h_flex()
                            .id(id)
                            .debug_selector(move || id.into())
                            .min_w_0()
                            .gap(design::ui_px(cx, 4.0))
                            .tooltip(text_tooltip(tip.to_string()))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(design::moon(p.text_muted))
                                    .child(caption.to_string()),
                            )
                            .child(div().flex_none().font_family(design::mono()).child(figure))
                    }),
            )
    }
}

/// When a correlation read at `read_ms` is read again: with the next five minutes, or soon where there
/// was nothing to tell it from.
fn due_after(link: BtcCorrelation, read_ms: i64) -> i64 {
    let closes_ms = (read_ms.div_euclid(BAR_MS) + 1) * BAR_MS + CLOSE_LAG_MS;
    match link {
        BtcCorrelation::Unknown => closes_ms.min(read_ms + RETRY_MS),
        BtcCorrelation::Itself | BtcCorrelation::Percent(_) => closes_ms,
    }
}

/// The correlation as it is printed; nothing for Bitcoin, which would only be told it follows itself.
fn link_text(link: BtcCorrelation) -> Option<String> {
    match link {
        BtcCorrelation::Itself => None,
        BtcCorrelation::Unknown => Some(UNKNOWN.to_string()),
        BtcCorrelation::Percent(pct) => {
            Some(fmt::pct(pct, 0).map_or_else(|| UNKNOWN.to_string(), |(text, _)| text))
        }
    }
}

/// The turnover as the table prints it.
fn volume_text(volume: Option<f64>) -> String {
    match volume {
        Some(volume) if volume > 0.0 => fmt::short(volume, fmt::Form::Label),
        Some(_) => "0".to_string(),
        None => UNKNOWN.to_string(),
    }
}

#[cfg(test)]
mod tests;
