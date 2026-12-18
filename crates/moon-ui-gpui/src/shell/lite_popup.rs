//! Content of the header's Lite "Controls display" popover.
//!
//! One row per registry entry (`chrome::lite::LiteControl`), grouped by screen strip: a checkbox
//! (or a stepper for a strip of numbered buttons), a LIVE preview of the real control, its name,
//! and «Show». Editing works in both modes; it decides what Lite shows. A Shell method like the
//! sleep popup's, because the previews call builders that take Shell's own entities.

use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonCheckbox, MoonPalette, MoonStepper, h_flex, v_flex,
};
use rust_i18n::t;

use super::Shell;
use crate::chrome::lite::{LiteControl, LiteKind, LitePreviewCtx, LiteSection};
use crate::design;
use crate::panels::{popup_close_button, popup_group, popup_title};

/// Popup content width in logical pixels: selector, a preview wide enough for a six-button strip
/// at the default font, the control's name, and «Show».
pub(crate) const CONTENT_W: f32 = 560.0;

/// Width of the preview cell. A wider control (the manual-strategy buttons) is clipped at its
/// right edge; its left part is the face a newcomer looks for.
const PREVIEW_W: f32 = 260.0;

/// Width of the selector cell — a checkbox, or a stepper for a count.
const SELECTOR_W: f32 = 78.0;

/// Tallest the row list grows before it scrolls, so the popup stays inside a short window.
const LIST_MAX_H: f32 = 460.0;

