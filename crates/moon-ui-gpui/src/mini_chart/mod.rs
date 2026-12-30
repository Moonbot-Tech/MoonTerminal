//! A small candle chart for a cell of a grid, a preview beside a table or a dialog.
//!
//! What it draws is computed in `moon_chart::mini_chart`; this module turns it into a picture on a
//! plain gpui `canvas` — candles, turnover, zones, figure lines with captions, price and time
//! axes — with no GPU surface, pane or input of the main chart's engine behind it.
//!
//! # Keeping one in a cell
//!
//! [`MiniChart`] is the thing a cell keeps: one per chart, in the cell's own state, for as long as
//! the cell lives. It holds what the chart shows ([`MiniChartSpec`]) and the picture last built from
//! it. The cell hands [`MiniChart::element`] to its layout on every render; the picture is built on
//! the first paint and painted again as it is until something it depends on moves:
//!
//! - [`MiniChart::edit`] — new bars, a zoom, a pan, other figures, another [`ChartTheme`];
//! - the element's bounds, the theme's caption size, the palette, and with axes on the display zone
//!   — the chart notices these itself. The window's content zoom is not among them: gpui applies it
//!   to the painted primitives.
//!
//! The percent ruler ([`MiniChart::set_ruler`]) is not among them: it is painted over the kept
//! picture, so dragging it builds nothing.
//!
//! So a repaint of the window costs a chart its paint calls and no geometry. After an `edit` the
//! owner notifies its own view, as for any other state it changed. What the time axis takes from
//! the clock — which marks are past, which carry a date — is read when the picture is built, so it
//! follows the newest bar's edits rather than a timer.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::*;
use moon_chart::figures::FigureBand;
use moon_chart::mini_chart::{Scale, Viewport};
use moon_core::config::ChartTheme;
use moon_core::figures::Figure;
use moon_core::market::ChartCandle;

use crate::chartdx::RulerSpan;

mod cross;
mod lines;
mod picture;
mod ruler;

pub(crate) use cross::{Cross, cross_box};
pub(crate) use lines::{dash_pattern, draws, stroke_dashed};

use picture::{Picture, PictureKey};
use ruler::Ruler;

/// A figure and what is written at its right end.
#[derive(Debug, Clone)]
pub(crate) struct FigureLine {
    /// Only the tools the auto figures are drawn with are painted: a level, a horizontal ray, a
    /// segment and a ray.
    pub figure: Figure,
    pub caption: Option<SharedString>,
    /// Keep provenance through picture reuse, including a capture after an ordinary paint.
    pub private_caption: bool,
    /// The cross that deletes the line, on lines that can be deleted here ([`cross_box`]).
    pub cross: Option<Cross>,
}

/// Everything one mini chart shows. The default is an empty chart: it paints nothing.
#[derive(Debug, Clone, Default)]
pub(crate) struct MiniChartSpec {
    /// Bars of one timeframe, ascending; a `NaN` open or close marks a bar that has only a range.
    pub bars: Arc<[ChartCandle]>,
    pub tf_ms: i64,
    pub view: Viewport,
    pub theme: ChartTheme,
    /// Drawn in order; a caption that would cover an earlier one is left out, or, on a line with a
    /// cross, written under the line while there is room.
    pub lines: Vec<FigureLine>,
    /// Zones, under the lines and over the candles.
    pub bands: Vec<FigureBand>,
    /// Prices the vertical range takes in when they lie within `keep_reach` times the visible bars'
    /// own range outside it (`moon_chart::mini_chart::price_range`).
    pub keep_prices: Vec<f64>,
    pub keep_reach: f64,
    /// Turnover bars in the lower part of the plot.
    pub volume: bool,
    /// Prices along the right edge and times along the bottom.
    pub axes: bool,
    /// The market's price step, for the decimals of the price axis.
    pub price_tick: Option<f64>,
}

/// One chart and its last picture; a cheap handle, clones share both (see the module doc).
#[derive(Clone, Default)]
pub(crate) struct MiniChart(Rc<RefCell<Inner>>);

#[derive(Default)]
struct Inner {
    spec: MiniChartSpec,
    /// The picture of `spec` and what else it was built for. `None` after an edit.
    picture: Option<(PictureKey, Rc<Picture>)>,
    /// See [`MiniChart::scale`].
    scale: Option<Scale>,
    /// The ruler held over the chart.
    ruler: Option<Ruler>,
}

impl MiniChart {
    /// Change what the chart shows; the next paint builds a new picture.
    pub(crate) fn edit(&self, f: impl FnOnce(&mut MiniChartSpec)) {
        let mut inner = self.0.borrow_mut();
        f(&mut inner.spec);
        inner.picture = None;
    }

    /// The mapping of the picture on screen, for turning a pointer into an instant and a price;
    /// `None` before the first paint and for a chart with nothing on it. An edit keeps it until the
    /// next paint: until then the pointer is still over the old picture.
    pub(crate) fn scale(&self) -> Option<Scale> {
        self.0.borrow().scale
    }

    /// Show, move or drop the percent ruler; its text is written once per change.
    pub(crate) fn set_ruler(&self, span: Option<RulerSpan>) {
        self.0.borrow_mut().ruler = span.map(Ruler::new);
    }

    /// The chart as an element of the size its caller gives it.
    pub(crate) fn element(&self) -> impl IntoElement + Styled + use<> {
        let (chart, over) = (self.clone(), self.clone());
        canvas(
            move |bounds, window, cx| chart.picture(bounds, window, cx),
            move |_, picture, window, cx| {
                picture.paint(window, cx);
                over.paint_ruler(window, cx);
            },
        )
    }

    /// Paint the held ruler over the picture just painted, on that picture's scale.
    fn paint_ruler(&self, window: &mut Window, cx: &mut App) {
        let inner = self.0.borrow();
        if let Some((ruler, scale)) = inner.ruler.as_ref().zip(inner.scale.as_ref()) {
            ruler.paint(scale, &inner.spec.theme, window, cx);
        }
    }

    /// The picture for `bounds`: the kept one while nothing it depends on moved.
    fn picture(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) -> Rc<Picture> {
        let mut inner = self.0.borrow_mut();
        let key = PictureKey::now(bounds, inner.spec.axes, cx);
        if let Some((kept, picture)) = &inner.picture
            && *kept == key
        {
            return picture.clone();
        }
        crate::diag::bump(&crate::diag::MINI_CHART_PICTURE);
        let picture = Rc::new(Picture::build(&inner.spec, &key, window));
        inner.scale = picture.scale();
        inner.picture = Some((key, picture.clone()));
        picture
    }
}
