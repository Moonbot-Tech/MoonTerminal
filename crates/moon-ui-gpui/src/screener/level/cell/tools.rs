//! What the pointer does over a cell's chart besides opening the coin and moving the view: the
//! percent ruler, and the alerts. The ruler is a drag with its modifier, or the next drag after the
//! header's "%" ([`super::super::armed`]).
//!
//! Where an alert stands is the trader's to say: the bell beside it takes the price of his next click,
//! and the line is dragged to another. It is deleted by the cross at its right end, never by a click on
//! the line. The menu is the second way to both, and offers the coin's own level.

use gpui::*;
use moon_chart::axes::format_price;
use moon_core::figures::FigureKind;
use moon_ui::{MoonContextMenuWindowExt as _, MoonMenuItem, MoonWindowExt as _};
use rust_i18n::t;

use super::{LevelCell, Shown, at};
use crate::chartdx::RulerSpan;
use crate::design;
use crate::panels::chart::FIGURE_HIT_PX;
use crate::screener::level::alerts::{Held, Hot};
use crate::screener::level::armed::Tool;
use crate::screener::level::host::AlertLine;
use crate::screener::level::press::SLOP_PX;

/// What a row of the menu does.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum AlertAct {
    /// Set an alert at this price.
    Place(f64),
    /// Set one at the level the coin stands on the grid for, which is at this price now.
    AtLevel(f64),
    /// Delete this alert line.
    Remove(AlertLine),
}

/// What the percent ruler is doing over a cell's chart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Measure {
    /// Its button is held.
    Drag {
        /// The time and the price it was pressed at.
        from: (f64, f64),
        /// The pixel it was pressed at, until the pointer has gone further from it than a click does.
        click: Option<(f32, f32)>,
        /// The header's button was lit when it was begun: it stays when it is let go. One begun with
        /// the modifier alone goes with the drag.
        stays: bool,
    },
    /// Let go, and to be seen until the next press.
    Done,
}

impl LevelCell {
    /// Start the ruler when a left press carries its modifier over the plot — the plot only, as on
    /// the main chart.
    ///
    /// Returns:
    ///     Whether it took the press, which then neither pans nor opens the coin.
    pub(super) fn press_ruler(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        let held = event.modifiers;
        self.style
            .ruler_drag
            .matches(held.control, held.shift, held.alt)
            && self.start_ruler(at(event.position), false, cx)
    }

    /// Start the ruler at the pixel `(x, y)`.
    ///
    /// Args:
    ///     stays: Whether what it measures is still there after the drag.
    ///
    /// Returns:
    ///     Whether there is a plot there to measure on.
    fn start_ruler(&mut self, (x, y): (f32, f32), stays: bool, cx: &mut Context<Self>) -> bool {
        let on_plot = self.chart.scale().filter(|s| s.plot().contains((x, y)));
        let Some(scale) = on_plot else {
            return false;
        };
        self.ruler = Some(Measure::Drag {
            from: (scale.time_at(x), scale.price_at(y)),
            click: Some((x, y)),
            stays,
        });
        self.measure((x, y), cx);
        true
    }

    /// Move the held ruler's far end to the pointer.
    ///
    /// Returns:
    ///     Whether a ruler is held.
    pub(super) fn move_ruler(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let to = at(event.position);
        let Some(Measure::Drag { click, .. }) = &mut self.ruler else {
            return false;
        };
        *click = click.filter(|from| (to.0 - from.0).hypot(to.1 - from.1) <= SLOP_PX);
        self.measure(to, cx);
        true
    }

    /// Show the held ruler up to the pixel `(x, y)`.
    fn measure(&mut self, (x, y): (f32, f32), cx: &mut Context<Self>) {
        let (Some(Measure::Drag { from, .. }), Some(scale)) = (self.ruler, self.chart.scale())
        else {
            return;
        };
        self.chart.set_ruler(Some(RulerSpan {
            pane: 0,
            t0_ms: from.0,
            p0: from.1,
            t1_ms: scale.time_at(x),
            p1: scale.price_at(y),
        }));
        cx.notify();
    }

    /// The held ruler was let go. One of the header's button has done its work: what it measured
    /// stays and the button goes off, unless the press went nowhere and there is nothing to read —
    /// then it waits for the next one.
    pub(super) fn leave_ruler(&mut self, cx: &mut Context<Self>) {
        match self.ruler {
            Some(Measure::Drag {
                stays: true,
                click: None,
                ..
            }) => {
                self.ruler = Some(Measure::Done);
                self.armed.update(cx, |armed, cx| armed.disarm(cx));
            }
            Some(Measure::Drag { .. }) => self.drop_ruler(cx),
            Some(Measure::Done) | None => {}
        }
    }

