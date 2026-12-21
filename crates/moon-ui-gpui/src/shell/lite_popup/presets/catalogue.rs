//! The two picker groups, inline editor and footer share the popover's available width.

use super::{Action, Dispatch, PresetRefusal, Problem, Row};
use crate::design;
use gpui::{prelude::FluentBuilder, *};
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonInput, MoonInputState, MoonPalette, MoonRadio, h_flex,
    rgba_from, v_flex,
};
use rust_i18n::t;

/// Keep actions intact when the footer wraps at the group window's resize floor.
fn button(
    id: &'static str,
    text: String,
    action: Action,
    dispatch: &Dispatch,
    blocked: bool,
) -> AnyElement {
    let send = dispatch.clone();
    div()
        .flex_none()
        .debug_selector(move || id.into())
        .child(
            MoonButton::new(id)
                .disabled(blocked)
                .label(text)
                .variant(if matches!(action, Action::Save) {
                    MoonButtonVariant::Solid
                } else {
                    MoonButtonVariant::Soft
                })
                .when(matches!(action, Action::Tour), |b| {
                    b.tooltip(t!("tour.start_tip").to_string())
                })
                .small()
                .rounded(4.)
                .padding_x(6.)
                .on_click(move |_, window, cx| send(action.clone(), window, cx))
                .render(),
        )
        .into_any_element()
}

/// Row actions are siblings of the selection target so Reset and Delete never select.
fn entry(
    row: &Row,
    index: usize,
    first: bool,
    blocked: bool,
    dispatch: &Dispatch,
    width: f32,
    cx: &App,
) -> impl IntoElement {
    let p = MoonPalette::active(cx);
    let reset = row.active && row.edited;
    let stacked = width < design::font_w(cx, 360.);
    let below = reset && width < design::font_w(cx, 500.);
    let select = h_flex()
        .id(("preset-select", index))
        .when(!blocked, |el| {
            let click = dispatch.clone();
            let key = dispatch.clone();
            let id = row.id.clone();
            let key_id = id.clone();
            el.tab_index(0)
                .cursor_pointer()
                .focus(|s| s.bg(rgba_from(p.accent, 0.16)))
                .on_click(move |_, window, cx| click(Action::Select(id.clone()), window, cx))
                .on_key_down(move |e, window, cx| {
                    if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                        cx.stop_propagation();
                        key(Action::Select(key_id.clone()), window, cx)
                    }
                })
        })
        .when(below, |el| el.w_full())
        .when(!below, |el| el.flex_1())
        .min_w_0()
        .items_start()
        .gap(design::ui_px(cx, 10.))
        .text_size(design::t_body_lg(cx))
        .child(
            div().flex_none().mt(design::ui_px(cx, 2.)).child(
                MoonRadio::new(format!("preset-radio-{}", row.id.0))
                    .checked(row.active)
                    .disabled(blocked),
            ),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .items_start()
                .whitespace_normal()
                .when(stacked, |el| el.flex_col())
                .when(!stacked, |el| el.gap(design::ui_px(cx, 10.)))
                .child(
                    div()
                        .debug_selector(move || format!("preset-name-{index}"))
                        .when(stacked, |el| el.w_full())
                        .when(!stacked, |el| {
                            el.flex_none()
                                .w(px(width * 0.30))
                                .min_w(design::font_w_px(cx, 110.))
                        })
                        .when(row.active, |el| el.text_color(rgb(p.accent)))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(row.name.clone()),
                )
                .child(
                    div()
                        .debug_selector(move || format!("preset-description-{index}"))
                        .when(stacked, |el| el.w_full())
                        .when(!stacked, |el| el.flex_1())
                        .min_w_0()
                        .text_color(rgb(p.text_muted))
                        .child(row.description.clone()),
                ),
        );
    h_flex()
        .w_full()
        .flex_none()
        .items_start()
        .when(below, |el| el.flex_col())
        .gap(design::ui_px(cx, 10.))
        .debug_selector(move || format!("preset-row-{index}"))
        .px(design::ui_px(cx, 10.))
        .py(design::ui_px(cx, 8.))
        .when(!first, |el| el.border_t_1().border_color(rgb(p.border)))
        .when(row.active, |el| el.bg(rgba_from(p.accent, 0.12)))
        .when(!blocked, |el| {
            el.hover(|s| s.bg(rgba_from(p.accent, if row.active { 0.18 } else { 0.08 })))
        })
        .child(select)
        .when(reset || row.own, |el| {
            el.child(
                h_flex()
                    .flex_none()
                    .when(below, |el| el.w_full().justify_end().flex_wrap())
                    .gap(design::ui_px(cx, 8.))
                    .when(reset, |el| {
                        el.child(
                            div()
                                .text_size(design::t_body(cx))
                                .text_color(rgb(p.text_muted))
                                .child(t!("presets.edited").to_string()),
                        )
                        .child(button(
                            "preset-reset",
                            t!("presets.reset").to_string(),
                            Action::Reset(row.id.clone()),
                            dispatch,
                            blocked,
                        ))
                    })
                    .when(row.own, |el| {
                        let delete = dispatch.clone();
                        let id = row.id.clone();
                        el.child(
                            MoonButton::new(("preset-delete", index))
                                .disabled(blocked)
                                .icon("icons/delete.svg")
                                .ghost()
                                .xsmall()
                                .tooltip(t!("presets.delete").to_string())
                                .on_click(move |_, window, cx| {
                                    delete(Action::Delete(id.clone()), window, cx)
                                })
                                .render(),
                        )
                    }),
            )
        })
}

