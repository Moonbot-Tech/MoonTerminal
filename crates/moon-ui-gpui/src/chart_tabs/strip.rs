//! Chart-tab strip rendering for `ChartTabs`: the Main/AddToChart strip, gather-windows and layout
//! controls, and the active panel below. Tab and synchronization logic lives in [`super`], while
//! detached windows live in [`super::windows`].

use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonVariant, MoonInput, MoonPalette, MoonSize,
    MoonTabItem, MoonTabStrip, h_flex, rgba_from, v_flex,
};
use rust_i18n::t;

use super::auto_figures_popup;
use super::candle_popup;
use super::common;
use super::common::{CoinPopupHost as _, LayoutPopupHost as _};
use super::fig_tools;
use super::graphics_popup::{self, GraphicsPopupHost as _};
use super::history_popup;
use super::labels_popup;
use super::popup_slot::ChartPopup;
use super::strip_fit::{self, StripNeeds};
use super::volumes_popup;
use super::{ChartTabs, Tab, chart_tab_strip_h, coin_search};
use crate::chrome::lite::LiteControl;
use crate::design;
use moon_core::config::ChartBucket;

/// Left padding of the tab strip and the gap between its tabs. Rendered pixels: `MoonTabStrip`
/// takes both unscaled.
const TABS_PAD: f32 = 8.0;
const TABS_GAP: f32 = 4.0;

/// A single press belongs to the window that received it. Emitting an event keeps separate
/// presses ordered and gives a newly restored dock no saved request to replay.
pub(crate) struct TabStep {
    pub(crate) window: AnyWindowHandle,
    pub(crate) host: String,
    pub(crate) forward: bool,
}

impl EventEmitter<TabStep> for crate::Backend {}

/// Change the scale on exactly one strip of this window.
pub(crate) struct ScaleStep {
    pub(crate) window: AnyWindowHandle,
    pub(crate) host: String,
    pub(crate) up: bool,
}

impl EventEmitter<ScaleStep> for crate::Backend {}

impl TabStep {
    /// A hidden strip cannot change the active trading target behind another dock panel.
    pub(super) fn target(
        &self,
        window: AnyWindowHandle,
        visible: bool,
        tabs: impl DoubleEndedIterator<Item = Tab>,
        active: &Tab,
    ) -> Option<Tab> {
        if self.window != window || !visible {
            return None;
        }
        neighbor(tabs, active, self.forward)
    }
}

/// A chart that leaves the scene keeps its handle alive. Move focus to the persistent chart
/// body before the old dispatch path disappears. A closing popover must not later restore its
/// old chart either. An unrelated dock or the market search field keeps the keyboard.
pub(super) fn hand_off_focus(
    body: &FocusHandle,
    panel: &FocusHandle,
    closing_settings: bool,
    window: &mut Window,
    cx: &mut App,
) {
    if body.contains_focused(window, cx) || (closing_settings && panel.contains_focused(window, cx))
    {
        window.focus(body, cx);
    }
}

/// All navigable tabs, including overflow items. Only numbered tabs have a badge source.
pub(super) fn strip_tabs<'a, T>(
    add: &'a [(u32, ChartBucket, T)],
    custom: &'a [(u32, ChartBucket, T)],
) -> impl DoubleEndedIterator<Item = (Tab, Option<&'a T>)> {
    std::iter::once((Tab::Main, None))
        .chain(
            add.iter()
                .map(|(n, bucket, panel)| (Tab::Add(*n, bucket.clone()), Some(panel))),
        )
        .chain(
            custom
                .iter()
                .map(|(n, bucket, _)| (Tab::Custom(*n, bucket.clone()), None)),
        )
}

/// Step by identity, so equal numbers in different buckets stay distinct and neither end wraps.
pub(super) fn neighbor(
    mut tabs: impl DoubleEndedIterator<Item = Tab>,
    active: &Tab,
    forward: bool,
) -> Option<Tab> {
    if forward {
        tabs.find(|tab| tab == active)?;
        tabs.next()
    } else {
        tabs.rfind(|tab| tab == active)?;
        tabs.next_back()
    }
}

