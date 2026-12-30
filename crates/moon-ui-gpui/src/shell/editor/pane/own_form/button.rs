//! Action, caption, glyph and ink of a library button. The preview has no command target.

use gpui::{prelude::FluentBuilder, *};
use moon_core::config::{
    KeySlot,
    presets::{
        actions::ButtonAction,
        library::{Button, LibraryId},
    },
};
use moon_ui::{MoonButton, h_flex, v_flex};
use rust_i18n::t;

use super::{Form, caption, edit_button, form};
use crate::{
    design,
    panels::own_button_block as block,
    shell::own_button::{ButtonState, action::Description},
};

/// The action allowlist supplies the order. The group label never supplies an action.
fn category(action: ButtonAction) -> String {
    use KeySlot as K;
    match action {
        ButtonAction::Window(_) => t!("editor.windows"),
        ButtonAction::Key(K::OrderSize(_) | K::SellPreset(_)) => t!("hotkeys.group.presets"),
        ButtonAction::Key(
            K::SwitchCharts
            | K::PreviousChartTab
            | K::NextChartTab
            | K::SwitchFigure
            | K::ScalePlus
            | K::ScaleMinus
            | K::ChartShot,
        ) => t!("hotkeys.group.chart"),
        ButtonAction::Key(K::ShiftBuyUp | K::ShiftBuyDown | K::ShiftSellUp | K::ShiftSellDown) => {
            t!("hotkeys.group.order_move")
        }
        _ => t!("hotkeys.group.trading"),
    }
    .to_string()
}

/// An unassigned button immediately offers the complete list. A configured one starts collapsed.
fn actions(form: &mut Form<'_>, button: &Button, command: &str) {
    if button.action.is_some() {
        if !form.disclosure(
            "action",
            t!("editor.action").to_string(),
            command.to_owned(),
            None,
            form.editor.saving,
        ) {
            return;
        }
    } else {
        form.add(
            div()
                .flex_none()
                .text_color(rgb(form.p.text_muted))
                .child(t!("editor.action").to_string()),
        );
    }
    let b = form.editor.backend.read(form.cx);
    // At 200% zoom the inspector has just 72 logical pixels below its fixed tab.
    let height = form
        .screen
        .read(form.cx)
        .pane
        .bounds
        .get()
        .map_or(310., |pane| {
            let page = pane.size.height.as_f32() - super::super::TAB_HEIGHT;
            (page - 12.).clamp(52., 310.)
        });
    // Keep a wheel over the choices from moving both this list and its inspector.
    let mut list = v_flex()
        .id("editor-actions")
        .occlude()
        .w_full()
        .h(px(height))
        .flex_none()
        .overflow_y_scroll()
        .p(px(4.))
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(form.p.border))
        .bg(rgb(form.p.panel_high))
        .debug_selector(|| "editor-actions".into());
    let mut group = String::new();
    for (index, action) in ButtonAction::all().enumerate() {
        let Some(info) = Description::effective(action, &form.editor.group, b) else {
            continue;
        };
        let next = category(action);
        if next != group {
            group = next;
            list = list.child(
                div()
                    .w_full()
                    .flex_none()
                    .pt(px(7.))
                    .pb(px(3.))
                    .px(design::ui_px(form.cx, 8.))
                    .text_size(design::t_caption(form.cx))
                    .text_color(rgb(form.p.text_muted))
                    .child(
                        div()
                            .w_full()
                            .debug_selector(move || format!("editor-action-group-{index}"))
                            .child(group.clone()),
                    ),
            );
        }
        let text = info.command_name(false);
        let screen = form.screen.downgrade();
        let name = form.name.to_owned();
        list = list.child(
            div()
                .w_full()
                .h(px(26.))
                .flex_none()
                .debug_selector(move || format!("editor-action-{index}"))
                .child(
                    div()
                        .size_full()
                        .debug_selector(|| format!("editor-choice-{text}"))
                        .child(form::choice_row(
                            ("own-action", index),
                            text,
                            button.action == Some(action),
                            form.editor.saving,
                            form.cx,
                            move |_, w, cx| {
                                w.blur();
                                let _ = screen.update(cx, |s, cx| {
                                    s.pane.dismiss();
                                    s.pane.form.set_offset(Point::default());
                                    form::update(&s.editor, &name, cx, |e, n, cx| {
                                        edit_button(e, n, |b| b.action = Some(action), cx)
                                    });
                                    cx.notify();
                                });
                            },
                        )),
                ),
        );
    }
    // Reserve the bottom inset inside the scrollable children as well. At the
    // final offset GPUI measures the last child edge, excluding trailing padding.
    form.add(list.child(div().flex_none().h(px(6.))));
}

