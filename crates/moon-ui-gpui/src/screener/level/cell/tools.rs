//! What the pointer does over a cell's chart besides opening the coin and moving the view: the
//! percent ruler, and the alerts.
//!
//! No click here deletes anything: an alert is taken off through the menu, which says which one.

use gpui::*;
use moon_chart::axes::format_price;
use moon_core::figures::FigureKind;
use moon_ui::{MoonContextMenuWindowExt as _, MoonMenuItem, MoonWindowExt as _};
use rust_i18n::t;

use super::{LevelCell, Shown, at};
use crate::chartdx::RulerSpan;
use crate::screener::level::host::AlertLine;

/// What a row of the menu does.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum AlertAct {
    /// Set an alert at this price.
    Place(f64),
    /// Delete this alert line.
    Remove(AlertLine),
}

impl LevelCell {
    /// Start the ruler when a left press carries its modifier over the plot — the plot only, as on
    /// the main chart.
    ///
    /// Returns:
    ///     Whether it took the press, which then neither pans nor opens the coin.
    pub(super) fn press_ruler(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        let held = event.modifiers;
        if !self
            .host
            .ruler_drag(cx)
            .matches(held.control, held.shift, held.alt)
        {
            return false;
        }
        let (x, y) = at(event.position);
        let on_plot = self.chart.scale().filter(|s| s.plot().contains((x, y)));
        let Some(scale) = on_plot else {
            return false;
        };
        self.ruler = Some((scale.time_at(x), scale.price_at(y)));
        self.measure((x, y), cx);
        true
    }

    /// Move the held ruler's far end to the pointer.
    ///
    /// Returns:
    ///     Whether a ruler is held.
    pub(super) fn move_ruler(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        self.ruler.is_some() && {
            self.measure(at(event.position), cx);
            true
        }
    }

    /// Show the held ruler up to the pixel `(x, y)`.
    fn measure(&mut self, (x, y): (f32, f32), cx: &mut Context<Self>) {
        let Some(((t0_ms, p0), scale)) = self.ruler.zip(self.chart.scale()) else {
            return;
        };
        self.chart.set_ruler(Some(RulerSpan {
            pane: 0,
            t0_ms,
            p0,
            t1_ms: scale.time_at(x),
            p1: scale.price_at(y),
        }));
        cx.notify();
    }

    /// Drop the ruler, if one is held; nothing it measured is kept.
    pub(super) fn drop_ruler(&mut self, cx: &mut Context<Self>) {
        if self.ruler.take().is_some() {
            self.chart.set_ruler(None);
            cx.notify();
        }
    }

    /// Take the alerts of the market as they are now, and repaint when that changes anything.
    pub(super) fn follow_alerts(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else {
            return;
        };
        let (lines, core) = self.alerts.follow(&*self.host, &shown.id, shown.core, cx);
        if lines {
            self.redraw();
        }
        if lines || core {
            cx.notify();
        }
    }

    /// Where the level the coin stands on the grid for is now.
    pub(super) fn level_price(&self) -> Option<f64> {
        let price = self.loaded.price.map(f64::from).filter(|p| *p > 0.0)?;
        let now_ms = moon_core::util::time::now_unix_ms_i64();
        self.near?.price(price, now_ms as f64)
    }

    /// Set an alert at that level.
    pub(super) fn alert_at_level(&mut self, cx: &mut Context<Self>) {
        if let Some((shown, price)) = self.shown.clone().zip(self.level_price()) {
            self.act(&shown, &AlertAct::Place(price), cx);
        }
    }

    /// Do `act` on the coin it was offered for, and show what came of it.
    pub(super) fn act(&mut self, on: &Shown, act: &AlertAct, cx: &mut Context<Self>) {
        match act {
            AlertAct::Place(price) => {
                self.host.place_alert(on.core, &on.id.market, *price, cx);
            }
            AlertAct::Remove(line) => self.host.remove_alert(line, &on.id.market, cx),
        }
        self.follow_alerts(cx);
    }

    /// What the menu offers for the pixel `(x, y)`, and whether each can be done now: the alert line
    /// under it, if there is one, then an alert at its price. Nothing off the plot, where no price is
    /// drawn.
    pub(super) fn alert_acts(&self, (x, y): (f32, f32), cx: &App) -> Vec<(AlertAct, bool)> {
        let on_plot = self.chart.scale().filter(|s| s.plot().contains((x, y)));
        let Some(scale) = on_plot else {
            return Vec::new();
        };
        let line = self.alerts.at((x, y), &scale);
        line.map(|line| {
            let ready = self.host.can_command(line.core, cx);
            (AlertAct::Remove(line.clone()), ready)
        })
        .into_iter()
        .chain([(AlertAct::Place(scale.price_at(y)), self.alerts.ready)])
        .collect()
    }

    /// The menu of a right click over the chart.
    ///
    /// Its rows act on the coin that was under the pointer: a ranking may put another one into the
    /// cell while the menu is up.
    pub(super) fn alert_menu(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = self.shown.clone() else {
            return;
        };
        let acts = self.alert_acts(at(event.position), cx);
        if acts.is_empty() {
            return;
        }
        let away = acts.iter().any(|(_, ready)| !ready);
        let printed = |price: f64| format_price(price, self.loaded.tick);
        let mut items: Vec<MoonMenuItem> = acts
            .into_iter()
            .map(|(act, ready)| {
                let (key, label) = match &act {
                    AlertAct::Place(price) => (
                        "level-alert-place",
                        t!("screener.level.alert_place", price = printed(*price)),
                    ),
                    AlertAct::Remove(line) => (
                        "level-alert-remove",
                        match &line.figure.kind {
                            FigureKind::HLine(at) => {
                                t!("screener.level.alert_remove", price = printed(at.price))
                            }
                            // A sloped line has no one price to be named by.
                            _ => t!("alerts.delete_armed"),
                        },
                    ),
                };
                let (cell, shown) = (cx.entity(), shown.clone());
                MoonMenuItem::with_key(key, label.to_string())
                    .disabled(!ready)
                    .on_click(move |_, window, app| {
                        window.close_context_menu(app);
                        cell.update(app, |cell, cx| cell.act(&shown, &act, cx));
                    })
            })
            .collect();
        if away {
            items.push(MoonMenuItem::label(t!("alerts.arm.offline").to_string()));
        }
        window.open_fitted_moon_context_menu(
            cx,
            "level-cell-menu",
            event.position,
            items,
            200.0,
            560.0,
        );
        cx.stop_propagation();
    }
}

#[cfg(test)]
mod tests;
