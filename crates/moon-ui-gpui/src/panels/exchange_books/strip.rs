//! Snap the strip to complete venues, including when a long override changes the page size.

use gpui::{Pixels, ScrollDelta, ScrollHandle, ScrollWheelEvent, TouchPhase, point, px};

/// Accumulate sub-column touchpad deltas across renders. A discrete wheel notch still
/// advances immediately, while a zero-distance phase marker never advances the strip.
#[derive(Default)]
pub(super) struct Wheel(f32);

impl Wheel {
    /// Return the signed number of steps earned by this event, limited to a single venue.
    fn advance(&mut self, event: &ScrollWheelEvent) -> isize {
        if matches!(event.touch_phase, TouchPhase::Started | TouchPhase::Ended) {
            self.0 = 0.;
        }
        let delta = event.delta.pixel_delta(px(super::view::COLUMN_W));
        let distance = f32::from(if delta.x.abs() > delta.y.abs() {
            delta.x
        } else {
            delta.y
        });
        if distance == 0. {
            return 0;
        }
        if self.0 * distance < 0. {
            self.0 = 0.;
        }
        self.0 += distance;
        if self.0.abs() < super::view::COLUMN_W {
            return 0;
        }
        let step = -self.0.signum() as isize;
        self.0 = if matches!(event.delta, ScrollDelta::Lines(_)) {
            0.
        } else {
            self.0 % super::view::COLUMN_W
        };
        step
    }
}

#[cfg(test)]
mod tests;

/// Prefix boundaries in scroll coordinates and the fitted width of every column.
pub(super) struct Strip {
    pub widths: Vec<f32>,
    offsets: Vec<f32>,
    first: usize,
}

impl Strip {
    /// Pick the nearest column boundary. Fill spare width equally only among columns that
    /// can use the equal share, reserving exact minima for the remaining amount overrides.
    pub fn fit(mut widths: Vec<f32>, viewport: f32, scale: f32, scroll: &ScrollHandle) -> Self {
        // GPUI snaps authored widths before layout. Perform both fitting and prefix sums
        // in device pixels, then return to content space only at the API boundary.
        let viewport = (viewport * scale).round().max(1.);
        for width in &mut widths {
            *width = (*width * scale).round().min(viewport);
        }
        // A single-slot viewport must keep its entire scroll range in full-width steps.
        if viewport < 2. * (super::view::COLUMN_W * scale).round() {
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
        let position = -f32::from(scroll.offset().x) * scale;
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
        // Snap cumulative boundaries. Rounding each share independently can leave the
        // last book half a pixel outside the viewport and make it non-actionable.
        let mut edge = 0.0_f32;
        for width in visible {
            let left = edge.round();
            edge += width.max(share);
            *width = edge.round() - left;
        }
        for value in widths.iter_mut().chain(&mut offsets) {
            *value /= scale;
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
    pub fn step(&self, event: &ScrollWheelEvent, wheel: &mut Wheel) -> Option<Pixels> {
        if self.offsets.len() <= 1 {
            return None;
        }
        let next = self.first.checked_add_signed(wheel.advance(event))?;
        self.offsets.get(next).map(|w| -px(*w))
    }
}
