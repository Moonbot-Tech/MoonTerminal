//! The Level tab: a grid of coins near their levels. Not built yet — the tab holds one sentence.

use gpui::*;
use moon_ui::{MoonPalette, v_flex};
use rust_i18n::t;

use super::tabs::ScreenerPage;
use crate::design;

/// The Level tab's page.
pub(super) struct LevelView {
    focus: FocusHandle,
}

impl LevelView {
    /// An empty page.
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
        }
    }
}

impl ScreenerPage for LevelView {
    /// Nothing runs here yet, so there is nothing to stop or to catch up on.
    fn set_shown(&mut self, _shown: bool, _cx: &mut Context<Self>) {}
}

impl Focusable for LevelView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for LevelView {
    /// Say what will be here, in the middle of the page.
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .items_center()
            .justify_center()
            .font_family(design::ui_font())
            .text_size(design::t_body(cx))
            .text_color(rgb(p.text_muted))
            .child(t!("screener.level.empty").to_string())
    }
}
