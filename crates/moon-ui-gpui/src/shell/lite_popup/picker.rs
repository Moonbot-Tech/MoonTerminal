//! Title, bordered group and selectable rows shared by the two workspace pickers.

use crate::{design, panels::popup_close_button};
use gpui::{prelude::FluentBuilder, *};
use moon_ui::{MoonPalette, MoonRadio, h_flex, rgba_from, v_flex};

/// One spacing unit on either edge of a row and between its three columns.
const COLUMN_GAP: f32 = 10.;

/// Weight of a row's name, for drawing and measuring alike.
const NAME_WEIGHT: FontWeight = FontWeight::SEMIBOLD;

/// Reserve a line-height square for the radio and rounding, plus two group borders.
/// Constrain the row before layout so wrapped descriptions count towards popup height.
pub(crate) fn measured_width(names: f32, descriptions: f32, cx: &App) -> f32 {
    let chrome = 4. * COLUMN_GAP + design::CONTROL_TIER.control_metrics().line_height;
    names + descriptions + design::ui_value(cx, chrome) + 2.
}

/// Leave the picker surface's padding and border outside the rows.
pub(crate) fn content_limit(viewport: f32, cx: &App) -> f32 {
    (super::popup_width(viewport, cx) - 26.).max(1.)
}

/// Keep both headings the same distance from their first group.
pub(crate) fn body(cx: &App) -> Div {
    v_flex().gap(design::ui_px(cx, 8.))
}

/// The width a picker may take, and the device pixels per logical pixel it is laid out at.
#[derive(Clone, Copy)]
pub(crate) struct Room {
    pub width: f32,
    pub scale: f32,
}

impl Room {
    /// Pair a width with the current scale of the window that draws it.
    pub(crate) fn new(width: f32, window: &Window) -> Self {
        Self {
            width,
            scale: window.scale_factor(),
        }
    }
}

/// Width of the longest name as [`entry`] draws it, at the body size plus `step`.
pub(crate) fn names_width<'a>(
    names: impl IntoIterator<Item = &'a str>,
    step: f32,
    cx: &App,
) -> f32 {
    names.into_iter().fold(0., |widest: f32, name| {
        let size = design::BODY_TEXT + step;
        widest.max(design::ui_text_width_zoomed(
            cx,
            name,
            size,
            NAME_WEIGHT.0,
            false,
        ))
    })
}

/// At high zoom a narrow group needs the full line for its description.
pub(crate) fn name_column(room: Room, width: f32, cx: &App) -> Option<Pixels> {
    (room.width >= design::font_w(cx, 360.)).then(|| design::whole_device_px(width, room.scale))
}

/// Keep the dismiss button beside the title even when the heading wraps.
pub(crate) fn heading(
    title: String,
    close_id: &'static str,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    p: MoonPalette,
    cx: &App,
) -> Div {
    h_flex()
        .flex_none()
        .w_full()
        .items_center()
        // Named here, so neither picker's title takes the face its popup happens to inherit.
        .font_family(design::ui_font())
        .child(
            div()
                .debug_selector(|| "picker-title".into())
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_color(rgb(p.text))
                .child(title)
                .text_size(design::t_body_step_px(cx, 2.))
                .font_weight(FontWeight::BOLD),
        )
        .child(
            div()
                .debug_selector(move || close_id.into())
                .flex_none()
                .child(popup_close_button(close_id, close)),
        )
}

/// Both catalogues clip the full-row selection fill at the group's rounded border.
pub(crate) fn group(p: MoonPalette, cx: &App) -> Div {
    v_flex()
        .flex_none()
        .w_full()
        .border_1()
        .border_color(rgb(p.border))
        .rounded(design::ui_px(cx, 6.))
        .overflow_hidden()
}

/// The name column is shared across a group. Omit its width to stack narrow rows.
pub(crate) struct Choice {
    pub index: usize,
    pub radio_id: String,
    pub name: String,
    pub description: String,
    pub active: bool,
    pub blocked: bool,
    pub first: bool,
    pub name_width: Option<Pixels>,
    pub text_size: Pixels,
    pub actions_below: bool,
}

/// Take Enter and Space for a focused element whose `on_click` acts on them.
///
/// GPUI turns the RELEASE of either key into a click, so a second handler that acted on the press
/// would run the action twice. The press is only kept from the handlers above the element.
pub(crate) fn hold_activation_key(event: &KeyDownEvent, _: &mut Window, app: &mut App) {
    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
        app.stop_propagation();
    }
}

