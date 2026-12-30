//! Library of reusable definitions. A click places a link. The independent
//! remove control deletes the definition, even when it currently has no placements.

use gpui::{prelude::FluentBuilder, *};
use moon_core::config::presets::{
    edit::bars::Source,
    ids::BlockKind,
    library::{Button, LibraryId, OwnBlock, Tile},
};
use moon_ui::{MoonButton, MoonPalette, MoonSelectableCard, h_flex, v_flex};
use rust_i18n::t;

use super::{
    super::{Screen, drag},
    look,
};
use crate::{
    design,
    panels::{common::LiveTip, own_button_block, tile},
    persistence::panel_meta,
    shell::own_button::ButtonState,
};

/// Never use a filtered row index as authority for a keyboard placement.
#[derive(Clone, PartialEq, Eq)]
enum Address {
    Card(BlockKind, Option<LibraryId>),
    Restore(Source),
    Look(look::Choice),
    Choose(moon_core::config::presets::sections::bars::PlaceId),
}

/// The editor owns Tab while the trading keyboard is locked. The focused card
/// follows its identity across paints and only mounted choices can receive Enter.
pub(super) struct Navigation {
    pub(super) focus: FocusHandle,
    selected: Option<Address>,
    choices: std::cell::RefCell<Vec<(Address, ScrollAnchor)>>,
}

impl Navigation {
    /// The holder exists only as long as this editor, never in the live workspace.
    pub(super) fn new(cx: &App) -> Self {
        Self {
            focus: cx.focus_handle(),
            selected: None,
            choices: Default::default(),
        }
    }

    /// Shelf entries share keyboard navigation with the library in visual order.
    pub(super) fn button(&self, source: &Source, spare: bool, anchor: ScrollAnchor) -> bool {
        let address = match source {
            Source::Move(id) if !spare => Address::Choose(id.clone()),
            _ => Address::Restore(source.clone()),
        };
        let selected = self.selected.as_ref() == Some(&address);
        self.choices.borrow_mut().push((address, anchor));
        selected
    }

    /// A filter change can drop the selected card without changing the draft.
    pub(super) fn clear(&self) {
        self.choices.borrow_mut().clear();
    }

    /// Leaving the library retires the previous keyboard target.
    pub(super) fn reset(&mut self) {
        self.selected = None;
        self.clear();
    }
}

impl super::Pane {
    /// Keep a keyboard outline out of the measured control. The pane owns Tab because
    /// the trading key interceptor never forwards workspace shortcuts while editing.
    pub(super) fn look_target(
        &self,
        choice: look::Choice,
        control: Div,
        p: MoonPalette,
    ) -> Stateful<Div> {
        let address = Address::Look(choice);
        let selected = self.cards.selected.as_ref() == Some(&address);
        let anchor = ScrollAnchor::for_handle(self.look.scroll.clone());
        let mut choices = self.cards.choices.borrow_mut();
        let index = choices.len();
        choices.push((address, anchor.clone()));
        control
            .id(("editor-look-target", index))
            .relative()
            .anchor_scroll(Some(anchor))
            .when(selected, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(6.))
                        .track_focus(&self.cards.focus)
                        .focus_visible(move |style| style.border_2().border_color(rgb(p.accent))),
                )
            })
    }

    /// Arrow keys can only move the slider while its focus belongs to this editor.
    pub(in crate::shell::editor) fn step_focused(
        &self,
        state: &Screen,
        direction: i8,
        w: &Window,
        cx: &mut App,
    ) {
        if self.cards.focus.is_focused(w)
            && self.cards.selected == Some(Address::Look(look::Choice::Scale))
        {
            look::key_scale(state, direction, cx);
        }
    }

    /// Tab and Shift-Tab cycle in display order, revealing the destination in a long list.
    pub(in crate::shell::editor) fn move_card_focus(
        &mut self,
        back: bool,
        w: &mut Window,
        cx: &mut Context<Screen>,
    ) {
        let choices = self.cards.choices.borrow();
        let n = choices.len();
        if n == 0 {
            return;
        }
        let previous = self
            .cards
            .selected
            .as_ref()
            .filter(|_| self.cards.focus.is_focused(w))
            .and_then(|current| choices.iter().position(|(key, _)| key == current));
        let index = if back {
            previous.unwrap_or(0).checked_sub(1).unwrap_or(n - 1)
        } else {
            previous.map_or(0, |i| (i + 1) % n)
        };
        let (key, anchor) = &choices[index];
        self.cards.selected = Some(key.clone());
        w.focus(&self.cards.focus, cx);
        anchor.scroll_to(w, cx);
        cx.notify();
    }

    /// Keep the same admission and selection path as a short pointer press.
    pub(in crate::shell::editor) fn place_focused(
        &self,
        state: &Screen,
        w: &mut Window,
        cx: &mut App,
    ) {
        let Some(address) = &self.cards.selected else {
            return;
        };
        if !self.cards.focus.is_focused(w)
            || !self
                .cards
                .choices
                .borrow()
                .iter()
                .any(|(key, _)| key == address)
        {
            return;
        }
        if !matches!(address, Address::Look(_)) {
            w.blur();
        }
        let editor = &state.editor;
        match address {
            Address::Look(choice) => choice.activate(state, cx),
            Address::Card(kind, link) => {
                if !editor.read(cx).backend.read(cx).presets.library.read_only() {
                    editor.update(cx, |e, cx| e.place_card(*kind, *link, cx));
                }
            }
            Address::Choose(place) => editor.update(cx, |e, cx| e.choose_button(place.clone(), cx)),
            Address::Restore(source) => state.add_spare(source.clone(), cx),
        }
    }
}

