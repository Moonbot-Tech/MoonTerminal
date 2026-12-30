//! The alerts of the market in a cell, as last read from the figure store: how they are drawn, which
//! one is under the pointer or its cross is, which one the hand holds, and whether one stands at a
//! price already.

use gpui::{App, Pixels, SharedString};
use moon_chart::axes::format_price;
use moon_chart::figures::resting_stroke;
use moon_chart::mini_chart::Scale;
use moon_core::figures::{FigureKind, Grab, drag_figure};
use moon_core::session::CoreId;

use super::host::{AlertLine, CellHost};
use super::select::MarketId;
use crate::mini_chart::{Cross, FigureLine, cross_box};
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

/// How far beside its box a press still takes a cross, in pixels.
const CROSS_REACH_PX: f32 = 2.0;

/// What a press would do with the alert line under the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Hot {
    /// There is none.
    #[default]
    Nothing,
    /// Take it along.
    Line,
    /// Delete it, by its cross: the line of this core with this number.
    Cross(CoreId, u64),
    /// Nothing, though it is on a cross: the core that holds the alert is away.
    Locked,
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
    pub(super) hot: Hot,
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

    /// The lines as the chart draws an armed figure, each with its cross, and with `caption` and its
    /// price at the end, in steps of `tick`; the held one where the hand has it.
    pub(super) fn drawn<'a>(
        &'a self,
        caption: &'a str,
        tick: Option<f64>,
    ) -> impl Iterator<Item = FigureLine> + 'a {
        self.lines.iter().map(move |line| {
            let stroke = resting_stroke(&line.figure);
            let mut figure = line.figure.clone();
            let held =
                |held: &&Held| (held.line.core, held.line.figure.id) == (line.core, line.figure.id);
            if let Some(Held { by, .. }) = self.held.as_ref().filter(held) {
                drag_figure(&mut figure, Grab::Body, by.0, by.1);
            }
            figure.color = stroke.color.map(|c| (c * 255.0).round() as u8);
            figure.thickness = stroke.thickness;
            let mark = if figure.alert_at_drawing() { "" } else { "? " };
            let caption: SharedString = match &figure.kind {
                FigureKind::HLine(at) => {
                    format!("{mark}{caption} {}", format_price(at.price, tick))
                }
                // A sloped line has no one price.
                _ => format!("{mark}{caption}"),
            }
            .into();
            let hot = self.hot == Hot::Cross(line.core, line.figure.id);
            FigureLine {
                figure,
                caption: Some(caption),
                private_caption: false,
                cross: Some(if hot { Cross::Hot } else { Cross::Resting }),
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

    /// The line whose cross is at the pixel `at`, the nearest of several; captions are `font_size`.
    pub(super) fn crossed(
        &self,
        at: (f32, f32),
        scale: &Scale,
        font_size: Pixels,
    ) -> Option<&AlertLine> {
        let away = |line: &AlertLine| {
            let place = cross_box(&line.figure.kind, scale, font_size)?;
            let reach = place.width() / 2.0 + CROSS_REACH_PX;
            let dx = (at.0 - (place.left + place.right) / 2.0).abs();
            let dy = (at.1 - (place.top + place.bottom) / 2.0).abs();
            (dx <= reach && dy <= reach).then_some(dy)
        };
        self.lines
            .iter()
            .filter_map(|line| Some((line, away(line)?)))
            // The last of equals: its cross is painted over the others.
            .max_by(|a, b| b.1.total_cmp(&a.1))
            .map(|(line, _)| line)
    }

    /// Whether a horizontal alert line stands at the level `price`, where the market's ATR is `atr`.
    /// Near, not equal: a sloped level moves with the clock, and the alert set at it a minute ago is
    /// still its alert.
    pub(super) fn stands_at(&self, price: f64, atr: Option<f64>) -> bool {
        let near = (atr.unwrap_or_default() * SAME_LEVEL_ATR).max(price.abs() * SAME_PRICE);
        self.lines.iter().any(|line| match &line.figure.kind {
            FigureKind::HLine(at) => (at.price - price).abs() <= near,
            _ => false,
        })
    }
}

#[cfg(test)]
mod tests;
