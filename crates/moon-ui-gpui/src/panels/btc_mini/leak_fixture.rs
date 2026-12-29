//! Bypass asynchronous history reads while retaining the production caption and plot.

use super::{BtcMiniPanel, Line, body};
use gpui::{AnyElement, App, IntoElement, Window};

impl BtcMiniPanel {
    /// The public ticker must stay legible in a nonempty chart.
    pub(crate) fn market_fixture(
        samples: Vec<(i64, f32)>,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let line = Line {
            samples,
            day: Some(61000.),
        };
        body(
            "BTCUSDT".into(),
            None,
            line.into(),
            Some(0.01),
            moon_ui::MoonPalette::active(cx).green,
            window,
            cx,
        )
        .into_any_element()
    }
}