/// One resolution supplies search, tooltip, pressed state and the actual button face.
enum Content<'a> {
    New,
    Tile(&'a Tile),
    Button(&'a Button, Box<ButtonState>),
}

/// A hover-revealed cross belongs to the card, outside the placement gesture.
#[derive(IntoElement)]
struct Delete {
    group: SharedString,
    index: usize,
    button: MoonButton,
}

impl RenderOnce for Delete {
    /// Keyboard navigation also exposes the control without requiring pointer movement.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let index = self.index;
        div()
            .absolute()
            .top(px(3.))
            .right(px(3.))
            .size(px(22.))
            .rounded(px(4.))
            .bg(rgb(p.surface))
            .border_1()
            .border_color(rgb(p.border))
            .when(!window.last_input_was_keyboard(), |d| {
                d.opacity(0.).group_hover(self.group, |s| s.opacity(1.))
            })
            .debug_selector(move || format!("editor-own-delete-{index}"))
            .on_mouse_down(MouseButton::Left, |_, _, app| app.stop_propagation())
            .child(self.button)
    }
}

/// A typed card owns its address and its explanation. Neither depends on the filtered index.
struct Card<'a> {
    kind: BlockKind,
    link: Option<LibraryId>,
    content: Content<'a>,
    title: String,
    tip: String,
}

impl Card<'_> {
    /// Clicking the cross cannot begin a drag or create a placement on release.
    fn draw(
        &self,
        screen: &Entity<Screen>,
        index: usize,
        width: f32,
        p: MoonPalette,
        cx: &App,
    ) -> AnyElement {
        let handle = &screen.read(cx).editor;
        let editor = handle.read(cx);
        let b = editor.backend.read(cx);
        let disabled = editor.saving || b.presets.library.read_only();
        let kind = self.kind;
        let link = self.link;
        let name = kind.panel_name();
        let ui = screen.clone();
        let key = link.map_or_else(|| format!("new-{name}"), |id| format!("own-{id:?}"));
        let content = match &self.content {
            Content::New => MoonSelectableCard::new(format!("editor-{key}"))
                .disabled(disabled)
                .child(
                    v_flex()
                        .min_h(px(42.))
                        .w_full()
                        .justify_center()
                        .items_center()
                        .gap(px(4.))
                        .text_size(design::t_body_step_px(cx, -0.5))
                        .line_height(px(16.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(
                            svg()
                                .path("icons/plus.svg")
                                .size(px(14.))
                                .text_color(rgb(p.accent)),
                        )
                        .child(div().max_w_full().text_center().child(self.title.clone())),
                )
                .into_any_element(),
            Content::Tile(tile) => div()
                .w_full()
                .border_1()
                .border_color(rgb(p.border))
                .rounded(px(6.))
                .overflow_hidden()
                .child(tile::Face {
                    id: format!("preview-{key}").into(),
                    card: Some(width - 2.),
                    tile: (*tile).clone(),
                    backend: editor.backend.clone(),
                    group: editor.group.clone(),
                })
                .into_any_element(),
            Content::Button(button, state) => {
                own_button_block::card(button, state, width, index, cx)
            }
        };
        let trigger = div()
            .id(SharedString::from(key.clone()))
            .relative()
            .w_full()
            .rounded(px(6.))
            .debug_selector(move || {
                if link.is_some() {
                    format!("editor-own-card-{index}")
                } else {
                    format!("editor-card-{name}")
                }
            })
            .child(content)
            .when(!disabled, |d| {
                let pane = &screen.read(cx).pane;
                let anchor = ScrollAnchor::for_handle(pane.library.clone());
                pane.cards
                    .choices
                    .borrow_mut()
                    .push((Address::Card(kind, link), anchor.clone()));
                d.cursor_grab()
                    .anchor_scroll(Some(anchor))
                    .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
                        w.prevent_default();
                        drag::library_card(&ui, kind, link, ev.position, w, cx);
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .border_1()
                            .rounded(px(6.))
                            .border_color(transparent_black())
                            .when(
                                pane.cards.selected == Some(Address::Card(kind, link)),
                                |d| {
                                    d.track_focus(&pane.cards.focus).focus_visible(move |s| {
                                        s.border_2().border_color(rgb(p.accent))
                                    })
                                },
                            )
                            .hover(move |d| d.border_color(rgb(p.accent))),
                    )
            });
        let trigger = if matches!(self.content, Content::Tile(_)) {
            trigger.into_any_element()
        } else {
            LiveTip {
                id: key.clone().into(),
                text: self.tip.clone(),
                root: trigger,
            }
            .into_any_element()
        };
        let editor = handle.clone();
        let group = SharedString::from(format!("editor-card-{key}"));
        div()
            .relative()
            .group(group.clone())
            .flex_none()
            .w(px(width))
            .child(trigger)
            .when_some(link, |column, id| {
                column.child(Delete {
                    group,
                    index,
                    button: MoonButton::new(SharedString::from(format!("editor-delete-{key}")))
                        .xsmall()
                        .ghost()
                        .icon("icons/close.svg")
                        .disabled(disabled)
                        .tooltip(t!("editor.delete_own").to_string())
                        .on_click(move |_, w, cx| {
                            w.blur();
                            editor.update(cx, |editor, cx| editor.delete_own(id, cx));
                        }),
                })
            })
            .into_any_element()
    }
}

