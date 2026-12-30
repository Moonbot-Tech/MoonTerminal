//! Ordered check lists for a table or an exchange book. A drag edits only on release.

use std::{cell::Cell, collections::HashMap, rc::Rc};

use gpui::{prelude::FluentBuilder, *};
use moon_core::config::presets::{
    ids::BlockKind,
    sections::{blocks::VenueChoice, columns::TableColumns},
};
use moon_ui::{MoonCheckbox, h_flex};
use rust_i18n::t;

use super::{
    Gesture, books,
    form::{self, Form},
    tables,
};
use crate::{
    design,
    panels::{
        AlertsPanel, AssetsView, CoinsPanel, CoreStatusView, OrdersPanel, ReportPanel,
        common::text_tooltip,
    },
    persistence::table_persist,
    problem_report::covers,
    shell::editor::{Editor, preferences::Tables},
};

const ROW: f32 = 28.;

/// The same registry supplies labels, stable keys and initial visibility on an empty profile.
pub(in crate::shell::editor) fn catalog(kind: BlockKind) -> Vec<(&'static str, String, bool)> {
    match kind {
        BlockKind::Orders => OrdersPanel::editor_columns(),
        BlockKind::Assets => AssetsView::editor_columns(),
        BlockKind::Figures => AlertsPanel::editor_columns(),
        BlockKind::CoreStatus => CoreStatusView::editor_columns(),
        BlockKind::Coins => CoinsPanel::editor_columns(),
        BlockKind::Report => ReportPanel::editor_columns(),
        _ => Vec::new(),
    }
}

/// Drop retired keys and keep new ones in registry order. Never offer an empty table.
pub(super) fn fields(form: &mut Form<'_>, stored: Option<TableColumns>) {
    let source = catalog(form.kind);
    if source.is_empty() {
        return;
    }
    let mut cols = Tables::new(form.editor, form.cx).columns(
        form.name,
        form.kind,
        form.screen.read(form.cx).preferences.columns(),
        stored.unwrap_or_default(),
    );
    let live = source.iter().map(|(key, _, _)| *key).collect::<Vec<_>>();
    cols.order = if cols.order.is_empty() {
        live.iter().map(|s| s.to_string()).collect()
    } else {
        table_persist::merge_column_order(&cols.order, &live)
    };
    cols.visible = cols
        .order
        .iter()
        .filter(|key| cols.visible.contains(key))
        .cloned()
        .collect();
    if cols.visible.is_empty() {
        cols.visible = source
            .iter()
            .filter(|(_, _, on)| *on)
            .map(|(k, _, _)| k.to_string())
            .collect();
    }
    let labels: HashMap<_, _> = source.into_iter().map(|(k, v, _)| (k, v)).collect();
    let names = cols
        .order
        .iter()
        .map(|k| Label::Column(labels.get(k.as_str()).cloned().unwrap_or_else(|| k.clone())))
        .collect();
    list(
        form,
        t!("screener.columns").to_string(),
        Rows::Columns(cols),
        names,
    );
}

/// Venue order and visibility travel together, including disconnected exchanges.
pub(super) fn venues(form: &mut Form<'_>, choices: Vec<VenueChoice>, names: Vec<Label>) {
    list(
        form,
        t!("books.venues.gear").to_string(),
        Rows::Venues(choices),
        names,
    );
}

/// A venue has a separate account column so either name can elide independently.
pub(super) enum Label {
    Column(String),
    Venue {
        title: String,
        private: bool,
        core: String,
        cover: Option<covers::Kind>,
    },
}

