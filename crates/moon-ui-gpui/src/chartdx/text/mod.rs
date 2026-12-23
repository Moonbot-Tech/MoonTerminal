//! Text emitted by chart `gpu_canvas.prepare_text`: axis labels and cursor readout.
//! This keeps chart-zone text on the retained GPU path instead of repainting the
//! GPUI view tree on every mouse move.

use gpui::{FontWeight, GpuCanvasTextMetrics, Hsla, point, px};

use super::*;

const FONT_SIZE: f32 = 11.5;
pub(super) const LINE_H: f32 = FONT_SIZE + 4.0;
/// Size and weight of the bottom-volume band's max/average scale labels.
///
/// Unlike a price-axis label, which sits in an empty gutter, these two are drawn ON the band, over
/// the bars they annotate. At the axis size and weight they read as part of that texture instead of
/// as its scale, so they take one step up in size and the SEMIBOLD face — a static Geist Mono cut
/// MoonUI bundles (`moon_ui::init`), so no synthetic emboldening is involved.
const VOLUME_SCALE_FONT_SIZE: f32 = FONT_SIZE + 1.5;
const VOLUME_SCALE_LINE_H: f32 = VOLUME_SCALE_FONT_SIZE + 4.0;
const VOLUME_SCALE_WEIGHT: FontWeight = FontWeight::SEMIBOLD;
/// Inset of the horizontal-volume zone's captions from its edges, logical px.
const HVOL_CAPTION_PAD: f32 = 4.0;
/// How much larger the cursor's volume readout is than an order-line label.
///
/// It is read while the pointer moves, against candles rather than against a gutter, and it carries
/// the amounts a reader is comparing digit by digit. It follows the label-size slider like every
/// other chart readout; this is a fixed step on top of it, not a second setting.
pub(super) const READOUT_FONT_BUMP: f32 = 1.5;
/// How much larger the Sells-to-zone mode badge is than the cursor readout it sits among.
///
/// Same unscaled step [`crate::design::t_body_lg`] adds on [`crate::design::BODY_TEXT`]: one
/// density-tier step above neighbouring figures, without taking the UI-zoom channel the chart
/// text path strips out.
pub(super) const CURSOR_BADGE_TIER_STEP: f32 = crate::design::BODY_LG_STEP;
pub(crate) const READOUT_PAD_X: f32 = 5.0;
pub(crate) const READOUT_PAD_Y: f32 = 2.5;
const READOUT_INSET: f32 = 2.0;
// Offset of the cursor's mode badge from the crosshair (px): far enough that neither crosshair line
// runs through it, close enough to read as belonging to the cursor.
pub(super) const CURSOR_BADGE_DX: f32 = 10.0;
pub(super) const CURSOR_BADGE_DY: f32 = 8.0;
// Distance from an order-line label to the line itself (px). Large enough that the badge
// (its bottom/top = dy ± READOUT_PAD_Y) does not cover the line: GAP > READOUT_PAD_Y.
const LABEL_LINE_GAP: f32 = 4.0;
// Insets of the corner caption (the coin, then the core name) from the zone `text::caption`
// resolves for it. The close button occupies the outermost ~26 px of the pane (bounds `right-26`,
// width 22), so a 30 px right inset keeps the caption's own right edge ~4 px clear of it and stops
// text from hiding underneath.
pub(super) const CAPTION_PAD_X: f32 = 30.0;
pub(super) const CAPTION_PAD_Y: f32 = 4.0;
const FIRETEST_TEXT_FONT_SIZE: f32 = 9.0;
const FIRETEST_TEXT_LINE_H: f32 = 11.0;

fn color(hex: u32) -> Hsla {
    gpui::rgb(hex).into()
}

fn readout_rect_dst(
    anchor_x: f32,
    anchor_y: f32,
    metrics: GpuCanvasTextMetrics,
    ax: f32,
    ay: f32,
    scale: f32,
) -> [f32; 4] {
    let text_w = metrics.width.as_f32();
    let line_h = metrics.line_height.as_f32();
    let x = anchor_x - text_w * ax - READOUT_PAD_X;
    let y = anchor_y - line_h * ay - READOUT_PAD_Y;
    [
        x * scale,
        y * scale,
        (text_w + READOUT_PAD_X * 2.0) * scale,
        (line_h + READOUT_PAD_Y * 2.0) * scale,
    ]
}

