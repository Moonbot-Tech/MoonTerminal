//! Figure lines as strokes: which part of a figure is on the plot, and its dash pattern.

use gpui::{Path, PathBuilder, Pixels, point, px};
use moon_chart::mini_chart::PlotRect;
use moon_core::figures::{FigureKind, LineKind};

/// A point in pixels.
pub(super) type Pt = (f32, f32);

/// Dash pattern of a line kind as alternating on/off lengths in pixels, scaled by the stroke.
/// Empty for a solid line.
pub(crate) fn dash_pattern(kind: LineKind, thickness: f32) -> Vec<f32> {
    let u = thickness.max(1.0);
    match kind {
        LineKind::Solid => Vec::new(),
        LineKind::Dash => vec![6.0 * u, 4.0 * u],
        LineKind::Dot => vec![1.5 * u, 2.5 * u],
        LineKind::DashDot => vec![6.0 * u, 3.0 * u, 1.5 * u, 3.0 * u],
        LineKind::DashDotDot => vec![6.0 * u, 3.0 * u, 1.5 * u, 3.0 * u, 1.5 * u, 3.0 * u],
    }
}

/// Cut the segment `a → b` into the visible dashes of `pattern` (whole segment when empty).
fn dashes(a: Pt, b: Pt, pattern: &[f32]) -> Vec<(Pt, Pt)> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = (dx * dx + dy * dy).sqrt();
    if !len.is_finite() || len <= 0.0 {
        return Vec::new();
    }
    let period: f32 = pattern.iter().sum();
    if pattern.is_empty() || period <= 0.0 {
        return vec![(a, b)];
    }
    let at = |s: f32| (a.0 + dx * s / len, a.1 + dy * s / len);
    let mut out = Vec::new();
    let mut s = 0.0;
    // Bounded by the length over the shortest step, so a degenerate pattern cannot spin.
    let min_step = pattern
        .iter()
        .copied()
        .fold(f32::INFINITY, f32::min)
        .max(0.5);
    let max_steps = (len / min_step) as usize + pattern.len() + 1;
    for k in 0..max_steps {
        if s >= len {
            break;
        }
        let step = pattern[k % pattern.len()];
        let end = (s + step).min(len);
        if k % 2 == 0 {
            out.push((at(s), at(end)));
        }
        s = end;
    }
    out
}

/// The segment `a → b` stroked in `pattern` as one path, or `None` when it has no length.
pub(crate) fn stroke_dashed(a: Pt, b: Pt, pattern: &[f32], thickness: f32) -> Option<Path<Pixels>> {
    let parts = dashes(a, b, pattern);
    if parts.is_empty() {
        return None;
    }
    let mut path = PathBuilder::stroke(px(thickness));
    for (s, e) in parts {
        path.move_to(point(px(s.0), px(s.1)));
        path.line_to(point(px(e.0), px(e.1)));
    }
    path.build().ok()
}

/// The two ends of a figure inside the time window `(t_lo, t_hi)`, as `(t, price)` pairs, or `None`
/// for a tool the mini chart does not draw.
pub(super) fn figure_ends(
    kind: &FigureKind,
    (t_lo, t_hi): (f64, f64),
) -> Option<((f64, f64), (f64, f64))> {
    let along = |a: (f64, f64), b: (f64, f64), t: f64| {
        let span = b.0 - a.0;
        if span.abs() < f64::EPSILON {
            a.1
        } else {
            a.1 + (b.1 - a.1) * (t - a.0) / span
        }
    };
    match kind {
        FigureKind::HLine(h) => Some(((t_lo, h.price), (t_hi, h.price))),
        FigureKind::HorizontalRay(r) => {
            let t0 = r.origin.time_ms.max(t_lo);
            Some(((t0, r.origin.price), (t_hi, r.origin.price)))
        }
        FigureKind::Segment(s) => Some(((s.a.time_ms, s.a.price), (s.b.time_ms, s.b.price))),
        FigureKind::Ray(r) => {
            let a = (r.a.time_ms, r.a.price);
            let b = (r.b.time_ms, r.b.price);
            let end_t = if b.0 >= a.0 { t_hi } else { t_lo };
            Some((a, (end_t, along(a, b, end_t))))
        }
        _ => None,
    }
}

/// Whether a mini chart draws figures of this kind.
pub(crate) fn draws(kind: &FigureKind) -> bool {
    figure_ends(kind, (0.0, 1.0)).is_some()
}

/// The part of the segment `a → b` inside `plot`, or `None` when it misses the plot or an end is
/// not a finite point.
///
/// Cut before the dashes are: an extrapolated line can run far past the plot, and each of its
/// dashes out there would be built only for the mask to drop it. `slack` widens the plot upwards
/// and downwards by the stroke, so a line lying on the edge keeps the half of it that shows.
pub(super) fn clip(a: Pt, b: Pt, plot: PlotRect, slack: f32) -> Option<(Pt, Pt)> {
    if ![a.0, a.1, b.0, b.1].iter().all(|v| v.is_finite()) {
        return None;
    }
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    // Liang–Barsky: the share of the segment on the inner side of each of the four edges.
    let (mut from, mut to) = (0.0f32, 1.0f32);
    for (d, room) in [
        (-dx, a.0 - plot.left),
        (dx, plot.right - a.0),
        (-dy, a.1 - (plot.top - slack)),
        (dy, plot.bottom + slack - a.1),
    ] {
        if d == 0.0 {
            if room < 0.0 {
                return None;
            }
        } else if d < 0.0 {
            from = from.max(room / d);
        } else {
            to = to.min(room / d);
        }
    }
    let at = |k: f32| (a.0 + dx * k, a.1 + dy * k);
    (from <= to).then_some((at(from), at(to)))
}

#[cfg(test)]
mod tests;