impl Tab {
    /// Main is permanent; every other tab carries an "x" and closes by the middle button.
    fn closable(&self) -> bool {
        *self != Tab::Main
    }
}

/// One tab as the strip draws it: selected when active, closable when the tab can go away.
pub(super) fn tab_item(tab: &Tab, label: String, active: &Tab) -> MoonTabItem {
    MoonTabItem::new(label)
        .selected(active == tab)
        .closable(tab.closable())
}

/// Turn a strip position the user closed into its tab. The strip reports both the "x" and a
/// middle click on the tab here; a shortcut (`None`) and a permanent tab never reach `close`.
///
/// Args:
///     tabs: The tabs behind the drawn strip, in its order.
///     close: Closes one tab.
///
/// Returns:
///     The handler for `MoonTabStrip::on_close`.
pub(super) fn on_tab_close(
    tabs: Rc<Vec<Option<Tab>>>,
    close: impl Fn(Tab, &mut App) + 'static,
) -> impl Fn(usize, &ClickEvent, &mut Window, &mut App) + 'static {
    move |ix, _event, _window, app| {
        if let Some(Some(tab)) = tabs.get(ix)
            && tab.closable()
        {
            close(tab.clone(), app);
        }
    }
}

/// Take a closed tab out of the strip's lists. Main takes over only when that tab was active.
pub(super) fn drop_tab<T>(
    add: &mut Vec<(u32, ChartBucket, T)>,
    custom: &mut Vec<(u32, ChartBucket, T)>,
    active: &mut Tab,
    tab: &Tab,
) {
    match tab {
        Tab::Main => return,
        Tab::Add(num, bucket) => add.retain(|(n, b, _)| (n, b) != (num, bucket)),
        Tab::Custom(num, bucket) => custom.retain(|(n, b, _)| (n, b) != (num, bucket)),
    }
    if active == tab {
        *active = Tab::Main;
    }
}

impl ChartTabs {
    /// Resolve against the live strip, never a saved index or an entry in the detached list.
    pub(super) fn step_tab(&mut self, step: &TabStep, window: &mut Window, cx: &mut Context<Self>) {
        if step.host != self.host || !self.docked(cx) {
            return;
        }
        let tabs = strip_tabs(&self.add, &self.custom)
            .filter(|(tab, _)| self.includes_tab(tab))
            .map(|(tab, _)| tab);
        if let Some(tab) = step.target(self.window_handle, self.host_visible, tabs, &self.active) {
            // A second step can arrive before any fresh pointer hit. Its new frame must own
            // the next hit even though the first step already retired the old hover.
            self.backend.update(cx, |b, bcx| {
                if b.chart_pointer_guard.waiting(self.window_handle).is_some() {
                    b.chart_pointer_guard.switched(self.window_handle, false);
                    bcx.emit(crate::hotkeys::ChartHoverLost(self.window_handle));
                }
            });
            self.select_tab(tab, window, cx);
        }
    }

    /// A single click and a keyboard step must publish exactly the same active chart. The
    /// keyboard bypasses outside-click dismissal, so settle any edits against the OLD tab.
    fn select_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.active == tab {
            return;
        }
        let settings = self
            .popup
            .current()
            .filter(|popup| !matches!(popup, ChartPopup::Coin | ChartPopup::FigStyle));
        hand_off_focus(
            &self.body_focus,
            &self.focus,
            settings.is_some(),
            window,
            cx,
        );
        match settings {
            Some(ChartPopup::Layout) => self.close_layout_popup(window, cx),
            Some(ChartPopup::Graphics) => self.close_graphics_popup(window, cx),
            Some(popup) => self.close_chart_popup(popup, cx),
            None => {}
        }
        self.active = tab;
        self.sync_strip_selection(cx);
    }

    /// Resolve the lender before dropping its stack, then publish the surviving selection.
    pub(super) fn close_tab(&mut self, tab: &Tab, cx: &mut Context<Self>) {
        if let Tab::Custom(n, bucket) = tab {
            self.remove_custom_spec(*n, bucket, cx);
        }
        self.forget_tab(tab, cx);
        drop_tab(&mut self.add, &mut self.custom, &mut self.active, tab);
        self.reoffer_loans(cx);
        self.select_available();
        self.sync_strip_selection(cx);
    }

    /// Keep the visible stack and the trading target together after selection or close.
    fn sync_strip_selection(&mut self, cx: &mut Context<Self>) {
        self.sync_seen_for_active(cx);
        self.sync_inactive_chart_visibility(cx);
        self.refresh_orderbook_gates(cx);
        self.sync_main_chart_target(cx);
        cx.notify();
    }
}