fn rect_x_range_log(dst: [f32; 4], scale: f32) -> (f32, f32) {
    let l = dst[0] / scale;
    (l, l + dst[2] / scale)
}

fn rect_y_range_log(dst: [f32; 4], scale: f32) -> (f32, f32) {
    let t = dst[1] / scale;
    (t, t + dst[3] / scale)
}

/// Returns the gap between cursor labels (size/volume/%) and the crosshair's horizontal line.
///
/// The label badge (text ± `READOUT_PAD_Y`) must not cover the line, which would create a
/// visible break in the cursor. Accounts for crosshair thickness (device px → logical px)
/// with an additional 1 px margin.
fn cursor_label_gap(cursor_thickness_dev: f32, sf: f32) -> f32 {
    LABEL_LINE_GAP.max(READOUT_PAD_Y + cursor_thickness_dev / sf.max(0.1) * 0.5 + 1.0)
}

/// Formats a signed percentage such as `+1.25%` for cursor labels relative to current price.
///
/// Also used by order-line labels (`data_state::orders`).
///
/// Deliberately NOT `moon_core::util::fmt::signed_pct`: this runs per label in the GPU frame
/// path on `f32` cursor deltas, and a deviation that rounds to zero sits at the cursor's own
/// price line, where the sign carries the direction the reader is dragging toward — the ambiguity
/// the shared formatter removes is information here.
pub(in crate::chartdx) fn fmt_pct(v: f32) -> String {
    format!("{v:+.2}%")
}

/// Format figure values with the axis's own price format and the percent ruler's localized
/// duration spelling.
///
/// Args:
///     value: The figure label to render.
///     tick: The pane's price grid, so a price reads exactly like the axis beside it.
fn figure_label_text(
    value: &moon_chart::figures::LabelValue,
    tick: Option<f64>,
) -> Option<std::borrow::Cow<'_, str>> {
    use moon_chart::figures::LabelValue;
    use std::borrow::Cow;

    let pct =
        |from: f64, to: f64| (from != 0.0).then(|| fmt_pct(((to / from - 1.0) * 100.0) as f32));
    Some(match value {
        LabelValue::Ready(s) => Cow::Borrowed(s),
        LabelValue::Price(p) => Cow::Owned(moon_chart::axes::format_price(*p, tick)),
        LabelValue::PctDelta { from, to } => Cow::Owned(pct(*from, *to)?),
        LabelValue::RectSpan {
            duration_ms,
            price_move,
        } => {
            let duration = super::ruler::duration_text(*duration_ms);
            Cow::Owned(match price_move.and_then(|(from, to)| pct(from, to)) {
                Some(pct) => format!("{pct} · {duration}"),
                None => duration,
            })
        }
    })
}

/// Returns the price a cursor's percentage and color are measured against.
///
/// Moonbot measures from the NEAREST side of the book — best bid below the current price, best
/// ask above it — so the spread shifts the percentage and a long's reference differs from a
/// short's. `book_best` comes from the WHOLE book (`OrderBookModel::best_bid_ask`), never from
/// the pane's visible slice: a reference picked out of whatever levels happen to be on screen
/// travels with the camera, which made the percentage change while the chart was merely panned.
/// Falls back to `last` when the pane holds no book — none for the market yet, or the order book
/// switched off for the window, which clears the field rather than letting it freeze.
///
/// A one-sided book deliberately measures both directions against its single side:
/// `best_bid_ask` reports that side in both positions, and it is a live execution price where
/// `last` may be minutes old. No positivity check here — the producer already rejects a
/// non-finite or non-positive side.
///
/// Shared by the real cursor (`prepare`) and the compare-mode ghost (`runs`) so the same price
/// reads the same percentage on either chart.
pub(in crate::chartdx) fn cursor_ref_price(
    book_best: Option<(f32, f32)>,
    last: f32,
    price: f32,
) -> f32 {
    book_best.map_or(last, |(bid, ask)| if price >= last { ask } else { bid })
}

