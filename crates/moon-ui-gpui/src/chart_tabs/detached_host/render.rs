//! `Render` implementation for `DetachedChartHost`: a window header with the timeframes and the
//! drawing tools, market search, scale, the candlestick and ⚙ layout popups, and "close all charts"
//! above the chart-stack panel. The ⚙ popup overlay and market-search plumbing are shared with the
//! tab strip through [`super::super::common`], and the header's group/divider structure mirrors
//! that strip's.

#[cfg(test)]
mod leak_fixture;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonInput, MoonPalette, MoonSize, MoonWindowFrame,
    MoonWindowFrameControls, h_flex, rgba_from, v_flex,
};
use rust_i18n::t;

use super::super::auto_figures_popup;
use super::super::candle_popup;
use super::super::common;
use super::super::common::{CoinPopupHost as _, LayoutPopupHost as _};
use super::super::fig_tools;
use super::super::graphics_popup::{self, GraphicsPopupHost as _};
use super::super::history_popup;
use super::super::labels_popup;
use super::super::popup_slot::ChartPopup;
use super::super::strip_fit::{self, StripNeeds};
use super::super::volumes_popup;
use super::super::{chart_pane_label, coin_search};
use super::DetachedChartHost;
use crate::chrome::lite::LiteControl;
use crate::design;

/// Strength of the highlight ink along the top of the title bar under the Facet skin: the value
/// the group window's header starts from, so both windows are lit alike.
const FACET_TITLE_LIGHT: f32 = 0.06;

impl Render for DetachedChartHost {
    /// Renders the detached chart window with the dock toolbar's grouping and popup behavior.
    ///
    /// The market dropdown and dismiss layer use the measured header height so scaling cannot move
    /// either layer across the search field.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::diag::bump(&crate::diag::CHART_HOST_RENDER);
        let _render_us = crate::diag::scope(&crate::diag::CHART_HOST_RENDER_US);
        crate::hotkeys::restore_root_focus(&self.focus, window, cx);
        // Shift+middle-click on THIS window's chart applies X scale to its panel and persists the spec.
        {
            let (rev, req) = {
                let b = self.backend.read(cx);
                (b.chart_x_sync_rev, b.chart_x_sync)
            };
            if rev != self.last_x_sync_rev {
                self.last_x_sync_rev = rev;
                if let Some((handle, ppm)) = req
                    && handle == window.window_handle()
                {
                    self.panel
                        .update(cx, |s, c| s.set_x_ppm(Some(ppm), true, c));
                    let backend = self.backend.clone();
                    let (num, bucket) = (self.num, self.bucket.clone());
                    common::upsert_spec(
                        &backend,
                        &self.group,
                        &self.host,
                        num,
                        &bucket,
                        cx,
                        move |s| s.x_ppm = Some(ppm),
                    );
                }
            }
        }
        let p = MoonPalette::active(cx);
        // The chart's price and time gutters (and, under Facet, the top-lit title bar and the gaps
        // between chart tiles) are unfilled, so the window's clear colour has to follow the theme.
        let facet = design::is_facet(cx);
        self.ground.sync(p.chart_bg, window, cx);
        // Scale belongs to this panel per tab and is edited directly on it.
        let scale = self.panel.read(cx).scale();

