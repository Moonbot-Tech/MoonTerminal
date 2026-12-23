//! Compact header geometry and window decoration choices.

use super::*;

/// Ceiling for a header selector label (core, manual strategy).
///
/// Those pills size to their content and both names are arbitrary user text, so without a ceiling
/// one long name pushes the right-hand cluster — clock and window controls included — off the
/// window. Matches the other selectors' ceiling; the full name stays in the open menu.
/// This is the unscaled width passed through [`font_w`].
pub const HEADER_LABEL_MAX_W: f32 = 260.0;

const HEADER_UPDATE_LABEL_MIN_W: f32 = 900.;
const HEADER_SINGLE_ROW_MIN_W: f32 = 500.;

/// Content width used to budget short header names at high zoom or on small displays.
pub(crate) const COMPACT_HEADER_W: f32 = 520.;

/// Keep both account identity and the two selectors reachable at maximum content zoom.
pub fn header_stacked(cx: &App, width: f32) -> bool {
    width < font_w(cx, HEADER_SINGLE_ROW_MIN_W)
}

/// The update action remains available as an icon below the label breakpoint.
pub fn header_update_label_visible(cx: &App, width: f32) -> bool {
    width >= font_w(cx, HEADER_UPDATE_LABEL_MIN_W)
}

/// Transparent macOS titlebars keep native traffic-light buttons over the client
/// area. Keep terminal chrome content and drag hitboxes out of that strip.
pub fn titlebar_leading_inset() -> f32 {
    if cfg!(target_os = "macos") {
        76.0
    } else {
        HEADER_PAD_X
    }
}

pub fn show_custom_window_controls() -> bool {
    !cfg!(target_os = "macos")
}

pub fn platform_window_decorations() -> Option<WindowDecorations> {
    if cfg!(target_os = "linux") {
        Some(WindowDecorations::Client)
    } else {
        None
    }
}