/// Rough width of a label before it is shaped, in logical pixels.
///
/// Used only to decide whether the real measurement is worth taking: a label nowhere near the
/// plot's right edge cannot need flipping, and text shaping is the expensive call on this path.
/// Scales with the font slider, unlike a fixed margin, so a large font still flips.
///
/// Deliberately an OVER-estimate: under-shooting would skip the measurement for a wide label and
/// let it run past the plot, while over-shooting only costs a measurement that changes nothing.
pub(in crate::chartdx) fn rough_label_width(text: &str, label_font_delta: f32) -> f32 {
    text.chars().count() as f32 * label_font_px(label_font_delta)
}

/// Formats cumulative order-book notional for the cursor labels and the ladder, as a lone label.
fn fmt_amount(v: f32) -> String {
    moon_core::util::fmt::short(f64::from(v), moon_core::util::fmt::Form::Label)
}

/// The scale's quote-turnover spelling, with no layout opinion.
///
/// Args:
///     value: Turnover in the quote currency.
///     quote: The market's quote asset. Empty means the unit is not known yet.
///
/// Returns:
///     `None` when `quote` is empty — a unitless figure would read as a coin count.
///     Otherwise the scale form (`Form::Scale`: `1.6 k$`, `875.3 m BTC`).
pub(in crate::chartdx) fn quote_turnover_label(value: f32, quote: &str) -> Option<String> {
    if quote.is_empty() {
        return None;
    }
    let amount = moon_core::util::fmt::short(f64::from(value), moon_core::util::fmt::Form::Scale);
    Some(if moon_core::symbol::is_usd_stable(quote) {
        format!("{amount}$")
    } else {
        format!("{amount} {quote}")
    })
}

/// Build a complete quote-turnover label within the available logical width.
///
/// Uses the pane's market quote, as the cursor tooltip does. Unknown units and labels wider
/// than `available_width` are omitted whole: truncating a currency could misidentify the scale.
/// `measure_width` must use the volume-scale face and size used to draw the returned text.
///
/// The figure is the scale's own form (`Form::Scale`: `1.6 k$`, `875.3 m BTC`), not the
/// caption/cursor `Form::Label` — the two labels on one bracket are compared by eye, so they print
/// at one density (issue #579). The cursor readout in the band stays exact and is untouched.
/// The horizontal-volume crosshair does not use this gate: its line is already on screen, and
/// dropping the longer tiers left that line bare. See [`hvol_value_caption`].
fn volume_scale_label(
    value: f32,
    quote: &str,
    available_width: f32,
    measure_width: impl FnOnce(&str) -> f32,
) -> Option<String> {
    let label = quote_turnover_label(value, quote)?;
    (measure_width(&label) <= available_width).then_some(label)
}

/// Where one horizontal-volume crosshair value is drawn.
struct HvolValueCaption {
    /// Scale spelling of the turnover at this level, including its unit.
    text: String,
    /// Anchor x in logical pixels.
    x: f32,
    /// Anchor y in logical pixels.
    y: f32,
    /// Horizontal alignment: `0` left, `1` right.
    ax: f32,
    /// Vertical alignment: `0` top, `1` bottom.
    ay: f32,
}

