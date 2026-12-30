//! The two picker groups, inline editor and footer share the popover's available width.

use super::{Action, Dispatch, Picker, PresetRefusal, Problem, Row};
use crate::design;
use crate::shell::lite_popup::picker::{self, Room};
use gpui::{prelude::FluentBuilder, *};
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonVariant, MoonContextMenuWindowExt as _, MoonInput,
    MoonInputState, MoonMenuItem, MoonPalette, MoonWindowExt as _, h_flex, rgba_from, v_flex,
};
use rust_i18n::t;

#[cfg(test)]
mod tests;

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
                .when(matches!(action, Action::Edit), |b| b.outline())
                .small()
                .rounded(4.)
                .padding_x(6.)
                .on_click(move |_, window, cx| send(action.clone(), window, cx))
                .render(),
        )
        .into_any_element()
}

/// The two starting points share the root's fitted menu and dismissal behaviour.
fn new_preset(dispatch: &Dispatch, blocked: bool) -> AnyElement {
    let send = dispatch.clone();
    div()
        .flex_none()
        .debug_selector(|| "preset-new".into())
        .child(
            MoonButton::new("preset-new")
                .label(t!("presets.new").to_string())
                .leading_icon(MoonButtonIconSlot::new("icons/plus.svg"))
                .small()
                .outline()
                .rounded(4.)
                .padding_x(6.)
                .disabled(blocked)
                .on_click(move |_, window, cx| {
                    let items = [
                        ("preset-from-window", t!("presets.from_window"), false),
                        ("preset-blank", t!("presets.blank"), true),
                    ]
                    .into_iter()
                    .map(|(key, title, empty)| {
                        let send = send.clone();
                        MoonMenuItem::with_key(key, title.to_string()).on_click(
                            move |_, window, cx| {
                                window.close_context_menu(cx);
                                send(Action::New { empty }, window, cx);
                            },
                        )
                    })
                    .collect();
                    let at = window.mouse_position();
                    window.open_fitted_moon_context_menu(
                        cx,
                        "preset-new-menu",
                        at,
                        items,
                        200.,
                        420.,
                    );
                })
                .render(),
        )
        .into_any_element()
}

/// Column geometry shared by every row of both groups.
#[derive(Clone, Copy)]
struct Columns {
    room: f32,
    name: Option<Pixels>,
}

impl Columns {
    /// Keep every shipped name whole. A user's own name may be any length and wraps instead.
    fn new(list: &[Row], room: Room, cx: &App) -> Self {
        let shipped = list.iter().filter(|row| !row.own);
        let names = picker::names_width(
            shipped.map(|row| row.name.as_str()),
            design::BODY_LG_STEP,
            cx,
        );
        let share = (room.width * 0.30).max(design::font_w(cx, 110.));
        Self {
            room: room.width,
            name: picker::name_column(room, share.max(names), cx),
        }
    }
}

