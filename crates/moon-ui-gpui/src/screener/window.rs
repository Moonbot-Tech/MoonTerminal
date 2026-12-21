//! The Screener window: its title, its tab strip with the settings gear, and the tab on screen.
//!
//! The window draws the frame and nothing else. What a tab shows is a page of its own
//! ([`super::tabs`]), and only the chosen page is drawn: switching tells the page left behind that
//! it is hidden, and it stops following the feed until it is chosen again. Closing the window drops
//! every page with it.
//!
//! The window's own render reads no `Backend` while no popup of the gear is up. Reading an entity
//! during a draw makes every later notification of it repaint the window, and `Backend` notifies on
//! any order or status change — a tab that shows none of that would repaint for all of it.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonBackgroundPolicy, MoonPalette, MoonTabItem, MoonTabStrip, MoonWindowFrame, Root, h_flex,
    v_flex,
};
use rust_i18n::t;

use super::tabs::{ScreenerTab, TabDeck};
use super::view::min_window_size;
use crate::design::{moon, moon_alpha};
use crate::{Backend, design};

/// Design-unit height of the title bar.
const HEADER_H: f32 = 32.0;

/// The singleton Screener window: the tabs and the settings popup.
pub(super) struct ScreenerWindow {
    pub(super) backend: Entity<Backend>,
    pub(super) deck: TabDeck,
    /// Which popup hangs under the gear.
    pub(super) popup: Option<WindowPopup>,
}

/// A popup of the gear. One at a time: the second is reached from the first and takes its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WindowPopup {
    /// The window's settings.
    Settings,
    /// The auto figures of the Levels grid.
    Figures,
}

impl ScreenerWindow {
    /// Open on the tab the last window was left on.
    fn new(backend: Entity<Backend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tab = ScreenerTab::from_key(backend.read(cx).layout.screener_tab.as_deref());
        let page = tab.build(&backend, window, cx);

        // Persist window position and size in the layout so the window reopens in the same geometry.
        cx.observe_window_bounds(window, |this, window, cx| {
            let geom = crate::window::windowing::window_geom_rect(window, cx);
            this.backend.update(cx, |b, _| {
                let geom = geom.keeping_display_of(b.layout.screener_window);
                if b.layout.screener_window != Some(geom) {
                    b.layout.screener_window = Some(geom);
                    b.layout_dirty = true;
                }
            });
        })
        .detach();
        Self {
            backend,
            deck: TabDeck::new(tab, page),
            popup: None,
        }
    }

    /// Show another tab, remember it for the next window, and hand it the keyboard.
    fn select_tab(&mut self, tab: ScreenerTab, window: &mut Window, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        if !self.deck.select(tab, window, cx, |window, cx| {
            tab.build(&backend, window, cx)
        }) {
            return;
        }
        self.backend.update(cx, |b, _| {
            b.layout.screener_tab = Some(tab.key().to_string());
            b.layout_dirty = true;
        });
        // Keys a page listens for reach it only while the focus is inside it.
        window.focus(&self.deck.page().focus, cx);
        cx.notify();
    }

    /// The row under the title: the tabs on the left, the settings gear on the right.
    ///
    /// A row of its own rather than a place in the title: the title is the window's drag handle,
    /// its hit overlay lies over the whole bar, and a tab under it would never see a click.
    fn tab_row(&self, p: MoonPalette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let facet = design::is_facet(cx);
        let active = self.deck.active();
        let view = cx.entity();
        let strip = MoonTabStrip::new("screener-tabs")
            .padding_left(8.0)
            .gap(4.0)
            // Facet skin: the row rules its whole width with one fading rule, so the strip's own
            // would lie over it across the tabs.
            .bottom_rule(!facet)
            .items(
                ScreenerTab::ALL
                    .iter()
                    .map(|tab| MoonTabItem::new(tab.caption()).selected(*tab == active)),
            )
            .on_click(move |ix, _event, window, app| {
                let Some(tab) = ScreenerTab::ALL.get(ix).copied() else {
                    return;
                };
                view.update(app, |this, cx| this.select_tab(tab, window, cx));
            });
        let strip = design::chrome_tab_strip(strip, p, window, cx);
        h_flex()
            .relative()
            .flex_none()
            .w_full()
            .h(design::tab_strip_h(cx))
            .items_center()
            // The row paints the ground the strip paints over its own width, so the gear stands on
            // the same surface as the tabs. The Facet skin paints neither.
            .when(!facet, |row| row.bg(moon(p.shell_high)))
            // The hairline that closes the row, continued under the gear where the strip's ends.
            .child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .bottom(px(0.0))
                    .w_full()
                    .h(px(1.0))
                    .map(|line| match facet {
                        true => line.child(moon_ui::fading_rule_h(design::facet_ink(
                            p,
                            design::FACET_PANEL_RULE,
                        ))),
                        false => line.bg(moon_alpha(p.border, 0.78)),
                    }),
            )
            .child(div().flex_1().min_w_0().h_full().child(strip))
            .child(
                div()
                    .flex_none()
                    .px(design::ui_px(cx, 8.0))
                    .child(self.gear(p, cx)),
            )
            .into_any_element()
    }
}