/// The value caption for the horizontal-volume line at one price level.
///
/// The crosshair draws that line across the zone whether or not a caption follows. The
/// bottom-band scale omits a label that does not fit its bracket; reusing that omission here
/// dropped the longer tiers (`0.50 k$`, `875.3 m$`) on a narrow zone while `23 k$` still fitted,
/// so some stretches showed a bare line. The caption is emitted for every finite turnover whose
/// quote can name the unit. Width only chooses the edge: a right-edge readout wider than the zone
/// anchors on the left so the digits stay inside the pane instead of sliding off it.
///
/// Vertical placement sits just above the line, and drops below it when the line is close enough
/// to the zone top that the caption would fall outside the chart's text clip. The zone box is the
/// one the layout already resolved, so a carved strip and an overlay strip are the same decision.
///
/// Args:
///     zone: Zone rectangle in logical pixels, `[x, y, w, h]`.
///     level_y: The crosshair line's y, in the same space.
///     value: Bought plus sold turnover at that price, quote currency.
///     quote: The market's quote asset.
///     readout_left: Draw at the zone's left edge. Otherwise the right edge.
///     measure_width: Width of the scale face. Consulted only for a right-edge readout.
///
/// Returns:
///     The caption and where to anchor it, or `None` when the zone is absent, the line does not
///     cross it, the turnover is not finite, or the quote cannot name a unit.
fn hvol_value_caption(
    zone: [f32; 4],
    level_y: f32,
    value: f32,
    quote: &str,
    readout_left: bool,
    measure_width: impl FnOnce(&str) -> f32,
) -> Option<HvolValueCaption> {
    let (zone_w, zone_h) = (zone[2], zone[3]);
    if !(zone_w >= 1.0 && zone_h >= 1.0 && level_y.is_finite() && value.is_finite()) {
        return None;
    }
    let zone_left = zone[0];
    let zone_top = zone[1];
    let zone_right = zone_left + zone_w;
    let zone_bottom = zone_top + zone_h;
    if !(zone_left.is_finite() && zone_top.is_finite())
        || level_y < zone_top
        || level_y > zone_bottom
    {
        return None;
    }
    let text = quote_turnover_label(value, quote)?;
    let (x, ax) = if readout_left {
        (zone_left + HVOL_CAPTION_PAD, 0.0)
    } else {
        let inner = zone_w - 2.0 * HVOL_CAPTION_PAD;
        if measure_width(&text) > inner {
            (zone_left + HVOL_CAPTION_PAD, 0.0)
        } else {
            (zone_right - HVOL_CAPTION_PAD, 1.0)
        }
    };
    // One pixel off the line, matching the gap the readout has always used. Above the line
    // unless that would put the caption outside the zone — the chart clips text to the pane,
    // and the zone's top is the pane's top.
    let above = level_y - 1.0;
    let (y, ay) = if above - VOLUME_SCALE_LINE_H >= zone_top {
        (above, 1.0)
    } else {
        let below = level_y + 1.0;
        if below + VOLUME_SCALE_LINE_H <= zone_bottom {
            (below, 0.0)
        } else {
            (zone_top, 0.0)
        }
    };
    Some(HvolValueCaption { text, x, y, ax, ay })
}

/// Formats a prospective order size for the cursor label, as a lone label (`1.5 k`) — the unit the
/// size buttons print. The order line it becomes cuts to two places below a thousand and adds `$`
/// (`data_state::orders::fmt_size_2dp`), so the two agree on the unit, not on every digit.
fn fmt_prospective_order_size(usd: f64) -> String {
    moon_core::util::fmt::short(usd, moon_core::util::fmt::Form::Label)
}

/// Returns the current chart theme's positive or negative color for a signed percentage.
fn pct_hsla(v: f32, positive: u32, negative: u32) -> Hsla {
    color(if v >= 0.0 { positive } else { negative })
}

/// Inset of a price-axis plate's right edge from the axis' outer edge, logical pixels.
const AXIS_READOUT_INSET: f32 = 3.0;

/// The right-edge X of a plate printed on the price axis — the crosshair's price and the
/// current-price level's caption — in logical pixels.
///
/// One answer for every plate on the axis, and for the backdrop drawn under the crosshair's (in
/// `render_state.rs`), so a plate and its text cannot land at two different places. On the right
/// axis the plate hugs the pane's right edge; on the left one it hugs the plot, pushed right only
/// as far as a text wider than the gutter needs to stay inside the pane.
///
/// Args:
///     axis_on_right: Whether the tab shows its axis right of the order book.
///     pane_left: The pane's left edge.
///     pane_right: The pane's right edge.
///     plot_left: The plot's left edge, where a left axis ends.
///     text_w: The plate's text width.
///
/// Returns:
///     The X the text's right edge is anchored at (alignment 1.0).
pub(in crate::chartdx) fn axis_readout_x(
    axis_on_right: bool,
    pane_left: f32,
    pane_right: f32,
    plot_left: f32,
    text_w: f32,
) -> f32 {
    if axis_on_right {
        pane_right - AXIS_READOUT_INSET
    } else {
        (plot_left - AXIS_READOUT_INSET).max(pane_left + READOUT_INSET + READOUT_PAD_X + text_w)
    }
}

