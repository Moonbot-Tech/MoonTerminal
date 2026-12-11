//! The Screener window's floor: the narrowest window whose bottom bar still shows every control.
//!
//! The window is meant to sit beside a chart on one monitor, so it may be dragged as narrow as its
//! bottom bar allows (#1423). The bar is one row that does not wrap: below its natural width the
//! controls clip. The floor is therefore measured from the bar's own parts, with the same functions
//! and constants the bar is drawn with, in the locale and the font size the window opens under.
//! It is not derived from the columns: two narrow columns would leave no room for the bar's
//! controls, and the table scales its columns down or scrolls on its own.
//!
//! The OS takes the floor once, when the window opens. A Font slider moved while the Screener is
//! open widens the bar without moving the floor until the window is opened again.

use gpui::{App, Pixels, Size, px, size};
use moon_ui::MoonButtonSize;

use super::scan::{APPROACH_BOX_W, SCAN_GAP, calculate_label};
use super::{BAR_GAP, BAR_PAD_X, FILTER_BOX_W, MIN_WINDOW_HEIGHT, filters_trigger_w};
use crate::controls::{CORE_COMBO_TRIGGER_W, trigger_fit};
use crate::design;

/// Weight of the semibold `=` the bar shows in exact-ticker mode.
const EXACT_MARK_WEIGHT: f32 = 600.0;

/// Smallest window the Screener's native host accepts: as wide as the bottom bar, never shorter
/// than [`MIN_WINDOW_HEIGHT`].
///
/// Args:
///     cx: Application context supplying the active locale's captions and the theme's metrics.
///
/// Returns:
///     The minimum window size, rounded up to a whole pixel.
pub(in crate::screener) fn min_window_size(cx: &App) -> Size<Pixels> {
    size(px(bottom_bar_width(cx).ceil()), MIN_WINDOW_HEIGHT)
}

/// Width of the bottom bar with every control it can show at once whole, in pixels.
///
/// The controls that come and go with a mode the trader picks are reserved, not skipped: the
/// exact-ticker `=` and the approach box with its `%`. A floor measured without them would clip the
/// controls right of them the moment they appear. Three children are not reserved, because they
/// yield instead: the flexible gap, the coin count (it ellipsizes, its text kept in a tooltip), and
/// the scope marker's tail after it (it clips by design). A running Calculate's `done / total` is
/// not reserved either: it takes the count's room first and clips after that. Each of the three
/// still costs its gap.
///
/// Args:
///     cx: Application context supplying the active locale's captions and the theme's metrics.
pub(super) fn bottom_bar_width(cx: &App) -> f32 {
    let parts = bar_parts(cx);
    let gaps = parts.len().saturating_sub(1) as f32;
    2.0 * design::ui_value(cx, BAR_PAD_X)
        + parts.iter().sum::<f32>()
        + gaps * design::ui_value(cx, BAR_GAP)
}

/// Width of each direct child of the bottom bar, in the bar's order, in pixels.
///
/// One entry per child, because the bar puts one gap between each two of them.
fn bar_parts(cx: &App) -> Vec<f32> {
    let size = MoonButtonSize::density(cx);
    vec![
        // The core selector: a fixed design width, scaled as the component scales it.
        CORE_COMBO_TRIGGER_W * trigger_fit::design_scale(cx, size),
        // The Filters button, at the one width it keeps whatever it reads.
        filters_trigger_w(cx) * trigger_fit::design_scale(cx, size),
        FILTER_BOX_W,
        design::mono_body_text_width(cx, "=", EXACT_MARK_WEIGHT),
        FILTER_BOX_W,
        scan_controls_width(cx, size),
        // The flexible gap, the count and the scope tail, each yielding to nothing.
        0.0,
        0.0,
        0.0,
        design::glyph_btn_w(cx),
    ]
}

/// Width of the auto-figures controls with the approach box shown and Calculate idle, in pixels.
fn scan_controls_width(cx: &App, size: MoonButtonSize) -> f32 {
    let gap = design::ui_value(cx, SCAN_GAP);
    let percent = design::mono_body_text_width(cx, "%", 400.0);
    // Three children: the approach box, its `%`, and the button.
    design::ui_value(cx, APPROACH_BOX_W) + gap + percent + gap + calculate_width(cx, size)
}

/// Width reserved for the Calculate button: its idle caption, in pixels.
///
/// Measured as a caret trigger of the same size: that is the component's own text measurement,
/// and the caret it adds is wider than the difference between the two controls' paddings, so the
/// estimate errs wide, never narrow (`tests` holds the drawn button to it).
pub(super) fn calculate_width(cx: &App, size: MoonButtonSize) -> f32 {
    trigger_fit::natural_px(cx, &calculate_label(None), size)
}

#[cfg(test)]
mod tests;
