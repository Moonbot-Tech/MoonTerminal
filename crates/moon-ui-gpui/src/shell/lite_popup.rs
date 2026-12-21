//! The workspace picker and the existing per-control preview editor share one header popup.

mod presets;
pub(super) use presets::Picker;
pub(crate) use presets::active_name;

#[cfg(test)]
mod tests;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonCheckbox, MoonPalette, MoonStepper, h_flex, v_flex,
};
use rust_i18n::t;

use super::Shell;
use crate::chrome::lite::{LiteControl, LiteKind, LitePreviewCtx, LiteSection};
use crate::design;
use crate::panels::{popup_close_button, popup_group, popup_title};

/// Checkbox column width, font-scaled units.
const CHECK_W: f32 = 22.0;

/// Name column width, font-scaled units: a short control name; a longer one truncates.
const NAME_W: f32 = 132.0;

/// Preview column width, font-scaled units: an icon button, a pill, a short readout or a stepper.
/// A wider control (the manual-strategy buttons) is clipped to it, never spilling into the next
/// column.
const PREVIEW_W: f32 = 176.0;

/// Gap between the columns of a half and the padding at its two ends, font-scaled units.
const COL_GAP: f32 = 6.0;

/// One half of a table row: three columns, the gaps between them and the padding at both ends.
const HALF_W: f32 = CHECK_W + NAME_W + PREVIEW_W + 4.0 * COL_GAP;

/// Popup content width in logical pixels: two halves and the rule between them inside a group
/// frame (`POPUP_GROUP_INSET`: its padding and border on both sides).
pub(crate) const CONTENT_W: f32 = 2.0 * HALF_W + 1.0 + crate::panels::common::POPUP_GROUP_INSET;

/// Leave space for the popover's viewport margin and its own border.
pub(crate) fn popup_width(viewport: f32, cx: &App) -> f32 {
    (f32::from(design::font_w_px(cx, CONTENT_W)) + 28.).min((viewport - 24.).max(1.))
}

/// Stack the preview when preserving its width would leave no room for a readable label.
fn stack_preview(inner: f32, cx: &App) -> bool {
    inner
        < f32::from(design::font_w_px(
            cx,
            CHECK_W + PREVIEW_W + 4. * COL_GAP + 44.,
        ))
}

/// In Full, start editing from every visible control and the complete button strips.
/// Enabling overrides must not hide unrelated controls or change the shortcut policy.
fn editable(mut cfg: moon_core::config::LiteCfg) -> moon_core::config::LiteCfg {
    if !cfg.on {
        cfg.on = true;
        for control in LiteControl::ALL {
            if matches!(control.kind(), LiteKind::Toggle) {
                cfg.set_shown(control.key(), control.lite_default(), true);
            }
        }
        cfg.set_size_buttons(moon_core::config::lite::SIZE_BUTTONS_MAX);
        cfg.set_sell_buttons(moon_core::config::lite::SELL_BUTTONS_MAX);
    }
    cfg
}

/// Vertical padding of a row around its tallest cell, UI-scaled units.
const ROW_PAD_Y: f32 = 3.0;

