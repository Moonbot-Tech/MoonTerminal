//! Shared definition fields. Only the editor changes the draft and only Done publishes it.

mod button;
mod tile;

use gpui::*;
use moon_core::config::presets::{
    library::{Button, LibraryId, OwnBlock, Tile},
    sections::bars::PlaceId,
};
use moon_ui::{MoonInput, MoonInputEvent, MoonInputState};
use rust_i18n::t;

use super::form::{self, Form};
use crate::{design, panels::common::text_tooltip, problem_report::covers, shell::editor::Editor};

/// A delayed callback must use the current definition, never a clone captured before another edit.
fn entry<'a>(e: &'a Editor, name: &str, cx: &'a App) -> Option<(LibraryId, &'a OwnBlock)> {
    let draft = &e.record.draft;
    let id = if let Some(place) = name.strip_prefix(form::ROW_PREFIX) {
        e.rows(cx)
            .placements()
            .find(&PlaceId(place.into()))?
            .1
            .library_id()?
    } else {
        draft.view().blocks.entries.get(name)?.library_id()?
    };
    Some((id, draft.own(&e.backend.read(cx).presets.library, id)?))
}

/// Do nothing when choosing an already active value. This also keeps redo available.
fn edit(e: &mut Editor, name: &str, change: impl FnOnce(&mut OwnBlock), cx: &mut Context<Editor>) {
    if let Some((id, old)) = entry(e, name, cx) {
        let mut next = old.clone();
        change(&mut next);
        if *old != next {
            e.change_own(id, next, cx);
        }
    }
}

/// A table core pick and a tile core pick use exactly the same membership rule.
pub(super) fn edit_tile(
    e: &mut Editor,
    name: &str,
    change: impl FnOnce(&mut Tile),
    cx: &mut Context<Editor>,
) {
    edit(
        e,
        name,
        |block| {
            if let OwnBlock::Tile(tile) = block {
                change(tile);
            }
        },
        cx,
    );
}

/// Keep the command, label, colour and icon in the same journalled row.
fn edit_button(
    e: &mut Editor,
    name: &str,
    change: impl FnOnce(&mut Button),
    cx: &mut Context<Editor>,
) {
    edit(
        e,
        name,
        |block| {
            if let OwnBlock::Button(button) = block {
                change(button);
            }
        },
        cx,
    );
}

/// An input and subscription live only as long as their placement remains selected.
struct Field {
    input: Entity<MoonInputState>,
    _subscription: Subscription,
}

/// A replacement occupying the same dock key receives a fresh input and history.
#[derive(IntoElement)]
struct Caption {
    id: LibraryId,
    editor: Entity<Editor>,
    name: String,
    text: String,
    placeholder: String,
    disabled: bool,
}

impl RenderOnce for Caption {
    /// Undo and an action change can update the text without producing another input event.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let key = SharedString::from(format!("own-title-{}-{id:?}", self.name));
        let state = window.use_keyed_state(key.clone(), cx, |window, cx| {
            let input = cx.new(|cx| {
                MoonInputState::new(window, cx)
                    .default_value(self.text.clone())
                    .validate(|text, _| {
                        text.chars().count() <= 64
                            && !text.contains(char::is_control)
                            && !text.contains(['\u{2028}', '\u{2029}'])
                    })
            });
            let editor = self.editor.clone();
            let name = self.name.clone();
            let watch = cx.subscribe_in(
                &input,
                window,
                move |_, field, ev: &MoonInputEvent, w, cx| match ev {
                    MoonInputEvent::Change => {
                        let text = field.read(cx).value().to_string();
                        let value = (!text.trim().is_empty()).then_some(text);
                        form::update(&editor, &name, cx, |e, n, cx| {
                            if entry(e, n, cx).is_some_and(|(current, _)| current == id) {
                                edit(
                                    e,
                                    n,
                                    |block| match block {
                                        OwnBlock::Tile(tile) => tile.title = value,
                                        OwnBlock::Button(button) => button.label = value,
                                    },
                                    cx,
                                );
                            }
                        });
                    }
                    MoonInputEvent::PressEnter { .. } => w.blur(),
                    _ => {}
                },
            );
            Field {
                input,
                _subscription: watch,
            }
        });
        let input = state.read(cx).input.clone();
        if input.read(cx).value().as_ref() != self.text.as_str() {
            input.update(cx, |field, cx| field.sync_value(self.text, cx));
        }
        covers::covered_input(
            &input,
            MoonInput::new(format!("{key}-input"))
                .state(&input)
                .size(design::INPUT_SIZE)
                .disabled(self.disabled)
                .cleanable(true)
                .placeholder(self.placeholder),
        )
    }
}

