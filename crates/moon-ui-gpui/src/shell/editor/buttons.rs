//! A placement keeps the same address on a row, in More and on the inspector shelf.
//! The live controls still decide what fits. Only their final painted forms supply hits.

mod gesture;
mod marks;

pub(super) use gesture::Drag;
pub(crate) use marks::Tracking;

use gpui::*;
use moon_core::config::presets::{
    edit::{
        EditOp,
        bars::{BarOp, Source},
    },
    library::{Button, LibraryId, OwnBlock},
    sections::bars::{BarId, Item, PlaceId, controls},
};

use super::{Editor, EditorEvent, Screen, preferences};
use crate::chrome::lite::{LiteControl, LiteView};
use rust_i18n::t;

/// Names shared by the inspector, spare shelf, folded menu and accessibility tooltips.
pub(super) fn label(key: &str) -> String {
    match key {
        controls::TRADE_MODE => t!("editor.buttons.trade_mode").to_string(),
        controls::CORE => t!("editor.buttons.core").to_string(),
        controls::STOP => t!("editor.buttons.stop").to_string(),
        controls::TIMEFRAMES => t!("editor.buttons.timeframes").to_string(),
        _ => LiteControl::from_key(key)
            .map(|control| t!(control.label_key()).to_string())
            .unwrap_or_default(),
    }
}

impl Editor {
    /// Reuse the block inspector's authority, including unpublished creations and removals.
    pub(in crate::shell::editor) fn own_button<'a>(
        &'a self,
        link: LibraryId,
        cx: &'a App,
    ) -> Option<&'a Button> {
        let live = &self.backend.read(cx).presets.library;
        let OwnBlock::Button(button) = self.record.draft.own(live, link)? else {
            return None;
        };
        Some(button)
    }

    /// Custom commands always name the same affected target on the shelf and in More.
    pub(in crate::shell::editor) fn button_title(&self, item: &Item, cx: &App) -> String {
        if let Some(id) = item.library_id() {
            return self
                .own_button(id, cx)
                .map(|button| {
                    crate::shell::own_button::ButtonState::resolve(
                        button,
                        &self.group,
                        self.backend.read(cx),
                    )
                    .text()
                })
                .unwrap_or_else(|| t!("editor.own_unavailable").to_string());
        }
        label(item.key())
    }

    /// Block names and placement ids are separate namespaces.
    pub(super) fn has_selection(&self) -> bool {
        self.selected.is_some() || self.buttons.selected().is_some()
    }

    /// The inspector never reads a stale row between two edits in the same frame.
    pub(super) fn rows(&self, cx: &App) -> LiteView {
        preferences::draft_lite(
            &self.record.draft,
            &self.backend.read(cx).layout,
            &self.group,
        )
    }

    /// Undo, deleting a panel or resetting the preset can retire an inspected address.
    pub(super) fn reconcile_button(&mut self, cx: &mut Context<Self>) {
        self.buttons.dismiss();
        if let Some(selected) = self.buttons.selected()
            && self.rows(cx).placements().find(&selected).is_none()
        {
            self.buttons.clear_selection();
            cx.emit(EditorEvent::Selected);
        }
    }

    /// A click changes the inspector without pushing an undo step or opening a live popup.
    pub(super) fn choose_button(&mut self, place: PlaceId, cx: &mut Context<Self>) {
        if self.saving || self.rows(cx).placements().find(&place).is_none() {
            return;
        }
        self.selected = None;
        self.buttons.choose(place);
        cx.emit(EditorEvent::Selected);
        cx.notify();
    }

    /// A duplicate keeps the original adjacent and starts an independent definition.
    pub(super) fn duplicate_row_button(&mut self, cx: &mut Context<Self>) {
        let Some(place) = self.buttons.selected() else {
            return;
        };
        let rows = self.rows(cx);
        let Some((row, item)) = rows.placements().find(&place) else {
            return;
        };
        if item.library_id().is_some()
            && let Some(index) = rows.row(row).iter().position(|item| item.place() == &place)
        {
            self.put_button(
                EditOp::Bars(BarOp::Place {
                    source: Source::Duplicate(place),
                    row: row.clone(),
                    index: index + 1,
                }),
                cx,
            );
        }
    }

    /// Deletion by key and by inspector button goes through the same required-control checks.
    pub(super) fn remove_button(&mut self, cx: &mut Context<Self>) {
        if let Some(place) = self.buttons.selected() {
            let _ = self.apply(EditOp::Bars(BarOp::Remove(place)), cx);
        }
    }

    /// A new button panel lands under its block name. Select its first member, even if folded.
    pub(super) fn put_button(&mut self, op: EditOp, cx: &mut Context<Self>) {
        let panel = matches!(op, EditOp::PlaceButton { .. });
        let remove = matches!(op, EditOp::Bars(BarOp::Remove(_)));
        let Ok(landing) = self.apply(op, cx) else {
            return;
        };
        if remove {
            return;
        }
        let place = if panel {
            self.rows(cx)
                .row(&BarId::Panel(landing.name))
                .first()
                .map(|item| item.place().clone())
        } else {
            Some(PlaceId(landing.name))
        };
        if let Some(place) = place {
            self.choose_button(place, cx);
        }
    }
}