/// Keep Main first whenever the strip has one.
pub(super) fn shortcut_index(tabs: &[Option<Tab>]) -> usize {
    usize::from(tabs.first() == Some(&Some(Tab::Main)))
}

impl Render for ChartTabs {
    /// Let the editor own the tabs while the grouped toolbar keeps its actual width.
    ///
    /// Popup hosts remain outside the strip's clipping layer so search results and anchored
    /// settings are not cut off when the tab row overflows.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::diag::bump(&crate::diag::CHART_TABS_RENDER);
        let _render_us = crate::diag::scope(&crate::diag::CHART_TABS_RENDER_US);
        if !self.preview {
            crate::firetest::dense::install_main(
                &self.main,
                &self.backend,
                &self.group,
                window,
                cx,
            );
        }
        // The private filming overlay drives the Main charts and needs to find them, per window:
        // a group window has chart tabs of its own.
        #[cfg(uidoc)]
        crate::uidoc::note_main_stack(&self.main, window.window_handle());
        // And the stack of the active set or comparison tab, which it drags as well (the leader of
        // a comparison pulls the others along); `None` while Main is the active tab.
        #[cfg(uidoc)]
        crate::uidoc::note_tab_stack(
            match &self.active {
                Tab::Main => None,
                Tab::Add(n, bucket) | Tab::Custom(n, bucket) => self.add_stack(*n, bucket),
            },
            window.window_handle(),
        );
        // Keep one snapshot for the click and close callbacks, including the non-navigable shortcut.
        // How much room the tabs want, which the foldable buttons must leave them.
        let mut tab_widths = Vec::new();
        let (mut tab_keys, mut items): (Vec<_>, Vec<_>) = strip_tabs(&self.add, &self.custom)
            .filter(|(tab, _)| self.includes_tab(tab))
            .map(|(tab, panel)| {
                let label = match &tab {
                    Tab::Main => "Main".to_string(),
                    Tab::Add(n, bucket) | Tab::Custom(n, bucket) => self.add_label(*n, bucket, cx),
                };
                let badge = match (&tab, panel) {
                    (Tab::Add(n, bucket), Some(panel)) => {
                        let count = panel.read(cx).pane_count(cx);
                        let seen = self.seen.get(&(*n, bucket.clone())).copied().unwrap_or(0);
                        (count > seen).then(|| (count - seen).to_string())
                    }
                    _ => None,
                };
                tab_widths.push(strip_fit::tab_width(
                    cx,
                    &label,
                    badge.as_deref(),
                    tab.closable(),
                ));
                let mut item = tab_item(&tab, label, &self.active);
                if let Some(badge) = badge {
                    item = item.badge(badge);
                }
                (Some(tab), item)
            })
            .unzip();
        let shortcut = shortcut_index(&tab_keys);
        tab_keys.insert(shortcut, None);
        items.insert(shortcut, MoonTabItem::new("+").closable(false));
        tab_widths.insert(shortcut, strip_fit::tab_width(cx, "+", None, false));
        let tab_keys = Rc::new(tab_keys);
        let view = cx.entity();
        // Match the strip height to `fit_height` so UI or font scaling keeps its underline aligned.
        let strip_h = chart_tab_strip_h(cx);
        let strip = MoonTabStrip::new("chart-tabs-strip")
            .padding_left(TABS_PAD)
            .gap(TABS_GAP)
            .overflow_menu(true)
            // Facet skin: the row below rules its whole width with one fading rule, so the
            // strip's own, which would lie over it across the tabs, is turned off.
            .bottom_rule(!design::is_facet(cx))
            .items(items)
            .on_click({
                let tab_keys = tab_keys.clone();
                let view = view.clone();
                move |ix, event, window, app| {
                    let Some(tab_id) = tab_keys.get(ix).cloned() else {
                        return;
                    };
                    let Some(tab_id) = tab_id else {
                        view.update(app, |this, cx| {
                            this.open_coin_popup(cx);
                            this.popup_slot_mut().pick_for_new_tab();
                            window.focus(&this.coin_field().read(cx).focus_handle(cx), cx);
                        });
                        return;
                    };
                    // Read before entering the view update: the detached window must open on THIS
                    // window's display, and `detach` can no longer ask the owner for it from inside
                    // the owner's own update. Gated on the detaching gesture because the read walks
                    // every monitor, and a plain tab switch is the common case.
                    let detaching = matches!(tab_id, Tab::Add(..) | Tab::Custom(..))
                        && event.click_count() >= 2;
                    let owner_display = detaching
                        .then(|| crate::window::windowing::window_display_id(window, app))
                        .flatten();
                    view.update(app, |this, cx| {
                        // Double-click detaches Add and Custom tabs into OS windows, but never Main.
                        if detaching {
                            this.detach(tab_id, owner_display, cx);
                            return;
                        }
                        // The callback may outlive the snapshot it captured.
                        if strip_tabs(&this.add, &this.custom).any(|(tab, _)| tab == tab_id) {
                            this.select_tab(tab_id, window, cx);
                        }
                    });
                }
            })
            .on_close(on_tab_close(tab_keys.clone(), {
                let view = view.clone();
                move |tab_id, app| {
                    view.update(app, |this, cx| this.close_tab(&tab_id, cx));
                }
            }));