    /// A press takes what was measured off the chart, wherever it falls.
    ///
    /// Returns:
    ///     Whether there was anything: a press on this chart has done its work then, and does not open
    ///     the coin.
    pub(super) fn clear_measured(&mut self, cx: &mut Context<Self>) -> bool {
        let done = self.ruler == Some(Measure::Done);
        if done {
            self.drop_ruler(cx);
        }
        done
    }

    /// Another tool is in the hand, or none: a ruler put down in the middle of its drag measures
    /// nothing.
    pub(super) fn follow_armed(&mut self, tool: Option<Tool>, cx: &mut Context<Self>) {
        if matches!(self.ruler, Some(Measure::Drag { stays: true, .. }))
            && tool != Some(Tool::Ruler)
        {
            self.drop_ruler(cx);
        }
    }

    /// Take the ruler off the chart, held or not.
    pub(super) fn drop_ruler(&mut self, cx: &mut Context<Self>) {
        if self.ruler.take().is_some() {
            self.chart.set_ruler(None);
            cx.notify();
        }
    }

    /// The alert line at the pixel `(x, y)` that a press takes: on the plot, and of a core that is
    /// there to be told where the line went.
    fn line_to_take(&self, (x, y): (f32, f32), cx: &App) -> Option<AlertLine> {
        let scale = self.chart.scale().filter(|s| s.plot().contains((x, y)))?;
        let line = self.alerts.at((x, y), &scale)?;
        (line.figure.can_move_alert() && self.host.can_command(line.core, cx)).then(|| line.clone())
    }

    /// The alert line whose cross is at the pixel.
    fn crossed(&self, at: (f32, f32), cx: &App) -> Option<&AlertLine> {
        let scale = self.chart.scale()?;
        self.alerts.crossed(at, &scale, design::t_caption(cx))
    }

    /// What a press at `position` would do with an alert line. Nothing while a tool is armed: the
    /// press is that tool's then.
    pub(super) fn under(&self, position: Point<Pixels>, cx: &App) -> Hot {
        if self.armed.read(cx).tool().is_some() {
            return Hot::Nothing;
        }
        let at = at(position);
        match self.crossed(at, cx) {
            Some(line) if self.host.can_command(line.core, cx) => {
                Hot::Cross(line.core, line.figure.id)
            }
            Some(_) => Hot::Locked,
            None if self.line_to_take(at, cx).is_some() => Hot::Line,
            None => Hot::Nothing,
        }
    }

    /// Show it by the pointer and by the cross.
    pub(super) fn heat(&mut self, hot: Hot, cx: &mut Context<Self>) {
        let was = std::mem::replace(&mut self.alerts.hot, hot);
        if was == hot {
            return;
        }
        if matches!(was, Hot::Cross(..)) || matches!(hot, Hot::Cross(..)) {
            self.redraw();
        }
        cx.notify();
    }

    /// A left press while a tool is armed. The bell's sets an alert at the price under it, on this
    /// coin; the ruler's starts a measurement there. Where neither can be, beside the plot or, for an
    /// alert, with the core away, the tool goes on waiting.
    ///
    /// Returns:
    ///     Whether one was armed, and the press was its own.
    pub(super) fn press_armed(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let (x, y) = at(position);
        match self.armed.read(cx).tool() {
            None => return false,
            Some(Tool::Ruler) => {
                self.start_ruler((x, y), true, cx);
                return true;
            }
            Some(Tool::Bell) => {}
        }
        let on_plot = self.chart.scale().filter(|s| s.plot().contains((x, y)));
        if let Some((scale, shown)) = on_plot.zip(self.shown.clone())
            && self.host.can_command(shown.core, cx)
        {
            self.act(&shown, &AlertAct::Place(scale.price_at(y)), cx);
        }
        true
    }

    /// Delete the alert line whose cross is under a left press; with its core away nothing happens.
    ///
    /// Returns:
    ///     Whether the press was on a cross, which then neither opens the coin nor takes the line.
    pub(super) fn press_cross(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some(line) = self.crossed(at(position), cx).cloned() else {
            return false;
        };
        if self.host.can_command(line.core, cx)
            && let Some(shown) = self.shown.clone()
        {
            self.act(&shown, &AlertAct::Remove(line), cx);
            self.heat(Hot::Nothing, cx);
        }
        true
    }