pub(super) fn clamp_anchor(value: f32, min: f32, max: f32) -> f32 {
    if min <= max {
        value.clamp(min, max)
    } else {
        (min + max) * 0.5
    }
}

fn label_font_px(label_font_delta: f32) -> f32 {
    (FONT_SIZE + label_font_delta).clamp(6.0, 40.0)
}

/// Line height of a label at [`label_font_px`], logical pixels: the height the label helpers draw
/// and measure with, and the room a ladder row is sized to hold.
pub(in crate::chartdx) fn label_line_px(label_font_delta: f32) -> f32 {
    label_font_px(label_font_delta) + 4.0
}

/// Size of the cursor's volume readout: the order-line label size plus [`READOUT_FONT_BUMP`].
///
/// Clamped again after the bump so the step cannot push the largest slider setting past the bound
/// [`label_font_px`] exists to hold.
fn readout_font_px(label_font_delta: f32) -> f32 {
    (label_font_px(label_font_delta) + READOUT_FONT_BUMP).clamp(6.0, 40.0)
}

/// Size of the Sells-to-zone mode badge: the larger of the control-tier body and the cursor
/// readout, then one [`CURSOR_BADGE_TIER_STEP`] on top so it still reads as a mode among the
/// neighbouring figures when the label slider is turned up.
fn cursor_badge_font_px(label_font_delta: f32) -> f32 {
    (readout_font_px(label_font_delta).max(crate::design::BODY_TEXT) + CURSOR_BADGE_TIER_STEP)
        .clamp(6.0, 40.0)
}

/// Whether a reference line at `frac` of a `band`-tall band has room for its own label.
///
/// The label is centred on the line, so half of it hangs below; too close to the band floor it
/// would print over the plot's bottom edge. The threshold is derived from the label's own line
/// height rather than fixed, so changing the scale labels' size cannot silently start clipping
/// them.
fn volume_scale_label_fits(band: f32, frac: f32) -> bool {
    band * frac >= VOLUME_SCALE_LINE_H * 0.5
}

/// The chart's mono face at one weight; SEMIBOLD resolves to MoonUI's bundled GeistMono-SemiBold.
fn mono_font(weight: FontWeight) -> gpui::Font {
    let mut font = gpui::font(crate::design::mono());
    font.weight = weight;
    font
}

fn ensure_text_run(runs: &mut Vec<GpuCanvasTextRun>, cursor: usize) {
    if cursor >= runs.len() {
        runs.push(GpuCanvasTextRun::default());
    }
}

/// Draw the volume scale and cursor readout with their explicit size and weight.
/// Where the chart's text crosses into GPUI.
///
/// The chart lays its text out in its own logical pixels — the platform's, so the chart keeps
/// device density under UI zoom — while GPUI shapes and places text in the window's content
/// pixels, which are those divided by the window's content zoom. Sizes and origins cross here on
/// the way in and measured widths cross back through [`chart_metrics`]; nothing else in the text
/// layer knows the zoom.
pub(in crate::chartdx) fn content_px(ctx: &GpuCanvasTextContext<'_>, chart_px: f32) -> Pixels {
    px(chart_px / ctx.content_zoom().max(0.1))
}

/// The inverse of [`content_px`] for what GPUI measured, back into the chart's logical pixels.
pub(in crate::chartdx) fn chart_metrics(
    ctx: &GpuCanvasTextContext<'_>,
    metrics: GpuCanvasTextMetrics,
) -> GpuCanvasTextMetrics {
    let zoom = ctx.content_zoom().max(0.1);
    GpuCanvasTextMetrics {
        width: metrics.width * zoom,
        line_height: metrics.line_height * zoom,
    }
}