impl Label {
    /// Keep the venue and account in the inspector's scale and preserve their full hover label.
    fn render(self, i: usize, locked: bool, p: moon_ui::MoonPalette, cx: &App) -> (String, Div) {
        match self {
            Self::Column(name) => {
                let tip = if locked {
                    format!("{name} · {}", t!("editor.last_column"))
                } else {
                    name.clone()
                };
                (
                    tip,
                    div().w_full().truncate().child(name).when(locked, |el| {
                        el.debug_selector(|| "editor-last-column".into())
                    }),
                )
            }
            Self::Venue {
                title,
                private,
                core,
                cover,
            } => (
                format!("{title} · {core}"),
                h_flex()
                    .w_full()
                    .gap(design::ui_px(cx, 6.))
                    .child(covers::covered_if(
                        private,
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .debug_selector(|| format!("editor-venue-{i}"))
                            .child(title),
                    ))
                    .child(form::covered(
                        cover,
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_right()
                            .text_color(rgb(p.text_muted))
                            .debug_selector(|| format!("editor-venue-core-{i}"))
                            .child(core),
                    )),
            ),
        }
    }
}

/// The stable identities are independent of their localized and possibly equal titles.
#[derive(Clone)]
enum Rows {
    Columns(TableColumns),
    Venues(Vec<VenueChoice>),
}

impl Rows {
    /// Last-column protection is a data rule and is repeated on commit.
    fn state(&self, i: usize) -> (bool, bool) {
        match self {
            Self::Columns(c) => {
                let on = c.order.get(i).is_some_and(|k| c.visible.contains(k));
                (on, on && c.visible.len() == 1)
            }
            Self::Venues(v) => (v.get(i).is_some_and(|x| x.on), false),
        }
    }

    /// Keep a table's visible order aligned with its full order after either edit.
    fn apply(mut self, name: &str, editor: &Entity<Editor>, cx: &mut App) {
        form::update(editor, name, cx, |e, n, cx| match &mut self {
            Self::Columns(c) => {
                c.visible = c
                    .order
                    .iter()
                    .filter(|key| c.visible.contains(key))
                    .cloned()
                    .collect();
                if !c.visible.is_empty() {
                    tables::edit(e, n, |table| table.columns = Some(std::mem::take(c)), cx);
                }
            }
            Self::Venues(choices) => books::edit(
                e,
                n,
                |block| block.venues = Some(std::mem::take(choices)),
                cx,
            ),
        });
    }

    /// Hiding the last column would mean "restore defaults" in older layouts.
    fn toggle(&self, i: usize, editor: &Entity<Editor>, name: &str, cx: &mut App) {
        let (on, locked) = self.state(i);
        if locked {
            return;
        }
        let mut next = self.clone();
        match &mut next {
            Self::Columns(c) => {
                let Some(key) = c.order.get(i) else { return };
                if on {
                    c.visible.retain(|v| v != key)
                } else {
                    c.visible.push(key.clone())
                }
            }
            Self::Venues(v) => {
                let Some(choice) = v.get_mut(i) else { return };
                choice.on = !on;
            }
        }
        next.apply(name, editor, cx);
    }
}

/// Storing the rendered list binds the move to exactly the identities that were pressed.
pub(in crate::shell::editor) struct Reorder {
    name: String,
    rows: Rc<Rows>,
    scroll: ScrollHandle,
    top: Pixels,
    pointer: Pixels,
    pitch: f32,
    from: usize,
    len: usize,
}

impl Reorder {
    /// Wheel input can scroll the list without another motion event.
    pub fn sample(&mut self, pos: Point<Pixels>) {
        self.pointer = pos.y;
    }

    /// The highlight and release both use the current content offset, including a stationary drag.
    fn target(&self) -> usize {
        let y = self.pointer - self.top - self.scroll.offset().y;
        ((y.as_f32() / self.pitch) as usize).min(self.len.saturating_sub(1))
    }

    /// A cancelled drag and a press without displacement add no history.
    pub fn finish(self, editor: &Entity<Editor>, cx: &mut App) {
        let to = self.target();
        if to == self.from {
            return;
        }
        let mut next = (*self.rows).clone();
        match &mut next {
            Rows::Columns(c) => move_row(&mut c.order, self.from, to),
            Rows::Venues(v) => move_row(v, self.from, to),
        }
        next.apply(&self.name, editor, cx);
    }
}