    /// Take the alert line under a left press, if there is one. The press itself goes on: let go where
    /// it began, it opens the coin as anywhere on the chart.
    pub(super) fn take_line(&mut self, position: Point<Pixels>, cx: &App) {
        let (x, y) = at(position);
        let taken = self.line_to_take((x, y), cx).zip(self.chart.scale());
        self.alerts.held = taken.map(|(line, scale)| Held {
            line,
            from: (scale.time_at(x), scale.price_at(y)),
            by: (0.0, 0.0),
        });
    }

    /// Bring the held line along to the pointer.
    pub(super) fn drag_line(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y) = at(position);
        let Some((held, scale)) = self.alerts.held.as_mut().zip(self.chart.scale()) else {
            return;
        };
        // A line let go off the plot would be nowhere to be seen. It may have been taken this far
        // beside its stroke, so the hand stops that much before the edge.
        let y = y
            .min(scale.plot().bottom - FIGURE_HIT_PX)
            .max(scale.plot().top + FIGURE_HIT_PX);
        let by = (
            scale.time_at(x) - held.from.0,
            scale.price_at(y) - held.from.1,
        );
        if std::mem::replace(&mut held.by, by) != by {
            self.redraw();
            cx.notify();
        }
    }

    /// The held line was let go: it stays where it is drawn, and its core is told once. With the core
    /// gone meanwhile it goes back: the terminal must not show a price the core knows nothing of.
    pub(super) fn leave_line(&mut self, cx: &mut Context<Self>) {
        let Some((held, shown)) = self.alerts.held.take().zip(self.shown.clone()) else {
            return;
        };
        if held.by != (0.0, 0.0) && self.host.can_command(held.line.core, cx) {
            self.host
                .move_alert(&held.line, &shown.id.market, held.by, cx);
        }
        self.follow_alerts(cx);
        self.redraw();
        cx.notify();
    }

    /// Put the held line back where the store has it.
    ///
    /// Returns:
    ///     Whether one was held, and the cell is to be repainted.
    pub(super) fn drop_line(&mut self) -> bool {
        let held = self.alerts.held.take().is_some();
        if held {
            self.redraw();
        }
        held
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
        if core {
            // What a press here would do has changed; the next move of the pointer asks anew.
            self.heat(Hot::Nothing, cx);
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

    /// Do `act` on the coin it was offered for, and show what came of it. An alert that was set, by
    /// the menu too, is the one an armed bell was waiting for.
    pub(super) fn act(&mut self, on: &Shown, act: &AlertAct, cx: &mut Context<Self>) {
        match act {
            AlertAct::Place(price) | AlertAct::AtLevel(price) => {
                self.host.place_alert(on.core, &on.id.market, *price, cx);
                if self.armed.read(cx).tool() == Some(Tool::Bell) {
                    self.armed.update(cx, |armed, cx| armed.disarm(cx));
                }
            }
            AlertAct::Remove(line) => self.host.remove_alert(line, &on.id.market, cx),
        }
        self.follow_alerts(cx);
    }

    /// What the menu offers for the pixel `(x, y)`, and whether each can be done now: the alert line
    /// under it, if there is one, then an alert at its price, and one at the coin's level unless it
    /// has one. Nothing off the plot, where no price is drawn.
    pub(super) fn alert_acts(&self, (x, y): (f32, f32), cx: &App) -> Vec<(AlertAct, bool)> {
        let on_plot = self.chart.scale().filter(|s| s.plot().contains((x, y)));
        let Some(scale) = on_plot else {
            return Vec::new();
        };
        let atr = self.main().and_then(|line| line.atr);
        let level = self
            .level_price()
            .filter(|price| !self.alerts.stands_at(*price, atr));
        let line = self.alerts.at((x, y), &scale);
        line.map(|line| {
            let ready = self.host.can_command(line.core, cx);
            (AlertAct::Remove(line.clone()), ready)
        })
        .into_iter()
        .chain([(AlertAct::Place(scale.price_at(y)), self.alerts.ready)])
        .chain(level.map(|price| (AlertAct::AtLevel(price), self.alerts.ready)))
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
        self.clear_measured(cx);
        let Some(shown) = self.shown.clone() else {
            return;
        };
        let acts = self.alert_acts(at(event.position), cx);
        if acts.is_empty() {
            return;
        }
        // The card would lie over the menu.
        self.point(None, false, cx);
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
                    AlertAct::AtLevel(price) => (
                        "level-alert-at-level",
                        t!("screener.level.alert_level", price = printed(*price)),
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
