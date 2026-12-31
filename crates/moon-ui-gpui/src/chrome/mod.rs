//! Window chrome: the custom title-bar/header and the header clock widget.

pub(crate) mod clock;
pub(crate) mod controls;
pub(crate) mod lite;
pub(crate) mod market_badge;
pub(crate) mod quiet;
pub(crate) mod terminal_chrome;

/// Shell replay and label measurement must agree on the window's presentation.
#[derive(PartialEq)]
pub(crate) struct Presentation {
    scale: f32,
    zoom: f32,
    rem: gpui::Pixels,
    locale: String,
    theme: moon_ui::MoonThemeTokens,
}

impl Presentation {
    /// Read the effective theme and geometry inside the current window.
    pub(crate) fn read(window: &gpui::Window, cx: &gpui::App) -> Self {
        Self {
            scale: window.scale_factor(),
            zoom: window.content_zoom(),
            rem: window.rem_size(),
            locale: rust_i18n::locale().to_string(),
            theme: moon_ui::MoonTheme::active_tokens(cx),
        }
    }
}

/// Passive measurements also depend on the resolved proportional and fixed-width fonts.
#[derive(PartialEq)]
pub(crate) struct MeasureStyle {
    presentation: Presentation,
    fonts: [u64; 2],
}

impl MeasureStyle {
    /// Resolve both families only for measurements, keeping replay independent of font lookup.
    pub(crate) fn read(window: &gpui::Window, cx: &gpui::App) -> Self {
        Self {
            presentation: Presentation::read(window, cx),
            fonts: measurement_fonts(cx),
        }
    }
}

/// Header fitting and zoom validation sample the same two control fonts.
fn measurement_fonts(cx: &gpui::App) -> [u64; 2] {
    [false, true].map(|mono| {
        crate::design::text_metrics_key_zoomed(cx, crate::design::BODY_TEXT, 500., mono)
    })
}

#[cfg(test)]
pub(crate) mod tests;