impl Shell {
    /// Build the Lite popup content for the header's Lite button.
    ///
    /// Args:
    ///     p: Active palette.
    ///     cx: Shell context used to read the backend and build the previews.
    ///
    /// Returns:
    ///     The complete popup body.
    pub(crate) fn lite_settings_content(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let width = popup_width(window.viewport_size().width.into(), cx);
        let columns = if width - 26. >= f32::from(design::font_w_px(cx, CONTENT_W)) {
            2
        } else {
            1
        };
        let available = width - 26.;
        let stack = stack_preview(
            available
                - f32::from(design::font_w_px(
                    cx,
                    crate::panels::common::POPUP_GROUP_INSET,
                )),
            cx,
        );
        let (picker, name) = self.preset_picker(p, window, cx);
        let cfg = editable(self.backend.read(cx).lite_cfg(&self.group));
        let (max_order, quote) = self.lite_max_order(cx);
        let ctx = LitePreviewCtx {
            group: &self.group,
            backend: &self.backend,
            shell: cx.entity(),
            search_input: &self.lite_search_preview,
            max_order,
            quote: &quote,
            p,
        };
        let sections = LiteSection::ALL.map(|section| {
            let controls: Vec<_> = LiteControl::ALL
                .into_iter()
                .filter(|c| c.section() == section)
                .collect();
            let rows = controls.len().div_ceil(columns);
            // Row-major pairs, so the table reads left to right in the strip's own order.
            let table = controls.chunks(columns).enumerate().map(|(row, pair)| {
                let left = self.lite_half(pair[0], &cfg, &ctx, p, stack, cx);
                let right = (columns == 2).then(|| match pair.get(1) {
                    Some(&control) => self.lite_half(control, &cfg, &ctx, p, stack, cx),
                    None => lite_empty_half(cx),
                });
                h_flex()
                    .w_full()
                    .items_stretch()
                    .when(row + 1 < rows, |r| {
                        r.border_b_1().border_color(rgb(p.border))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .when(columns == 1, |el| el.w_full())
                            .when(columns == 2, |el| {
                                el.border_r_1().border_color(rgb(p.border_hover))
                            })
                            .child(left),
                    )
                    .children(right)
            });
            popup_group(
                SharedString::from(format!("lite-section-{section:?}")),
                t!(section.title_key()).to_string(),
            )
            .child(v_flex().w_full().children(table))
        });
        let tour_backend = self.backend.clone();
        let tour_shell = cx.entity();
        v_flex()
            .id("lite-settings-popup")
            .w_full()
            .max_h(px(
                (f32::from(window.viewport_size().height) - 84.).max(100.)
            ))
            .overflow_y_scroll()
            .gap(design::ui_px(cx, 8.))
            .child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .items_center()
                    .child(
                        popup_title(t!("presets.title").to_string(), p, cx)
                            .text_size(design::t_body_step_px(cx, 2.))
                            .font_weight(FontWeight::BOLD),
                    )
                    .child(popup_close_button(
                        "header-lite-close",
                        cx.listener(|this, _ev, window, cx| {
                            this.set_lite_settings_open(false, window, cx)
                        }),
                    )),
            )
            .child(picker)
            .child(
                v_flex()
                    .flex_none()
                    .w_full()
                    .gap(design::ui_px(cx, 6.))
                    .child(
                        div()
                            .truncate()
                            .text_size(design::t_body(cx))
                            .text_color(rgb(p.text_muted))
                            .child(t!("presets.controls", name = name).to_string()),
                    )
                    .children(sections),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_none()
                    .justify_end()
                    .gap(design::ui_px(cx, 6.0))
                    // The newcomer tour again, from its first step, whatever its «Don't show
                    // again» says: the popup closes so the tour's first step can point at the eye.
                    .child(
                        MoonButton::new("lite-tour")
                            .label(t!("presets.tour").to_string())
                            .variant(MoonButtonVariant::Soft)
                            .padding_x(12.0)
                            .tooltip(t!("tour.start_tip").to_string())
                            .on_click(move |_, window, app| {
                                tour_shell.update(app, |shell, cx| {
                                    shell.set_lite_settings_open(false, window, cx)
                                });
                                crate::tour::start(&tour_backend, window, app);
                            })
                            .render(),
                    ),
            )
            .into_any_element()
    }

    /// One half of a table row: checkbox, name, preview, each in its fixed column.
    ///
    /// The name and the preview are the way to find the control: a click on either, or Enter /
    /// Space while it holds the focus, closes the popup and flashes the real control in place
    /// (`Shell::lite_show`). A control with nothing to draw right now shows its name and a muted
    /// placeholder, and neither is clickable. A numbered strip has an empty checkbox cell and its
    /// stepper in the preview column; it is always on the toolbar, so its name always reveals.
    fn lite_half(
        &self,
        control: LiteControl,
        cfg: &moon_core::config::LiteCfg,
        ctx: &LitePreviewCtx<'_>,
        p: MoonPalette,
        stack: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = control.key();
        let name = t!(control.label_key()).to_string();
        let (check, picture, present) = match control.kind() {
            LiteKind::Toggle => {
                let check = self.lite_check(control, cfg).into_any_element();
                match control.preview(ctx, cx) {
                    // The real control, drawn by its own builder. A shield over it eats every
                    // click and hover the control itself would take: a preview that toggled Sleep
                    // or opened a popup would be a second, hidden copy of the control rather than
                    // a picture of it. The shield's own click is "show me where it is". The wheel
                    // passes, to scroll the list.
                    Some(preview) => {
                        let shield = div()
                            .id(SharedString::from(format!("lite-shield-{key}")))
                            .absolute()
                            .inset_0()
                            .rounded(design::r_button(cx))
                            .cursor_pointer()
                            .tab_index(0)
                            .hover(move |s| s.bg(design::moon_alpha(p.accent, 0.10)))
                            .focus(move |s| s.border_1().border_color(rgb(p.accent)))
                            // Not `occlude`: that blocks the wheel too, and the list could then be
                            // scrolled only with the pointer off every preview.
                            .block_mouse_except_scroll();
                        let picture = div()
                            // Its own id: every element of the preview hangs under it, so the
                            // copy's state (a popover's focus, a toggle's animation) is keyed apart
                            // from the real one.
                            .id(SharedString::from(format!("lite-preview-{key}")))
                            .relative()
                            .size_full()
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .child(preview)
                            .child(self.lite_reveal_on_activate(shield, control, cx))
                            .into_any_element();
                        (check, picture, true)
                    }
                    None => (
                        check,
                        div()
                            .truncate()
                            .text_size(design::t_caption(cx))
                            .text_color(rgb(p.text_muted))
                            .child(t!("lite.preview_absent").to_string())
                            .into_any_element(),
                        false,
                    ),
                }
            }
            LiteKind::Count { .. } => (
                div().into_any_element(),
                self.lite_stepper(control, cfg),
                true,
            ),
        };
        let name_cell = div()
            .id(SharedString::from(format!("lite-name-{key}")))
            .w_full()
            .truncate()
            .text_size(design::t_body(cx))
            .text_color(rgb(p.text));
        // A truncated name keeps its full text on hover; a name that fits says it twice, which is
        // harmless and cheaper than measuring every label to decide.
        let name_cell = if present {
            self.lite_reveal_on_activate(
                name_cell
                    .cursor_pointer()
                    .tab_index(0)
                    .hover(move |s| s.text_color(rgb(p.accent)))
                    .focus(move |s| s.text_color(rgb(p.accent))),
                control,
                cx,
            )
        } else {
            name_cell
        }
        .tooltip(crate::panels::common::text_tooltip(name.clone()))
        .child(name);
        lite_columns(check, name_cell.into_any_element(), picture, stack, cx)
    }

