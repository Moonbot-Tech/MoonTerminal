//! A window-local library and inspector. Only the user's chosen pane width survives the session.

mod books;
mod cards;
pub(super) mod chart;
mod coin;
mod columns;
mod form;
mod look;
pub(super) mod monitor_map;
mod own_cards;
mod own_form;
mod spare;
pub(super) mod tables;
pub(super) mod windows;

use std::{cell::Cell, rc::Rc};

use gpui::*;
use moon_core::config::{
    AUTO_WORKSPACE_RAIL_WIDTH_MIN,
    presets::{allocate::need, ids::BlockKind},
};
use moon_ui::{
    MoonInputEvent, MoonInputState, MoonPalette, MoonScrollAxis, MoonScrollbarVisibility,
    MoonTabItem, MoonTabStrip, moon_scrollbar_overlay_with_palette, v_flex,
};
use rust_i18n::t;

use super::{GAP, Screen, dividers::Resize, drag::Gesture};
use crate::{Backend, design};
pub(super) use cards::chart_picture;
pub(super) use columns::Reorder;
pub(super) use look::ScaleDrag;

const MIN: f32 = 260.;
const MAX: f32 = 480.;
const DEFAULT: f32 = 312.;
const TAB_HEIGHT: f32 = 36.;
const PAGE_INSET: f32 = 12.;
pub(super) const SCENE_MIN: f32 = need(BlockKind::Orders).min[0];

/// Fitting at a high zoom must leave an ordinary block and the icon rung usable together.
pub(super) fn fitted(preferred: f32, width: f32, auto: bool, ratio: f32) -> f32 {
    let reserved = SCENE_MIN
        + if auto {
            AUTO_WORKSPACE_RAIL_WIDTH_MIN + GAP
        } else {
            0.
        };
    preferred.min((width - reserved) / ratio).clamp(MIN, MAX) * ratio
}

/// A page switch never changes the active dock or its undo history.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Blocks,
    Windows,
    Look,
}

/// This state belongs to one open editor. Switching blocks resets only the form scroll.
pub(super) struct Pane {
    pub page: Page,
    pub width: f32,
    pub bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    search: Entity<MoonInputState>,
    market: Entity<MoonInputState>,
    matches: coin::Matches,
    library: ScrollHandle,
    cards: own_cards::Navigation,
    form: ScrollHandle,
    look: look::Controls,
    expanded: Option<String>,
    /// Selection or journal revision changes invalidate the count, pointer movement does not.
    uses: Cell<Option<(moon_core::config::presets::library::LibraryId, u64, usize)>>,
}

impl Pane {
    /// Skip the extra header and toolbar measurements while editing unrelated blocks.
    pub(super) fn appearance_open(&self) -> bool {
        self.page == Page::Look
    }

