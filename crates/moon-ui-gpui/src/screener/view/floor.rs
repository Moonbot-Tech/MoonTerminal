//! The Screener window's floor: the narrowest window whose bottom bar still shows every control and
//! whose shipped columns still fit.
//!
//! The window is meant to sit beside a chart on one monitor, so it may be dragged as narrow as its
//! bottom bar allows (#1423). The bar is one row that does not wrap: below its natural width the
//! controls clip. The floor is therefore measured from the bar's own parts, with the same functions
//! and constants the bar is drawn with, in the locale and the font size the window opens under.
//! The shipped columns are the other half: the table scales a column down to a limit and scrolls past
//! it, and the view every trader starts with must not need scrolling. A trader who adds columns takes
//! the scroll with them: the floor does not follow his choice, nor drop below the bar for two columns.
//!
//! The OS takes the floor once, when the window opens. A Font slider moved while the Screener is
//! open widens the bar without moving the floor until the window is opened again.

use gpui::{App, Pixels, Size, px, size};
use moon_ui::MoonButtonSize;

use super::super::table::DEFAULT_COLS;
use super::{BAR_GAP, BAR_PAD_X, FILTER_BOX_W, MIN_WINDOW_HEIGHT, filters_trigger_w};
use crate::controls::{CORE_COMBO_TRIGGER_W, trigger_fit};
use crate::design;

/// Weight of the semibold `=` the bar shows in exact-ticker mode.
const EXACT_MARK_WEIGHT: f32 = 600.0;

/// The narrowest MoonUI's table draws a column before it scrolls, in pixels.
const MIN_COLUMN_W: f32 = 40.0;
/// What the shipped columns get over that limit, in pixels. The table gives it to the widest of them,
/// and the Exchange cell needs it to keep its logo beside the caption.
const COLUMNS_SLACK_W: f32 = 20.0;

/// Smallest window the Screener's native host accepts: as wide as the bottom bar or the shipped
/// columns, whichever needs more, never shorter than [`MIN_WINDOW_HEIGHT`].
///
/// Args:
///     cx: Application context supplying the active locale's captions and the theme's metrics.
///
/// Returns:
///     The minimum window size, rounded up to a whole pixel.
pub(in crate::screener) fn min_window_size(cx: &App) -> Size<Pixels> {
    let columns = DEFAULT_COLS.len() as f32 * MIN_COLUMN_W + COLUMNS_SLACK_W;
    let width = bottom_bar_width(cx).max(columns).ceil();
    size(px(width), MIN_WINDOW_HEIGHT)
}

/// Width of the bottom bar with every control it can show at once whole, in pixels.
///
/// The exact-ticker `=`, which comes and goes with what is typed, is reserved, not skipped: a floor
/// measured without it would clip the controls right of it the moment it appears. Three children are
/// not reserved, because they yield instead: the flexible gap, the coin count (it ellipsizes, its
/// text kept in a tooltip), and the scope marker's tail after it (it clips by design). Each of the
/// three still costs its gap.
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
        // The flexible gap, the count and the scope tail, each yielding to nothing.
        0.0,
        0.0,
        0.0,
        design::glyph_btn_w(cx),
    ]
}

#[cfg(test)]
mod tests;