    /// Make `el` reveal `control` on a click, or on Enter / Space while it holds the focus.
    fn lite_reveal_on_activate(
        &self,
        el: Stateful<Div>,
        control: LiteControl,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key_view = cx.entity();
        let click_view = cx.entity();
        el.on_key_down(move |ev: &KeyDownEvent, window, app| {
            if matches!(ev.keystroke.key.as_str(), "enter" | "space") {
                app.stop_propagation();
                key_view.update(app, |this, cx| this.lite_show(control, window, cx));
            }
        })
        .on_click(move |_, window, app| {
            click_view.update(app, |this, cx| this.lite_show(control, window, cx));
        })
    }

    /// The checkbox of a control Lite shows or hides.
    fn lite_check(&self, control: LiteControl, cfg: &moon_core::config::LiteCfg) -> MoonCheckbox {
        let backend = self.backend.clone();
        let group = self.group.clone();
        let key = control.key();
        let default = control.lite_default();
        MoonCheckbox::new(SharedString::from(format!("lite-check-{key}")))
            .checked(cfg.shows(key, default))
            .on_change(move |value, _window, app| {
                let shown = *value;
                backend.update(app, |b, cx| {
                    b.edit_lite(
                        &group,
                        |c| {
                            *c = editable(std::mem::take(c));
                            c.set_shown(key, default, shown)
                        },
                        cx,
                    )
                });
            })
    }

    /// The stepper of a numbered strip: how many of its buttons Lite shows.
    fn lite_stepper(&self, control: LiteControl, cfg: &moon_core::config::LiteCfg) -> AnyElement {
        let backend = self.backend.clone();
        let group = self.group.clone();
        let key = control.key();
        match control.kind() {
            // A toggle has no count; the caller only asks for a counted strip.
            LiteKind::Toggle => div().into_any_element(),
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
                                &group,
                                |c| {
                                    *c = editable(std::mem::take(c));
                                    match control {
                                        LiteControl::SellButtons => c.set_sell_buttons(count),
                                        _ => c.set_size_buttons(count),
                                    }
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

/// Lay one half of a row out in the three fixed columns, the same widths in every section.
fn lite_columns(
    check: AnyElement,
    name: AnyElement,
    preview: AnyElement,
    stack: bool,
    cx: &App,
) -> AnyElement {
    if stack {
        return v_flex()
            .w_full()
            .min_w_0()
            .py(design::ui_px(cx, ROW_PAD_Y))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(design::ui_px(cx, COL_GAP))
                    .child(check)
                    .child(div().min_w_0().flex_1().child(name)),
            )
            .child(
                div()
                    .w_full()
                    .h(px(design::action_control_h_value(cx)))
                    .overflow_hidden()
                    .child(preview),
            )
            .into_any_element();
    }
    h_flex()
        .max_w_full()
        .min_w_0()
        .w(design::font_w_px(cx, HALF_W))
        .min_h(px(
            design::action_control_h_value(cx) + 2.0 * design::ui_value(cx, ROW_PAD_Y)
        ))
        .items_center()
        .gap(design::font_w_px(cx, COL_GAP))
        .px(design::font_w_px(cx, COL_GAP))
        .child(
            div()
                .flex_none()
                .w(design::font_w_px(cx, CHECK_W))
                .flex()
                .justify_center()
                .child(check),
        )
        .child(
            div()
                .w(design::font_w_px(cx, NAME_W))
                .min_w_0()
                .overflow_hidden()
                .child(name),
        )
        .child(
            div()
                .flex_none()
                .w(design::font_w_px(cx, PREVIEW_W))
                .h(px(design::action_control_h_value(cx)))
                .flex()
                .items_center()
                .overflow_hidden()
                .child(preview),
        )
        .into_any_element()
}

/// The empty right half of a section's last row when the section lists an odd number of controls:
/// the same width, so the vertical rule and the row line run the full table.
fn lite_empty_half(cx: &App) -> AnyElement {
    div()
        .flex_none()
        .w(design::font_w_px(cx, HALF_W))
        .into_any_element()
}