/// A legacy title made only of formatting controls must show the default placeholder.
fn caption(
    form: &mut Form<'_>,
    id: LibraryId,
    label: String,
    value: Option<String>,
    placeholder: String,
) {
    form.row(
        "own-caption",
        label,
        Caption {
            id,
            editor: form.screen.read(form.cx).editor.clone(),
            name: form.name.to_owned(),
            text: value
                .as_deref()
                .and_then(moon_core::config::presets::library::clean_caption)
                .unwrap_or_default(),
            placeholder,
            disabled: form.editor.saving,
        },
    );
}

/// Count distinct presets, including saved but unmounted drafts, just once per editor revision.
fn usage(form: &Form<'_>, id: LibraryId) -> String {
    let pane = &form.screen.read(form.cx).pane;
    let state = &form.editor.backend.read(form.cx).presets;
    let n = match pane.uses.get() {
        Some((last, revision, n)) if last == id && revision == state.revision => n,
        _ => {
            let count = state.library_uses(id, Some(&form.editor.record.draft));
            pane.uses.set(Some((id, state.revision, count)));
            count
        }
    };
    if n <= 1 {
        t!("editor.only_here").to_string()
    } else {
        t!("editor.shared", count = n).to_string()
    }
}

/// At 200 percent the shortest supported inspector can be only 72 content pixels
/// tall. Keep the entire preview and Back visible together, even before scrolling.
fn preview(
    form: &mut Form<'_>,
    selector: &'static str,
    width: f32,
    height: f32,
    body: impl IntoElement,
) {
    let pane = &form.screen.read(form.cx).pane;
    let page = pane.bounds.get().map_or(f32::INFINITY, |b| {
        b.size.height.as_f32() - super::TAB_HEIGHT
    });
    let inset = 12.;
    let back_row = 30.;
    let short = page < height + inset + back_row;
    let room = if short { form.width - 36. } else { form.width };
    let minimum = moon_core::config::presets::allocate::need(form.kind).min[1];
    let h = height.min((page - inset).max(minimum));
    let mut row = moon_ui::h_flex()
        .flex_none()
        .w_full()
        .items_center()
        .justify_center()
        .mb(px(6.));
    if short {
        row = row.gap(px(6.)).child(form.back(true));
    } else {
        form.add(form.back(false));
    }
    form.add(
        row.child(
            div()
                .flex_none()
                .w(px(width.min(room)))
                .h(px(h))
                .debug_selector(move || selector.into())
                .overflow_hidden()
                .child(body),
        ),
    );
}

/// The placement-level Duplicate and Remove controls stay in the shared inspector footer.
pub(super) fn fields(form: &mut Form<'_>) {
    let Some((id, block)) = entry(form.editor, form.name, form.cx) else {
        form.add(form.back(false));
        form.add(t!("editor.own_unavailable").to_string());
        return;
    };
    if form
        .editor
        .backend
        .read(form.cx)
        .presets
        .library
        .read_only()
    {
        form.add(form.back(false));
        form.add(t!("editor.unavailable").to_string());
        return;
    }
    match block {
        OwnBlock::Tile(value) => tile::fields(form, id, value),
        OwnBlock::Button(value) => {
            button::fields(form, id, value);
            if value.action.is_none() {
                return;
            }
        }
    }
    let text = usage(form, id);
    form.add(
        div()
            .id("editor-own-usage")
            .debug_selector(|| "editor-own-usage".into())
            .mt(px(8.))
            .w_full()
            .flex_none()
            .truncate()
            .text_size(design::t_caption(form.cx))
            .text_color(rgb(form.p.text_muted))
            .tooltip(text_tooltip(text.clone()))
            .child(text),
    );
}