impl Shell {
    /// Build the Lite popup content for the header's ⚙ popover.
    ///
    /// Args:
    ///     p: Active palette.
    ///     cx: Shell context used to read the backend and build the previews.
    ///
    /// Returns:
    ///     The complete popup body.
    pub(crate) fn lite_settings_content(
        &self,
        p: MoonPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cfg = self.backend.read(cx).lite_cfg();
        let (max_order, quote) = self.lite_max_order(cx);
        let ctx = LitePreviewCtx {
            group: &self.group,
            backend: &self.backend,
            shell: cx.entity(),
            size_input: &self.size_input,
            sell_input: &self.sell_input,
            search_input: &self.lite_search_preview,
            max_order,
            quote: &quote,
            p,
        };
        let sections = LiteSection::ALL.map(|section| {
            let rows = LiteControl::ALL
                .into_iter()
                .filter(|c| c.section() == section)
                .map(|control| self.lite_row(control, &cfg, &ctx, p, cx));
            popup_group(
                SharedString::from(format!("lite-section-{section:?}")),
                t!(section.title_key()).to_string(),
            )
            .children(rows)
        });
        let reset_backend = self.backend.clone();
        v_flex()
            .id("lite-settings-popup")
            // `w_full`: the popover owns the box width (`content_width_font(CONTENT_W)`), see the
            // sleep popup for why restating it here drifts.
            .w_full()
            .gap(design::ui_px(cx, 6.0))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(design::ui_px(cx, 4.0))
                    .child(popup_title(t!("lite.title").to_string(), p, cx))
                    .child(popup_close_button(
                        "header-lite-close",
                        cx.listener(|this, _ev, window, cx| {
                            this.set_lite_settings_open(false, window, cx)
                        }),
                    )),
            )
            .child(
                div()
                    .text_size(design::t_caption(cx))
                    .text_color(rgb(p.text_muted))
                    .child(t!("lite.hint").to_string()),
            )
            .child(
                v_flex()
                    .id("lite-settings-list")
                    .w_full()
                    .max_h(design::ui_px(cx, LIST_MAX_H))
                    .overflow_y_scroll()
                    .gap(design::ui_px(cx, 6.0))
                    .children(sections),
            )
            .child(
                h_flex().w_full().justify_end().child(
                    MoonButton::new("lite-reset")
                        .label(t!("lite.reset").to_string())
                        .variant(MoonButtonVariant::Soft)
                        .padding_x(12.0)
                        .tooltip(t!("lite.reset_tip").to_string())
                        .on_click(move |_, _window, app| {
                            reset_backend
                                .update(app, |b, cx| b.edit_lite(|c| c.reset_to_newcomer(), cx));
                        })
                        .render(),
                ),
            )
            .into_any_element()
    }

    /// One popup row: selector, live preview, name, «Show».
    fn lite_row(
        &self,
        control: LiteControl,
        cfg: &moon_core::config::LiteCfg,
        ctx: &LitePreviewCtx<'_>,
        p: MoonPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = control.key();
        let selector = self.lite_selector(control, cfg);
        // The real control, drawn by its own builder. A shield over it eats every click and
        // hover: a preview that toggled Sleep or opened a popup would be a second, hidden copy of
        // the control rather than a picture of it. The wheel passes, to scroll the list.
        let preview = control.preview(ctx, cx).unwrap_or_else(|| {
            div()
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.text_muted))
                .child(t!("lite.preview_absent").to_string())
                .into_any_element()
        });
        let show_view = cx.entity();
        h_flex()
            .id(SharedString::from(format!("lite-row-{key}")))
            .w_full()
            .items_center()
            .gap(design::ui_px(cx, 8.0))
            .child(
                div()
                    .flex_none()
                    .w(design::font_w_px(cx, SELECTOR_W))
                    .child(selector),
            )
            .child(
                div()
                    // Its own id: every element of the preview hangs under it, so the copy's state
                    // (a popover's focus, a toggle's animation) is keyed apart from the real one.
                    .id(SharedString::from(format!("lite-preview-{key}")))
                    .relative()
                    .flex_none()
                    .w(design::font_w_px(cx, PREVIEW_W))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(preview)
                    .child(
                        div()
                            .id(SharedString::from(format!("lite-shield-{key}")))
                            .absolute()
                            .inset_0()
                            // Not `occlude`: that blocks the wheel too, and the row list could
                            // then be scrolled only with the pointer off every preview.
                            .block_mouse_except_scroll(),
                    ),
            )
            .child(
                // Wraps rather than truncating: the cell is what is left of a fixed-width row, and
                // the longer names in several languages ("Режим АВТО / РУЧНОЙ", "Monitor de
                // ganancias") do not fit one line of it at the default font. A second line is
                // read; an ellipsis hides the very word the operator is looking for.
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .text_size(design::t_body(cx))
                    .text_color(rgb(p.text))
                    .child(t!(control.label_key()).to_string()),
            )
            .child(
                MoonButton::new(SharedString::from(format!("lite-show-{key}")))
                    .label(t!("lite.show").to_string())
                    .variant(MoonButtonVariant::Soft)
                    .padding_x(10.0)
                    .tooltip(t!("lite.show_tip").to_string())
                    .on_click(move |_, window, app| {
                        show_view.update(app, |this, cx| this.lite_show(control, window, cx));
                    })
                    .render(),
            )
            .into_any_element()
    }

    /// The row's selector: a checkbox for a control Lite shows or hides, a stepper for a count.
    fn lite_selector(&self, control: LiteControl, cfg: &moon_core::config::LiteCfg) -> AnyElement {
        let backend = self.backend.clone();
        let key = control.key();
        match control.kind() {
            LiteKind::Toggle { hideable } => {
                let default = control.lite_default();
                MoonCheckbox::new(SharedString::from(format!("lite-check-{key}")))
                    // A control that cannot be hidden is listed ticked and disabled: it is there
                    // for «Show», and the tick says it is always on screen.
                    .checked(!hideable || cfg.shows(key, default))
                    .disabled(!hideable)
                    .on_change(move |value, _window, app| {
                        let shown = *value;
                        backend.update(app, |b, cx| {
                            b.edit_lite(|c| c.set_shown(key, default, shown), cx)
                        });
                    })
                    .into_any_element()
            }
            LiteKind::Count { min, max } => {
                let value = match control {
                    LiteControl::SellButtons => cfg.sell_buttons(),
                    _ => cfg.size_buttons(),
                };
                MoonStepper::new(SharedString::from(format!("lite-count-{key}")))
                    .min(min as f32)
                    .max(max as f32)
                    .step(1.0)
                    .precision(0)
                    .value(value as f32)
                    .on_change(move |value: f32, _window, app| {
                        // The stepper is bounded, but its value is a float: round, then let the
                        // config clamp again — `1..=6` for sizes is the one rule, in moon-core.
                        let count = value.round().max(0.0) as usize;
                        backend.update(app, |b, cx| {
                            b.edit_lite(
                                |c| match control {
                                    LiteControl::SellButtons => c.set_sell_buttons(count),
                                    _ => c.set_size_buttons(count),
                                },
                                cx,
                            )
                        });
                    })
                    .render()
                    .into_any_element()
            }
        }
    }
}
