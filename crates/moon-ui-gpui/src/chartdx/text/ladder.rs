//! Row text for the order-book ladder: each row's volume and price, printed inside the book zone.
//!
//! The bars are the book layer's level lines (`moon_core::data::ladder_instances`); this pass only
//! prints over them. It runs every present, like the rest of the text layer, over the rows and the
//! strings the last book sync built — no book read and no formatting happens here.

use super::*;

/// Horizontal inset of the row text from the zone's edges, logical pixels.
const LADDER_TEXT_PAD_X: f32 = 4.0;

/// Slots in a pane's ladder run pool. A row's slot is its grid index modulo this, so two rows
/// share one only when they are this many rows apart — farther than any zone shows at once.
const LADDER_RUN_SLOTS: i64 = 512;

/// Only a cursor anchored beyond the volume column needs a measurement before drawing.
pub(super) enum LadderPass<'a> {
    MeasureVolumes,
    Draw(&'a [PlacedLabel]),
}

/// Format each row's volume and price for the text pass, once per rebuild.
///
/// Args:
///     rows: The rows just built.
///     tick: The grid's tick; the price prints with its decimals, so adjacent rows line up.
///     out: Cleared, then filled index-aligned with `rows`.
pub(in crate::chartdx) fn format_ladder_labels(
    rows: &[moon_core::data::LadderRow],
    tick: f64,
    out: &mut Vec<(String, String)>,
) {
    let decimals = moon_chart::ladder::tick_decimals(tick);
    out.clear();
    out.extend(
        rows.iter()
            .map(|r| (fmt_amount(r.notional), format!("{:.*}", decimals, r.price))),
    );
}

/// Derive the default once per theme, against the least forgiving ladder background.
/// The GPU blends a row-height level directly in sRGB, sometimes across the spread.
pub(crate) fn ladder_highlight(theme: &ChartTheme) -> [u8; 3] {
    use crate::contrast::{contrast_ratio, lift_to_contrast, pole};

    let target = pole(theme.book_bg);
    let mut limiting = theme.book_bg;
    for (bid, side) in [(true, theme.book_bg_bid), (false, theme.book_bg_ask)] {
        let level = theme.resolved_book_level(bid);
        let alpha = theme.book_level_alpha.clamp(0., 1.);
        for bg in [side, theme.book_bg] {
            let bar = std::array::from_fn(|i| {
                (level[i] * 255. * alpha + f32::from(bg[i]) * (1. - alpha)).round() as u8
            });
            for ground in [bg, bar] {
                if contrast_ratio(target, ground) < contrast_ratio(target, limiting) {
                    limiting = ground;
                }
            }
        }
    }
    lift_to_contrast(theme.price_line, limiting, 4.5)
}

impl RenderState {
    /// Resolve a picked volume colour or the theme default used on the ladder.
    pub(super) fn ladder_volume_ink(&self, picked: Option<[u8; 3]>) -> u32 {
        picked.map_or(self.ladder_highlight_ink, crate::design::rgb_to_u32)
    }

