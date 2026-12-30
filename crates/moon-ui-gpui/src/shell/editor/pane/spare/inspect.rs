//! A placement form writes only the selected strip's count. Order values live in the backend.

use gpui::*;
use moon_core::config::presets::{
    edit::{EditOp, bars::BarOp},
    sections::bars::{PlaceId, controls},
};
use moon_ui::{MoonButton, MoonPalette, MoonStepper, h_flex, v_flex};
use rust_i18n::t;

use super::{Screen, inventory, label, reason};
use crate::{
    chrome::lite::{LiteControl, LiteKind},
    design,
    shell::editor::pane::form,
};

/// Use the bounded control shared with the rest of the application. Recheck the selected
/// id in case the field received a delayed click after an undo or a switch to another panel.
fn count_field(
    screen: &Entity<Screen>,
    id: &PlaceId,
    count: usize,
    range: (usize, usize),
    width: f32,
    cx: &App,
) -> Div {
    let handle = screen.read(cx).editor.clone();
    let place = id.clone();
    let field = MoonStepper::new("editor-count")
        .range(range.0 as f32, range.1 as f32)
        .step(1.)
        .precision(0)
        .value(count as f32)
        .disabled(handle.read(cx).saving)
        .on_change(move |value, window, cx| {
            window.blur();
            handle.update(cx, |e, cx| {
                if e.buttons.selected().as_ref() == Some(&place) {
                    let op = BarOp::SetCount {
                        place: place.clone(),
                        count: value.round().max(0.) as usize,
                    };
                    let _ = e.apply(EditOp::Bars(op), cx);
                }
            });
        })
        .render();
    let caption = t!("editor.buttons.count").to_string();
    let fits = design::ui_body_text_width(cx, &caption, 400.) + design::ui_value(cx, 114.) <= width;
    (if fits {
        h_flex().justify_between().items_center()
    } else {
        v_flex().items_start()
    })
    .flex_none()
    .w_full()
    .gap(design::ui_px(cx, 6.))
    .child(div().child(caption))
    .child(
        div()
            .flex_none()
            .debug_selector(|| "editor-button-count".into())
            .child(field),
    )
}

/// A hidden member explains its temporary state. A required one has no destructive action.
pub(in crate::shell::editor::pane) fn inspect(
    screen: &Entity<Screen>,
    place: &PlaceId,
    width: f32,
    p: MoonPalette,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let state = screen.read(cx);
    let handle = state.editor.clone();
    let mut body = v_flex()
        .flex_none()
        .w_full()
        .items_start()
        .gap(design::ui_px(cx, 12.))
        .debug_selector(|| "editor-button-form".into())
        .child(form::back_button(screen, false, cx));
    let Some(rows) = state.preferences.lite() else {
        return body;
    };
    let Some((_, member)) = rows.placements().find(place) else {
        return body;
    };
    if member.library_id().is_some() {
        let name = format!("{}{}", form::ROW_PREFIX, place.as_str());
        return form::view(screen, &name, width, p, window, cx);
    }
    let key = member.key();
    body = body.child(
        div()
            .w_full()
            .text_size(design::t_body_step_px(cx, 1.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(label(key)),
    );
    if let Some(count) = member.count()
        && let Some(LiteKind::Count { min, max }) =
            LiteControl::from_key(key).map(LiteControl::kind)
    {
        body = body.child(count_field(screen, place, count, (min, max), width, cx));
    }
    let hidden = inventory(state, &rows, cx)
        .unseen
        .into_iter()
        .find(|(_, items)| items.contains(&member));
    if let Some((why, _)) = hidden {
        body = body.child(div().text_color(rgb(p.text_muted)).child(format!(
            "{} · {}",
            t!("editor.buttons.unseen"),
            reason(why)
        )));
    }
    if controls::REQUIRED.contains(&key)
        && !rows
            .placements()
            .items()
            .any(|(_, item)| item.key() == key && item.place() != place)
    {
        return body.child(
            div()
                .text_color(rgb(p.text_muted))
                .debug_selector(|| "editor-button-locked".into())
                .child(t!("editor.buttons.required").to_string()),
        );
    }
    let id = place.clone();
    body.child(
        div()
            .debug_selector(|| "editor-button-delete".into())
            .child(
                MoonButton::new("editor-button-delete")
                    .small()
                    .ghost()
                    .text_segment(t!("editor.remove").to_string(), p.red, 500.)
                    .disabled(handle.read(cx).saving)
                    .on_click(move |_, w, cx| {
                        w.blur();
                        handle.update(cx, |e, cx| {
                            if e.buttons.selected().as_ref() == Some(&id) {
                                e.remove_button(cx);
                            }
                        });
                    }),
            ),
    )
}