        // Lite: what this strip draws this frame. A popup whose button it no longer draws closes
        // first, through that popup's own exit, so nothing below builds it.
        let mut lite = crate::chrome::lite::LiteView::resolve(
            self.backend.read(cx),
            &self.group,
            window.window_handle(),
            cx,
        );
        if self.popup_slot().picking_for_new_tab() {
            lite.pin(LiteControl::ChartCoinSearch);
        }
        super::lite::close_hidden_popup(self, &lite, window, cx);
        let p_strip = MoonPalette::active(cx);
        // Facet skin: the tab row carries no fill and closes on a fading rule; see the row below.
        let facet = design::is_facet(cx);
        // MoonUI keys an inactive tab label off `text_muted` and exposes no per-tab colour prop,
        // so the lift is handed in as a palette. `render_with_theme`, never `render_with_palette`:
        // the latter substitutes default tokens and would silently drop the user's font delta and
        // UI scale, shrinking the labels and pulling the strip off `chart_tab_strip_h`.
        // The editor replaces only the tab faces, inside the actual space beside the toolbar.
        let strip = crate::shell::editor::chart_strip(&self.host, window, cx)
            .unwrap_or_else(|| design::chrome_tab_strip(strip, p_strip, window, cx));
        // Timeframes and drawing tools: buttons where the row has room beside its tabs, folded
        // where it has not.
        let strip = self.strip_room.lead(strip);
        // Named sets, groups, bundles and cores share a string-only tab strip.
        let strip = if self.add.is_empty() && self.custom.is_empty() {
            strip.into_any_element()
        } else {
            crate::problem_report::covers::covered_whole(strip)
        };
        let needs = StripNeeds::beside_tabs(&tab_widths, TABS_PAD, TABS_GAP, &lite, cx);
        let fold = self.strip_room.fold(needs);
        strip_fit::note_drawn(&self.group, fold, cx);