impl Render for ScreenerWindow {
    /// Render this window with native minimize, maximize, and close controls.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let chrome_width = crate::window::windowing::responsive_width(window);
        let tab_row = self.tab_row(p, window, cx);
        v_flex()
            .size_full()
            .relative()
            // Under the Facet skin `MoonRoot` paints the window backdrop behind this view, and an
            // opaque fill on the window root would cover it.
            .when(!design::is_facet(cx), |this| this.bg(moon(p.shell)))
            .text_color(moon(p.text))
            .child(window_header(p, cx))
            .child(tab_row)
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .child(self.deck.page().view.clone()),
            )
            .child(
                MoonWindowFrame::tool("screener-window-frame-hit", chrome_width)
                    .controls(moon_ui::MoonWindowFrameControls::MinimizeMaximizeClose)
                    .header_height(HEADER_H)
                    .leading_inset(design::titlebar_leading_inset())
                    .show_controls(design::show_custom_window_controls())
                    .hit_overlay(),
            )
    }
}

/// Build the window header with native minimize, maximize, and close controls.
///
/// Under the Facet skin the header paints no fill of its own, so the window backdrop's top light
/// shows through it, and its bottom border becomes a rule that fades toward the window edges.
fn window_header(p: MoonPalette, cx: &App) -> impl IntoElement {
    let facet = design::is_facet(cx);
    h_flex()
        .id("screener-window-header")
        .relative()
        .flex_none()
        .w_full()
        .h(design::fit_h_px(cx, HEADER_H, 14.0, 9.0))
        .justify_between()
        .pl(design::ui_px(cx, design::titlebar_leading_inset()))
        .pr(design::ui_px(cx, design::HEADER_PAD_X))
        .when(!facet, |this| this.bg(moon(p.shell_high)))
        .border_b(px(1.0))
        .border_color(moon_alpha(p.border, 1.0))
        .when(facet, |this| {
            design::facet_bottom_rule(this, design::facet_ink(p, design::FACET_CHROME_RULE))
        })
        .child(
            MoonWindowFrame::tool("screener-titlebar-title", 0.0)
                .title_cluster(t!("screener.window_title").to_string(), cx)
                .h_full()
                .flex_1()
                .min_w_0(),
        )
        .when(design::show_custom_window_controls(), |this| {
            this.child(
                MoonWindowFrame::tool("screener-window-frame-visual", 0.0)
                    .controls(moon_ui::MoonWindowFrameControls::MinimizeMaximizeClose)
                    .header_height(HEADER_H)
                    .show_controls(true)
                    .visual_controls(cx),
            )
        })
}

/// Open the singleton Screener tool window, focusing the existing backend-tracked handle when valid.
pub fn open(
    backend: Entity<Backend>,
    owner: Option<AnyWindowHandle>,
    owner_display: Option<DisplayId>,
    cx: &mut App,
) {
    // Focus an existing live window instead of opening a duplicate.
    if let Some(handle) = backend.read(cx).screener_window
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    let saved = backend.read(cx).layout.screener_window;
    let bounds = saved.map_or(
        Bounds {
            origin: point(px(100.0), px(80.0)),
            size: size(px(1500.0), px(760.0)),
        },
        |g| Bounds {
            origin: point(px(g.x as f32), px(g.y as f32)),
            size: size(px(g.w as f32), px(g.h as f32)),
        },
    );
    // Choose a display from saved geometry when supported, otherwise fall back to the owner display.
    let display_id = crate::window::windowing::saved_or_owner_display_id(
        saved.and_then(|g| g.display_uuid),
        saved.is_some().then_some(bounds),
        owner,
        owner_display,
        cx,
    );
    let title = |_: &App| t!("screener.window_title").to_string();
    let mut opts = crate::window::windowing::tool_window_options(
        title(cx),
        crate::window::windowing::restored_window_bounds(
            saved,
            crate::window::windowing::reachable_window_bounds(bounds, display_id, None, cx),
        ),
        Some(min_window_size(cx)),
        owner,
    );
    opts.display_id = display_id;
    let b = backend.clone();
    let open_span = crate::diag::stall::span(crate::diag::stall::StallKind::Open, "screener");
    let opened = cx.open_window(opts, move |window, cx| {
        crate::window::windowing::configure_shell_clear_color(window, cx);
        let view = cx.new(|cx| ScreenerWindow::new(b, window, cx));
        cx.new(|cx| {
            crate::window::windowing::frame(
                Root::new(view, window, cx).background_policy(MoonBackgroundPolicy::Opaque),
            )
        })
    });
    drop(open_span);
    if let Ok(handle) = opened {
        backend.update(cx, |bk, _| bk.screener_window = Some(handle));
        crate::window::titles::track(handle.into(), owner.is_some(), title, cx);
        crate::window::windowing::activate_new_window(handle.into(), cx);
    }
}
