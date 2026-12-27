//! Integer scissors for the native Metal and wgpu passes.

use super::types::ChartViewGpu;

/// The base pass's clip: from the plot's left edge to the book's right one. Deliberately NOT
/// widened to the horizontal-volume zone: the layers under it cull only loosely at the plot's
/// edges, and a wider clip would let a candle or a price line spill into the zone or the axis
/// gutter. The zone's own rows draw under their own scissor, and the cached base is blitted
/// under [`blit_scissor`], which does take the zone in.
pub(super) fn scissor_rect(
    view: &ChartViewGpu,
    orderbook_view: &ChartViewGpu,
    width: u32,
    height: u32,
) -> (u32, u32, u32, u32) {
    let clip = view.content_clip(orderbook_view);
    let (l, w) = scissor_span(clip[0], clip[2], width);
    let (t, h) = scissor_span(clip[1], clip[3], height);
    (l, t, w, h)
}

/// A scissor over `bounds` (`[x, y, w, h]`), kept inside a `width` x `height` target.
pub(super) fn bounds_scissor(bounds: [f32; 4], width: u32, height: u32) -> (u32, u32, u32, u32) {
    let (l, w) = scissor_span(bounds[0], bounds[0] + bounds[2], width);
    let (t, h) = scissor_span(bounds[1], bounds[1] + bounds[3], height);
    (l, t, w, h)
}

/// One axis of a scissor: the span `lo..hi` as `(start, len)`, at least one pixel long and
/// wholly inside `0..limit`.
///
/// The start is pulled in to `limit - 1` too, not only the end: a pane can lie at or past the
/// target's edge — a panel touching the right or bottom edge, or, on X11, a window dragged
/// larger while MoonUI still draws into the surface of the old size (its deferred surface
/// rebuild). Clamping the end alone into `start + 1..limit` would then ask `f32::clamp` for a
/// minimum above its maximum, which panics inside the frame; DX11's `bounds_clip` met the same
/// crash. wgpu also rejects a scissor reaching past its target, so the rect must stay inside.
fn scissor_span(lo: f32, hi: f32, limit: u32) -> (u32, u32) {
    let limit = limit.max(1);
    let start = (lo.floor().max(0.0) as u32).min(limit - 1);
    let end = (hi.ceil().max(0.0) as u32).clamp(start + 1, limit);
    (start, end - start)
}

/// The cached base's blit clip: [`scissor_rect`] widened to take in the horizontal-volume zone
/// where it sits outboard of the plot or the book — the zone bakes into the same texture, and a
/// blit clipped to the plot-to-book span would leave it baked and never shown.
pub(super) fn blit_scissor(
    view: &ChartViewGpu,
    orderbook_view: &ChartViewGpu,
    hvol_zone: [f32; 4],
    width: u32,
    height: u32,
) -> (u32, u32, u32, u32) {
    let (l, t, w, h) = scissor_rect(view, orderbook_view, width, height);
    if hvol_zone[2] < 1.0 {
        return (l, t, w, h);
    }
    let zone_l = hvol_zone[0].floor().max(0.0) as u32;
    let zone_r = (hvol_zone[0] + hvol_zone[2])
        .ceil()
        .clamp(0.0, width.max(1) as f32) as u32;
    let l2 = l.min(zone_l);
    let r2 = (l + w).max(zone_r).max(l2 + 1);
    (l2, t, r2 - l2, h)
}

#[cfg(test)]
mod tests;