/// Reset and Delete keep their presses (`picker::row_action`), so neither selects the row.
fn entry(
    row: &Row,
    index: usize,
    first: bool,
    blocked: bool,
    dispatch: &Dispatch,
    columns: Columns,
    cx: &App,
) -> Stateful<Div> {
    let p = MoonPalette::active(cx);
    let below = (row.active || row.own) && columns.room < design::font_w(cx, 390.);
    let mut actions = row.active.then(|| {
        h_flex()
            .flex_none()
            .w_full()
            .flex_wrap()
            .gap(design::ui_px(cx, 8.))
            .child(picker::row_action(button(
                "preset-edit",
                t!("presets.edit").to_string(),
                Action::Edit,
                dispatch,
                blocked,
            )))
            .when(row.edited, |el| {
                el.child(picker::row_action(button(
                    "preset-reset",
                    t!("presets.reset").to_string(),
                    Action::Reset(row.id.clone()),
                    dispatch,
                    blocked,
                )))
                .child(
                    div()
                        .debug_selector(|| "preset-edited".into())
                        .text_size(design::t_body(cx))
                        .text_color(rgb(p.text_muted))
                        .child(t!("presets.edited").to_string()),
                )
            })
    });
    let send = dispatch.clone();
    let id = row.id.clone();
    picker::entry_with_actions(
        picker::Choice {
            index,
            radio_id: format!("preset-radio-{}", row.id.0),
            name: row.name.clone(),
            description: row.description.clone(),
            active: row.active,
            blocked,
            first,
            text_size: design::t_body_lg(cx),
            name_width: columns.name,
            actions_below: below,
        },
        move |window, cx| send(Action::Select(id.clone()), window, cx),
        if below { None } else { actions.take() },
        cx,
    )
    .children(actions)
    .when(row.own, |el| {
        let delete = dispatch.clone();
        let id = row.id.clone();
        el.child(
            picker::row_action(
                MoonButton::new(("preset-delete", index))
                    .disabled(blocked)
                    .icon("icons/delete.svg")
                    .ghost()
                    .xsmall()
                    .tooltip(t!("presets.delete").to_string())
                    .on_click(move |_, window, cx| delete(Action::Delete(id.clone()), window, cx))
                    .render(),
            )
            .when(below, |el| el.self_end())
            .debug_selector(|| "preset-delete".into()),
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
    problem: Option<Problem>,
    blocked: bool,
    dispatch: &Dispatch,
    width: f32,
    p: MoonPalette,
    cx: &App,
) -> impl IntoElement {
    let stacked = width < design::font_w(cx, 390.);
    let invalid = matches!(problem, Some(Problem::Name));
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
                .debug_selector(move || {
                    if invalid {
                        "preset-invalid-name"
                    } else {
                        "preset-valid-name"
                    }
                    .into()
                })
                .border_color(rgb(if invalid { p.red } else { p.accent }))
                .child(crate::problem_report::covers::covered_whole(
                    MoonInput::new("preset-name")
                        .state(input)
                        .placeholder(t!("presets.placeholder").to_string())
                        .size(design::INPUT_SIZE),
                )),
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
        .when_some(problem, |el, issue| {
            let (title, details) = issue.message();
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

/// Move only as far as necessary, including after wrapping a long translated row.
fn reveal_in(scroll: &ScrollHandle, row: &mut Bounds<Pixels>) -> bool {
    let viewport = scroll.bounds();
    let delta = if row.top() < viewport.top() || row.size.height > viewport.size.height {
        viewport.top() - row.top()
    } else {
        (viewport.bottom() - row.bottom()).min(px(0.))
    };
    let offset = scroll.offset();
    let y = (offset.y + delta).clamp(-scroll.max_offset().y, px(0.));
    if offset.y == y {
        return false;
    }
    scroll.set_offset(point(offset.x, y));
    row.origin.y += y - offset.y;
    true
}

/// The inner list and the popup both have measured bounds by the row's first prepaint.
fn reveal_row(picker: &Picker, personal: bool) -> AnyElement {
    let pending = picker.reveal.clone();
    let popup = picker.popup.clone();
    let list = personal.then(|| picker.personal.clone());
    canvas(
        move |mut row, w, _| {
            if !pending.replace(false) {
                return;
            }
            let moved = list.as_ref().is_some_and(|s| reveal_in(s, &mut row));
            if reveal_in(&popup, &mut row) || moved {
                w.on_next_frame(|w, _| w.refresh());
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// Keep built-ins in factory order and scroll only the personal portion of the catalogue.
pub(in crate::shell::lite_popup) fn catalogue(
    list: &[Row],
    picker: &Picker,
    error: Option<Problem>,
    dispatch: Dispatch,
    room: Room,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let columns = Columns::new(list, room, cx);
    let read_only = matches!(error, Some(Problem::Unavailable(PresetRefusal::ReadOnly)));
    let blocked =
        read_only || matches!(error, Some(Problem::Unavailable(PresetRefusal::OrderEdit)));
    let (builtins, personal) = list.split_at(super::builtin_count(list));
    let target = list
        .iter()
        .find(|row| picker.fresh.as_ref() == Some(&row.id))
        .or_else(|| list.iter().find(|row| row.active));
    let reveal = picker.reveal.get();
    let group = |title: String, id: &'static str, rows: &[Row], offset: Option<usize>| {
        let own = offset.is_some();
        let offset = offset.unwrap_or_default();
        v_flex()
            .when(blocked, |el| el.opacity(0.55))
            .flex_none()
            .w_full()
            .gap(design::ui_px(cx, 6.))
            .child(
                h_flex()
                    .debug_selector(move || id.into())
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .gap(design::ui_px(cx, 8.))
                    .text_size(design::t_caption(cx))
                    .text_color(rgb(p.text_muted))
                    .child(title)
                    .when(own, |heading| heading.child(new_preset(&dispatch, blocked))),
            )
            .child(
                picker::group(p, cx)
                    .id(id)
                    .when(own, |el| {
                        el.debug_selector(|| "preset-personal-list".into())
                            .max_h(design::ui_px(cx, 190.))
                            .overflow_y_scroll()
                            .track_scroll(&picker.personal)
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
                        let entry = entry(row, offset + i, i == 0, blocked, &dispatch, columns, cx)
                            .relative()
                            .when(picker.fresh.as_ref() == Some(&row.id), |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_0()
                                        .bottom_0()
                                        .debug_selector(|| "preset-fresh".into())
                                        .w(design::ui_px(cx, 3.))
                                        .bg(rgb(p.accent)),
                                )
                            })
                            .when(reveal && target.is_some_and(|r| r.id == row.id), |el| {
                                el.child(reveal_row(picker, own))
                            });
                        if row.own {
                            crate::problem_report::covers::covered_name(
                                crate::problem_report::covers::Alias::Preset,
                                entry,
                            )
                        } else {
                            entry.into_any_element()
                        }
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
        .when_some(
            error.filter(|e| !matches!(e, Problem::Name | Problem::Taken)),
            |el, e| el.child(warning(e, p, cx)),
        )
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
        .when_some(picker.editor.as_ref(), |el, input| {
            el.child(editor(
                input,
                error.filter(|e| matches!(e, Problem::Name | Problem::Taken)),
                blocked,
                &dispatch,
                room.width,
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
