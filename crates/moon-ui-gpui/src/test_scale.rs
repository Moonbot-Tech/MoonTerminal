//! Test windows at the scales a real display runs at.
//!
//! GPUI's test platform reports a fixed scale of 2, which hides everything a fractional scale
//! rounds. The window's content zoom multiplies it, so half a zoom draws at a real 100 %.

use gpui::{Bounds, Pixels, Render, TestAppContext, VisualTestContext, px, size};

/// The display scales a layout is checked at: 100, 125, 150 and 175 %.
pub(crate) const DISPLAY_SCALES: [f32; 4] = [1.0, 1.25, 1.5, 1.75];

/// Scale the test platform reports for every window.
const PLATFORM_SCALE: f32 = 2.0;

/// Draw `view` in a window of `width` by `height` layout pixels at a real display `scale`, under
/// the Light theme.
pub(crate) fn draw_at<V: Render>(
    cx: &mut TestAppContext,
    (width, height): (f32, f32),
    scale: f32,
    view: V,
) -> VisualTestContext {
    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(
                moon_core::config::UiThemeMode::Light,
                1.0,
            ),
            app,
        )
    });
    let zoom = scale / PLATFORM_SCALE;
    let window = cx.open_window(size(px(width * zoom), px(height * zoom)), |_, _| view);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.update(|window, cx| {
        window.set_content_zoom(zoom, cx);
        assert_eq!(window.scale_factor(), scale, "the zoom sets the scale");
    });
    for _ in 0..3 {
        visual.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }
    visual
}

/// Bounds of the element drawn under `selector`.
pub(crate) fn bounds_of(visual: &mut VisualTestContext, selector: String) -> Bounds<Pixels> {
    // `debug_bounds` takes a `'static` selector; these are built per run.
    let selector: &'static str = Box::leak(selector.into_boxed_str());
    visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"))
}
