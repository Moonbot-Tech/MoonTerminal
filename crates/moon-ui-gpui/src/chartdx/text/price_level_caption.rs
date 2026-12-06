//! The current-price level's caption: the price the dashed level marks, printed at the home the
//! tab chose (`ChartGraphicsCfg::price_level_label`).
//!
//! The text is formatted on the sync (`data_state::market`, `PaneRender::price_level_caption`);
//! this module only decides where it goes and draws it, on the row of the dash the layers
//! actually hold (`PaneRender::price_level`), so caption and dash never sit a row apart.

use super::*;
use moon_core::config::PriceLevelLabel;

/// Where the level is and what surrounds it this frame, in logical pixels.
#[derive(Debug, Clone, Copy)]
pub(super) struct LevelCaptionFrame {
    /// The dash's row.
    pub row: f32,
    /// The plot's left edge.
    pub plot_left: f32,
    /// The plot's top edge.
    pub plot_top: f32,
    /// The plot's bottom edge.
    pub plot_bottom: f32,
    /// The order book's left edge — or the control zone's when the book is hidden: the edge the
    /// crosshair's figures and the order-line captions align to.
    pub zone_left: f32,
    /// The pane's left edge.
    pub pane_left: f32,
    /// The pane's right edge.
    pub pane_right: f32,
    /// `Some(on_right)` while the tab shows its price axis, `None` when it hides it.
    pub axis: Option<bool>,
    /// Distance from the dash to a caption printed above it, so the plate does not cover it.
    pub gap: f32,
}

/// The point a caption is anchored at and its alignment, as the label draw helpers take them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct CaptionAnchor {
    /// Anchor X.
    pub x: f32,
    /// Anchor Y.
    pub y: f32,
    /// Horizontal alignment: 0 left edge, 1 right edge.
    pub ax: f32,
    /// Vertical alignment: 0 top, 0.5 centre, 1 bottom.
    pub ay: f32,
}

/// Where the caption prints this frame, or `None` when it prints nowhere.
///
/// Nowhere when the tab chose no caption, when the level's price lies outside the visible range
/// (the dash is not on screen then, and a caption pinned to an edge would claim a price the
/// reader cannot see), and for the axis home while the tab hides its axis. The homes against the book, in it
/// and at the plot's left edge sit ABOVE the dash, which stays readable under them; the axis
/// plate is centred on the dash, as the crosshair's own price plate is on its line.
///
/// Args:
///     spot: The tab's chosen home.
///     frame: The level's row and the edges around it.
///     text_w: The caption's measured width; only the left axis needs it.
pub(super) fn caption_anchor(
    spot: PriceLevelLabel,
    frame: &LevelCaptionFrame,
    text_w: f32,
) -> Option<CaptionAnchor> {
    if !(frame.plot_top..=frame.plot_bottom).contains(&frame.row) {
        return None;
    }
    let above = frame.row - frame.gap;
    Some(match spot {
        PriceLevelLabel::None => return None,
        PriceLevelLabel::Right => CaptionAnchor {
            x: frame.zone_left - READOUT_PAD_X,
            y: above,
            ax: 1.0,
            ay: 1.0,
        },
        PriceLevelLabel::Book => CaptionAnchor {
            x: frame.zone_left + READOUT_PAD_X,
            y: above,
            ax: 0.0,
            ay: 1.0,
        },
        PriceLevelLabel::Left => CaptionAnchor {
            x: frame.plot_left + READOUT_PAD_X + READOUT_INSET,
            y: above,
            ax: 0.0,
            ay: 1.0,
        },
        PriceLevelLabel::Axis => CaptionAnchor {
            x: axis_readout_x(
                frame.axis?,
                frame.pane_left,
                frame.pane_right,
                frame.plot_left,
                text_w,
            ),
            y: frame.row,
            ax: 1.0,
            ay: 0.5,
        },
    })
}

impl RenderState {
    /// Draw one pane's level caption, if it has one this frame.
    ///
    /// The caption prints in the price line's ink on the dense plate the crosshair's values get:
    /// it sits over candles, and over the order book in the book home. The stored text is taken
    /// and put back rather than cloned, so a frame costs no allocation.
    ///
    /// Args:
    ///     ctx: Text context of the current pass.
    ///     idx: Pane index; supplies the caption and its home.
    ///     frame: The level's row and the edges around it.
    ///     placed: The pane's label layout for this frame, extended with the caption's plate.
    ///
    /// Returns:
    ///     The vertical span the caption covers on the price axis, so the axis' own price labels
    ///     under it are skipped; `None` for every other home and when nothing was drawn.
    ///
    /// Errors:
    ///     Propagates a failed text draw.
    pub(super) fn draw_price_level_caption(
        &mut self,
        ctx: &mut GpuCanvasTextContext<'_>,
        idx: usize,
        frame: &LevelCaptionFrame,
        placed: &mut Vec<PlacedLabel>,
    ) -> anyhow::Result<Option<(f32, f32)>> {
        let Some((spot, text)) = self.panes[idx].price_level_caption.take() else {
            return Ok(None);
        };
        let drawn = self.draw_level_caption_text(ctx, spot, &text, frame, placed);
        self.panes[idx].price_level_caption = Some((spot, text));
        drawn
    }

    /// Place and draw a caption whose text the caller holds; see [`Self::draw_price_level_caption`].
    fn draw_level_caption_text(
        &mut self,
        ctx: &mut GpuCanvasTextContext<'_>,
        spot: PriceLevelLabel,
        text: &str,
        frame: &LevelCaptionFrame,
        placed: &mut Vec<PlacedLabel>,
    ) -> anyhow::Result<Option<(f32, f32)>> {
        let text_w = match spot {
            PriceLevelLabel::Axis => self.measure_label_text(ctx, text).width.as_f32(),
            _ => 0.0,
        };
        let Some(at) = caption_anchor(spot, frame, text_w) else {
            return Ok(None);
        };
        let m = self.draw_label_text(
            ctx,
            text,
            at.x,
            at.y,
            at.ax,
            at.ay,
            color(self.price_line_ink),
        )?;
        let (w, h) = (m.width.as_f32(), m.line_height.as_f32());
        placed.push(PlacedLabel {
            x: at.x,
            y: at.y,
            ax: at.ax,
            ay: at.ay,
            w,
            h,
            solid: true,
        });
        Ok((spot == PriceLevelLabel::Axis).then(|| {
            let top = at.y - h * at.ay - READOUT_PAD_Y;
            (top, top + h + READOUT_PAD_Y * 2.0)
        }))
    }
}

#[cfg(test)]
mod tests;
