//! The desktop list and the selected window's inspector share one vertical scroll area.

use gpui::{prelude::FluentBuilder, *};
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonDisclosureDirection, MoonToggle, h_flex, v_flex,
};

use super::*;
use crate::{design, problem_report::covers};

/// The only field shown while the preset leaves the real desktop alone.
fn include(screen: &Entity<Screen>, on: bool, locked: bool) -> Div {
    let owner = screen.downgrade();
    h_flex()
        .flex_none()
        .items_center()
        .w_full()
        .gap(px(8.))
        .min_h(px(30.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .line_height(px(17.))
                .child(t!("editor.windows.include").to_string()),
        )
        .child(
            div()
                .flex_none()
                .debug_selector(|| "editor-win-switch".into())
                .child(
                    MoonToggle::new("editor-win-switch")
                        .checked(on)
                        .disabled(locked)
                        .on_change(move |&value, w, c| {
                            w.blur();
                            let _ = owner.update(c, |s, c| {
                                if s.finish_window_field(c) {
                                    s.include_windows(value, w, c);
                                }
                            });
                        }),
                ),
        )
}

/// The row label has its own hit target. Its adjacent controls never select a different row.
fn actions(screen: &Entity<Screen>, id: Uuid, i: usize, enabled: bool, locked: bool) -> Div {
    let toggle = screen.downgrade();
    let open = toggle.clone();
    let delete = toggle.clone();
    h_flex()
        .items_center()
        .flex_none()
        .gap(px(2.))
        .child(
            div()
                .flex_none()
                .debug_selector(move || format!("editor-win-toggle-{i}"))
                .child(
                    MoonToggle::new(format!("editor-win-toggle-{id}"))
                        .checked(enabled)
                        .disabled(locked)
                        .on_change(move |&value, w, c| {
                            w.blur();
                            let _ = toggle.update(c, |s, c| {
                                if s.finish_window_field(c) {
                                    s.window_edit(WindowOp::SetEnabled { id, enabled: value }, c);
                                }
                            });
                        }),
                ),
        )
        .child(
            div()
                .flex_none()
                .debug_selector(move || format!("editor-win-open-{i}"))
                .child(
                    MoonButton::new(("editor-win-open", i))
                        .ghost()
                        .xsmall()
                        .icon("icons/external-link.svg")
                        .tooltip(t!("editor.windows.open").to_string())
                        .disabled(locked || !enabled)
                        .on_click(move |_, w, c| {
                            w.blur();
                            let _ = open.update(c, |s, c| {
                                if s.finish_window_field(c) {
                                    s.open_dock(Some(id), c);
                                }
                            });
                        }),
                ),
        )
        .child(
            div()
                .flex_none()
                .debug_selector(move || format!("editor-win-delete-{i}"))
                .child(
                    MoonButton::new(("editor-win-delete", i))
                        .ghost()
                        .xsmall()
                        .icon("icons/close.svg")
                        .tooltip(t!("editor.remove").to_string())
                        .disabled(locked)
                        .on_click(move |_, w, c| {
                            w.blur();
                            let _ = delete.update(c, |s, c| {
                                if s.finish_window_field(c) {
                                    s.window_edit(WindowOp::Delete(id), c);
                                }
                            });
                        }),
                ),
        )
}

/// The title alone can contain user text. The display number and size must remain readable.
fn row(
    screen: &Entity<Screen>,
    set: &WindowsSection,
    target: DockId,
    i: usize,
    p: MoonPalette,
    cx: &App,
) -> Div {
    let state = screen.read(cx);
    let desk = &state.desk;
    let locked = state.editor.read(cx).saving;
    let selected = target == desk.selected;
    let item = match target {
        DockId::Main => None,
        DockId::Window(id) => set.get(id),
    };
    let enabled = item.is_none_or(|w| w.enabled);
    let rect = desk.rect(set, target);
    let title = div()
        .w_full()
        .truncate()
        .font_weight(FontWeight::SEMIBOLD)
        .debug_selector(move || format!("editor-win-title-{i}"))
        .text_color(rgb(if enabled { p.text } else { p.text_muted }))
        .child(desk.title(set, target));
    let caption = if item.is_some_and(|w| w.name.is_some()) {
        covers::covered(covers::Kind::Name(covers::Alias::Preset), title)
    } else {
        title.into_any_element()
    };
    let number = rect.and_then(|r| desk.number(r));
    let meta = match (number, rect) {
        (Some(n), Some(r)) => format!(
            "{} · {} × {}",
            t!("editor.windows.monitor", n = n),
            r.w,
            r.h
        ),
        (None, Some(r)) => desk.map_number(set, r).map_or_else(
            || t!("editor.windows.missing").to_string(),
            |n| {
                format!(
                    "{} · {} × {} · {}",
                    t!("editor.windows.monitor", n = n),
                    r.w,
                    r.h,
                    t!("editor.windows.missing")
                )
            },
        ),
        _ => t!("editor.windows.missing").to_string(),
    };
    let owner = screen.downgrade();
    let label = v_flex()
        .id(("editor-win-row", i))
        .flex_1()
        .min_w_0()
        .debug_selector(move || format!("editor-win-row-{i}"))
        .line_height(px(17.))
        .cursor_pointer()
        .child(caption)
        .child(
            div()
                .w_full()
                .debug_selector(move || format!("editor-win-meta-{i}"))
                .text_size(design::t_body_step_px(cx, -1.))
                .text_color(rgb(if number.is_some() {
                    p.text_muted
                } else {
                    p.amber
                }))
                .child(meta),
        )
        .on_click(move |_, w, c| {
            w.blur();
            let _ = owner.update(c, |s, c| {
                if !locked && s.finish_window_field(c) {
                    s.select_window(target, c);
                }
            });
        });
    h_flex()
        .flex_none()
        .w_full()
        .min_h(px(48.))
        .gap(px(4.))
        .items_center()
        .px(px(6.))
        .py(px(5.))
        .rounded(px(6.))
        .border_1()
        .border_color(design::moon_alpha(
            p.accent,
            if selected { 0.52 } else { 0. },
        ))
        .when(selected, |d| d.bg(design::moon_alpha(p.accent, 0.10)))
        .when(!selected, |d| {
            d.hover(move |d| d.bg(design::moon_alpha(p.accent, 0.06)))
        })
        .child(label)
        .when_some(item, |d, item| {
            d.child(actions(screen, item.id, i, enabled, locked))
        })
}

/// The inline choice cannot float outside the shield. A lost display remains the caption
/// until the trader actively picks a connected work area.
fn monitors(
    screen: &Entity<Screen>,
    set: &WindowsSection,
    target: DockId,
    r: GeomRect,
    disabled: bool,
    cx: &App,
) -> Div {
    let state = screen.read(cx);
    let current = state.desk.number(r);
    let open = state.pane.expanded.as_deref() == Some("monitor");
    let owner = screen.downgrade();
    let label = state.desk.display_label(set, r);
    let offline = state.desk.map_number(set, r).filter(|_| current.is_none());
    let mut list = v_flex()
        .w_full()
        .flex_none()
        .gap(px(3.))
        .when_some(offline, |d, n| {
            d.debug_selector(move || format!("editor-win-offline-{n}"))
        })
        .child(
            div()
                .w_full()
                .flex_none()
                .debug_selector(|| "editor-win-screen-label".into())
                .text_size(design::t_body_step_px(cx, -0.5))
                .child(t!("editor.windows.screen").to_string()),
        )
        .child(
            div()
                .w_full()
                .debug_selector(|| "editor-win-monitor".into())
                .child(
                    MoonButton::new("editor-win-monitor")
                        .small()
                        .full_width()
                        .label(label)
                        .tooltip(t!("editor.windows.screen").to_string())
                        .disabled(disabled)
                        .trailing_icon(
                            MoonButtonIconSlot::caret(MoonDisclosureDirection::DownUp, open)
                                .size(8.),
                        )
                        .on_click(move |_, w, c| {
                            w.blur();
                            let _ = owner.update(c, |s, c| {
                                if s.finish_window_field(c) {
                                    s.pane.expanded = (!open).then(|| "monitor".into());
                                    c.notify();
                                }
                            });
                        }),
                ),
        );
    if open && !disabled {
        for (index, &monitor) in state.desk.monitors.iter().enumerate() {
            let n = index + 1;
            let name = t!("editor.windows.monitor", n = n);
            let pixels = state
                .desk
                .desktop
                .iter()
                .find(|m| m.id == monitor.id)
                .unwrap_or(&monitor);
            let owner = screen.downgrade();
            list = list.child(
                div()
                    .w_full()
                    .debug_selector(move || format!("editor-win-display-{n}"))
                    .child(
                        MoonButton::new(("editor-win-display", n))
                            .small()
                            .ghost()
                            .full_width()
                            .selected(Some(n) == current)
                            .label(format!("{name} · {} × {}", pixels.work.2, pixels.work.3))
                            .on_click(move |_, w, c| {
                                w.blur();
                                let _ = owner.update(c, |s, c| {
                                    s.pane.dismiss();
                                    if s.desk.selected == target && current != Some(n) {
                                        s.move_to(target, monitor, [r.x, r.y], c);
                                    }
                                    c.notify();
                                });
                            }),
                    ),
            );
        }
    }
    list
}

/// The labelled display field follows the selection. Add precedes the optional detail form.
pub(super) fn view(screen: &Entity<Screen>, width: f32, p: MoonPalette, cx: &App) -> Div {
    let state = screen.read(cx);
    let e = state.editor.read(cx);
    let set = &e.record.draft.view().windows;
    let mut page = v_flex()
        .flex_none()
        .gap(px(8.))
        .child(include(screen, set.is_some(), e.saving));
    let Some(set) = set else { return page };
    let mut list =
        v_flex()
            .flex_none()
            .w_full()
            .gap(px(3.))
            .child(row(screen, set, DockId::Main, 0, p, cx));
    for (index, item) in set.windows.iter().enumerate() {
        list = list.child(row(screen, set, DockId::Window(item.id), index + 1, p, cx));
    }
    let add = screen.downgrade();
    let button = MoonButton::new("editor-win-add")
        .small()
        .full_width()
        .label(t!("editor.windows.add").to_string())
        .leading_icon(MoonButtonIconSlot::new("icons/plus.svg"))
        .disabled(e.saving || state.desk.monitors.is_empty())
        .on_click(move |_, w, c| {
            w.blur();
            let _ = add.update(c, |s, c| {
                if s.finish_window_field(c) {
                    s.add_window(c);
                }
            });
        });
    page = page
        .child(monitor_map::view(screen, set, width, p, cx))
        .child(list);
    let target = state.desk.selected;
    let form = state.desk.rect(set, target).map(|r| {
        let disabled = e.saving || e.record.draft.view().dock_for(target).is_none();
        let fixed = disabled || state.desk.number(r).is_none();
        (
            monitors(screen, set, target, r, disabled, cx),
            state.desk.fields.form(target, e.saving, fixed, p, cx),
        )
    });
    let add = div()
        .flex_none()
        .w_full()
        .debug_selector(|| "editor-win-add".into())
        .child(button);
    match form {
        Some((choice, details)) => page.child(choice).child(add).child(details),
        None => page.child(add),
    }
}
