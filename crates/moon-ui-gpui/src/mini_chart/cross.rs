//! The cross at the right end of a line that can be deleted from the chart. Where it stands is asked
//! by the paint and by the press alike, so a press takes the cross that is seen.

use gpui::Pixels;
use moon_chart::mini_chart::{PlotRect, Scale};
use moon_core::figures::FigureKind;

use super::lines::{clip, figure_ends};

/// Side of the box as a share of the caption's font size.
const SIDE: f32 = 1.5;

/// Pixels between the box and the end of its line.
const GAP: f32 = 2.0;

/// How the cross of a line is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cross {
    /// In the colour of its line.
    Resting,
    /// Under the pointer: a press deletes the line.
    Hot,
}

/// The box of the cross on a line of this `kind`, over the line's right end and whole inside the
/// plot; `None` for a line that is not on it.
///
/// Args:
///     font_size: The size the chart's captions are written in.
pub(crate) fn cross_box(kind: &FigureKind, scale: &Scale, font_size: Pixels) -> Option<PlotRect> {
    let plot = scale.plot();
    let at = |(t, price): (f64, f64)| (scale.x(t), scale.y(price));
    let (a, b) = figure_ends(kind, scale.window())?;
    let (a, b) = clip(at(a), at(b), plot, 0.0)?;
    let end = if b.0 >= a.0 { b } else { a };
    let side = f32::from(font_size) * SIDE;
    // Not `clamp`: a plot may be smaller than the box.
    let left = (end.0 - side - GAP).max(plot.left);
    let top = (end.1 - side / 2.0).min(plot.bottom - side).max(plot.top);
    Some(PlotRect {
        left,
        top,
        right: left + side,
        bottom: top + side,
    })
}

#[cfg(test)]
mod tests;