/// Rotate instead of swapping so intervening columns retain their relative order.
fn move_row<T>(rows: &mut [T], from: usize, to: usize) {
    if let Some(span) = rows.get_mut(from.min(to)..=from.max(to)) {
        if from < to {
            span.rotate_left(1)
        } else {
            span.rotate_right(1)
        }
    }
}

/// A separate handle starts a drag. Clicking a title has the same effect as its checkbox.
fn list(form: &mut Form<'_>, title: String, rows: Rows, names: Vec<Label>) {
    let p = form.p;
    let len = names.len();
    let rows = Rc::new(rows);
    let pitch = design::ui_value(form.cx, ROW);
    form.add(
        div()
            .flex_none()
            .mt(design::ui_px(form.cx, 10.))
            .mb(design::ui_px(form.cx, 6.))
            .text_color(rgb(p.text_muted))
            .child(title),
    );
    if len == 0 {
        form.add(
            div()
                .text_color(rgb(p.text_muted))
                .child(t!("books.venues.nowhere").to_string()),
        );
    }
    let origin = Rc::new(Cell::new(px(0.)));
    let scroll = form.screen.read(form.cx).pane.form.clone();
    for (i, label) in names.into_iter().enumerate() {
        let (on, locked) = rows.state(i);
        let (tooltip, caption) = label.render(i, locked, p, form.cx);
        let state = form.screen.read(form.cx);
        let selected = matches!(&state.gesture,Some(Gesture::Reorder(r)) if r.target() == i);
        let disabled = locked || form.editor.saving;
        let editor = state.editor.clone();
        let data = rows.clone();
        let name = form.name.to_owned();
        let toggle = move |w: &mut Window, cx: &mut App| {
            if !disabled {
                w.blur();
                data.toggle(i, &editor, &name, cx);
            }
        };
        let check = toggle.clone();
        let ui = form.screen.downgrade();
        let data = rows.clone();
        let name = form.name.to_owned();
        let top = origin.clone();
        let grip = h_flex()
            .id(("editor-grip", i))
            .w(design::ui_px(form.cx, 25.))
            .h_full()
            .justify_center()
            .items_center()
            .debug_selector(|| format!("editor-grip-{i}"))
            .flex_none()
            .cursor_grab()
            .text_color(rgb(p.text_muted))
            .tooltip(text_tooltip(t!("books.venues.drag").to_string()))
            .child("⋮⋮")
            .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
                w.blur();
                let _ = ui.update(cx, |s, cx| {
                    if !s.editor.read(cx).saving && s.gesture.is_none() {
                        s.gesture = Some(Gesture::Reorder(Reorder {
                            name: name.clone(),
                            rows: data.clone(),
                            scroll: s.pane.form.clone(),
                            top: top.get(),
                            pointer: ev.position.y,
                            pitch,
                            from: i,
                            len,
                        }));
                        cx.notify();
                    }
                });
                cx.stop_propagation();
            });
        form.add(
            h_flex()
                .w_full()
                .h(px(pitch))
                .items_center()
                .flex_none()
                .gap(design::ui_px(form.cx, 7.))
                .rounded(design::ui_px(form.cx, 4.))
                .debug_selector(|| format!("editor-row-{i}"))
                .when(i == 0, |row| {
                    let origin = origin.clone();
                    let scroll = scroll.clone();
                    row.relative().child(
                        canvas(
                            move |b, _, _| origin.set(b.top() - scroll.offset().y),
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                })
                .when(selected, |d| d.bg(design::moon_alpha(p.accent, 0.16)))
                .child(
                    MoonCheckbox::new(format!("editor-checkbox-{i}"))
                        .checked(on)
                        .disabled(disabled)
                        .on_change(move |_, w, cx| check(w, cx)),
                )
                .child(
                    div()
                        .id(("editor-item", i))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .debug_selector(|| format!("editor-item-{i}"))
                        .tooltip(text_tooltip(tooltip))
                        .child(caption)
                        .when(!disabled, |d| {
                            d.cursor_pointer().on_click(move |_, w, cx| toggle(w, cx))
                        }),
                )
                .child(grip),
        );
    }
}
