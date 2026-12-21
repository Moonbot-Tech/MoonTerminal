//! The dashed horizontal level at the current price (#1497): what it draws and when it must be
//! re-uploaded, decided once here for every GPU backend.
//!
//! The level is ONE full-width [`LineInstance`] drawn by the order-line pipeline every backend
//! already has (`hline_vertex` / `hline_fragment`), from a one-slot buffer of its own beside the
//! trade clusters, over the base blit. The order geometry is never rebuilt for it.
//!
//! The shader places the line from its PRICE on every frame, snapping it to a pixel row, so the
//! instance only has to change when the row it lands on would change. [`level_update`] answers
//! exactly that: a new trade inside the same row, or a mouse move, uploads nothing and asks for
//! no present. A pan or a zoom is re-checked against the new scale, because a price the old scale
//! put on the right row can land a row away under the new one.

use crate::layers::LineInstance;

#[cfg(test)]
mod tests;

/// Pattern id of the level's stroke in the shaders' `pattern_on` (0 solid, 1 dash, …): dashed, so
/// it is not read as an order line.
pub const LEVEL_STYLE_DASHED: f32 = 1.0;

/// Stroke of the level in LOGICAL px: a reading aid across the whole plot, thinner than the
/// price paths and the order lines it sits under.
pub const LEVEL_THICKNESS_LOGICAL_PX: f32 = 1.0;

/// How a price maps to a pixel row in the pass the level is drawn in, in PHYSICAL px — the
/// numbers of the pane's chart view uniform.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PriceRows {
    /// Top edge of the plot.
    pub top: f32,
    /// Bottom edge of the plot: `bounds.y + bounds.h`, the shader's `base`.
    pub bottom: f32,
    /// Price at the bottom edge.
    pub view_price0: f32,
    /// Pixels per unit of price.
    pub price_to_px: f32,
}

impl PriceRows {
    /// Invert the plotted price axis in device pixels before snapping to a market tick.
    pub fn price_at(&self, y: f32) -> f64 {
        f64::from(self.view_price0) + f64::from(self.bottom - y) / f64::from(self.price_to_px)
    }

    /// The row the order-line shader snaps `price` to: `round(base - (price - p0) * k)`, the same
    /// expression in the same `f32`, so this and the GPU agree on which row a price lands on.
    ///
    /// Clamped to just outside the plot (by `margin`, the stroke), so a price moving above or
    /// below the visible range reports one row and uploads nothing while it cannot be seen. A
    /// view that is not set up yet (a non-finite result) reports the row above the plot.
    ///
    /// Args:
    ///     price: The price to place.
    ///     margin: How far outside the plot a row still counts as its own, physical px.
    ///
    /// Returns:
    ///     The row, a whole number of physical px.
    pub fn row(&self, price: f32, margin: f32) -> f32 {
        let lo = self.top - margin;
        let hi = self.bottom + margin;
        let row = (self.bottom - (price - self.view_price0) * self.price_to_px).round();
        if row.is_finite() {
            row.clamp(lo.min(hi), hi.max(lo))
        } else {
            lo
        }
    }
}

/// The level the pane should draw now.
///
/// Args:
///     enabled: The tab's «current price level» switch, already gated by the caller on a live
///         chart with a plot (a frozen replay has no current price, a book-only pane no plot).
///     price: The pane's current price — the last trade, else the book mid.
///     color: The theme's price-line colour with its alpha, `[r, g, b, a]` in `0..=1` — the sRGB
///         channel values themselves, which the line shaders write without conversion.
///     ppp: Physical pixels per logical pixel.
///
/// Returns:
///     The instance to draw, or `None` when the switch is off or there is no usable price.
pub fn wanted_level(
    enabled: bool,
    price: Option<f32>,
    color: [f32; 4],
    ppp: f32,
) -> Option<LineInstance> {
    let price = price.filter(|p| enabled && p.is_finite() && *p > 0.0)?;
    let ppp = if ppp.is_finite() && ppp > 0.0 {
        ppp
    } else {
        1.0
    };
    Some(LineInstance {
        price,
        color,
        style: LEVEL_STYLE_DASHED,
        thickness: (LEVEL_THICKNESS_LOGICAL_PX * ppp).round().max(1.0),
    })
}

/// Whether the drawn level must be replaced, and by what.
///
/// Args:
///     drawn: The instance the pane uploaded last, `None` when it draws no level.
///     wanted: [`wanted_level`] now.
///     rows: The pane's current price-to-row mapping.
///
/// Returns:
///     `None` when the pixels would not change — nothing to upload and nothing to present;
///     `Some(next)` when the level appears, goes, changes colour or stroke, or its row moves.
pub fn level_update(
    drawn: Option<&LineInstance>,
    wanted: Option<LineInstance>,
    rows: PriceRows,
) -> Option<Option<LineInstance>> {
    match (drawn, wanted) {
        (None, None) => None,
        (Some(_), None) | (None, Some(_)) => Some(wanted),
        (Some(d), Some(w)) => {
            let restyled = d.color != w.color || d.style != w.style || d.thickness != w.thickness;
            let moved = rows.row(d.price, w.thickness) != rows.row(w.price, w.thickness);
            (restyled || moved).then_some(Some(w))
        }
    }
}