/// A standing refusal belongs above the groups, as do file and persistence errors.
fn warning(problem: Problem, p: MoonPalette, cx: &App) -> impl IntoElement {
    let (title, details) = problem.message();
    v_flex()
        .debug_selector(|| "preset-warning".into())
        .w_full()
        .flex_none()
        .whitespace_normal()
        .border_1()
        .border_color(rgb(p.red))
        .rounded(design::ui_px(cx, 6.))
        .bg(rgba_from(p.red, 0.12))
        .px(design::ui_px(cx, 10.))
        .py(design::ui_px(cx, 8.))
        .child(div().font_weight(FontWeight::BOLD).child(title))
        .child(details)
}

/// The draft and validation feedback stay outside the personal list's scroll viewport.
fn editor(
    input: &Entity<MoonInputState>,
    invalid: bool,
    blocked: bool,
    dispatch: &Dispatch,
    width: f32,
    p: MoonPalette,
    cx: &App,
) -> impl IntoElement {
    let stacked = width < design::font_w(cx, 390.);
    h_flex()
        .debug_selector(|| "preset-editor".into())
        .flex_none()
        .flex_wrap()
        .w_full()
        .gap(design::ui_px(cx, 8.))
        .border_1()
        .border_color(rgb(p.border))
        .rounded(design::ui_px(cx, 6.))
        .px(design::ui_px(cx, 10.))
        .py(design::ui_px(cx, 8.))
        .child(
            div()
                .when(stacked, |el| el.w_full().flex_none())
                .when(!stacked, |el| el.flex_1())
                .min_w_0()
                .rounded(design::ui_px(cx, 5.))
                .border_1()
                .border_color(rgb(if invalid { p.red } else { p.accent }))
                .child(
                    MoonInput::new("preset-name")
                        .state(input)
                        .placeholder(t!("presets.placeholder").to_string())
                        .size(design::INPUT_SIZE),
                ),
        )
        .child(button(
            "preset-save",
            t!("presets.save").to_string(),
            Action::Save,
            dispatch,
            blocked,
        ))
        .child(button(
            "preset-cancel",
            t!("presets.cancel").to_string(),
            Action::Cancel,
            dispatch,
            false,
        ))
        .when(invalid, |el| {
            let (title, details) = Problem::Name.message();
            el.child(
                div()
                    .debug_selector(|| "preset-name-error".into())
                    .w_full()
                    .whitespace_normal()
                    .text_color(rgb(p.red))
                    .child(format!("{title} · {details}")),
            )
        })
}

