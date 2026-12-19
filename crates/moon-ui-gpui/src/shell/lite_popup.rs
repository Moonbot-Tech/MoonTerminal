//! Content of the header's Lite "Controls display" popover.
//!
//! The title row carries the Full/Lite switch (`chrome::lite::lite_mode_toggle`). Under it, a
//! compact grid per screen strip (`chrome::lite::LiteSection`): one cell per registry entry
//! (`chrome::lite::LiteControl`) holding a checkbox (or a stepper for a strip of numbered buttons)
//! and a LIVE preview of the real control; a click on the preview closes the popup and flashes the
//! real control where it stands. The control's name is the tooltip of each part of the cell.
//! Editing works in both modes; it decides what Lite shows. A Shell method like the sleep popup's,
//! because the previews call builders that take Shell's own entities.

use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonCheckbox, MoonPalette, MoonStepper, h_flex, v_flex,
};
use rust_i18n::t;

use super::Shell;
use crate::chrome::lite::{LiteControl, LiteKind, LitePreviewCtx, LiteSection};
use crate::design;
use crate::panels::{popup_close_button, popup_group, popup_title};

/// Width of one grid cell in font-scaled units: a checkbox and a preview wide enough for an icon
/// button, a pill or a short readout.
const CELL_W: f32 = 168.0;

/// Gap between cells, both ways.
const CELL_GAP: f32 = 6.0;

/// Cells per row the popup is sized for. A wide control takes two.
const COLUMNS: f32 = 4.0;

/// Inner padding of a `popup_group` frame on each side, which the grid has to fit inside.
const GROUP_PAD: f32 = 8.0;

/// Popup content width in logical pixels: [`COLUMNS`] cells with their gaps inside a group frame.
pub(crate) const CONTENT_W: f32 =
    COLUMNS * CELL_W + (COLUMNS - 1.0) * CELL_GAP + 2.0 * GROUP_PAD + 2.0;

/// Tallest the grid grows before it scrolls, so the popup stays inside a short window.
const LIST_MAX_H: f32 = 460.0;

/// Whether a control's preview needs two cells: the numbered strips with their steppers and the
/// controls that are a strip themselves. Everything else is one icon, pill or short readout.
fn spans_two(control: LiteControl) -> bool {
    matches!(
        control,
        LiteControl::SizeButtons
            | LiteControl::SellButtons
            | LiteControl::ManualStrategy
            | LiteControl::Ticker
            | LiteControl::Leverage
            | LiteControl::ChartFigTools
    )
}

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
        // A section with no control to list draws no empty frame.
        let sections: Vec<_> = LiteSection::ALL
            .into_iter()
            .filter_map(|section| {
                let cells: Vec<_> = LiteControl::ALL
                    .into_iter()
                    .filter(|c| c.section() == section)
                    .map(|control| self.lite_cell(control, &cfg, &ctx, p, cx))
                    .collect();
                (!cells.is_empty()).then(|| {
                    popup_group(
                        SharedString::from(format!("lite-section-{section:?}")),
                        t!(section.title_key()).to_string(),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .gap(design::ui_px(cx, CELL_GAP))
                            .children(cells),
                    )
                })
            })
            .collect();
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
                    .gap(design::ui_px(cx, 8.0))
                    .child(popup_title(t!("lite.title").to_string(), p, cx))
                    // The mode itself, beside the title: the header keeps only the bare gear.
                    .child(crate::chrome::lite::lite_mode_toggle(&self.backend, cx))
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

    /// One grid cell: selector and live preview. The control's name is the tooltip of both.
    ///
    /// The preview is the way to find the control: a click on it, or Enter / Space while it holds
    /// the focus, closes the popup and flashes the real control in place (`Shell::lite_show`). A
    /// control with nothing to draw right now gets a muted placeholder and no click.
    fn lite_cell(
        &self,
        control: LiteControl,
        cfg: &moon_core::config::LiteCfg,
        ctx: &LitePreviewCtx<'_>,
        p: MoonPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = control.key();
        let name = t!(control.label_key()).to_string();
        let selector = self.lite_selector(control, cfg);
        let cell_w = if spans_two(control) {
            2.0 * CELL_W + CELL_GAP
        } else {
            CELL_W
        };
        // The real control, drawn by its own builder. A shield over it eats every click and
        // hover the control itself would take: a preview that toggled Sleep or opened a popup
        // would be a second, hidden copy of the control rather than a picture of it. The shield's
        // own click is "show me where it is". The wheel passes, to scroll the grid.
        let picture = match control.preview(ctx, cx) {
            Some(preview) => {
                let show_view = cx.entity();
                div()
                    // Its own id: every element of the preview hangs under it, so the copy's state
                    // (a popover's focus, a toggle's animation) is keyed apart from the real one.
                    .id(SharedString::from(format!("lite-preview-{key}")))
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(preview)
                    .child(
                        div()
                            .id(SharedString::from(format!("lite-shield-{key}")))
                            .absolute()
                            .inset_0()
                            .rounded(design::r_button(cx))
                            .cursor_pointer()
                            // A tab stop that Enter and Space press, for the keyboard.
                            .tab_index(0)
                            .hover(move |s| s.bg(design::moon_alpha(p.accent, 0.10)))
                            .focus(move |s| s.border_1().border_color(rgb(p.accent)))
                            .tooltip(crate::panels::common::text_tooltip(name.clone()))
                            // Not `occlude`: that blocks the wheel too, and the grid could then be
                            // scrolled only with the pointer off every preview.
                            .block_mouse_except_scroll()
                            .on_key_down({
                                let show_view = show_view.clone();
                                move |ev: &KeyDownEvent, window, app| {
                                    if matches!(ev.keystroke.key.as_str(), "enter" | "space") {
                                        app.stop_propagation();
                                        show_view.update(app, |this, cx| {
                                            this.lite_show(control, window, cx)
                                        });
                                    }
                                }
                            })
                            .on_click(move |_, window, app| {
                                show_view
                                    .update(app, |this, cx| this.lite_show(control, window, cx));
                            }),
                    )
                    .into_any_element()
            }
            None => div()
                .id(SharedString::from(format!("lite-preview-{key}")))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.text_muted))
                .tooltip(crate::panels::common::text_tooltip(name.clone()))
                .child(t!("lite.preview_absent").to_string())
                .into_any_element(),
        };
        h_flex()
            .id(SharedString::from(format!("lite-cell-{key}")))
            .flex_none()
            .w(design::font_w_px(cx, cell_w))
            .items_center()
            .gap(design::ui_px(cx, 4.0))
            // The name rides each part rather than the cell: the preview's shield blocks the
            // pointer for whatever lies under it, the cell included, so a tooltip on the cell
            // would never open over the picture.
            .child(
                div()
                    .id(SharedString::from(format!("lite-select-{key}")))
                    .flex_none()
                    .tooltip(crate::panels::common::text_tooltip(name))
                    .child(selector),
            )
            .child(picture)
            .into_any_element()
    }

    /// The cell's selector: a checkbox for a control Lite shows or hides, a stepper for a count.
    fn lite_selector(&self, control: LiteControl, cfg: &moon_core::config::LiteCfg) -> AnyElement {
        let backend = self.backend.clone();
        let key = control.key();
        match control.kind() {
            LiteKind::Toggle => {
                let default = control.lite_default();
                MoonCheckbox::new(SharedString::from(format!("lite-check-{key}")))
                    .checked(cfg.shows(key, default))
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
