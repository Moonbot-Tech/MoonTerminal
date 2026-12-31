//! The tour's popup: built by MoonUI Root's overlay slot on every Root render while a tour runs.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonCheckbox, MoonPalette, MoonPopover, MoonPopoverPlacement,
    MoonRect, h_flex, v_flex,
};
use rust_i18n::t;

use super::{Dir, TourStep};
use crate::design;

/// Content width of the popup, font-scaled units: room for three short sentences in a few lines.
const CARD_W: f32 = 300.0;

/// Gap between the popup's rows, UI-scaled units.
const ROW_GAP: f32 = 8.0;

/// Gap between the popup's buttons, UI-scaled units.
const BUTTON_GAP: f32 = 6.0;

/// Build the overlay: a full-window layer that ends the tour on any click outside the popup, and
/// the popup anchored to the open step's control.
///
/// Before the control's first paint there is nothing to anchor to: the layer stands alone for that
/// one frame and the step's presence check is queued (`tour::probe`).
pub(super) fn overlay(window: &mut Window, cx: &mut App) -> AnyElement {
    let Some(shown) = super::shown(window, cx) else {
        return div().into_any_element();
    };
    let layer = div()
        .id("tour-layer")
        .absolute()
        .inset_0()
        // Modal while it stands: the window under it neither hovers nor takes a click.
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            cx.stop_propagation();
            super::close(window, cx);
        })
        .on_mouse_down(MouseButton::Right, |_, window, cx| {
            cx.stop_propagation();
            super::close(window, cx);
        });
    let Some(bounds) = shown.bounds else {
        if !shown.probed.replace(true) {
            let token = shown.token.clone();
            window.on_next_frame(move |window, cx| super::probe(token, window, cx));
        }
        return layer.into_any_element();
    };
    // The popup opens toward the middle of the window, so neither a control at the right end of the
    // header nor one low in the window pushes it off the edge.
    let (at, middle) = (bounds.center(), window.viewport_size() / 2.0);
    let placement = match (at.x > middle.width, at.y > middle.height) {
        (false, false) => MoonPopoverPlacement::BottomStart,
        (true, false) => MoonPopoverPlacement::BottomEnd,
        (false, true) => MoonPopoverPlacement::TopStart,
        (true, true) => MoonPopoverPlacement::TopEnd,
    };
    let anchor = MoonRect::new(
        f32::from(bounds.origin.x),
        f32::from(bounds.origin.y),
        f32::from(bounds.size.width),
        f32::from(bounds.size.height),
    );
    layer
        .child(
            MoonPopover::new("tour-step")
                .bounds(anchor)
                // Sized explicitly: the popover's own wrapper has no size, so a `size_full`
                // trigger would lay out zero tall and the popup would open over the control.
                .trigger(div().w(bounds.size.width).h(bounds.size.height))
                .placement(placement)
                .open(true)
                // The layer above already ends the tour on an outside click.
                .overlay_closable(false)
                .content_width_font(CARD_W)
                // Esc inside the popup.
                .on_open_change(|open, window, cx| {
                    if !open {
                        super::close(window, cx);
                    }
                })
                .content(card(shown.step, shown.progress, shown.disabled, cx)),
        )
        .into_any_element()
}

/// The popup's body: «N of M», the title, the text, «Don't show again» and the buttons.
fn card(
    entry: &TourStep,
    (ordinal, total): (usize, usize),
    disabled: Option<bool>,
    cx: &App,
) -> AnyElement {
    let p = MoonPalette::active(cx);
    let last = ordinal == total;
    let buttons = h_flex()
        .w_full()
        .items_center()
        .gap(design::ui_px(cx, BUTTON_GAP))
        .when(ordinal > 1, |row| {
            row.child(
                div()
                    .flex_none()
                    .debug_selector(|| "tour-back".into())
                    .child(
                        MoonButton::new("tour-back")
                            .label(t!("tour.back").to_string())
                            .variant(MoonButtonVariant::Soft)
                            .on_click(|_, window, cx| super::go(Dir::Back, window, cx))
                            .render(),
                    ),
            )
        })
        .child(div().flex_1())
        .child(
            MoonButton::new("tour-close")
                .label(t!("tour.close").to_string())
                .variant(MoonButtonVariant::Ghost)
                .on_click(|_, window, cx| super::close(window, cx))
                .render(),
        )
        .child(
            div()
                .flex_none()
                .debug_selector(|| "tour-next".into())
                .child(
                    MoonButton::new("tour-next")
                        .label(if last {
                            t!("tour.done").to_string()
                        } else {
                            t!("tour.next").to_string()
                        })
                        .variant(MoonButtonVariant::Solid)
                        .on_click(|_, window, cx| super::go(Dir::Forward, window, cx))
                        .render(),
                ),
        );
    v_flex()
        .id("tour-card")
        .debug_selector(|| format!("tour-progress-{ordinal}-{total}"))
        .w_full()
        .gap(design::ui_px(cx, ROW_GAP))
        .child(
            div()
                .text_size(design::t_body(cx))
                .text_color(rgb(p.text_muted))
                .child(t!("tour.progress", n = ordinal, m = total).to_string()),
        )
        .child(
            div()
                .text_size(design::t_title(cx))
                .text_color(rgb(p.text))
                .child(t!(entry.title).to_string()),
        )
        .child(
            div()
                .w_full()
                .text_size(design::t_body(cx))
                .text_color(rgb(p.text))
                .child(t!(entry.text).to_string()),
        )
        .children(disabled.map(|disabled| {
            MoonCheckbox::new("tour-dont-show")
                .label(t!("tour.dont_show").to_string())
                .checked(disabled)
                .on_change(|value, window, cx| super::set_disabled(*value, window, cx))
        }))
        .child(buttons)
        .into_any_element()
}
