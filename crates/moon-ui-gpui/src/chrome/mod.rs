//! Window chrome: the custom title-bar/header and the header clock widget.

pub(crate) mod clock;
pub(crate) mod controls;
pub(crate) mod lite;
pub(crate) mod market_badge;
pub(crate) mod quiet;
pub(crate) mod terminal_chrome;

/// The same label can occupy different space in a differently scaled or themed window.
#[derive(PartialEq)]
pub(crate) struct MeasureStyle {
    scale: f32,
    zoom: f32,
    rem: gpui::Pixels,
    locale: String,
    theme: moon_ui::MoonThemeTokens,
    fonts: [u64; 2],
}

impl MeasureStyle {
    /// Resolve both font families after the window has installed its own presentation.
    pub(crate) fn read(window: &gpui::Window, cx: &gpui::App) -> Self {
        Self {
            scale: window.scale_factor(),
            zoom: window.content_zoom(),
            rem: window.rem_size(),
            locale: rust_i18n::locale().to_string(),
            theme: moon_ui::MoonTheme::active_tokens(cx),
            fonts: [false, true].map(|mono| {
                crate::design::text_metrics_key_zoomed(cx, crate::design::BODY_TEXT, 500., mono)
            }),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