    /// Measure the volume column or print the rows clear of this frame's captions and cursor.
    ///
    /// Rows too thin for a line print nothing — the bars still show the grid. A row whose notional
    /// reaches the tab's highlight threshold of the biggest visible row prints its volume in the
    /// tab's own highlight colour or the theme's contrast-adjusted accent.
    ///
    /// The text goes through the pane's own run pool, a row's two runs fixed by its grid index, so
    /// it never moves the shared cursor the chart's other labels are cached on.
    ///
    /// Args:
    ///     ctx: Text context of the current pass.
    ///     idx: Pane index.
    ///     sf: Physical pixels per logical pixel of the text layer.
    ///     pass: Measure before cursor placement or draw after it.
    ///
    /// Returns:
    ///     The right edge of the widest visible volume during measurement, otherwise none.
    ///
    /// Errors:
    ///     Propagates a failed text draw.
    pub(super) fn layout_ladder_text(
        &mut self,
        ctx: &mut GpuCanvasTextContext<'_>,
        idx: usize,
        sf: f32,
        pass: LadderPass<'_>,
    ) -> anyhow::Result<Option<f32>> {
        let (grid, view, max_notional, big_pct, big_color) = {
            let pr = &self.panes[idx];
            let Some(grid) = pr.ladder_grid else {
                return Ok(None);
            };
            if !pr.orderbook_enabled || pr.ladder_rows.is_empty() {
                return Ok(None);
            }
            (
                grid,
                pr.orderbook_view,
                pr.ladder_max_notional,
                pr.ladder_big_pct,
                pr.ladder_big_color,
            )
        };
        let row_h = grid.row_height();
        let row_px = (row_h * f64::from(view.price_to_px)) as f32 / sf;
        // A tenth of slack: the step sized the row from the sync's pixel ratio, which can differ from
        // this pass's by the window's content zoom.
        let line_h = label_line_px(self.label_font_delta);
        if row_px < line_h * 0.9 {
            return Ok(None);
        }
        let left = view.bounds[0] / sf + LADDER_TEXT_PAD_X;
        let right = (view.bounds[0] + view.bounds[2]) / sf - LADDER_TEXT_PAD_X;
        let top = view.bounds[1] / sf;
        let bottom = (view.bounds[1] + view.bounds[3]) / sf;
        let big_at =
            (big_pct > 0 && max_notional > 0.0).then(|| max_notional * f32::from(big_pct) / 100.0);
        let ink = color(self.axis_label);
        let big_ink = color(self.ladder_volume_ink(big_color));
        let delta = self.label_font_delta;
        let pr = &mut self.panes[idx];
        if let LadderPass::Draw(placed) = pass {
            // Only keep plates that reach the book. Most order and figure labels end at
            // its edge and need no further checks for each visible ladder row.
            pr.ladder_captions.extend(placed.iter().filter_map(|p| {
                let rect = crate::chartdx::render_state::readout_rect_dst(
                    p.x, p.y, p.w, p.h, p.ax, p.ay, 1.,
                );
                (rect[0] < right && rect[0] + rect[2] > left).then_some(rect)
            }));
        }
        let [pane_x, pane_y, pane_w, _] = pr.pane_bounds;
        let close = crate::design::chart_close_bounds(
            (pane_x + pane_w) / sf,
            pane_y / sf,
            ctx.content_zoom(),
        );
        // The widest volume printed this frame: the crosshair's "past the volumes" home clears it.
        let mut volumes_w: Option<f32> = None;
        for (row, (volume, price)) in pr.ladder_rows.iter().zip(&pr.ladder_labels) {
            let y = (view.bounds[1] + view.bounds[3]
                - (row.price as f32 - view.view_price0) * view.price_to_px)
                / sf;
            let first = y - line_h * 0.5;
            let last = y + line_h * 0.5;
            if first < top || last > bottom {
                continue;
            }
            // Keep each label on its own level. A control on the price side need not
            // hide the opposite volume (and a left-aligned caption need not hide a price).
            let mut volume_end = right;
            let mut price_start = left;
            for [x, y, w, h] in std::iter::once(close)
                .chain(pr.action_rects.iter().map(|b| [b.x, b.y, b.w, b.h]))
                .chain(pr.ladder_captions.iter().copied())
            {
                if x < right && x + w > left && y < last && y + h > first {
                    volume_end = volume_end.min(x);
                    price_start = price_start.max(x + w);
                }
            }
            // Only a label near a boundary needs shaping before the retained draw.
            let fits = |text: &str, room: f32| {
                room > 0.
                    && (rough_label_width(text, delta) <= room
                        || measure_run_width(ctx, text, label_font_px(delta)) <= room)
            };
            let show_volume = fits(volume, volume_end - left);
            let grid_index = (row.price / row_h).round() as i64;
            let mut volume_slot = grid_index.rem_euclid(LADDER_RUN_SLOTS) as usize * 2;
            // Grid slots can be sparse even on the first measurement of a fresh pane.
            let mut price_slot = volume_slot + 1;
            if pr.ladder_runs.len() <= price_slot {
                pr.ladder_runs
                    .resize_with(price_slot + 1, GpuCanvasTextRun::default);
            }
            if matches!(pass, LadderPass::MeasureVolumes) {
                if show_volume {
                    let m = measure_label_text_run(
                        &mut pr.ladder_runs,
                        volume_slot,
                        ctx,
                        delta,
                        volume,
                    );
                    let w = m.width.as_f32();
                    volumes_w = Some(volumes_w.map_or(w, |widest| widest.max(w)));
                }
                continue;
            }
            let show_price = fits(price, right - price_start);
            let row_ink = if big_at.is_some_and(|at| row.notional >= at) {
                big_ink
            } else {
                ink
            };
            if show_volume {
                draw_label_text_run(
                    &mut pr.ladder_runs,
                    &mut volume_slot,
                    ctx,
                    delta,
                    volume,
                    left,
                    y,
                    0.0,
                    0.5,
                    row_ink,
                )?;
            }
            if show_price {
                draw_label_text_run(
                    &mut pr.ladder_runs,
                    &mut price_slot,
                    ctx,
                    delta,
                    price,
                    right,
                    y,
                    1.0,
                    0.5,
                    ink,
                )?;
            }
        }
        Ok(volumes_w.map(|w| left + w))
    }
}
