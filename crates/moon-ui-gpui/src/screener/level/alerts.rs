//! The alerts of the market in a cell, as last read from the figure store: how they are drawn, which
//! one is under the pointer, which one the hand holds, and whether one stands at a price already.

use gpui::{App, SharedString};
use moon_chart::figures::resting_stroke;
use moon_chart::mini_chart::Scale;
use moon_core::figures::{FigureKind, Grab, drag_figure};
use moon_core::session::CoreId;

use super::host::{AlertLine, CellHost};
use super::select::MarketId;
use crate::mini_chart::FigureLine;
use crate::panels::chart::FIGURE_HIT_PX;

/// An alert nearer to a level than this, in ATRs, is the alert of that level: closer than any bar
/// tells the two apart.
const SAME_LEVEL_ATR: f64 = 0.1;

/// The same as a share of the price, for a market whose ATR is not known: one price, written twice.
const SAME_PRICE: f64 = 1e-6;

/// An alert line under a held button. The store keeps its line where it is until the release: a core
/// told of every step would be told of prices nobody chose.
pub(super) struct Held {
    pub(super) line: AlertLine,
    /// The time and the price it was taken at.
    pub(super) from: (f64, f64),
    /// How far it has come since, `(ms, price)`.
    pub(super) by: (f64, f64),
}

/// The alerts of one market; the default is a market nothing was read of yet.
#[derive(Default)]
pub(super) struct Alerts {
    /// The store's revision the lines were read at.
    rev: Option<u64>,
    pub(super) lines: Vec<AlertLine>,
    /// Whether the core of the cell can take an alert now.
    pub(super) ready: bool,
    /// The line being dragged.
    pub(super) held: Option<Held>,
    /// The pointer is on a line a press would take.
    pub(super) hot: bool,
}

impl Alerts {
    /// Read again what may have moved. The lines only after the store did.
    ///
    /// Returns:
    ///     `(lines, ready)`: whether other lines are to be drawn, and whether the core came or went.
    pub(super) fn follow(
        &mut self,
        host: &dyn CellHost,
        id: &MarketId,
        core: CoreId,
        cx: &App,
    ) -> (bool, bool) {
        let ready = host.can_command(core, cx);
        let turned = std::mem::replace(&mut self.ready, ready) != ready;
        let rev = host.figures_rev(cx);
        if self.rev.replace(rev) == Some(rev) {
            return (false, turned);
        }
        let lines = host.alert_lines(id, cx);
        let moved = lines != self.lines;
        self.lines = lines;
        (moved, turned)
    }

    /// The lines as the chart draws an armed figure, `caption` at the end of each; the held one where
    /// the hand has it.
    pub(super) fn drawn<'a>(
        &'a self,
        caption: &'a SharedString,
    ) -> impl Iterator<Item = FigureLine> + 'a {
        self.lines.iter().map(|line| {
            let stroke = resting_stroke(&line.figure);
            let mut figure = line.figure.clone();
            let held =
                |held: &&Held| (held.line.core, held.line.figure.id) == (line.core, line.figure.id);
            if let Some(Held { by, .. }) = self.held.as_ref().filter(held) {
                drag_figure(&mut figure, Grab::Body, by.0, by.1);
            }
            figure.color = stroke.color.map(|c| (c * 255.0).round() as u8);
            figure.thickness = stroke.thickness;
            FigureLine {
                figure,
                caption: Some(caption.clone()),
            }
        })
    }

    /// The line under a pointer at `at`, the nearest of several. By place, not by the id
    /// `figures::pick_figure` answers with: these are the lines of several cores, and two of them may
    /// number theirs alike.
    pub(super) fn at(&self, at: (f32, f32), scale: &Scale) -> Option<&AlertLine> {
        self.lines
            .iter()
            .map(|line| (line, line.figure.kind.shape().hit(at, scale)))
            .filter(|(_, away)| *away <= FIGURE_HIT_PX)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(line, _)| line)
    }

    /// The price of the horizontal alert line that stands at the level `price`, where the market's ATR
    /// is `atr`. Near, not equal: a sloped level moves with the clock, and the alert set at it a
    /// minute ago is still its alert.
    pub(super) fn stand_at(&self, price: f64, atr: Option<f64>) -> Option<f64> {
        let near = (atr.unwrap_or_default() * SAME_LEVEL_ATR).max(price.abs() * SAME_PRICE);
        let prices = self
            .lines
            .iter()
            .filter_map(|line| match &line.figure.kind {
                FigureKind::HLine(line) => Some(line.price),
                _ => None,
            });
        prices
            .filter(|at| (at - price).abs() <= near)
            .min_by(|a, b| (a - price).abs().total_cmp(&(b - price).abs()))
    }
}

#[cfg(test)]
mod tests;
