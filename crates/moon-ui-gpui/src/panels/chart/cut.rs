//! The cut tool's gesture on the chart panel: with the tool in hand a left drag over the plot marks
//! a stretch of time, and its release asks what is to become of it ([`card`]).
//!
//! The whole left press over the plot is the tool's while it is in hand, whatever modifiers ride
//! with it: a mark begins and ends wherever the piece does, order lines included, and a press that
//! grabbed one of those instead would move a live order. Everywhere else, the order book first of
//! all, a press does what it always does; the wheel and the right button go on moving the chart.
//!
//! The mark is kept in the chart's own time, taken off the very map its trades are drawn by, and
//! drawn by the engine (`chartdx/cut_band.rs`) without a repaint of the view tree.

mod card;
pub(crate) mod file;

use gpui::{App, Context, Window};
use moon_core::figures::Proj as _;
use moon_core::session::CoreId;

use super::ChartPanel;
use crate::chartdx::CutBand;

/// A press that moved less than this was a click, logical pixels.
const CLICK_SLOP: f32 = 3.0;

/// A mark whose far end the left button holds.
#[derive(Clone, Debug)]
pub(super) struct CutHold {
    pane: usize,
    core: CoreId,
    market: String,
    /// Where the press fixed it, Unix ms, and at which pixel.
    from_ms: f64,
    from_x: f32,
    /// Where the pointer is, Unix ms.
    to_ms: f64,
    moved: bool,
}

impl CutHold {
    /// The marked time, its first moment and its last, no later than `now_ms`: right of the live
    /// edge a chart shows time that has not come. `None` where nothing of it has passed.
    fn span(&self, now_ms: i64) -> Option<(i64, i64)> {
        let (from, to) = (self.from_ms.min(self.to_ms), self.from_ms.max(self.to_ms));
        let (from, to) = (from.round() as i64, (to.round() as i64).min(now_ms));
        (from < to).then_some((from, to))
    }
}

impl ChartPanel {
    /// Whether the tool is in hand and works on this chart. Not on a window that shows a closed
    /// trade: its tape is that trade's and is cut on the Backtest page.
    pub(super) fn cut_in_hand(&self, cx: &App) -> bool {
        !self.historical && self.backend.read(cx).cut_armed()
    }

    /// Begin a mark when the tool is in hand and the press lands on a pane's plot.
    ///
    /// Returns:
    ///     Whether the press was the tool's.
    pub(super) fn try_start_cut(&mut self, pos: (f32, f32), cx: &App) -> bool {
        if !self.cut_in_hand(cx) {
            return false;
        }
        let Some(pane) = self.chart_gesture_pane_at(pos) else {
            return false;
        };
        let (Some(map), Some((core, market))) = (self.pane_map(pane), self.fig_pane_key(pane))
        else {
            return false;
        };
        if !map.plot.contains(pos) {
            return false;
        }
        let at_ms = map.time_at_x(pos.0);
        self.cut = Some(CutHold {
            pane,
            core,
            market,
            from_ms: at_ms,
            from_x: pos.0,
            to_ms: at_ms,
            moved: false,
        });
        true
    }

    /// Move the mark's far end to the pointer, along the plot it was begun on.
    pub(super) fn update_cut(&mut self, pos: (f32, f32)) {
        let slop = CLICK_SLOP * self.last_ppp.max(1.0);
        let Some(map) = self.cut.as_ref().and_then(|hold| self.pane_map(hold.pane)) else {
            return;
        };
        let Some(hold) = &mut self.cut else {
            return;
        };
        hold.moved |= (pos.0 - hold.from_x).abs() >= slop;
        if !hold.moved {
            return;
        }
        let edge = map.plot.x + map.plot.w;
        hold.to_ms = map.time_at_x(pos.0.clamp(map.plot.x, edge));
        let band = CutBand {
            core: hold.core,
            market: hold.market.clone(),
            from_ms: hold.from_ms.min(hold.to_ms),
            to_ms: hold.from_ms.max(hold.to_ms),
        };
        self.chart.set_cut_band(Some(band));
    }

    /// The button is up: ask about what is marked. A click marks nothing and leaves the tool in
    /// hand; a mark puts it down, for the next press is most likely about the chart again.
    ///
    /// Returns:
    ///     Whether the release was the tool's.
    pub(super) fn finish_cut(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(hold) = self.cut.take() else {
            return false;
        };
        let now_ms = moon_core::util::now_unix_ms_i64();
        let Some(span) = hold.span(now_ms).filter(|_| hold.moved) else {
            self.chart.set_cut_band(None);
            return true;
        };
        self.backend.update(cx, |backend, cx| {
            backend.end_tool_modes();
            cx.notify();
        });
        let card = card::open(&self.backend, (hold.core, hold.market), span, window, cx);
        // Whichever way the question is closed, its band goes with it.
        cx.observe_release(&card, |panel, _, _| {
            panel.chart.set_cut_band(None);
        })
        .detach();
        true
    }

    /// Forget a mark that is being made: the tool was put down, or the chart was hidden.
    pub(super) fn drop_cut(&mut self) {
        if self.cut.take().is_some() {
            self.chart.set_cut_band(None);
        }
    }

    /// Whether the left button currently holds a mark.
    pub(super) fn cut_held(&self) -> bool {
        self.cut.is_some()
    }
}

#[cfg(test)]
mod tests;