fn draw_sized_text_run(
    runs: &mut Vec<GpuCanvasTextRun>,
    cursor: &mut usize,
    ctx: &mut GpuCanvasTextContext<'_>,
    text: &str,
    x: f32,
    y: f32,
    ax: f32,
    ay: f32,
    color: Hsla,
    size: f32,
    line_h: f32,
    weight: FontWeight,
) -> anyhow::Result<GpuCanvasTextMetrics> {
    ensure_text_run(runs, *cursor);
    let run = &mut runs[*cursor];
    *cursor += 1;
    let metrics = run.draw_aligned(
        ctx,
        point(content_px(ctx, x), content_px(ctx, y)),
        text,
        mono_font(weight),
        content_px(ctx, size),
        content_px(ctx, line_h),
        color,
        ax,
        ay,
    )?;
    Ok(chart_metrics(ctx, metrics))
}

/// The measuring partner of [`draw_sized_text_run`], taking the same size and weight.
fn measure_sized_text_run(
    runs: &mut Vec<GpuCanvasTextRun>,
    cursor: usize,
    ctx: &GpuCanvasTextContext<'_>,
    text: &str,
    size: f32,
    line_h: f32,
    weight: FontWeight,
) -> GpuCanvasTextMetrics {
    ensure_text_run(runs, cursor);
    let metrics = runs[cursor].measure(
        ctx,
        text,
        mono_font(weight),
        content_px(ctx, size),
        content_px(ctx, line_h),
    );
    chart_metrics(ctx, metrics)
}

/// Draw ordinary chart text without the volume-specific size or weight adjustment.
fn draw_text_run(
    runs: &mut Vec<GpuCanvasTextRun>,
    cursor: &mut usize,
    ctx: &mut GpuCanvasTextContext<'_>,
    text: &str,
    x: f32,
    y: f32,
    ax: f32,
    ay: f32,
    color: Hsla,
) -> anyhow::Result<GpuCanvasTextMetrics> {
    ensure_text_run(runs, *cursor);
    let run = &mut runs[*cursor];
    *cursor += 1;
    let metrics = run.draw_aligned(
        ctx,
        point(content_px(ctx, x), content_px(ctx, y)),
        text,
        gpui::font(crate::design::mono()),
        content_px(ctx, FONT_SIZE),
        content_px(ctx, LINE_H),
        color,
        ax,
        ay,
    )?;
    Ok(chart_metrics(ctx, metrics))
}

/// Measure ordinary chart text using the same metrics as its draw path.
fn measure_text_run(
    runs: &mut Vec<GpuCanvasTextRun>,
    cursor: usize,
    ctx: &GpuCanvasTextContext<'_>,
    text: &str,
) -> GpuCanvasTextMetrics {
    ensure_text_run(runs, cursor);
    let metrics = runs[cursor].measure(
        ctx,
        text,
        gpui::font(crate::design::mono()),
        content_px(ctx, FONT_SIZE),
        content_px(ctx, LINE_H),
    );
    chart_metrics(ctx, metrics)
}

/// One bottom-volume scale label, one step larger and SEMIBOLD; see [`VOLUME_SCALE_FONT_SIZE`].
fn draw_volume_scale_text_run(
    runs: &mut Vec<GpuCanvasTextRun>,
    cursor: &mut usize,
    ctx: &mut GpuCanvasTextContext<'_>,
    text: &str,
    x: f32,
    y: f32,
    ax: f32,
    ay: f32,
    color: Hsla,
) -> anyhow::Result<GpuCanvasTextMetrics> {
    draw_sized_text_run(
        runs,
        cursor,
        ctx,
        text,
        x,
        y,
        ax,
        ay,
        color,
        VOLUME_SCALE_FONT_SIZE,
        VOLUME_SCALE_LINE_H,
        VOLUME_SCALE_WEIGHT,
    )
}

