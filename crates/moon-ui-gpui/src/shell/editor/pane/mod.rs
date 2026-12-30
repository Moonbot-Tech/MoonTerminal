//! A window-local library and inspector. Only the user's chosen pane width survives the session.

mod books;
mod cards;
pub(super) mod chart;
mod coin;
mod columns;
mod form;
pub(super) mod tables;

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

const MIN: f32 = 260.;
const MAX: f32 = 480.;
const DEFAULT: f32 = 312.;
const TAB_HEIGHT: f32 = 36.;
pub(super) const SCENE_MIN: f32 = need(BlockKind::Orders).min[0];

/// Fitting at a high zoom must leave an ordinary block and the icon rung usable together.
pub(super) fn fitted(preferred: f32, width: f32, auto: bool) -> f32 {
    let reserved = SCENE_MIN
        + if auto {
            AUTO_WORKSPACE_RAIL_WIDTH_MIN + GAP
        } else {
            0.
        };
    preferred.min(width - reserved).clamp(MIN, MAX)
}

/// This state belongs to one open editor. Switching blocks resets only the form scroll.
pub(super) struct Pane {
    pub width: f32,
    pub bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    search: Entity<MoonInputState>,
    market: Entity<MoonInputState>,
    matches: coin::Matches,
    library: ScrollHandle,
    form: ScrollHandle,
    expanded: Option<String>,
}

impl Pane {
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
            width: width
                .filter(|w| w.is_finite())
                .unwrap_or(DEFAULT)
                .clamp(MIN, MAX),
            bounds: Default::default(),
            search,
            market,
            matches: coin::Matches::default(),
            library: ScrollHandle::new(),
            form: ScrollHandle::new(),
            expanded: None,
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

    /// A newly selected block starts at its first field.
    pub fn selection_changed(&mut self) {
        self.expanded = None;
        self.form.set_offset(Point::default());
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
    let editor = state.editor.read(cx);
    let inner = width - 25.;
    let (body, scroll) = if let Some(name) = &editor.selected {
        (
            form::view(screen, name, inner, p, cx),
            state.pane.form.clone(),
        )
    } else {
        (
            cards::library(screen, inner, p, cx),
            state.pane.library.clone(),
        )
    };
    let weak = screen.downgrade();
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
        .border_l_1()
        .border_color(rgb(p.border))
        .child(
            canvas(move |b, _, _| bounds.set(Some(b)), |_, (), _, _| {})
                .absolute()
                .inset_0(),
        )
        .child(
            div()
                .w_full()
                .h(px(TAB_HEIGHT))
                .flex_none()
                .pt(px(4.))
                .overflow_hidden()
                .child(
                    MoonTabStrip::new("editor-pages")
                        .padding_left(8.)
                        .item(MoonTabItem::new(t!("editor.blocks").to_string()).selected(true)),
                ),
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
                        .child(body.p(px(12.)).w_full()),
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
                .w(px(7.))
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
