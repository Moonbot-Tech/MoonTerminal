//! The interface language as a select, every language beside its flag.
//!
//! `MoonSelect` draws its field and its rows from text alone; MoonUI's combobox is the same field and
//! list with rows of any content.

#[cfg(test)]
mod tests;

use gpui::*;
use moon_core::config::Language;
use moon_ui::{
    MoonButtonSize, MoonCombobox, MoonComboboxEvent, MoonComboboxState, MoonComponentIndexPath,
    MoonPalette, MoonSearchableListItem, MoonSearchableVec, h_flex, rgba_from,
};

use super::marks::flag;
use crate::design;

/// What an owner keeps of the picker.
pub(crate) type LanguageState = MoonComboboxState<MoonSearchableVec<LanguageItem>>;

/// One language of the list.
#[derive(Clone)]
pub(crate) struct LanguageItem(Language);

impl MoonSearchableListItem for LanguageItem {
    type Value = Language;

    fn title(&self) -> SharedString {
        self.0.label().into()
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        Marked(self.0)
    }

    fn value(&self) -> &Language {
        &self.0
    }
}

/// A language's flag and its own name for itself.
#[derive(IntoElement)]
struct Marked(Language);

impl RenderOnce for Marked {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        h_flex()
            .items_center()
            .gap(design::ui_px(cx, 8.0))
            .child(flag(self.0, cx))
            .child(self.0.label())
    }
}

/// The picker's state; `on_pick` takes the language the user picks.
pub(crate) fn language_state<V: 'static>(
    current: Language,
    on_pick: impl Fn(&mut V, Language, &mut Context<V>) + 'static,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Entity<LanguageState> {
    let state = cx.new(|cx| closed_list(current, window, cx));
    cx.subscribe(&state, move |this, _, event, cx| {
        let MoonComboboxEvent::Change(picked) = event else {
            return;
        };
        if let Some(language) = picked.first() {
            on_pick(this, *language, cx);
        }
    })
    .detach();
    state
}

/// A closed list of every language with `current` picked.
fn closed_list(
    current: Language,
    window: &mut Window,
    cx: &mut Context<LanguageState>,
) -> LanguageState {
    let items = MoonSearchableVec::new(Language::ALL.map(LanguageItem));
    MoonComboboxState::new(items, index(current), window, cx)
}

/// The picker. It shows `current`, the language its owner holds, so a pick that was refused does not
/// stay on screen.
#[derive(IntoElement)]
pub(crate) struct LanguagePicker {
    pub(crate) id: &'static str,
    pub(crate) state: Entity<LanguageState>,
    pub(crate) current: Language,
    pub(crate) disabled: bool,
    /// Width of the field and of its list.
    pub(crate) width: Pixels,
}

impl RenderOnce for LanguagePicker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.state.read(cx).selected_value() != Some(self.current) {
            self.state.update(cx, |state, cx| {
                state.set_selected_indices(index(self.current), window, cx);
            });
        }
        let muted = rgba_from(MoonPalette::active(cx).text_muted, 1.0);
        let (state, current) = (self.state.downgrade(), self.current);
        div().id(self.id).w(self.width).child(
            MoonCombobox::new(&self.state)
                .trigger_button_size(MoonButtonSize::density(cx))
                .menu_width(self.width)
                .disabled(self.disabled)
                .render_trigger(move |trigger, window, cx| {
                    // Disabled, the field opens no list, and one already open could still be picked
                    // from. The combobox closes its list for nobody outside, so it starts anew.
                    if trigger.open && trigger.disabled {
                        let state = state.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = state.update(cx, |state, cx| {
                                *state = closed_list(current, window, cx);
                                cx.notify();
                            });
                        });
                    }
                    // A trigger of one's own comes without the field's arrow.
                    let arrow = svg()
                        .path("icons/chevron-down.svg")
                        .flex_none()
                        .size(design::ui_px(cx, 12.0))
                        .text_color(muted);
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .children(trigger.selection.first().map(|(_, item)| Marked(item.0)))
                        .child(arrow)
                }),
        )
    }
}

/// Where `language` stands in the list, as a selection of it.
fn index(language: Language) -> Vec<MoonComponentIndexPath> {
    let row = Language::ALL.iter().position(|other| *other == language);
    row.map(MoonComponentIndexPath::new).into_iter().collect()
}