/// Draw ordinary order labels with the configured label-size adjustment.
fn draw_label_text_run(
    runs: &mut Vec<GpuCanvasTextRun>,
    cursor: &mut usize,
    ctx: &mut GpuCanvasTextContext<'_>,
    label_font_delta: f32,
    text: &str,
    x: f32,
    y: f32,
    ax: f32,
    ay: f32,
    color: Hsla,
) -> anyhow::Result<GpuCanvasTextMetrics> {
    let fp = label_font_px(label_font_delta);
    ensure_text_run(runs, *cursor);
    let run = &mut runs[*cursor];
    *cursor += 1;
    let metrics = run.draw_aligned(
        ctx,
        point(content_px(ctx, x), content_px(ctx, y)),
        text,
        gpui::font(crate::design::mono()),
        content_px(ctx, fp),
        content_px(ctx, label_line_px(label_font_delta)),
        color,
        ax,
        ay,
    )?;
    Ok(chart_metrics(ctx, metrics))
}

/// Measure ordinary order labels with the same mono face and size used for drawing.
fn measure_label_text_run(
    runs: &mut Vec<GpuCanvasTextRun>,
    cursor: usize,
    ctx: &GpuCanvasTextContext<'_>,
    label_font_delta: f32,
    text: &str,
) -> GpuCanvasTextMetrics {
    let fp = label_font_px(label_font_delta);
    ensure_text_run(runs, cursor);
    let metrics = runs[cursor].measure(
        ctx,
        text,
        gpui::font(crate::design::mono()),
        content_px(ctx, fp),
        content_px(ctx, label_line_px(label_font_delta)),
    );
    chart_metrics(ctx, metrics)
}

/// The cursor volume readout's own size, above the order-line label size by a fixed step.
fn draw_readout_text_run(
    runs: &mut Vec<GpuCanvasTextRun>,
    cursor: &mut usize,
    ctx: &mut GpuCanvasTextContext<'_>,
    label_font_delta: f32,
    text: &str,
    x: f32,
    y: f32,
    ax: f32,
    ay: f32,
    color: Hsla,
) -> anyhow::Result<GpuCanvasTextMetrics> {
    let fp = readout_font_px(label_font_delta);
    draw_sized_text_run(
        runs,
        cursor,
        ctx,
        text,
        x,
        y,
        ax,
        ay,
        color,
        fp,
        fp + 4.0,
        FontWeight::NORMAL,
    )
}

/// Draw the Sells-to-zone mode badge: UI face, control-tier size, not the mono readout style.
fn draw_cursor_badge_text_run(
    runs: &mut Vec<GpuCanvasTextRun>,
    cursor: &mut usize,
    ctx: &mut GpuCanvasTextContext<'_>,
    label_font_delta: f32,
    text: &str,
    x: f32,
    y: f32,
    ax: f32,
    ay: f32,
    color: Hsla,
) -> anyhow::Result<GpuCanvasTextMetrics> {
    let fp = cursor_badge_font_px(label_font_delta);
    ensure_text_run(runs, *cursor);
    let run = &mut runs[*cursor];
    *cursor += 1;
    let metrics = run.draw_aligned(
        ctx,
        point(content_px(ctx, x), content_px(ctx, y)),
        text,
        gpui::font(crate::design::ui_font()),
        content_px(ctx, fp),
        content_px(ctx, fp + 4.0),
        color,
        ax,
        ay,
    )?;
    Ok(chart_metrics(ctx, metrics))
}

/// Measure the Sells-to-zone mode badge with the same UI face and size used for drawing.
fn measure_cursor_badge_text_run(
    runs: &mut Vec<GpuCanvasTextRun>,
    cursor: usize,
    ctx: &GpuCanvasTextContext<'_>,
    label_font_delta: f32,
    text: &str,
) -> GpuCanvasTextMetrics {
    let fp = cursor_badge_font_px(label_font_delta);
    ensure_text_run(runs, cursor);
    let metrics = runs[cursor].measure(
        ctx,
        text,
        gpui::font(crate::design::ui_font()),
        content_px(ctx, fp),
        content_px(ctx, fp + 4.0),
    );
    chart_metrics(ctx, metrics)
}

/// Measure the enlarged volume readout using its draw path's font and line height.
fn measure_readout_text_run(
    runs: &mut Vec<GpuCanvasTextRun>,
    cursor: usize,
    ctx: &GpuCanvasTextContext<'_>,
    label_font_delta: f32,
    text: &str,
) -> GpuCanvasTextMetrics {
    let fp = readout_font_px(label_font_delta);
    measure_sized_text_run(runs, cursor, ctx, text, fp, fp + 4.0, FontWeight::NORMAL)
}

