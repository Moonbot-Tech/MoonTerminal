//! The percent ruler over a mini chart: the main chart's own measurement (`chartdx::ruler`) — its
//! wording, tints and side of the pointer — painted with gpui primitives.

use gpui::*;
use moon_chart::mini_chart::Scale;
use moon_core::config::ChartTheme;

use super::picture::{CAPTION_LINE, Captions};
use crate::chartdx::ruler::{BORDER_ALPHA, FILL_ALPHA, band_between, move_text, text_corner};
use crate::chartdx::{READOUT_PAD_X, READOUT_PAD_Y, RulerSpan};
use crate::design::{self, moon, moon_alpha};

/// A held ruler: what it measures and the text about it.
pub(super) struct Ruler {
    span: RulerSpan,
    text: SharedString,
}

impl Ruler {
    pub(super) fn new(span: RulerSpan) -> Self {
        Self {
            span,
            text: move_text(span).into(),
        }
    }

    /// Paint the measured band and its text over the picture `scale` belongs to.
    pub(super) fn paint(
        &self,
        scale: &Scale,
        theme: &ChartTheme,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (span, plot) = (&self.span, scale.plot());
        let start = (scale.x(span.t0_ms), scale.y(span.p0));
        let end = (scale.x(span.t1_ms), scale.y(span.p1));
        // The order book's buy and sell colours, and the labels' own, as on the main chart.
        let (hue, ink) = match span.up() {
            true => (theme.book_bid, theme.label_positive),
            false => (theme.book_ask, theme.label_negative),
        };
        let area = [plot.left, plot.top, plot.width(), plot.height()];
        if let Some(band) = band_between(start, end, area) {
            let hue = design::rgb_to_u32(hue);
            let (fill, edge) = (moon_alpha(hue, FILL_ALPHA), moon_alpha(hue, BORDER_ALPHA));
            window.paint_quad(framed(band, fill, edge, 1.0));
        }
        let size = design::t_caption(cx);
        let ink = moon(design::rgb_to_u32(ink));
        let line = Captions { window, size }.shape(self.text.clone(), ink);
        let (w, h) = (f32::from(line.width()), f32::from(size) * CAPTION_LINE);
        let edges = [plot.left, plot.top, plot.right, plot.bottom];
        let (x, y) = text_corner(span, end, (w, h), edges);
        let ground = design::rgb_to_u32(theme.bg);
        window.paint_quad(framed(
            [
                x - READOUT_PAD_X,
                y - READOUT_PAD_Y,
                w + 2.0 * READOUT_PAD_X,
                h + 2.0 * READOUT_PAD_Y,
            ],
            moon_alpha(ground, theme.readout_bg_alpha),
            moon_alpha(ground, theme.readout_border_alpha),
            theme.readout_border_px,
        ));
        let origin = point(px(x), px(y));
        if let Err(error) = line.paint(origin, px(h), TextAlign::Left, None, window, cx) {
            log::debug!("mini chart: the ruler's text was not painted: {error}");
        }
    }
}

/// `[x, y, w, h]` filled and edged.
fn framed([x, y, w, h]: [f32; 4], fill: Hsla, edge: Hsla, edge_px: f32) -> PaintQuad {
    let bounds = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
    quad(
        bounds,
        px(0.0),
        fill,
        px(edge_px),
        edge,
        BorderStyle::default(),
    )
}
