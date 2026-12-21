//! Snap the strip to complete venues, including when a long override changes the page size.

use gpui::{Pixels, ScrollHandle, ScrollWheelEvent, point, px};

/// Prefix boundaries in scroll coordinates and the fitted width of every column.
pub(super) struct Strip {
    pub widths: Vec<f32>,
    offsets: Vec<f32>,
    first: usize,
}

impl Strip {
    /// Pick the nearest column boundary. Fill spare width equally only among columns that
    /// can use the equal share, reserving exact minima for the remaining amount overrides.
    pub fn fit(mut widths: Vec<f32>, viewport: f32, scroll: &ScrollHandle) -> Self {
        let viewport = viewport.max(1.).round();
        for width in &mut widths {
            *width = width.min(viewport);
        }
        // A single-slot viewport must keep its entire scroll range in full-width steps.
        if viewport < 2. * super::view::COLUMN_W {
            widths.fill(viewport);
        }
        let mut last = widths.len();
        let mut remaining = viewport;
        while last > 0 && widths[last - 1] <= remaining {
            last -= 1;
            remaining -= widths[last];
        }
        let mut offsets = vec![0.];
        for i in 0..last {
            offsets.push(offsets[i] + widths[i]);
        }
        let position = -f32::from(scroll.offset().x);
        let first = offsets
            .windows(2)
            .take_while(|pair| position >= (pair[0] + pair[1]) * 0.5)
            .count();
        let mut end = first;
        let mut sum = 0.;
        while end < widths.len() && sum + widths[end] <= viewport {
            sum += widths[end];
            end += 1;
        }
        let visible = &mut widths[first..end];
        let mut share = viewport / visible.len().max(1) as f32;
        let mut minima = visible.to_vec();
        minima.sort_by(|a, b| b.total_cmp(a));
        let mut available = viewport;
        for (i, w) in minima.iter().enumerate() {
            if *w <= share || i + 1 == minima.len() {
                break;
            }
            available -= w;
            share = available / (minima.len() - i - 1) as f32;
        }
        for width in visible {
            *width = width.max(share);
        }
        scroll.set_offset(point(-px(offsets[first]), px(0.)));
        Self {
            widths,
            offsets,
            first,
        }
    }

    /// Convert either wheel axis to one step. The MoonUI thumb uses the same offsets
    /// through the tracked scroll handle and snaps on the next render.
    pub fn step(&self, event: &ScrollWheelEvent) -> Option<Pixels> {
        if self.offsets.len() <= 1 {
            return None;
        }
        let delta = event.delta.pixel_delta(px(17.));
        let direction = if delta.x.abs() > delta.y.abs() {
            delta.x
        } else {
            delta.y
        };
        let next = if direction < px(0.) {
            self.first + 1
        } else {
            self.first.checked_sub(1)?
        };
        self.offsets.get(next).map(|w| -px(*w))
    }
}