/// Wrap one action button of a row, keeping its press from selecting the row it stands in.
pub(crate) fn row_action(button: impl IntoElement) -> Div {
    div()
        .flex_none()
        .on_mouse_down(MouseButton::Left, |_, _, app| app.stop_propagation())
        .child(button)
}

/// The whole row selects under the mouse; its text block is the keyboard stop. Optional actions
/// are appended as siblings of the text, each inside [`row_action`].
pub(crate) fn entry(
    row: Choice,
    activate: impl Fn(&mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> Stateful<Div> {
    entry_with_actions(row, activate, None, cx)
}

/// Wide preset rows align their actions with the description regardless of radio or name width.
pub(super) fn entry_with_actions(
    row: Choice,
    activate: impl Fn(&mut Window, &mut App) + Clone + 'static,
    actions: Option<Div>,
    cx: &App,
) -> Stateful<Div> {
    let p = MoonPalette::active(cx);
    let Choice {
        index,
        first,
        blocked,
        actions_below: below,
        ..
    } = row;
    let stacked = row.name_width.is_none();
    let press = activate.clone();
    let key = activate.clone();
    let select = h_flex()
        .id(("preset-select", index))
        .when(!blocked, |el| {
            el.tab_index(0)
                .focus_visible(|s| s.underline())
                .on_key_down(hold_activation_key)
                // A mouse click here is also a click on the row around it, which takes it.
                .on_click(move |event, window, cx| {
                    if matches!(event, ClickEvent::Keyboard(_)) {
                        key(window, cx)
                    }
                })
        })
        .when(below, |el| el.w_full())
        .when(!below, |el| el.flex_1())
        .min_w_0()
        .items_start()
        .gap(design::ui_px(cx, COLUMN_GAP))
        .text_size(row.text_size)
        .child(
            div()
                .relative()
                .flex_none()
                .mt(design::ui_px(cx, 2.))
                .child(
                    MoonRadio::new(row.radio_id)
                        .checked(row.active)
                        .disabled(blocked),
                )
                // The radio stops the press before it reaches the row. A handler on the radio
                // would make it a second keyboard stop, so the press is taken above it instead.
                .when(!blocked, |el| {
                    el.child(
                        div()
                            .id(("preset-circle", index))
                            .absolute()
                            .inset_0()
                            .cursor_pointer()
                            .on_click(move |_, window, cx| press(window, cx)),
                    )
                }),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .items_start()
                .whitespace_normal()
                .when(stacked, |el| el.flex_col())
                .when(!stacked, |el| el.gap(design::ui_px(cx, COLUMN_GAP)))
                .child(
                    div()
                        .debug_selector(move || format!("preset-name-{index}"))
                        .when(stacked, |el| el.w_full())
                        .when_some(row.name_width, |el, width| el.flex_none().w(width))
                        .when(row.active, |el| el.text_color(rgb(p.accent)))
                        .font_weight(NAME_WEIGHT)
                        .child(row.name),
                )
                .child(
                    v_flex()
                        .when(stacked, |el| el.w_full())
                        .when(!stacked, |el| el.flex_1())
                        .min_w_0()
                        .child(
                            div()
                                .debug_selector(move || format!("preset-description-{index}"))
                                .w_full()
                                .text_color(rgb(p.text_muted))
                                .child(row.description),
                        )
                        .when_some(actions, |el, actions| {
                            // Without an explicit minimum, intrinsic sizing can reserve a line
                            // per action even when they fit together at the final column width.
                            el.min_h_0().gap(design::ui_px(cx, 6.)).child(actions)
                        }),
                ),
        );
    h_flex()
        .id(("preset-row", index))
        .w_full()
        .flex_none()
        .items_start()
        .when(!blocked, |el| {
            el.cursor_pointer()
                .on_click(move |_, window, cx| activate(window, cx))
        })
        .when(below, |el| el.flex_col())
        .gap(design::ui_px(cx, COLUMN_GAP))
        .debug_selector(move || format!("preset-row-{index}"))
        .px(design::ui_px(cx, COLUMN_GAP))
        .py(design::ui_px(cx, 8.))
        .when(!first, |el| el.border_t_1().border_color(rgb(p.border)))
        .when(row.active, |el| el.bg(rgba_from(p.accent, 0.12)))
        .when(!blocked && !row.active, |el| {
            el.hover(|s| s.bg(rgba_from(p.accent, 0.08)))
        })
        .child(select)
}