        // Every button in this cluster is icon-only, and that is load-bearing rather than a style
        // preference: MoonUI's `Button` takes its SQUARE path (`size_5`, one value for width and
        // height) only when there is no label and no child. Give one a text label and it switches
        // to `h_5().px_1()`, where the width follows that glyph's advance — which is how the row
        // came to hold three buttons of three different widths. A new button here needs an icon
        // from `moon-ui-components-assets/assets/icons`, not a glyph.
        //
        // Each button IS its popover's trigger, so the popup opens under its own button and rides
        // MoonUI's Root layer instead of an in-scene overlay the strip's clipping could cut. Each
        // is built only when Lite draws it, and wrapped in its flash ring while «Show» points at
        // it.
        let mut view_items: Vec<AnyElement> = Vec::new();
        // The active tab's scale dropdown and layout control are both per-tab.
        if lite.shows(LiteControl::ChartScale) {
            let scale = crate::controls::scale_dropdown_for_tabs(
                cx,
                self.active_scale_value(cx),
                cx.entity(),
                p_strip,
            );
            view_items.push(lite.mark(LiteControl::ChartScale, scale, cx));
        }
        // Gather Windows only while this group has detached windows. It activates every window; on
        // Windows it also restores and cascades them onto the primary display.
        let has_detached = self
            .backend
            .read(cx)
            .detached_chart_windows
            .iter()
            .any(|(g, _)| *g == self.group);
        if has_detached && lite.shows(LiteControl::ChartGather) {
            let entity = cx.entity();
            let gather = MoonButton::new("chart-gather-windows")
                // Two stacked windows, which is literally what the action does. Deliberately the
                // one FILLED icon in the strip: MoonUI's is a solid path rather than a Lucide
                // outline, and `render_alpha_mask` keeps only the raster's alpha, so its own black
                // fill is discarded and the silhouette takes the button's variant colour. It reads
                // heavier than its neighbours by choice, not by mistake.
                .leading_icon(MoonButtonIconSlot::new(super::lite::GATHER_FACE.0))
                // The glyph it replaces carried the button's whole meaning, so dropping it without
                // a tooltip would leave the action unnamed.
                .tooltip(t!(super::lite::GATHER_FACE.1).to_string())
                .size(MoonSize::Xs)
                .variant(MoonButtonVariant::Ghost)
                .on_click(move |_, _w, app| {
                    entity.update(app, |this, cx| this.gather_windows(cx));
                })
                .render();
            view_items.push(lite.mark(LiteControl::ChartGather, gather, cx));
        }
        // The popup buttons, in strip order. Candles edits the global setting set; graphics,
        // history, labels, auto figures and volumes edit the ACTIVE TAB's own.
        for control in [
            LiteControl::ChartCandles,
            LiteControl::ChartGraphics,
            LiteControl::ChartHistory,
            LiteControl::ChartLabels,
            LiteControl::ChartAutoFigures,
            LiteControl::ChartVolumes,
        ] {
            let Some((icon, tip)) = super::lite::strip_button_face(control) else {
                continue;
            };
            if !lite.shows(control) {
                continue;
            }
            let button = |id, popup| {
                super::lite::strip_icon_button(
                    id,
                    icon,
                    t!(tip).to_string(),
                    self.popup_shows(popup),
                )
            };
            let host = match control {
                LiteControl::ChartCandles => candle_popup::candle_popup_host(
                    self,
                    "chart-candles",
                    button("chart-candle-settings", ChartPopup::Candle),
                    cx,
                ),
                LiteControl::ChartGraphics => graphics_popup::graphics_popup_host(
                    self,
                    "chart-graphics",
                    button("chart-graphics-settings", ChartPopup::Graphics),
                    window,
                    cx,
                ),
                LiteControl::ChartHistory => history_popup::history_popup_host(
                    self,
                    "chart-history",
                    button("chart-history-settings", ChartPopup::History),
                    cx,
                ),
                LiteControl::ChartLabels => labels_popup::labels_popup_host(
                    self,
                    "chart-labels",
                    button("chart-labels-settings", ChartPopup::Labels),
                    cx,
                ),
                LiteControl::ChartAutoFigures => auto_figures_popup::auto_figures_popup_host(
                    self,
                    "chart-auto-figures",
                    button("chart-auto-figures-settings", ChartPopup::AutoFigures),
                    cx,
                ),
                LiteControl::ChartVolumes => volumes_popup::volumes_popup_host(
                    self,
                    "chart-volumes",
                    button("chart-volumes-settings", ChartPopup::Volumes),
                    cx,
                ),
                // Only the six popup buttons are listed above.
                _ => continue,
            };
            view_items.push(lite.mark(control, host, cx));
        }
        if lite.shows(LiteControl::ChartLayout) {
            // One wording wherever the press is made: what it reaches is chosen in the row it
            // opens, not by which tab happened to be active.
            let settings_btn = common::layout_popup_host(
                self,
                "chart-layout",
                crate::panels::common::popup_gear_trigger_dense(
                    "chart-layout-settings",
                    t!("chart.layout.title").to_string(),
                    self.popup_shows(ChartPopup::Layout),
                ),
                t!("chart.apply_all_tabs_windows").to_string(),
                cx,
            );
            view_items.push(lite.mark(LiteControl::ChartLayout, settings_btn, cx));
        }
        // Shown only in Auto Overview. Outside that state the history stays single-core whatever
        // the stored flag says, so a hidden button is the control the user does not have.
        // `write_cfg` is the popups' persistence path, including apply-to-all, so a detached
        // window and this strip edit one flag. Lite hides it only while it is OFF: switched on —
        // by apply-to-all as well — it is the one way back to single-core history.
        let all_cores_on = self.graphics_cfg(cx).history_all_cores;
        let all_cores_btn = (self.backend.read(cx).is_auto_overview_scope(&self.group)
            && (all_cores_on || lite.shows(LiteControl::ChartAllCores)))
        .then(|| {
            let btn = graphics_popup::all_cores_toggle_button(
                &cx.entity(),
                "chart-history-all-cores",
                self.graphics_cfg(cx).history_all_cores,
            )
            .render();
            lite.mark(LiteControl::ChartAllCores, btn, cx)
        });
        // The per-window market search sits left of scale and queries the active tab's cores.
        // The result list is lifted out of this field so it paints over the chart body.
        let coin_spot = crate::controls::coin_search::FieldSpot::default();
        let coin_popup = self.popup_shows(ChartPopup::Coin).then(|| {
            let server_context = {
                let b = self.backend.read(cx);
                let auto_core = super::auto_workspace_chart_core(b, &self.group);
                let bucket = super::coin_search_bucket(&self.active, auto_core);
                auto_core
                    .and_then(|_| {
                        crate::controls::coin_search::single_server_context(
                            b,
                            &self.group,
                            bucket.as_ref(),
                        )
                    })
                    .map(|name| crate::display_text::flatten_lines(&name))
            };
            let results = self.coin_results(cx);
            // The core a COIN row opens on, resolved by the same rule the trading controls use.
            let active_core = self.coin_active_core(cx);
            let view_toggle = cx.entity();
            let view_expand = cx.entity();
            let view_open = cx.entity();
            let view_tab = cx.entity();
            let view_unban = cx.entity();
            let view_unfav = cx.entity();
            let input_open = self.coin_field().clone();
            // The tab strip lives on THIS field only. A detached window is one bucket's chart, the
            // header ticker picks a rate and the Report field filters a column — none of them are
            // the place to read what a whole group's cores are holding out of trading.
            let tabs = Some(crate::controls::coin_search::CoinTabsCfg {
                active: self.coin_search.tab,
                on_select: std::rc::Rc::new(move |tab, window, app| {
                    view_tab.update(app, |this, cx| this.select_coin_tab(tab, window, cx));
                }),
                on_unban: std::rc::Rc::new(move |core, market, app| {
                    view_unban.update(app, |this, cx| this.lift_temp_ban(core, market, cx));
                }),
                on_unfav: std::rc::Rc::new(move |core, market, app| {
                    view_unfav.update(app, |this, cx| this.unmark_favorite(core, market, cx));
                }),
            });
            let ticked = self.coin_selected.iter().cloned().collect();
            let list = coin_search::render_popup(
                "tabs-coin",
                results,
                &ticked,
                &self.coin_search.expanded,
                true,
                active_core,
                server_context,
                tabs,
                p_strip,
                cx,
                common::coin_pick_handler(cx, self.coin_field().clone()),
                move |core, market, app| {
                    view_toggle.update(app, |this, cx| this.toggle_coin_selected(core, market, cx));
                },
                move |key, app| {
                    view_expand.update(app, |this, cx| this.toggle_coin_expanded(key, cx));
                },
                move |window, app| {
                    view_open.update(app, |this, cx| this.open_selected_in_new_tab(cx));
                    crate::controls::coin_search::release_focus(&input_open, window, app);
                },
            )
            .absolute()
            .top(px(strip_h))
            .right(design::ui_px(cx, 6.0))
            .mt(px(2.0));
            common::dismissible_coin_list(self, list, &coin_spot, window, cx)
        });
        // Built only when Lite draws it.
        let coin_search_el = lite.shows(LiteControl::ChartCoinSearch).then(|| {
            let field = div()
                .relative()
                .w(design::font_w_px(cx, 80.0))
                // `Focus` fires only on GAINING focus, so clicking a field that already has it
                // emits nothing and would leave a dismissed list closed. This reopens it.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _ev, _window, cx| {
                        this.open_coin_popup(cx);
                        cx.stop_propagation();
                    }),
                )
                .child(crate::problem_report::covers::covered_input(
                    self.coin_field(),
                    MoonInput::new("tabs-coin-search")
                        .state(self.coin_field())
                        .placeholder(rust_i18n::t!("chart.coin.search").to_string())
                        .cleanable(true)
                        .size(design::INPUT_SIZE),
                ))
                .child(coin_spot.probe());
            lite.mark(LiteControl::ChartCoinSearch, field, cx)
        });
        let fig_style_panel = fig_tools::render_fig_style_panel(self, px(strip_h), cx);
        // The tool-settings panel closes by a layer below the cluster that catches every click
        // that missed it. Without one the panel stays parked over the chart until its own button
        // is pressed again.
        let fig_dismiss = self.popup_shows(ChartPopup::FigStyle).then(|| {
            div()
                .id("tabs-fig-dismiss")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _w, cx| this.close_chart_popup(ChartPopup::FigStyle, cx)),
                )
        });
        let folding = strip_fit::sections(self, &lite, fold, "", "chart-timeframes", cx);
        // Right of the tabs, read left to right: the timeframe, what you DRAW on the chart, what
        // you PUT on it, the all-cores history mode when Auto Overview shows it, and how you VIEW
        // it. The first two yield to the tabs and stand apart from the cluster for it. The
        // groups are `chrome_section`s with a `chrome_divider` standing between them, so the
        // boundary comes from the rule rather than from wider spacing — the same block idiom
        // the terminal header and the trading toolbar use. A group Lite leaves empty is dropped
        // together with its rule (`lite::join_sections`).
        //
        // The yielding groups and the view group take the keyboard off the market field on press;
        // see `common::coin_toolbar_press_handler`. The all-cores section is left out of that pair:
        // both toolbars stay at exactly two such listeners. Built only while there IS a search
        // to end, because the listener is not free: it makes each `chrome_section` carry a
        // hitbox that every mouse-down in the window then walks. A frame always lands between
        // the two states and the next press — opening the list notifies, and taking the focus
        // refreshes past the view cache — so nothing a user can do slips through the gate.
        let coin_search_live = self.popup_shows(ChartPopup::Coin)
            || self
                .coin_field()
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
        let ends_search = coin_search_live.then(|| common::coin_toolbar_press_handler(cx));
        let view_group = super::lite::section(view_items, cx).map(|s| {
            s.when_some(ends_search.clone(), |this, end| {
                this.capture_any_mouse_down(end)
            })
            .into_any_element()
        });
        let sections = super::lite::join_sections(
            [
                super::lite::section(coin_search_el.into_iter().collect(), cx)
                    .map(IntoElement::into_any_element),
                super::lite::section(all_cores_btn.into_iter().collect(), cx)
                    .map(IntoElement::into_any_element),
                view_group,
            ],
            p_strip,
            cx,
        );
        let mut folding = super::lite::join_sections(folding, p_strip, cx);
        let parted = !folding.is_empty() && !sections.is_empty();
        if parted {
            folding.push(design::chrome_divider(cx, p_strip).into_any_element());
        }
        let folding = self
            .strip_room
            .foldable(folding, fold, needs, cx.entity(), cx)
            .when(parted, |s| s.pr(design::ui_px(cx, design::CHROME_GAP)))
            .when_some(ends_search, |this, end| this.capture_any_mouse_down(end));
        let right_cluster = h_flex()
            .flex_none()
            .items_center()
            .pr(design::ui_px(cx, 6.0))
            .gap(design::ui_px(cx, design::CHROME_GAP))
            .children(sections);
        let slot = self.book_slot.clone();
        self.painted_book_insets = self.book_insets;
        v_flex()
            .size_full()
            .relative()
            .child(
                canvas(move |bounds, _, _| slot.set(bounds), |_, _, _, _| ())
                    .absolute()
                    .inset_0()
                    .size_full(),
            )
            .when(self.strip_visible(), |root| {
                #[cfg(test)]
                let root = crate::chrome::tests::record::chart(root);
                root.child(
                    // Tabs yield (`flex_1 min_w_0`); the right chrome cluster is a real flex sibling,
                    // not an overlay. This row does not clip: hanging coin/figstyle layers are lifted.
                    //
                    // The ROW paints the surface, not the strip alone. `MoonTabStrip`'s root fills
                    // `shell_high` across its OWN width, and since it became an in-flow `w_full`
                    // sibling of the cluster that width is only the `flex_1` slot — so behind the
                    // toolbar the unpainted ancestors showed through, which in the dark theme reads as
                    // a black band around the figure combo and the gear. The same token here, once, on
                    // the container both of them sit in, so the seam is invisible in every theme.
                    //
                    // Facet skin: `MoonTabStrip` paints no fill there, and neither does the row, so
                    // tabs and toolbar stand on the window's own ground the way the rail beside them
                    // does.
                    h_flex()
                        .h(px(strip_h))
                        .w_full()
                        .min_w_0()
                        .relative()
                        .items_center()
                        .when(!facet, |row| row.bg(rgb(p_strip.shell_high)))
                        // ...and the same for the hairline that closes the row against the chart:
                        // `MoonTabStrip` draws its own, `w_full` of ITS width, so it stopped at the
                        // seam too. Continued here in the strip's own idiom and values. It is the
                        // FIRST child on purpose — a `Div` paints its background, then its children in
                        // order, so the strip's opaque fill covers this one on the left and redraws it
                        // identically, while the cluster (no background of its own, and every widget in
                        // it centred well above the last pixel) simply lets it through on the right.
                        // Nothing stacks, and no alpha is drawn twice.
                        //
                        // Facet skin: the line is a rule fading toward both ends of the ROW, in the
                        // strip's own ink, and the only one: the strip's own rule is turned off there
                        // (`bottom_rule`), so nothing adds up over the tabs.
                        .child(
                            div()
                                .absolute()
                                .left(px(0.0))
                                .bottom(px(0.0))
                                .w_full()
                                .h(px(1.0))
                                .map(|line| {
                                    if facet {
                                        line.child(moon_ui::fading_rule_h(design::facet_ink(
                                            p_strip,
                                            design::FACET_PANEL_RULE,
                                        )))
                                    } else {
                                        line.bg(rgba_from(p_strip.border, 0.78))
                                    }
                                }),
                        )
                        .child(div().flex_1().min_w_0().h_full().child(strip))
                        .child(folding)
                        .child(right_cluster),
                )
            })
            .child(
                div()
                    .track_focus(&self.body_focus)
                    .pt(px(self.painted_book_insets[0]))
                    .pb(px(self.painted_book_insets[1]))
                    .flex_1()
                    .w_full()
                    .min_h(px(0.0))
                    .relative()
                    .child(self.active_element(cx))
                    .children(fig_dismiss),
            )
            .children(coin_popup)
            .children(fig_style_panel)
    }
}
