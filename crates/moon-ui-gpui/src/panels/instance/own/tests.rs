//! Inspect the publication the live view supplied to MoonUI, without resolving another one.

use super::{ButtonState, OwnPanel};

thread_local! {
    /// Record the drawing inputs of the placed button independently of the editor controls.
    static FACE: std::cell::Cell<Option<(moon_ui::MoonPalette, f32)>> = const { std::cell::Cell::new(None) };
}

impl OwnPanel {
    /// A preview can share the window with an inspector using a different theme and scale.
    pub(crate) fn record_face(id: &str, palette: moon_ui::MoonPalette, cx: &gpui::App) {
        if id == "own-panel" {
            FACE.set(Some((palette, crate::design::ui_value(cx, 1.))));
        }
    }

    /// Read the last actual draw once so a stale sample cannot satisfy the next frame.
    pub(crate) fn take_face() -> Option<(moon_ui::MoonPalette, f32)> {
        FACE.take()
    }

    /// A stale face must fail the test even when the backend already knows the new address.
    pub(crate) fn painted_button(&self) -> &ButtonState {
        self.last_button
            .as_ref()
            .expect("button rendered by the dock")
    }
}
