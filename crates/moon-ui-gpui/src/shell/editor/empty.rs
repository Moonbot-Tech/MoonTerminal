//! The empty drop target and a non-interactive placeholder for panels still being created.

use gpui::*;
use moon_ui::{MoonPalette, h_flex, v_flex};
use rust_i18n::t;

use crate::{design, persistence::panel_meta};

/// A large accent outline makes the first drop surface legible even with the AUTO rail open.
pub(super) fn workspace(height: Pixels, p: MoonPalette, cx: &App) -> Div {
    let compact = height < px(124.);
    let content = if compact {
        h_flex().px(px(6.))
    } else {
        v_flex()
    };
    div()
        .absolute()
        .inset(px(8.))
        .border_2()
        .border_dashed()
        .debug_selector(|| "editor-empty".into())
        .rounded(px(8.))
        .overflow_hidden()
        .border_color(design::moon_alpha(p.accent, 0.45))
        .bg(rgb(p.shell))
        .flex()
        .items_center()
        .justify_center()
        .child(
            content
                .max_w_full()
                .items_center()
                .gap(px(if compact { 8. } else { 12. }))
                .child(
                    svg()
                        .path("icons/layout-dashboard.svg")
                        .flex_none()
                        .size(px(if compact { 32. } else { 40. }))
                        .text_color(rgb(p.accent)),
                )
                .child(
                    div()
                        .debug_selector(|| "editor-empty-label".into())
                        .min_w_0()
                        .max_w_full()
                        .text_center()
                        .font_family(design::ui_font())
                        .text_size(design::t_body_step_px(cx, if compact { 1. } else { 5. }))
                        .line_height(px(if compact { 18. } else { 22. }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.text))
                        .child(t!("editor.empty").to_string()),
                ),
        )
}

/// Draw no sample figures when a panel has no view yet.
pub(super) fn placeholder(name: &str, p: MoonPalette, cx: &App) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(p.panel))
        .text_size(design::t_caption(cx))
        .font_family(design::ui_font())
        .text_color(rgb(p.text_muted))
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(panel_meta::panel_title(name)),
        )
}
