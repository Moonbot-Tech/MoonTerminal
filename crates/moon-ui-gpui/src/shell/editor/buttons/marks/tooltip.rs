//! Folded commands are behind the editor's input shield. Their normal hover listeners
//! never see the bubble phase, so the editor's capture path owns the hover delay.

use super::{Hit, Tracking};
use crate::{panels::common::text_tooltip, problem_report::covers, shell::editor::Screen};
use gpui::*;
use moon_core::config::presets::sections::bars::PlaceId;
use std::{rc::Rc, time::Duration};

/// Dropping the hover on departure, dismissal or a new selection cancels the pending task.
pub(super) struct Hover {
    id: PlaceId,
    timer: Option<Task<()>>,
}

impl Hover {
    /// Match the exact menu placement, even if several entries use the same definition.
    pub(super) fn ready(&self, id: &PlaceId) -> bool {
        &self.id == id && self.timer.is_none()
    }
}

impl Tracking {
    /// Use the clipped editor hits. A held press cannot begin a tooltip during a drag.
    pub(in crate::shell::editor) fn hover_menu(
        &self,
        pos: Option<Point<Pixels>>,
        cx: &mut Context<Screen>,
    ) {
        let mut frame = self.0.borrow_mut();
        if frame.open.is_none() {
            return;
        }
        let next = pos.and_then(|pos| {
            frame.foreground(pos).iter().rev().find_map(|(hit, rect)| {
                if let Hit::Folded(id) = hit
                    && rect.contains(&pos)
                {
                    return Some(id.clone());
                }
                None
            })
        });
        if frame.hover.as_ref().map(|hover| &hover.id) == next.as_ref() {
            return;
        }
        if frame
            .hover
            .as_ref()
            .is_some_and(|hover| hover.timer.is_none())
        {
            cx.notify();
        }
        frame.hover = next.map(|id| {
            // GPUI's normal tooltip delay is private to the Div handler.
            let delay = cx.background_executor().timer(Duration::from_millis(800));
            let timer = cx.spawn(async move |screen, cx| {
                delay.await;
                let _ = screen.update(cx, |state, cx| {
                    let marks = state.editor.read(cx).buttons.clone();
                    if let Some(hover) = &mut marks.0.borrow_mut().hover {
                        hover.timer = None;
                        cx.notify();
                    }
                });
            });
            Hover {
                id,
                timer: Some(timer),
            }
        });
    }
}

/// Register the same covered text view as the live command, with the current menu's clip and zoom.
pub(super) fn tip(text: String) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let at = window.mouse_position();
            let visible = bounds.intersect(&window.content_mask().bounds);
            if covers::active() || !visible.contains(&at) {
                return;
            }
            let view = text_tooltip(text)(window, cx);
            window.set_tooltip(AnyTooltip {
                view,
                mouse_position: at,
                check_visible_and_update: Rc::new(move |_, w, _| {
                    visible.contains(&w.mouse_position())
                }),
            });
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0()
}
