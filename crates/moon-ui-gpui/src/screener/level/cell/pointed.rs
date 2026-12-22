//! Pointing at a line of a cell with Ctrl (Command on macOS) held: its caption, and the main chart's
//! card about it. A bare pointer asks for neither, so crossing the lines repaints nothing.

use gpui::*;
use moon_ui::MoonPalette;

use super::{LevelCell, at};
use crate::design;
use crate::panels::chart::line_card::{CARD_EDGE_INSET, CARD_GAP, CARD_W, line_card};
use crate::screener::level::lines::{card_line, line_at, title};

impl LevelCell {
    /// The pointer rests at `to`, `None` when it is not over the chart or does something else there;
    /// `held` is the modifier. A repaint only when it points at another line than before.
    pub(super) fn point(&mut self, to: Option<Point<Pixels>>, held: bool, cx: &mut Context<Self>) {
        self.pointer = to;
        let line = to.filter(|_| held).and_then(|to| self.line_under(to));
        if std::mem::replace(&mut self.pointed, line) != line {
            self.redraw();
            cx.notify();
        }
    }

    /// The modifier was pressed or let go: a resting pointer reaches the line under it, or leaves it.
    pub(in crate::screener::level) fn modifier(&mut self, held: bool, cx: &mut Context<Self>) {
        self.point(self.pointer, held, cx);
    }

    /// Whether the line pointed at is still under the pointer and the modifier still `held`, asked by
    /// every render as on the main chart: the lines move under a resting pointer, and a page without
    /// the keyboard never hears the modifier let go. No notify: the render that asks draws the answer.
    pub(super) fn revalidate(&mut self, held: bool) {
        if self.pointed.is_none() {
            return;
        }
        let line = self
            .pointer
            .filter(|_| held)
            .and_then(|to| self.line_under(to));
        if line != self.pointed {
            self.pointed = line;
            self.redraw();
        }
    }

    /// The line drawn under the pointer, by its place in the lines last read.
    pub(super) fn line_under(&self, position: Point<Pixels>) -> Option<usize> {
        let at = at(position);
        let scale = self.chart.scale().filter(|s| s.plot().contains(at))?;
        let now_ms = moon_core::util::time::now_unix_ms_i64() as f64;
        line_at(
            &self.loaded.lines,
            &self.style.figures,
            self.rows.event,
            at,
            &scale,
            now_ms,
        )
    }

    /// The card of the line pointed at, over whatever is beside the cell: a cell can be smaller than
    /// the card. It opens towards the middle of the window, so it never lies on the pointer.
    pub(super) fn card(
        &self,
        window: &Window,
        p: MoonPalette,
        cx: &App,
    ) -> Option<impl IntoElement> {
        let line = self.loaded.lines.get(self.pointed?)?;
        let title = title(line, &self.style.figures)?;
        let pointer = self.pointer?;
        let now_ms = moon_core::util::time::now_unix_ms_i64() as f64;
        let gap = design::ui_px(cx, CARD_GAP);
        let size = window.viewport_size();
        let (left, up) = (pointer.x > size.width / 2.0, pointer.y > size.height / 2.0);
        let anchor = match (left, up) {
            (false, false) => Anchor::TopLeft,
            (true, false) => Anchor::TopRight,
            (false, true) => Anchor::BottomLeft,
            (true, true) => Anchor::BottomRight,
        };
        let away = |back: bool| if back { -gap } else { gap };
        Some(deferred(
            anchored()
                .position(pointer)
                .anchor(anchor)
                .offset(point(away(left), away(up)))
                .snap_to_window_with_margin(design::ui_px(cx, CARD_EDGE_INSET))
                .child(
                    div()
                        .w(design::ui_px(cx, CARD_W))
                        .shadow_md()
                        .child(line_card(&card_line(line, &title), now_ms, p, cx)),
                ),
        ))
    }
}

#[cfg(test)]
mod tests;
