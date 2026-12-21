//! A vector price sparkline scaled to the series' own observed range: the Detects card line and
//! the BTC mini panel draw the same thing.

use gpui::*;

/// Fold a price series into points inside a `w` x `h` box.
///
/// Binning keeps roughly one point per 3 px; the vertical range is the binned series' own high and
/// low with 18% padding, so a tight range still fills the height rather than folding from zero.
///
/// Returns:
///     `(x, y)` points from the box's top-left corner, oldest first; empty when the box is too
///     small or the series has fewer than two finite values.
pub(crate) fn line_points(prices: &[f32], w: f32, h: f32) -> Vec<(f32, f32)> {
    if prices.len() < 2 || w < 2.0 || h < 2.0 {
        return Vec::new();
    }
    let target = ((w / 3.0) as usize).clamp(2, prices.len());
    let pts: Vec<f32> = (0..target)
        .map(|k| {
            let a = k * prices.len() / target;
            let b = (((k + 1) * prices.len() / target).max(a + 1)).min(prices.len());
            let sl = &prices[a..b];
            sl.iter().copied().filter(|v| v.is_finite()).sum::<f32>()
                / (sl.iter().filter(|v| v.is_finite()).count().max(1) as f32)
        })
        .collect();
    let (mut hi, mut lo) = (f32::NEG_INFINITY, f32::INFINITY);
    for &v in &pts {
        if v.is_finite() {
            hi = hi.max(v);
            lo = lo.min(v);
        }
    }
    if !hi.is_finite() || !lo.is_finite() {
        return Vec::new();
    }
    let span = (hi - lo).max(1e-9);
    let pad = (h * 0.18).max(2.0);
    let usable = (h - 2.0 * pad).max(1.0);
    let n = pts.len();
    pts.iter()
        .enumerate()
        .map(|(k, &v)| {
            (
                k as f32 / ((n - 1).max(1) as f32) * w,
                pad + (hi - v) / span * usable,
            )
        })
        .collect()
}

/// Draw [`line_points`] against the element's actual bounds with a fixed-width stroke.
///
/// Returns:
///     The canvas element, or `None` for a series shorter than two points.
pub(crate) fn line_canvas<C>(line: &[f32], color: C) -> Option<AnyElement>
where
    C: Into<Background> + Copy + 'static,
{
    if line.len() < 2 {
        return None;
    }
    let prices: Vec<f32> = line.to_vec();
    Some(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let pts = line_points(
                    &prices,
                    f32::from(bounds.size.width),
                    f32::from(bounds.size.height),
                );
                let mut pb = PathBuilder::stroke(px(2.0));
                for (k, &(x, y)) in pts.iter().enumerate() {
                    let p = gpui::point(bounds.origin.x + px(x), bounds.origin.y + px(y));
                    if k == 0 {
                        pb.move_to(p);
                    } else {
                        pb.line_to(p);
                    }
                }
                if pts.len() >= 2
                    && let Ok(path) = pb.build()
                {
                    window.paint_path(path, color);
                }
            },
        )
        .size_full()
        .into_any_element(),
    )
}