        let close_all_panel = self.panel.clone();
        let title = chart_pane_label(
            &self.backend,
            &self.group,
            &self.host,
            self.num,
            &self.bucket,
            cx,
        );
        let frame = MoonWindowFrame::detached_chart("detached-chart-window-frame", 0.0)
            .header_height(34.0)
            .controls(MoonWindowFrameControls::Close)
            .show_controls(design::show_custom_window_controls());
        // Lite: the same strip controls the docked strip draws, gated on the same view. «Show» is
        // pressed in a group window, so nothing flashes here; the hiding applies all the same.
        let lite = crate::chrome::lite::LiteView::resolve(
            self.backend.read(cx),
            &self.group,
            window.window_handle(),
            cx,
        );
        super::super::lite::close_hidden_popup(self, &lite, window, cx);
        // Timeframes and drawing tools: buttons where the header has room beside the title, folded
        // where it has not. The title is drawn at the size and weight `title_cluster` gives it; the
        // extra pixel is the rule after it.
        let needs = StripNeeds::beside_title(
            design::ui_text_width(cx, &title, 11.0, 400.0, true).ceil() + 1.0,
            &lite,
            cx,
        );
        let fold = self.strip_room.fold(needs);
        // Header market-search input and matches. Render the list at the `v_flex` level after the
        // body; otherwise the later-painted window body covers the header dropdown.
        // Built only when Lite draws it.
        let coin_spot = crate::controls::coin_search::FieldSpot::default();
        let coin_search_el = lite.shows(LiteControl::ChartCoinSearch).then(|| {
            let field = div()
                .relative()
                .w(design::font_w_px(cx, 80.0))
                // Reopen on a click into an already-focused field; see the tab strip's twin.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _ev, _window, cx| {
                        this.open_coin_popup(cx);
                        cx.stop_propagation();
                    }),
                )
                .child(crate::problem_report::covers::covered_input(
                    self.coin_field(),
                    MoonInput::new("detached-coin-search")
                        .state(self.coin_field())
                        .placeholder(rust_i18n::t!("chart.coin.search").to_string())
                        .cleanable(true)
                        .size(design::INPUT_SIZE),
                ))
                .child(coin_spot.probe());
            lite.mark(LiteControl::ChartCoinSearch, field, cx)
        });
        // A press on either control group beside the field takes the keyboard off it, and only while
        // there is a search to end; see `common::coin_toolbar_press_handler`.
        let coin_search_live = self.popup_shows(ChartPopup::Coin)
            || self
                .coin_field()
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
        let ends_search = coin_search_live.then(|| common::coin_toolbar_press_handler(cx));
        // Same toggle as the docked strip, and required here: apply-to-all can widen this window
        // while it is the only chart on screen, and without the button the user cannot turn that
        // off. Hidden outside Auto Overview, where the read stays single-core anyway. For the same
        // reason Lite hides it only while it is OFF.
        let all_cores_on = self.graphics_cfg(cx).history_all_cores;
        let all_cores_btn = (self.backend.read(cx).is_auto_overview_scope(&self.group)
            && (all_cores_on || lite.shows(LiteControl::ChartAllCores)))
        .then(|| {
            let btn = graphics_popup::all_cores_toggle_button(
                &cx.entity(),
                "detached-history-all-cores",
                self.graphics_cfg(cx).history_all_cores,
            )
            .render();
            lite.mark(LiteControl::ChartAllCores, btn, cx)
        });
        // The one button in this row that keeps a glyph: MoonUI ships no bin icon (its `delete.svg`
        // is a backspace key), and an X would read as "close the window" beside the real window
        // controls. So it is squared the way the column selectors are — a rendered width equal to
        // the size's own drawn height — instead of by the icon-only path.
        let close_all_btn = MoonButton::new("detached-close-all")
            .label("🗑")
            .width(design::micro_control_h_value(cx))
            .tooltip(t!("chartwin.clear").to_string())
            .size(MoonSize::Xs)
            .variant(MoonButtonVariant::Ghost)
            .on_click(move |_, _w, app| {
                close_all_panel.update(app, |p, cx| p.close_all_panes(cx));
            })
            .render();
        // The popup hangs off the header's ACTUAL height rather than the 34 it is built from: that
        // height is scaled, so a raw constant drifts under a non-default UI or font scale and leaves
        // the popup overlapping the header.
        let header_h = design::fit_h_px(cx, 34.0, 13.0, 10.5);
        let edit_frame = crate::shell::editor::gate::frame(self.backend.read(cx), window);
        let coin_popup = self.popup_shows(ChartPopup::Coin).then(|| {
            let results = self.coin_results(cx);
            // The same resolution the strip uses: a coin row opens on the core this window is
            // addressing. Its hits are already bucket-scoped, so a foreign active core simply
            // falls through to the first in-scope member.
            let active_core = self.coin_active_core(cx);
            let view_expand = cx.entity();
            let list = coin_search::render_popup(
                "detached-coin",
                results,
                &std::collections::HashSet::new(),
                &self.coin_search.expanded,
                false,
                active_core,
                None,
                // No tabs: a detached window is one bucket's chart, and its field is the search
                // that fills it. Favourites and the ban list belong where the whole group is in
                // view — the tab strip.
                None,
                p,
                cx,
                common::coin_pick_handler(cx, self.coin_field().clone()),
                |_core, _market, _app| {},
                move |key, app| {
                    view_expand.update(app, |this, cx| this.toggle_coin_expanded(key, cx));
                },
                |_window, _app| {},
            )
            .absolute()
            .right(design::ui_px(cx, 6.0))
            .top(header_h + design::ui_px(cx, 4.0));
            common::dismissible_coin_list(self, list, &coin_spot, window, cx)
        });
        // The tool-settings panel and the layer that closes it, as in the docked strip.
        let fig_style_panel = fig_tools::render_fig_style_panel(self, header_h, cx);
        let fig_dismiss = self.popup_shows(ChartPopup::FigStyle).then(|| {
            div()
                .id("detached-fig-dismiss")
                .absolute()
                .top(header_h)
                .left(px(0.0))
                .right(px(0.0))
                .bottom(px(0.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _w, cx| this.close_chart_popup(ChartPopup::FigStyle, cx)),
                )
        });
        // A modifier held for a MOUSE gesture is a prefix too, and releasing it must not fire a
        // lone-modifier binding. Window-level and in the capture phase: the chart consumes its own
        // presses, so a bubble listener on this root would never see them.
        //
        // Registered through a paint-phase hook rather than called here: `on_mouse_event`
        // belongs to paint and `render` runs a phase earlier (`window::input_hook`).
        let modifier_hook = {
            let view = cx.entity();
            crate::window::input_hook::window_mouse_hook(
                move |_e: &MouseDownEvent, phase, _window: &mut Window, cx| {
                    if phase == DispatchPhase::Capture {
                        view.update(cx, |this, _| this.modifier_watch.interrupt());
                    }
                },
            )
        };
        // Only detached tab windows have this header; the main dock does not. The all-cores
        // mode stands left of the icon run when Auto Overview shows it, scale leads that run,
        // and "close all charts" is on the right. Each button is built only when Lite draws it,
        // and a group Lite leaves empty is dropped with its rule (`lite::join_sections`).
        let mut view_items: Vec<AnyElement> = Vec::new();
        if lite.shows(LiteControl::ChartScale) {
            let scale_el = crate::controls::scale_dropdown_for_add_stack(cx, scale, cx.entity(), p);
            view_items.push(lite.mark(LiteControl::ChartScale, scale_el, cx));
        }
        // Each button IS its popover's trigger, so each popup opens under its own button on
        // MoonUI's Root layer. They mirror the dock strip's buttons; see `chart_tabs::strip`.
        for control in [
            LiteControl::ChartCandles,
            LiteControl::ChartGraphics,
            LiteControl::ChartHistory,
            LiteControl::ChartLabels,
            LiteControl::ChartAutoFigures,
            LiteControl::ChartVolumes,
        ] {
            let Some((icon, tip)) = super::super::lite::strip_button_face(control) else {
                continue;
            };
            if !lite.shows(control) {
                continue;
            }
            let button = |id, popup| {
                super::super::lite::strip_icon_button(
                    id,
                    icon,
                    t!(tip).to_string(),
                    self.popup_shows(popup),
                )
            };
            let host = match control {
                LiteControl::ChartCandles => candle_popup::candle_popup_host(
                    self,
                    "detached-chart-candles",
                    button("detached-candle-settings", ChartPopup::Candle),
                    cx,
                ),
                // Edits THIS window's chart-drawing settings, the way the candle button beside it
                // edits this window's candles.
                LiteControl::ChartGraphics => graphics_popup::graphics_popup_host(
                    self,
                    "detached-chart-graphics",
                    button("detached-graphics-settings", ChartPopup::Graphics),
                    window,
                    cx,
                ),
                LiteControl::ChartHistory => history_popup::history_popup_host(
                    self,
                    "detached-chart-history",
                    button("detached-history-settings", ChartPopup::History),
                    cx,
                ),
                LiteControl::ChartLabels => labels_popup::labels_popup_host(
                    self,
                    "detached-chart-labels",
                    button("detached-labels-settings", ChartPopup::Labels),
                    cx,
                ),
                LiteControl::ChartAutoFigures => auto_figures_popup::auto_figures_popup_host(
                    self,
                    "detached-chart-auto-figures",
                    button("detached-auto-figures-settings", ChartPopup::AutoFigures),
                    cx,
                ),
                LiteControl::ChartVolumes => volumes_popup::volumes_popup_host(
                    self,
                    "detached-chart-volumes",
                    button("detached-volumes-settings", ChartPopup::Volumes),
                    cx,
                ),
                // Only the six popup buttons are listed above.
                _ => continue,
            };
            view_items.push(lite.mark(control, host, cx));
        }
        if lite.shows(LiteControl::ChartLayout) {
            let layout = common::layout_popup_host(
                self,
                "detached-chart-layout",
                crate::panels::common::popup_gear_trigger_dense(
                    "detached-layout-settings",
                    t!("chart.layout.title").to_string(),
                    self.popup_shows(ChartPopup::Layout),
                ),
                t!("chart.apply_all_tabs_windows").to_string(),
                cx,
            );
            view_items.push(lite.mark(LiteControl::ChartLayout, layout, cx));
        }
        let view_group =
            super::super::lite::section(view_items, cx).map(IntoElement::into_any_element);
        let close_group = super::super::lite::section(vec![close_all_btn.into_any_element()], cx)
            .map(IntoElement::into_any_element);
        // One box for the two groups right of the field, so one listener covers both.
        let right_groups = design::chrome_section(cx)
            .children(super::super::lite::join_sections(
                [view_group, close_group],
                p,
                cx,
            ))
            .when_some(ends_search.clone(), |this, end| {
                this.capture_any_mouse_down(end)
            });
        // The rule after the title opens the part, so it is never empty and the row's gaps are the
        // same in every form; see `StripRoom::foldable`.
        let mut folding = vec![design::chrome_divider(cx, p).into_any_element()];
        let groups = super::super::lite::join_sections(
            strip_fit::sections(
                self,
                &lite,
                fold,
                "detached-",
                "detached-chart-timeframes",
                cx,
            ),
            p,
            cx,
        );
        if !groups.is_empty() {
            folding.extend(groups);
            folding.push(design::chrome_divider(cx, p).into_any_element());
        }
        let folding = self
            .strip_room
            .foldable(folding, fold, needs, cx.entity(), cx)
            .when_some(ends_search, |this, end| this.capture_any_mouse_down(end));
        let sections = super::super::lite::join_sections(
            [
                super::super::lite::section(coin_search_el.into_iter().collect(), cx)
                    .map(IntoElement::into_any_element),
                super::super::lite::section(all_cores_btn.into_iter().collect(), cx)
                    .map(IntoElement::into_any_element),
                Some(right_groups.into_any_element()),
            ],
            p,
            cx,
        );
        v_flex()
            .size_full()
            .relative()
            // Focusable root with window-hotkey handling through the shared dispatcher.
            .track_focus(&self.focus)
            .on_key_down(
                cx.listener(|this, ev: &KeyDownEvent, window, cx| this.on_hotkey(ev, window, cx)),
            )
            // Caps Lock and a lone modifier are bindable too, and neither arrives as a key press.
            .on_modifiers_changed(cx.listener(|this, ev: &ModifiersChangedEvent, window, cx| {
                this.on_modifier_hotkey(ev, window, cx)
            }))
            // Capture phase: a key a focused field consumes never bubbles to the listener above,
            // and a modifier held while it was typed must lose its claim to being a binding.
            // It is also where the `log.hotkeys` trace notes the press, before anything can eat it.
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, _window, _cx| {
                crate::hotkeys::trace_key_arrived(ev);
                this.modifier_watch.interrupt();
            }))
            // Capture phase, like the key-down trace below it: a key-up consumed by a focused field never
            // bubbles, and a release the root never hears would leave the cancel hold armed.
            .capture_key_up(cx.listener(|this, ev: &KeyUpEvent, window, cx| {
                crate::shell::editor::gate::release_key(&this.backend, &ev.keystroke.key, cx);
                if !crate::shell::editor::gate::is_edited(
                    this.backend.read(cx),
                    window.window_handle(),
                ) {
                    crate::hotkeys::release_cancel_key(&this.backend, &ev.keystroke, cx);
                }
            }))
            .child(crate::shell::editor::gate::capture(
                &self.backend,
                &self.group,
            ))
            .child(
                h_flex()
                    .h(header_h)
                    .w_full()
                    .items_center()
                    .gap(design::ui_px(cx, design::CHROME_GAP))
                    .pl(design::ui_px(cx, design::titlebar_leading_inset()))
                    .pr(design::ui_px(cx, 6.0))
                    .border_b_1()
                    .border_color(rgb(p.border))
                    .bg(rgb(p.shell_high))
                    // Facet skin: lit from above and settling into the chart ground below it.
                    // Still opaque, because this window's root paints no fill behind the bar.
                    .when(facet, |bar| {
                        design::facet_bottom_rule(
                            bar.bg(design::facet_band(
                                design::facet_lit(p, p.chart_bg, FACET_TITLE_LIGHT),
                                rgba_from(p.chart_bg, 1.0),
                            )),
                            design::facet_ink(p, design::FACET_CHROME_RULE),
                        )
                    })
                    .child(
                        div().flex_1().min_w_0().h_full().child(
                            self.strip_room
                                .lead(crate::problem_report::covers::covered_whole(
                                    self.strip_room.title(crate::shell::editor::gate::mark(
                                        frame
                                            .title_cluster(title, cx)
                                            .debug_selector(|| "edit-title".into())
                                            .size_full()
                                            .min_w_0()
                                            .items_center(),
                                        &edit_frame,
                                    )),
                                )),
                        ),
                    )
                    .child(folding)
                    .children(sections)
                    .when(design::show_custom_window_controls(), |this| {
                        this.child(crate::shell::editor::gate::mark(
                            frame
                                .visual_controls(cx)
                                .debug_selector(|| "window-controls".into()),
                            &edit_frame,
                        ))
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    // Deliberately no `.bg()`: the chart own-pass and text layer are under-scene, so
                    // any opaque body background would cover the chart. The dark window clear from
                    // the MoonUI fork fills beneath and between charts without a white background.
                    .child(self.panel.clone()),
            )
            .children(coin_popup)
            .children(fig_dismiss)
            .children(fig_style_panel)
            // The window-level modifier watch, installed when this is painted.
            .child(modifier_hook)
            .child(crate::panels::chart::watch_presses(&self.backend))
            .child(crate::shell::editor::gate::finish_release(&self.backend))
            .children(crate::shell::editor::gate::shield(
                self.backend.read(cx),
                window,
                header_h,
            ))
            .children(crate::problem_report::covers::host_stamp(
                &self.backend,
                crate::problem_report::covers::Host::Chart,
                window,
                cx,
            ))
    }
}
