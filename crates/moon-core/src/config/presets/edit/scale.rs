//! Limits for the workspace zoom. The editor itself uses the application's zoom.

/// The slider and the portable file share the same discrete percentage grid.
pub const MIN: u16 = 50;
pub const MAX: u16 = 200;
pub const STEP: u16 = 5;

/// An off-grid or out-of-range file value is damaged, not a request for the nearest endpoint.
pub fn valid(percent: u16) -> bool {
    (MIN..=MAX).contains(&percent) && percent.is_multiple_of(STEP)
}

/// Snap a continuous UI value to a slider tick, including a non-standard Settings scale.
pub fn snap(percent: f32) -> u16 {
    ((percent / STEP as f32).round() as u16).clamp(MIN / STEP, MAX / STEP) * STEP
}

/// The whole native client area in logical pixels. The edit strip leaves on save.
/// The fixed footprint at 100% covers the folded toolbar and the workspace bars.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScaleRoom {
    pub available: [f32; 2],
    pub fixed: [f32; 2],
}

impl ScaleRoom {
    /// Skip candidates already ruled out by the toolbar or the height. The header has
    /// variable-width captions, so measure it in the viewport of each remaining tick.
    pub fn largest_with_header(self, mut measure: impl FnMut(f32) -> f32) -> Option<u16> {
        let upper = self.largest()?;
        (MIN..=upper).step_by(STEP as usize).rev().find(|&percent| {
            let width = self.available[0];
            let need = measure(width / (percent as f32 / 100.));
            fits(width, need, percent)
        })
    }

    /// Compare complete pixels on both axes. Return no choice when even the first tick clips.
    pub fn largest(self) -> Option<u16> {
        (MIN..=MAX).step_by(STEP as usize).rev().find(|&percent| {
            self.available
                .into_iter()
                .zip(self.fixed)
                .all(|(available, need)| fits(available, need, percent))
        })
    }
}

/// A visible fraction of the last pixel still consumes a whole native pixel.
fn fits(available: f32, need: f32, percent: u16) -> bool {
    available.is_finite()
        && need.is_finite()
        && need > 0.
        && (need * percent as f32 / 100.).ceil() <= available
}

#[cfg(test)]
mod tests;
