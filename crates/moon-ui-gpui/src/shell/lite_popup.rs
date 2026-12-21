//! Content of the header's Lite "Controls display" popover.
//!
//! The title row carries the Full/Lite switch (`chrome::lite::lite_mode_toggle`). Under it, one
//! table per screen strip (`chrome::lite::LiteSection`): two halves side by side, split by a
//! vertical rule, each half three strict columns — checkbox, the control's name, a LIVE preview of
//! the real control — and a thin line between rows (the group frame closes the last one). The
//! column widths are the same constants in
//! every section, so all of them line up. A strip of numbered buttons has no checkbox; its stepper
//! takes the preview column. A click on the name or the preview closes the popup and flashes the
//! real control where it stands; the checkbox only toggles. Editing works in both modes; it decides
//! what Lite shows. A Shell method like the sleep popup's, because the previews call builders that
//! take Shell's own entities.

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

/// Tallest the table list grows before it scrolls, so the popup stays inside a short window.
const LIST_MAX_H: f32 = 460.0;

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
        &self,
        p: MoonPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cfg = self.backend.read(cx).lite_cfg(&self.group);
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
            let rows = controls.len().div_ceil(2);
            // Row-major pairs, so the table reads left to right in the strip's own order.
            let table = controls.chunks(2).enumerate().map(|(row, pair)| {
                let left = self.lite_half(pair[0], &cfg, &ctx, p, cx);
                let right = match pair.get(1) {
                    Some(&control) => self.lite_half(control, &cfg, &ctx, p, cx),
                    None => lite_empty_half(cx),
                };
                h_flex()
                    .w_full()
                    .items_stretch()
                    .when(row + 1 < rows, |r| {
                        r.border_b_1().border_color(rgb(p.border))
                    })
                    .child(
                        div()
                            .flex_none()
                            .border_r_1()
                            .border_color(rgb(p.border_hover))
                            .child(left),
                    )
                    .child(right)
            });
            popup_group(
                SharedString::from(format!("lite-section-{section:?}")),
                t!(section.title_key()).to_string(),
            )
            .child(v_flex().w_full().children(table))
        });
        let reset_backend = self.backend.clone();
        let reset_group = self.group.clone();
        let tour_backend = self.backend.clone();
        let tour_shell = cx.entity();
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
                    .gap(design::ui_px(cx, 8.0))
                    .child(popup_title(t!("lite.title").to_string(), p, cx))
                    // The mode itself, beside the title: the header keeps only its bare button.
                    .child(crate::chrome::lite::lite_mode_toggle(
                        &self.backend,
                        &self.group,
                        cx,
                    ))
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
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap(design::ui_px(cx, 6.0))
                    // The newcomer tour again, from its first step, whatever its «Don't show
                    // again» says: the popup closes so the tour's first step can point at the eye.
                    .child(
                        MoonButton::new("lite-tour")
                            .label(t!("tour.start").to_string())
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
                    )
                    .child(
                        MoonButton::new("lite-reset")
                            .label(t!("lite.reset").to_string())
                            .variant(MoonButtonVariant::Soft)
                            .padding_x(12.0)
                            .tooltip(t!("lite.reset_tip").to_string())
                            .on_click(move |_, _window, app| {
                                reset_backend.update(app, |b, cx| {
                                    b.edit_lite(&reset_group, |c| c.reset_to_newcomer(), cx)
                                });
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
        lite_columns(check, name_cell.into_any_element(), picture, cx)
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
                    b.edit_lite(&group, |c| c.set_shown(key, default, shown), cx)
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

/// Lay one half of a row out in the three fixed columns, the same widths in every section.
fn lite_columns(check: AnyElement, name: AnyElement, preview: AnyElement, cx: &App) -> AnyElement {
    h_flex()
        .flex_none()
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
                .flex_none()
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
