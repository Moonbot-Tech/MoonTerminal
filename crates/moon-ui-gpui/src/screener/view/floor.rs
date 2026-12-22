//! The Screener window's floor: the narrowest window whose control bar still shows every control.
//!
//! The window is meant to sit beside a chart on one monitor, so it may be dragged as narrow as its
//! control bar allows (#1423). The bar is one row that does not wrap: below its natural width the
//! controls clip. The floor is therefore measured from the bar's own parts, with the same functions
//! and constants the bar is drawn with, in the locale and the font size the window opens under.
//! The floor does not follow the columns: a table with no room for them scrolls sideways.
//!
//! The OS takes the floor once, when the window opens. A Font slider moved while the Screener is
//! open widens the bar without moving the floor until the window is opened again.

use gpui::{App, Pixels, Size, Window, px, size};
use moon_ui::MoonButtonSize;

use super::{
    BAR_GAP, BAR_PAD_X, FILTER_BOX_W, MIN_WINDOW_HEIGHT, bar_switch_w, filters_trigger_w,
    switch_captions,
};
use crate::controls::{CORE_COMBO_TRIGGER_W, trigger_fit};
use crate::design;
use crate::screener::volumes::{Home, trigger_px};

/// Weight of the semibold `=` the bar shows in exact-ticker mode.
const EXACT_MARK_WEIGHT: f32 = 600.0;

/// The narrowest MoonUI's table draws a column whatever it holds, in pixels. What the values of a
/// column need is more (`super::super::table::widths`).
pub(in crate::screener) const MIN_COLUMN_W: f32 = 40.0;
/// What the table gets over that limit, in pixels.
const COLUMNS_SLACK_W: f32 = 20.0;
/// The most columns [`columns_floor`] keeps room for: as many as the window was first shipped with,
/// which most traders who had it by then still show.
const ROOM_FOR_COLUMNS: usize = 16;

/// Smallest window the Screener's native host accepts: as wide as the control bar and as tall as
/// [`MIN_WINDOW_HEIGHT`].
///
/// Args:
///     cx: Application context supplying the active locale's captions and the theme's metrics.
///
/// Returns:
///     The minimum window size, rounded up to a whole pixel.
pub(in crate::screener) fn min_window_size(cx: &App) -> Size<Pixels> {
    size(px(control_bar_width(cx, false).ceil()), MIN_WINDOW_HEIGHT)
}

/// The least room a table of `count` columns is left beside the preview, in pixels, up to
/// [`ROOM_FOR_COLUMNS`]: more of them ask for no more than that. The values of the columns need more, and
/// past it the table scrolls sideways: a floor of what they need would take the preview, and the width
/// the trader gave it, out of a window that shows both.
pub(super) fn columns_floor(count: usize) -> f32 {
    count.min(ROOM_FOR_COLUMNS) as f32 * MIN_COLUMN_W + COLUMNS_SLACK_W
}

/// Width of the control bar with every control it can show at once whole, in pixels.
///
/// The exact-ticker `=`, which comes and goes with what is typed, is reserved, not skipped: a floor
/// measured without it would clip the controls right of it the moment it appears. Three children are
/// not reserved, because they yield instead: the flexible gap, the coin count (it ellipsizes, its
/// text kept in a tooltip), and the scope marker's tail after it (it clips by design). Each of the
/// three still costs its gap.
///
/// Args:
///     cx: Application context supplying the active locale's captions and the theme's metrics.
///     captioned: Whether the switches have their captions and the least volume its name. The window
///         may be narrower than that ([`bar_is_captioned`]): they are ticks and a number alone there.
fn control_bar_width(cx: &App, captioned: bool) -> f32 {
    let parts = bar_parts(cx, captioned);
    let gaps = parts.len().saturating_sub(1) as f32;
    2.0 * design::ui_value(cx, BAR_PAD_X)
        + parts.iter().sum::<f32>()
        + gaps * design::ui_value(cx, BAR_GAP)
}

/// Whether the window has room for the control bar with its captions.
pub(in crate::screener) fn bar_is_captioned(window: &Window, cx: &App) -> bool {
    f32::from(window.viewport_size().width) >= control_bar_width(cx, true)
}

/// Width of each direct child of the control bar, in the bar's order, in pixels.
///
/// One entry per child, because the bar puts one gap between each two of them; the switches, a child
/// together, stand as far apart.
fn bar_parts(cx: &App, captioned: bool) -> Vec<f32> {
    let size = MoonButtonSize::density(cx);
    let [preview, news] =
        switch_captions().map(|caption| bar_switch_w(captioned.then_some(&caption), cx));
    vec![
        // The core selector: a fixed design width, scaled as the component scales it.
        CORE_COMBO_TRIGGER_W * trigger_fit::design_scale(cx, size),
        // The Filters button, at the one width it keeps whatever it reads.
        filters_trigger_w(cx) * trigger_fit::design_scale(cx, size),
        FILTER_BOX_W,
        design::mono_body_text_width(cx, "=", EXACT_MARK_WEIGHT),
        trigger_px(Home::Coins, captioned, cx),
        // The flexible gap, the count and the scope tail, each yielding to nothing.
        0.0,
        0.0,
        0.0,
        preview,
        news,
        design::glyph_btn_w(cx),
    ]
}

#[cfg(test)]
mod tests;