    /// An absent or damaged width opens at the design's default.
    pub fn new(width: Option<f32>, window: &mut Window, cx: &mut Context<Screen>) -> Self {
        let search = cx.new(|cx| MoonInputState::new(window, cx));
        let market = cx.new(|cx| MoonInputState::new(window, cx));
        cx.subscribe(&market, |s, field, event: &MoonInputEvent, cx| {
            if matches!(event, MoonInputEvent::Change) {
                s.pane
                    .matches
                    .refresh(s.editor.read(cx), &field.read(cx).value(), cx);
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&search, |s, _, event: &MoonInputEvent, cx| {
            if matches!(event, MoonInputEvent::Change) {
                s.pane.library.set_offset(Point::default());
                cx.notify();
            }
        })
        .detach();
        Self {
            page: Page::Blocks,
            width: width
                .filter(|w| w.is_finite())
                .unwrap_or(DEFAULT)
                .clamp(MIN, MAX),
            bounds: Default::default(),
            search,
            market,
            matches: coin::Matches::default(),
            library: ScrollHandle::new(),
            cards: own_cards::Navigation::new(cx),
            form: ScrollHandle::new(),
            look: look::Controls::new(window, cx),
            expanded: None,
            uses: Cell::new(None),
        }
    }

    /// A delayed market catalogue only invalidates a query that is still open.
    pub fn catalog_changed(&mut self, editor: &Entity<super::Editor>, cx: &mut Context<Screen>) {
        if self.expanded.as_deref() == Some("coin") {
            self.matches = coin::Matches::default();
            self.matches
                .refresh(editor.read(cx), &self.market.read(cx).value(), cx);
            cx.notify();
        }
    }

    /// Never publish a temporary fit or a half-finished drag into the live layout.
    pub fn store(&self, backend: &Entity<Backend>, cx: &mut App) {
        if backend.read(cx).layout.editor_pane_width != Some(self.width) {
            backend.update(cx, |b, _| {
                b.layout.editor_pane_width = Some(self.width);
                b.layout_dirty = true;
            });
        }
    }

    /// Escape closes a subordinate choice before the block inspector.
    pub fn dismiss(&mut self) -> bool {
        self.expanded.take().is_some()
    }

    /// Selecting a block opens its first field. Clearing one keeps the requested page.
    pub fn selection_changed(&mut self, selected: bool) {
        if selected {
            self.page = Page::Blocks;
        }
        self.cards.reset();
        self.invalidate_uses();
        self.expanded = None;
        self.form.set_offset(Point::default());
    }

    /// Placement changes can affect the count without changing which block is selected.
    pub fn invalidate_uses(&self) {
        self.uses.set(None);
    }

    /// Present all members in the input-safe pane, even when the scene fits only an icon.
    pub fn open_dock_tabs(&mut self) {
        self.form.set_offset(Point::default());
        self.expanded = Some("dock-tab".into());
    }
}

/// A chart carries its own tab strip. The one-line feed and mini chart need no extra title.
pub(super) fn header_default(name: &str) -> bool {
    crate::panels::instance::editor_header(name, false, None)
}

/// Keep the tab fixed and let the library, search and long column lists scroll as a unit.
pub(super) fn view(
    screen: &Entity<Screen>,
    width: f32,
    p: MoonPalette,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let state = screen.read(cx);
    let bounds = state.pane.bounds.clone();
    let saving = state.editor.read(cx).saving;
    let selected = state.editor.read(cx).selected.clone();
    state.pane.cards.clear();
    let inner = width - design::ui_value(cx, 2. * PAGE_INSET + 1.);
    let (body, scroll) = if state.pane.page == Page::Windows {
        (
            windows::view(screen, inner, p, cx),
            state.desk.scroll.clone(),
        )
    } else if state.pane.page == Page::Look {
        (
            look::view(screen, inner, p, cx),
            state.pane.look.scroll.clone(),
        )
    } else if let Some(place) = state.editor.read(cx).buttons.selected() {
        let scroll = state.pane.form.clone();
        (spare::inspect(screen, &place, inner, p, window, cx), scroll)
    } else if let Some(name) = &selected {
        let scroll = state.pane.form.clone();
        (form::view(screen, name, inner, p, window, cx), scroll)
    } else {
        (
            cards::library(screen, inner, p, cx),
            state.pane.library.clone(),
        )
    };
    let body = body.p(design::ui_px(cx, PAGE_INSET)).w_full();
    // The form can mount a text input and needs exclusive access to the app.
    let state = screen.read(cx);
    let body = match &state.gesture {
        Some(Gesture::Scale(hold)) if state.pane.appearance_open() => {
            hold.anchor(body, scroll.clone(), cx)
        }
        _ => body.into_any_element(),
    };
    let weak = screen.downgrade();
    let tabs = weak.clone();
    let pages = [
        (Page::Blocks, t!("editor.blocks").to_string()),
        (Page::Windows, t!("editor.windows").to_string()),
        (Page::Look, t!("editor.look").to_string()),
    ];
    let order = pages.each_ref().map(|(page, _)| *page);
    v_flex()
        .flex_none()
        .relative()
        .h_full()
        .min_h_0()
        .w(px(width))
        .debug_selector(|| "editor-pane".into())
        .font_family(design::ui_font())
        .text_size(design::t_body(cx))
        .text_color(rgb(p.text))
        .bg(rgb(p.shell_high))
        .border_l(design::ui_px(cx, 1.))
        .border_color(rgb(p.border))
        .child(
            canvas(move |b, _, _| bounds.set(Some(b)), |_, (), _, _| {})
                .absolute()
                .inset_0(),
        )
        .child(
            div()
                .w_full()
                .h(design::ui_px(cx, TAB_HEIGHT))
                .flex_none()
                .pt(design::ui_px(cx, 4.))
                .overflow_hidden()
                .debug_selector(|| "editor-pages".into())
                .child(design::chrome_tab_strip(
                    MoonTabStrip::new("editor-pages")
                        .padding_left(design::ui_value(cx, 8.))
                        .gap(design::ui_value(cx, 2.))
                        .items(pages.into_iter().map(|(page, label)| {
                            MoonTabItem::new(label)
                                .selected(state.pane.page == page)
                                .disabled(saving)
                        }))
                        .on_click(move |index, _, w, c| {
                            if let Some(&page) = order.get(index) {
                                let _ = tabs.update(c, |s, c| s.show_page(page, w, c));
                            }
                        }),
                    p,
                    window,
                    cx,
                )),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .w_full()
                .child(
                    div()
                        .id("editor-page")
                        .debug_selector(|| "editor-page".into())
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .child(body),
                )
                .children(moon_scrollbar_overlay_with_palette(
                    "editor-scroll",
                    &scroll,
                    MoonScrollAxis::Vertical,
                    MoonScrollbarVisibility::Always,
                    p,
                    window,
                    cx,
                )),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(design::ui_px(cx, 7.))
                .cursor_col_resize()
                .debug_selector(|| "editor-pane-grip".into())
                .hover(move |d| d.bg(design::moon_alpha(p.accent, 0.28)))
                .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                    window.blur();
                    let _ = weak.update(cx, |state, cx| {
                        if !state.editor.read(cx).saving {
                            state.gesture = Some(Gesture::Resize(Resize::pane(
                                state,
                                event.position,
                                width,
                                window,
                                cx,
                            )));
                            cx.notify();
                        }
                    });
                }),
        )
}
