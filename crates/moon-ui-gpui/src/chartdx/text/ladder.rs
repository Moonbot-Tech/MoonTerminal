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

impl RenderState {
    /// Print complete rows clear of pane controls, volume on the left and price on the right.
    ///
    /// Rows too thin for a line print nothing — the bars still show the grid. A row whose notional
    /// reaches the tab's highlight threshold of the biggest visible row prints its volume in the
    /// tab's own highlight colour, or the last-price line's colour while the tab has picked none.
    ///
    /// The text goes through the pane's own run pool, a row's two runs fixed by its grid index, so
    /// it never moves the shared cursor the chart's other labels are cached on.
    ///
    /// Args:
    ///     ctx: Text context of the current pass.
    ///     idx: Pane index.
    ///     sf: Physical pixels per logical pixel of the text layer.
    ///
    /// Errors:
    ///     Propagates a failed text draw.
    pub(super) fn draw_ladder_text(
        &mut self,
        ctx: &mut GpuCanvasTextContext<'_>,
        idx: usize,
        sf: f32,
    ) -> anyhow::Result<()> {
        let (grid, view, max_notional, big_pct, big_color) = {
            let pr = &self.panes[idx];
            let Some(grid) = pr.ladder_grid else {
                return Ok(());
            };
            if pr.ladder_rows.is_empty() {
                return Ok(());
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
            return Ok(());
        }
        let left = view.bounds[0] / sf + LADDER_TEXT_PAD_X;
        let right = (view.bounds[0] + view.bounds[2]) / sf - LADDER_TEXT_PAD_X;
        let top = view.bounds[1] / sf;
        let bottom = (view.bounds[1] + view.bounds[3]) / sf;
        let big_at =
            (big_pct > 0 && max_notional > 0.0).then(|| max_notional * f32::from(big_pct) / 100.0);
        let ink = color(self.axis_label);
        // The tab's own colour once picked; until then the theme's price line, as before it existed.
        let big_ink = color(big_color.map_or(self.price_line_ink, |[r, g, b]| {
            (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
        }));
        let delta = self.label_font_delta;
        let pr = &mut self.panes[idx];
        let [pane_x, pane_y, pane_w, _] = pr.pane_bounds;
        let close = crate::design::chart_close_bounds(
            (pane_x + pane_w) / sf,
            pane_y / sf,
            ctx.content_zoom(),
        );
        let mut result = Ok(());
        // The widest volume printed this frame: the crosshair's "past the volumes" home clears it.
        let mut volumes_w: Option<f32> = None;
        for (row, (volume, price)) in pr.ladder_rows.iter().zip(&pr.ladder_labels) {
            let y = (view.bounds[1] + view.bounds[3]
                - (row.price as f32 - view.view_price0) * view.price_to_px)
                / sf;
            // Reserve a whole line at the original price. Moving it to dodge a button would
            // attach a different price to the depth bar underneath.
            let first = y - line_h * 0.5;
            let last = y + line_h * 0.5;
            let overlaps =
                |[x, y, w, h]: [f32; 4]| x < right && x + w > left && y < last && y + h > first;
            if first < top
                || last > bottom
                || overlaps(close)
                || pr
                    .action_rects
                    .iter()
                    .any(|b| overlaps([b.x, b.y, b.w, b.h]))
            {
                continue;
            }
            let row_ink = if big_at.is_some_and(|at| row.notional >= at) {
                big_ink
            } else {
                ink
            };
            let grid_index = (row.price / row_h).round() as i64;
            let mut slot = grid_index.rem_euclid(LADDER_RUN_SLOTS) as usize * 2;
            if pr.ladder_runs.len() < slot + 2 {
                pr.ladder_runs
                    .resize_with(slot + 2, GpuCanvasTextRun::default);
            }
            let drawn = draw_label_text_run(
                &mut pr.ladder_runs,
                &mut slot,
                ctx,
                delta,
                volume,
                left,
                y,
                0.0,
                0.5,
                row_ink,
            )
            .and_then(|m| {
                let w = m.width.as_f32();
                volumes_w = Some(volumes_w.map_or(w, |widest| widest.max(w)));
                draw_label_text_run(
                    &mut pr.ladder_runs,
                    &mut slot,
                    ctx,
                    delta,
                    price,
                    right,
                    y,
                    1.0,
                    0.5,
                    ink,
                )
            });
            if let Err(err) = drawn {
                result = Err(err);
                break;
            }
        }
        pr.ladder_volumes_right = volumes_w.map(|w| left + w);
        result
    }
}