/// Keep built-ins in factory order and scroll only the personal portion of the catalogue.
pub(in crate::shell::lite_popup) fn catalogue(
    list: &[Row],
    input: Option<&Entity<MoonInputState>>,
    error: Option<Problem>,
    dispatch: Dispatch,
    width: f32,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let read_only = matches!(error, Some(Problem::Unavailable(PresetRefusal::ReadOnly)));
    let blocked =
        read_only || matches!(error, Some(Problem::Unavailable(PresetRefusal::OrderEdit)));
    let (builtins, personal) = list.split_at(super::builtin_count(list));
    let group = |title: String, id: &'static str, rows: &[Row], offset: Option<usize>| {
        let own = offset.is_some();
        let offset = offset.unwrap_or_default();
        v_flex()
            .when(blocked, |el| el.opacity(0.55))
            .flex_none()
            .w_full()
            .gap(design::ui_px(cx, 6.))
            .child(
                div()
                    .debug_selector(move || id.into())
                    .text_size(design::t_caption(cx))
                    .text_color(rgb(p.text_muted))
                    .child(title),
            )
            .child(
                v_flex()
                    .flex_none()
                    .w_full()
                    .border_1()
                    .border_color(rgb(p.border))
                    .rounded(design::ui_px(cx, 6.))
                    .overflow_hidden()
                    .id(id)
                    .when(own, |el| {
                        el.debug_selector(|| "preset-personal-list".into())
                            .max_h(design::ui_px(cx, 190.))
                            .overflow_y_scroll()
                    })
                    .when(own && rows.is_empty(), |el| {
                        el.child(
                            div()
                                .debug_selector(|| "preset-empty".into())
                                .p(design::ui_px(cx, 10.))
                                .whitespace_normal()
                                .text_color(rgb(p.text_muted))
                                .child(t!("presets.empty").to_string()),
                        )
                    })
                    .children(rows.iter().enumerate().map(|(i, row)| {
                        entry(row, offset + i, i == 0, blocked, &dispatch, width, cx)
                    })),
            )
    };
    let actions = [
        (
            "preset-save-as",
            t!("presets.save_as"),
            Action::SaveAs,
            blocked,
        ),
        (
            "preset-import",
            t!("presets.import"),
            Action::Import,
            read_only,
        ),
        (
            "preset-export",
            t!("presets.export"),
            Action::Export,
            blocked,
        ),
        ("lite-tour", t!("presets.tour"), Action::Tour, false),
    ];
    v_flex()
        .w_full()
        .flex_none()
        .gap(design::ui_px(cx, 10.))
        .font_family(design::ui_font())
        .text_size(design::t_body(cx))
        .text_color(rgb(p.text))
        .when_some(error.filter(|e| !matches!(e, Problem::Name)), |el, e| {
            el.child(warning(e, p, cx))
        })
        .child(group(
            t!("presets.builtins").to_uppercase(),
            "preset-builtins",
            builtins,
            None,
        ))
        .child(group(
            format!(
                "{} · {}",
                t!("presets.personal").to_uppercase(),
                personal.len()
            ),
            "preset-personal",
            personal,
            Some(builtins.len()),
        ))
        .when_some(input, |el, input| {
            el.child(editor(
                input,
                matches!(error, Some(Problem::Name)),
                blocked,
                &dispatch,
                width,
                p,
                cx,
            ))
        })
        .child(
            h_flex()
                .flex_none()
                .w_full()
                .justify_end()
                .flex_wrap()
                .gap(design::ui_px(cx, 6.))
                .children(actions.into_iter().map(|(id, text, action, disabled)| {
                    button(id, text.to_string(), action, &dispatch, disabled)
                })),
        )
        .into_any_element()
}