/// A missing or unreadable library never looks like a writable empty one.
pub(super) fn section(
    screen: &Entity<Screen>,
    heading: &str,
    query: &str,
    width: f32,
    p: MoonPalette,
    cx: &App,
) -> Option<Div> {
    let editor = screen.read(cx).editor.read(cx);
    let b = editor.backend.read(cx);
    let matches = |s: &str| s.to_lowercase().contains(query);
    let all = matches(heading);
    let mut cards = Vec::new();
    for (kind, title) in [
        (BlockKind::Tile, t!("editor.new_tile").to_string()),
        (BlockKind::Button, t!("editor.new_button").to_string()),
    ] {
        if all || matches(&title) || matches(&panel_meta::panel_title(kind.panel_name())) {
            cards.push(Card {
                kind,
                link: None,
                content: Content::New,
                tip: title.clone(),
                title,
            });
        }
    }
    let fresh = cards.len();
    for (id, block) in editor.record.draft.own_entries(&b.presets.library) {
        let (title, tip, content) = match block {
            OwnBlock::Button(button) => {
                if button.action.is_none() {
                    continue;
                }
                let state = ButtonState::resolve(button, &editor.group, b);
                (
                    state.text(),
                    state.tooltip.clone(),
                    Content::Button(button, Box::new(state)),
                )
            }
            OwnBlock::Tile(value) => (
                tile::labels::title(value),
                tile::labels::figure(&value.figure),
                Content::Tile(value),
            ),
        };
        if all
            || matches(&title)
            || matches(&tip)
            || matches(&panel_meta::panel_title(block.kind().panel_name()))
        {
            cards.push(Card {
                kind: block.kind(),
                link: Some(id),
                content,
                title,
                tip,
            });
        }
    }
    if cards.is_empty() {
        return None;
    }
    let mut section = v_flex()
        .flex_none()
        .gap(design::ui_px(cx, 8.))
        .mb(design::ui_px(cx, 16.))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child(heading.to_owned()),
        );
    if b.presets.library.read_only() {
        section = section.child(
            div()
                .text_color(rgb(p.amber))
                .child(t!("editor.unavailable").to_string()),
        );
    }
    let (columns, column, gap) = super::cards::columns(width, cx);
    let start = usize::from(columns == 2 && cards.len() % 2 == 1);
    if start == 1
        && let Some(first) = cards.first()
    {
        section = section.child(first.draw(screen, 0, width, p, cx));
    }
    for (i, pair) in cards[start..].chunks(columns).enumerate() {
        section = section.child(h_flex().items_start().gap(px(gap)).children(
            pair.iter().enumerate().map(|(j, card)| {
                let index = (start + columns * i + j).saturating_sub(fresh);
                card.draw(screen, index, column, p, cx)
            }),
        ));
    }
    Some(section)
}
