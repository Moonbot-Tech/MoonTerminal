//! Ticker-source popup attached to the active placement in window coordinates.
//!
//! The popup reuses [`crate::chart_tabs::coin_search`] and persists the selected market and stable
//! core ID through `Backend::set_header_ticker`. Its overlay and dismiss layers follow the other
//! header popups.

use gpui::prelude::FluentBuilder as _;
use gpui::*;

use moon_ui::{MoonInput, MoonPalette, v_flex};
use rust_i18n::t;

use crate::chart_tabs::coin_search;
use crate::design;

use super::Shell;

/// Match MoonUI's private LAYER_MOON_POPOVER_MENU band. A picker opened in the overflow
/// must sit above the parent popover and below managed tooltips.
const TICKER_MENU_LAYER: usize = 31_000;

impl Shell {
    /// Toggle the ticker-source popup and clear its search query when opening it.
    pub(crate) fn toggle_ticker_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ticker_popup_open {
            self.ticker_popup_open = false;
        } else {
            self.ticker_popup_open = true;
            self.ticker_popup_hovered = false;
            // Defaults on open: the popup is closed from several places that never pass
            // `close_ticker_popup`, so opening is the only reliable reset point.
            self.ticker_expanded.clear();
            self.ticker_input
                .update(cx, |st, c| st.set_value(String::new(), window, c));
        }
        cx.notify();
    }

    /// Stop the list and forget any expansion choices from this opening.
    pub(super) fn close_ticker_popup(&mut self, cx: &mut Context<Self>) {
        if self.ticker_popup_open {
            self.ticker_popup_open = false;
            // The next open starts from the defaults, like the query does.
            self.ticker_expanded.clear();
            cx.notify();
        }
    }

    /// Records an explicit expansion override so the shared size-based defaults need no seeding.
    fn toggle_ticker_expanded(
        &mut self,
        key: crate::controls::coin_search::CoinGroupKey,
        cx: &mut Context<Self>,
    ) {
        if !self.ticker_expanded.remove(&key) {
            self.ticker_expanded.insert(key);
        }
        cx.notify();
    }

    /// A programmatic open can precede the first paint. Give a mounted ticker one frame to
    /// claim it, then drop the request if every host hid or folded its trigger.
    pub(super) fn ticker_layers(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Option<AnyElement>) {
        if !self.ticker_popup_open {
            return (None, None);
        }
        let Some((anchor, on_header)) = self.header_places.ticker(cx) else {
            let weak = cx.weak_entity();
            window.on_next_frame(move |window, cx| {
                let _ = weak.update(cx, |s, cx| {
                    if s.ticker_popup_open && s.header_places.ticker(cx).is_none() {
                        s.close_ticker_popup(cx);
                        crate::hotkeys::release_field_focus(&s.ticker_input, window, cx);
                    }
                });
            });
            return (None, None);
        };
        let native = self
            .header_needs
            .filter(|_| on_header)
            .and_then(|needs| needs.ticker_corner);
        self.ticker_popup_layers(anchor, native, p, window, cx)
    }

    /// Keep the full-window dismiss layer below the fitted popup of the mounted trigger.
    pub(super) fn ticker_popup_layers(
        &mut self,
        trigger: Bounds<Pixels>,
        native: Option<Point<Pixels>>,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Option<AnyElement>) {
        let query = self.ticker_input.read(cx).value().to_string();
        let results = {
            let b = self.backend.read(cx);
            coin_search::search(b, &self.group, None, &query)
        };
        let backend = self.backend.clone();
        let view = cx.entity();
        let ticker_field = self.ticker_input.clone();
        let view_expand = cx.entity();
        // Always a query list: this field picks a RATE to display in the header, so "recently
        // opened chart" and "biggest mover" would be the wrong universe to offer.
        let list = coin_search::render_popup(
            "header-ticker-search",
            crate::controls::coin_search::CoinResults::Query(results),
            &Default::default(),
            &self.ticker_expanded,
            false,
            // The header ticker is not scoped to a core: its rows open on the first core that
            // carries the instrument, exactly the row it showed first before grouping.
            None,
            None,
            // No tabs: this field picks a rate for the header, not a chart to open.
            None,
            p,
            cx,
            move |core, market, window, app| {
                backend.update(app, |b, bcx| {
                    b.set_header_ticker(core, market);
                    bcx.notify();
                });
                view.update(app, |this, cx| this.close_ticker_popup(cx));
                // The pick closed the list; holding the keyboard afterwards would eat the editing
                // shortcuts the hotkeys are bound to. See `release_focus`.
                crate::controls::coin_search::release_focus(&ticker_field, window, app);
            },
            |_, _, _| {},
            move |key, app| {
                view_expand.update(app, |this, cx| this.toggle_ticker_expanded(key, cx));
            },
            |_, _| {},
        );
        // Facet skin: the box below is the popup surface, so the list inside it gives up the
        // frame and shadow it would cast as a popup of its own and reads as part of that box.
        let facet = design::is_facet(cx);
        let list = if facet {
            list.bg(transparent_black())
                .border_color(transparent_black())
                .shadow(Vec::new())
        } else {
            list
        }
        .debug_selector(|| "header-ticker-list".into());

        let overlay = div()
            .id("header-ticker-popup-box")
            .max_h(window.viewport_size().height)
            .overflow_y_scroll()
            .on_mouse_down(MouseButton::Left, |_, _w, app| app.stop_propagation())
            // The results list inside occludes on its own, but this box extends above it — over
            // the caption and the query input — and that band would otherwise pass the wheel
            // straight through to whatever the header sits on.
            .occlude()
            // Only ARMS the leave-to-close. The result list occludes on its own, so the step from
            // the query field onto the list un-hovers this box while the pointer is still inside
            // the popup (#1313); the close itself is driven by the dismiss layer below.
            .on_hover(cx.listener(|this, hovered: &bool, _window, _cx| {
                if *hovered {
                    this.ticker_popup_hovered = true;
                }
            }))
            .child(
                // The width `render_popup` gives the list, plus this box's own padding and border.
                v_flex()
                    .debug_selector(|| "header-ticker-frame".into())
                    .w(
                        design::font_w_px(cx, crate::controls::coin_search::COIN_POPUP_W)
                            + design::ui_px(cx, 6.0) * 2.0
                            + px(2.0),
                    )
                    .gap(design::ui_px(cx, 4.0))
                    .p(design::ui_px(cx, 6.0))
                    // `panel_high`, NOT the `shell_high` a `MoonPopover` paints: this popup opens
                    // directly over the header and toolbar, and `chrome`/`tabbar` are literally the
                    // same value as `shell_high`, so that token would leave only a 1px border to
                    // separate the popup from the strip behind it. The anchored popovers survive it
                    // because they drop a shadow, which this box has no way to draw.
                    //
                    // Facet skin: MoonUI's popup surface — gradient fill, lit edge and the cast
                    // shadow that sets it off the chrome — at the same radius.
                    .bg(rgb(p.panel_high))
                    .border_1()
                    .border_color(rgb(p.border))
                    .rounded(design::r_button(cx))
                    .when(facet, |popup| {
                        design::facet_surface(popup, moon_ui::MoonFacetKind::Popup, cx)
                    })
                    .child(
                        div()
                            .text_size(design::t_caption(cx))
                            .text_color(rgb(p.text_muted))
                            .child(t!("header.ticker_pick").to_string()),
                    )
                    .child(crate::problem_report::covers::covered_input(
                        &self.ticker_input,
                        MoonInput::new("header-ticker-query")
                            .state(&self.ticker_input)
                            .size(design::INPUT_SIZE),
                    ))
                    .child(list),
            );
        let shell = cx.weak_entity();
        let overlay = coin_search::dismissible(
            overlay,
            // The field is inside the box.
            &Default::default(),
            crate::controls::coin_search::ClosingPress::Swallowed,
            &self.backend,
            window,
            cx,
            move |window, app| {
                let _ = shell.update(app, |this, cx| {
                    this.close_ticker_popup(cx);
                    crate::controls::coin_search::release_focus(&this.ticker_input, window, cx);
                });
            },
        )
        .into_any_element();
        let position = native.unwrap_or_else(|| trigger.bottom_right());
        let overlay = deferred(
            anchored()
                .anchor(Anchor::TopRight)
                .position(position)
                .snap_to_window()
                .child(overlay),
        )
        .with_priority(TICKER_MENU_LAYER)
        .into_any_element();
        // The dismiss layer spans the window beneath the popup, and both the popup box and its
        // result list occlude it, so this layer is hovered exactly when the pointer is over neither:
        // that is the real leave, wherever inside the popup the pointer was before.
        let dismiss = div()
            .id("header-ticker-popup-dismiss")
            .absolute()
            .inset_0()
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                if *hovered && this.ticker_popup_hovered && !cx.has_active_drag() {
                    this.close_ticker_popup(cx);
                    crate::controls::coin_search::release_focus(&this.ticker_input, window, cx);
                }
            }))
            .into_any_element();
        (Some(overlay), Some(dismiss))
    }
}

#[cfg(test)]
mod tests;
