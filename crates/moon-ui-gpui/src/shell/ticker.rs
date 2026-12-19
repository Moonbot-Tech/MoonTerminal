//! Header ticker-source popup hosted beside the right-aligned clock.
//!
//! The popup reuses [`crate::chart_tabs::coin_search`] and persists the selected market and stable
//! core ID through `Backend::set_header_ticker`. Its overlay and dismiss layers follow the other
//! header popups.

use gpui::prelude::FluentBuilder as _;
use gpui::*;

use moon_ui::{MoonInput, MoonPalette, MoonWindowFrame, v_flex};
use rust_i18n::t;

use crate::chart_tabs::coin_search;
use crate::design;

use super::Shell;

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

    /// Build the right-anchored ticker popup and its full-window dismiss layer.
    ///
    /// The box is a flat `panel_high` frame under the Flat skin and MoonUI's popup surface under
    /// Facet, where the result list inside it gives up its own frame.
    ///
    /// Both elements are `None` when the popup is closed or the header does not draw the ticker
    /// trigger — `chrome_width` drops it, or Lite hides it.
    pub(super) fn ticker_popup_layers(
        &mut self,
        chrome_width: f32,
        lite: &crate::chrome::lite::LiteView,
        p: MoonPalette,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Option<AnyElement>) {
        // The header's own answer for its right-hand readouts, so this popup and the header cannot
        // disagree about what stands beside the ticker.
        let shown = crate::chrome::terminal_chrome::AmbientShown::of(lite, chrome_width, cx);
        // Narrowing past the threshold takes the trigger away, so the open state has to go with it:
        // returning the layers as `None` while leaving the flag set means widening the window later
        // resurrects the popup — full-window dismiss layer and all — with no user action.
        // No `notify` needed: this frame renders nothing either way, and the flag only decides
        // subsequent frames.
        // Lite hiding the ticker (or a flash that drew it ending) takes the trigger away the same
        // way.
        if !shown.ticker {
            self.ticker_popup_open = false;
            return (None, None);
        }
        if !self.ticker_popup_open {
            return (None, None);
        }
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
        };

        // Anchored to the window's RIGHT edge and offset inward past everything that stands to the
        // ticker's right in the header cluster (see `terminal_chrome`): the dividers, the gaps, the
        // sleep cluster, the clock, the Lite button, and the window controls when they are shown.
        //
        // TEMPORARY, and deliberately so: hand-summing a chain of layout terms is fragile — every
        // one of them is a place a future header tweak can silently desync the popup from its
        // trigger, and nothing here can fail at compile time. The right shape is a MoonUI
        // Root-owned anchored layer that follows the trigger, which would delete this arithmetic
        // outright. `MoonPopover` alone does not fit: it cannot preserve this popup's
        // double-click-only opening, so that migration needs a MoonUI-side API first.
        let cluster_gap = f32::from(design::ui_px(cx, design::CHROME_GAP));
        let controls_w = if design::show_custom_window_controls() {
            // The controls themselves, plus the cluster gap between them and the Lite button. That
            // gap exists only when the controls do — adding it unconditionally shifted the popup a
            // full gap left on builds that hide them.
            cluster_gap
                + f32::from(design::ui_px(
                    cx,
                    MoonWindowFrame::main("header-ticker-popup-metrics", 0.0)
                        .show_controls(true)
                        .controls_width(),
                ))
        } else {
            0.0
        };
        // The clock's rendered width floats with the Font slider, so it is measured rather than
        // assumed — and measured through the clock's own model, so a change to what it draws
        // cannot leave this arithmetic behind. `vline` is a fixed `px(1.0)` and is deliberately
        // NOT font-scaled, so the divider term stays raw.
        // Right to left: window padding, the window controls, then each readout the header draws
        // to the ticker's right — the Lite button, the clock, the quiet-mode cluster — each with
        // the rule and the two gaps that join it to its left-hand neighbour
        // (`terminal_chrome::ambient_readouts`). A readout Lite hides contributes nothing, rule
        // included; the Lite button is always drawn. The quiet cluster renders at exactly
        // `header_quiet_width` and the Lite button at `header_lite_gear_width`, so their terms are
        // their layout widths rather than estimates.
        let joined = |width: f32| width + cluster_gap + 1.0 + cluster_gap;
        let lite_w = joined(crate::chrome::lite::header_lite_gear_width(cx));
        let clock_w = if shown.clock {
            joined(crate::chrome::clock::header_clock_width(&self.backend, cx))
        } else {
            0.0
        };
        let quiet_w = if shown.quiet {
            joined(crate::chrome::quiet::header_quiet_width(cx))
        } else {
            0.0
        };
        // The Lite button always stands between the ticker and the window controls; the gap
        // between it and the controls is the one `controls_w` already carries.
        let right = f32::from(design::ui_px(cx, design::HEADER_PAD_X))
            + controls_w
            + lite_w
            + clock_w
            + quiet_w;
        // Start below the drawn header, whatever height the font delta gives it, so the popup
        // never overlaps chrome.
        let top = design::header_height(cx);
        let overlay = div()
            .id("header-ticker-popup-box")
            .absolute()
            .right(px(right))
            .top(px(top))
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
                // `render_popup` font-scales the shared nominal width, while this outer box keeps
                // it as a raw pixel base and adds scaled horizontal padding plus two raw border
                // pixels. The dimensions align at the default font scale but do not scale together.
                v_flex()
                    .w(px(crate::controls::coin_search::COIN_POPUP_W
                        + 2.0 * f32::from(design::ui_px(cx, 6.0))
                        + 2.0))
                    .gap(design::ui_px(cx, 4.0))
                    .p(design::ui_px(cx, 6.0))
                    // `panel_high`, NOT the `shell_high` a `MoonPopover` paints: this popup opens
                    // directly over the header and toolbar, and `chrome`/`tabbar` are literally the
                    // same value as `shell_high`, so that token would leave only a 1px border to
                    // separate the popup from the strip behind it. The anchored popovers survive it
                    // because they drop a shadow, which this hand-positioned box has no way to draw.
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
                    .child(
                        MoonInput::new("header-ticker-query")
                            .state(&self.ticker_input)
                            .size(design::INPUT_SIZE),
                    )
                    .child(list),
            )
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
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, window, cx| {
                    this.close_ticker_popup(cx);
                    crate::controls::coin_search::release_focus(&this.ticker_input, window, cx);
                    cx.stop_propagation();
                }),
            )
            .into_any_element();
        (Some(overlay), Some(dismiss))
    }
}
