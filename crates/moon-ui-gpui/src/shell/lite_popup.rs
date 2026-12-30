//! Preset selection, transfer and editing entry points share one header popup.

pub(crate) mod picker;
mod presets;
pub(super) use presets::Picker;
pub(crate) use presets::active_name;

#[cfg(test)]
mod tests;

use gpui::*;
use moon_ui::MoonPalette;
use rust_i18n::t;

use super::Shell;
use crate::design;

/// Leave room for the frame and the fitted popover inset on narrow windows.
pub(crate) fn popup_width(viewport: f32, cx: &App) -> f32 {
    (design::ui_value(cx, 600.) + 28.).min((viewport - 24.).max(1.))
}

impl Shell {
    /// Keep every layout change behind the draft, with the current preset still selectable.
    pub(crate) fn preset_picker_content(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let picker = self.preset_picker(p, window, cx);
        let mut title = t!("presets.title").to_string();
        if self.applied_workspace_mode == moon_core::config::WorkspaceMode::AutoTrading {
            title.push_str(&format!(" · {}", t!("presets.auto_scope")));
        }
        picker::body(cx)
            .id("lite-settings-popup")
            .debug_selector(|| "preset-picker-body".into())
            .w_full()
            .max_h(px(
                (f32::from(window.viewport_size().height) - 84.).max(100.)
            ))
            .overflow_y_scroll()
            .track_scroll(&self.picker.popup)
            .child(picker::heading(
                title,
                "header-preset-close",
                cx.listener(|this, _ev, window, cx| this.set_preset_picker_open(false, window, cx)),
                p,
                cx,
            ))
            .child(picker)
            .into_any_element()
    }
}