/// Wrap glyphs at a fixed pitch instead of letting the input clip its final choices.
fn icons(form: &mut Form<'_>, button: &Button) {
    let choices = block::icon_choices();
    form.add(
        div()
            .mt(px(6.))
            .mb(px(4.))
            .text_color(rgb(form.p.text_muted))
            .child(t!("editor.icon").to_string()),
    );
    let mut row = h_flex().flex_wrap().flex_none().gap(px(4.)).w_full();
    for (index, (choice, label)) in choices.into_iter().enumerate() {
        let handle = form.screen.read(form.cx).editor.clone();
        let name = form.name.to_owned();
        row = row.child(
            div()
                .flex_none()
                .debug_selector(move || format!("editor-icon-{index}"))
                .child(
                    MoonButton::new(("own-icon", index))
                        .small()
                        .ghost()
                        .selected(choice == button.icon)
                        .disabled(form.editor.saving)
                        .icon(choice.map_or("icons/minus.svg", block::icon))
                        .tooltip(label.to_string())
                        .on_click(move |_, w, cx| {
                            w.blur();
                            form::update(&handle, &name, cx, |e, n, cx| {
                                edit_button(e, n, |b| b.icon = choice, cx)
                            });
                        }),
                ),
        );
    }
    form.add(row);
}

/// The sample pairs the actual ink and tint. The thicker edge marks the selection.
fn colors(form: &mut Form<'_>, button: &Button) {
    let choices = block::color_choices();
    form.add(
        div()
            .mt(px(8.))
            .mb(px(4.))
            .text_color(rgb(form.p.text_muted))
            .child(t!("editor.color").to_string()),
    );
    let mut row = h_flex().flex_wrap().flex_none().gap(px(5.)).w_full();
    for (index, (choice, label)) in choices.into_iter().enumerate() {
        let handle = form.screen.read(form.cx).editor.clone();
        let name = form.name.to_owned();
        let selected = choice == button.color;
        let ink = block::tone(choice).color(form.p);
        row = row.child(
            div()
                .flex_none()
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(ink))
                .bg(if index == 0 {
                    rgb(form.p.panel_high).into()
                } else {
                    design::moon_alpha(ink, 0.07)
                })
                .when(selected, |d| d.border_2().border_color(rgb(form.p.accent)))
                .debug_selector(move || format!("editor-color-{index}"))
                .child(
                    div()
                        .debug_selector(move || format!("editor-swatch-{index}"))
                        .child(
                            MoonButton::new(("own-color", index))
                                .small()
                                .ghost()
                                .padding_x(6.)
                                .disabled(form.editor.saving)
                                .text_segment(t!("editor.color_sample").to_string(), ink, 600.)
                                .tooltip(label.to_string())
                                .on_click(move |_, w, cx| {
                                    w.blur();
                                    form::update(&handle, &name, cx, |e, n, cx| {
                                        edit_button(e, n, |b| b.color = choice, cx)
                                    });
                                }),
                        ),
                ),
        );
    }
    form.add(row);
}

/// The live route supplies both the current face and the configured split count.
pub(super) fn fields(form: &mut Form<'_>, id: LibraryId, button: &Button) {
    let b = form.editor.backend.read(form.cx);
    let state = ButtonState::resolve(button, &form.editor.group, b);
    let command = button
        .action
        .and_then(|action| Description::effective(action, &form.editor.group, b))
        .map_or_else(
            || t!("editor.default_caption").to_string(),
            |d| d.command_name(state.pressed),
        );
    let face = div()
        .size_full()
        .debug_selector(|| format!("editor-command-{command}"))
        .child(block::face(
            "own-button-preview".into(),
            button,
            state,
            None,
            form.cx,
        ))
        .into_any_element();
    super::preview(form, "editor-button-preview", 176., 52., face);

    actions(form, button, &command);
    caption(
        form,
        id,
        t!("editor.caption").to_string(),
        button.label.clone(),
        command,
    );
    icons(form, button);
    colors(form, button);
}
