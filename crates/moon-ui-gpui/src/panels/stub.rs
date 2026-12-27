//! Fallback for an unknown panel name restored in a detached window.

use gpui::*;
use moon_ui::MoonPalette;
use rust_i18n::t;

pub struct StubPanel {
    title: SharedString,
    focus: FocusHandle,
}

impl StubPanel {
    pub fn new(title: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            title: title.into(),
            focus: cx.focus_handle(),
        }
    }
}

impl Focusable for StubPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for StubPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        div()
            .id("?")
            .size_full()
            .p_4()
            .track_focus(&self.focus)
            .text_color(rgb(p.text_soft))
            .child(t!("dock.stub_soon", name = self.title).to_string())
    }
}
