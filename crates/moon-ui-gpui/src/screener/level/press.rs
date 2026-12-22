//! A press on a cell: a click opens the coin, a drag moves its chart, or the alert line it began on.

use moon_chart::mini_chart::Viewport;

/// Pixels the pointer may wander before a press is a drag.
pub(super) const SLOP_PX: f32 = 4.0;

/// A held button, from the press to the release.
///
/// It keeps what was UNDER the pointer when it went down — the coin and the view — not where: a
/// ranking that lands meanwhile may put another coin into the cell, and the release must not open a
/// coin the trader never pressed.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Press<T> {
    pressed: T,
    at: (f32, f32),
    view: Viewport,
    /// Width of one bar slot in pixels, `None` over a chart that is not drawn.
    slot_px: Option<f32>,
    dragged: bool,
}

impl<T: PartialEq> Press<T> {
    pub(super) fn new(pressed: T, at: (f32, f32), view: Viewport, slot_px: Option<f32>) -> Self {
        Self {
            pressed,
            at,
            view,
            slot_px: slot_px.filter(|px| *px > 0.0),
            dragged: false,
        }
    }

    /// The view the pointer at `to` drags the chart to, over a series `len` slots long; `None` while
    /// it is still a click, and when the cell now shows something else than what was pressed.
    pub(super) fn drag(&mut self, shown: &T, to: (f32, f32), len: f64) -> Option<Viewport> {
        let (dx, dy) = (to.0 - self.at.0, to.1 - self.at.1);
        self.dragged |= dx.hypot(dy) > SLOP_PX;
        if !self.dragged || *shown != self.pressed {
            return None;
        }
        // From the view the press began on, so a step lost at an edge comes back with the pointer.
        Some(self.view.pan(f64::from(dx / self.slot_px?), len))
    }

    /// What a release here opens: the thing pressed, unless the press became a drag.
    pub(super) fn release(self) -> Option<T> {
        (!self.dragged).then_some(self.pressed)
    }
}

#[cfg(test)]
mod tests;