fn nearest_orderbook_notional(
    levels: &[moon_core::data::BookDepthPoint],
    price: f32,
    tol: f32,
) -> Option<f32> {
    fn consider(
        best: &mut Option<(f32, f32)>,
        level: Option<&moon_core::data::BookDepthPoint>,
        price: f32,
        tol: f32,
    ) {
        if let Some(level) = level {
            let d = (level.price - price).abs();
            if d <= tol && best.is_none_or(|(bd, _)| d < bd) {
                *best = Some((d, level.cum_notional));
            }
        }
    }

    let split = levels.partition_point(|level| !level.is_ask);
    let bids = &levels[..split];
    let asks = &levels[split..];
    let mut best = None;

    if !bids.is_empty() {
        let mut lo = 0;
        let mut hi = bids.len();
        while lo < hi {
            let mid = (lo + hi) / 2;
            if bids[mid].price > price {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        consider(&mut best, bids.get(lo), price, tol);
        if lo > 0 {
            consider(&mut best, bids.get(lo - 1), price, tol);
        }
    }

    if !asks.is_empty() {
        let ix = asks.partition_point(|level| level.price < price);
        consider(&mut best, asks.get(ix), price, tol);
        if ix > 0 {
            consider(&mut best, asks.get(ix - 1), price, tol);
        }
    }

    best.map(|(_, q)| q)
}

// Split by responsibility: runs contains RenderState draw/measure helpers, FireTest text, and
// the ghost cursor; prepare contains the main prepare_text implementation.
mod auto_captions;
pub(in crate::chartdx) use auto_captions::AutoCaptionScratch;
mod caption;
mod captions;
mod column_scroll;
mod cursor_labels;
mod labels;
pub(in crate::chartdx) use labels::hours_and_minutes;
mod clusters;
pub(in crate::chartdx) use clusters::{
    ClusterLabelKey, PlannedClusterLabel, note_cluster_discs_published,
};
mod ladder;
pub(in crate::chartdx) use ladder::format_ladder_labels;
pub(crate) use ladder::ladder_highlight;
mod prepare;
mod price_level_caption;
mod ruler;
mod runs;
mod tick_volume;

#[cfg(test)]
mod tests;

pub(in crate::chartdx) use caption::CaptionBox;
use caption::book_zone_left;
pub(in crate::chartdx) use caption::order_rows::OrderCaption;
pub(in crate::chartdx) use captions::{
    ActionDraw, CAPTION_PLATES, CaptionBar, CaptionGeomInput, FitMemo, RowPlanCache,
};
pub(crate) use column_scroll::notch_steps;
pub(in crate::chartdx) use column_scroll::{clamp_first, first_of};
pub(crate) use labels::FilterLineTarget;
/// The caption editor lives outside the chart and needs exactly one thing from the text pass:
/// the real formatter, applied to sample values.
pub(crate) use labels::preview_row;
pub(in crate::chartdx) use labels::{
    ActionInputs, ActionMark, BasisStats, LabelInputs, LabelState, OrderAge, collect_open_stats,
    order_age_clock, order_age_text, position_fills, step_order_ages,
};

/// Width of `text` at `size` in the caption font, without touching the retained run list.
///
/// [`crate::design::fit_text`] takes an `Fn` measuring closure, which cannot hold the `&mut self`
/// that [`RenderState::measure_text`] needs, and the caption draws its two rows at two different
/// sizes. Measuring through a throwaway run answers both: it borrows only the context, and it takes
/// the size the caller actually draws at — truncating against a narrower font would underestimate
/// the width and overflow anyway.
fn measure_run_width(ctx: &GpuCanvasTextContext<'_>, text: &str, size: f32) -> f32 {
    let metrics = GpuCanvasTextRun::default().measure(
        ctx,
        text,
        gpui::font(crate::design::mono()),
        content_px(ctx, size),
        content_px(ctx, size + 4.0),
    );
    chart_metrics(ctx, metrics).width.as_f32()
}
