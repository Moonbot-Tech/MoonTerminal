//! `ChartPanel` rendering: an own-pass canvas beneath the scene, an input layer for wheel/button/
//! pointer/hover events, and GPUI overlays for the empty-slot logo, FireTest probe, control-zone
//! marker, and chart controls.

use std::time::Instant;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonBadge, MoonBadgeVariant, MoonButton, MoonButtonVariant, MoonPalette, MoonRect, MoonSize,
    rgba_from,
};
use rust_i18n::t;

use crate::chartdx::now_unix_ms;

use super::render_input;
use super::report_trades::ReportTradesStatus;
use super::{ChartPanel, chart_bootstrap_present_rate_hz};

/// Fixed clearance for the chart's top-left control strip, so the status row never competes with
/// its corner controls for the same pixels.
const OVERLAY_LEFT_PX: f32 = 92.0;

/// Right-edge reserve that protects the price scale and the visible price action from an overlong
/// status row.
const OVERLAY_RIGHT_MARGIN_PX: f32 = 120.0;

/// Micro retry-action footprint reserved while it is visible, so the badges do not claim room the
/// button will occupy.
const RETRY_BUTTON_PX: f32 = 72.0;

/// Narrowest slot, in DEVICE pixels, that still states its durable-history status.
///
/// Below it the badge and its Retry button would sit on top of the price action rather than beside
/// it. Sized against the reserves above — the left control strip plus the right-edge margin plus the
/// button — so the row only appears where it has somewhere to go.
const HISTORY_STATUS_MIN_SLOT_W: u32 =
    ((OVERLAY_LEFT_PX + OVERLAY_RIGHT_MARGIN_PX + RETRY_BUTTON_PX) * 2.0) as u32;

impl ReportTradesStatus {
    /// Busy and recovery guidance can name the local database directory. Leave the
    /// neighboring Retry action and the ordinary progress labels outside the plate.
    pub(super) fn badge(self) -> Option<AnyElement> {
        let status = self.overlay_label()?;
        Some(crate::problem_report::covers::covered_if(
            matches!(self, Self::Failed(_)),
            MoonBadge::new(status)
                .variant(MoonBadgeVariant::Soft)
                .size(MoonSize::Xs.into())
                .render(),
        ))
    }
}

impl ChartPanel {
    /// Prefer the side with room. Above the pointer the bottom edge is the anchor,
    /// so a card can grow upwards without measuring the number of rows first.
    pub(super) fn card_at_cursor(
        &self,
        cursor: (f32, f32),
        sf: f32,
        width: f32,
        card: impl IntoElement,
        cx: &App,
    ) -> AnyElement {
        use super::line_card::{CARD_EDGE_INSET, CARD_GAP};
        use crate::design::ui_value;

        let sf = sf.max(0.1);
        let slot = self.chart.slot_dev_size();
        let (w, h) = (slot.0 as f32 / sf, slot.1 as f32 / sf);
        let (x, y) = (cursor.0 / sf, cursor.1 / sf);
        let gap = ui_value(cx, CARD_GAP);
        let inset = ui_value(cx, CARD_EDGE_INSET).min(w.min(h) * 0.25);
        let width = ui_value(cx, width).min((w - inset * 2.0).max(1.0));
        let left = if x + gap + width + inset <= w {
            x + gap
        } else {
            x - gap - width
        }
        .clamp(inset, (w - width - inset).max(inset));
        let above = y > h * 0.5;
        let offset = if above { h - y } else { y } + gap;
        let offset = offset.clamp(inset, (h - inset - 44.0).max(inset));
        let container = div()
            .absolute()
            .left(px(left))
            .w(px(width))
            .max_h(px((h - inset - offset).max(1.0)))
            .overflow_hidden()
            .shadow_md();
        let container = if above {
            container.bottom(px(offset))
        } else {
            container.top(px(offset))
        };
        container.child(card).into_any_element()
    }
}

impl Render for ChartPanel {
    /// Render the live chart and unscoped figure settings. Only a covered pane close yields to the editor.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::diag::bump(&crate::diag::CHART_RENDER);
        let _render_us = crate::diag::scope(&crate::diag::CHART_RENDER_US);
        let interactive = !self.preview
            && !crate::shell::editor::gate::is_edited(
                self.backend.read(cx),
                window.window_handle(),
            );
        if !self.preview && self.input_host != Some(window.window_handle()) {
            self.input_host = Some(window.window_handle());
            // A reparented slot may have moved between the editor and a live host
            // without any market event to refresh the colours of its retained marks.
            if !self.historical {
                self.sync_chart_marks(cx);
            }
        }
        if !self.stack_visibility {
            self.set_scene_visible(true, cx);
        }
        self.chart
            .set_market_source(Some(self.backend.read(cx).session.market_source()));
        // The chart keeps the monitor's density under UI zoom: its sizes go through the platform
        // factor alone, which is the window's effective factor with the content zoom taken out.
        let ppp = window.scale_factor() / window.content_zoom();
        // Cache DPI for the data-prepare path, which has no Window. DPI changes infrequently.
        self.last_ppp = ppp;
        self.chart.set_last_ppp(ppp);
        self.chart.report_text(window);
        // Device pixels per content pixel: what the engine's device-pixel geometry is divided
        // by to place a GPUI overlay in the slot. `ppp` above would land it at `zoom` times the
        // distance under UI zoom.
        let sf = window.scale_factor();
        let palette = MoonPalette::active(cx);
        self.chart.set_ui_palette(palette);
        // Bootstrap only: chartdx refines this from real `gpu_canvas.frame()` cadence,
        // so macOS/Linux do not depend on this fallback staying exact forever.
        let monitor_rate_hz = chart_bootstrap_present_rate_hz();
        let fast_divisor = (monitor_rate_hz / 60.0).round().max(1.0) as u32;
        let effective_present_rate_hz = if self.num.is_none() {
            monitor_rate_hz / fast_divisor as f32
        } else {
            60.0
        };
        self.chart.set_present_rate_hz(effective_present_rate_hz);
        // IMPORTANT: there is no request_animation_frame or continuous present. `gpu_canvas.frame()`
        // decides whether to present on the platform tick without dirtying the GPUI tree, and
        // `draw()` renders during that same tick.
        let (
            theme,
            orders_style,
            follow,
            live_scope,
            prospective_usd,
            candle_view,
            chart_graphics,
            chart_labels,
            arb_view,
            report_axis,
            probe_chart,
        ) = {
            let b = self.backend.read(cx);
            let eff = b.scene_appearance(self.workspace_group.as_deref(), window);
            // Prospective F1-F6 order size in dollars for the active coin's crosshair label.
            let prospective = self
                .chart
                .active_target()
                .and_then(|(core, _)| b.prospective_order_usd(core));
            // Obsidian has a separate chart table but shares the dark order lines.
            let orders = eff.orders().get(eff.mode.is_light()).clone();
            // App-wide, not per theme: it sits beside the two sets (#1409).
            let draw_take_profit = eff.orders().draw_take_profit;
            // App-wide for the same reason (#1402).
            let show_position_age = eff.orders().show_position_age;
            let theme = eff.chart_theme().clone();
            // Candles use the panel's per-tab override, or the default of the KIND of tab this
            // panel sits on — the main chart, a torn-off window, or a comparison. Resolving the
            // base field here instead would draw Main's default on every chart in the application
            // and make the split invisible.
            let candle_view = self
                .candle_view
                .unwrap_or_else(|| b.layout.candle_view_for(self.default_kind));
            // Chart graphics follow the same per-tab override as candles: the palette popup writes
            // the tab's own value, and only a tab without one falls back to its kind's default.
            let chart_graphics = self
                .chart_graphics
                .unwrap_or_else(|| b.layout.chart_graphics_for(self.default_kind));
            // Captions come from the settings SIGNATURE rather than being rebuilt here: it already
            // holds this panel's effective value, sanitized, and is restamped by the same backend
            // observation and the same setters that can change it. Rebuilding it per render meant
            // sanitizing sixteen rows and deep-copying their names on every frame.
            let chart_labels = self.settings_sig.chart_labels.clone();
            // The roster is GLOBAL: the same handle for every chart, taken straight off the
            // backend rather than through the per-tab settings signature beside it.
            let arb_view = b.arb_view.clone();
            // Only fetch the shared axis when the signature's revision has moved.
            let report_axis = (self.applied_report_axis_rev
                != Some(self.settings_sig.report_axis_rev))
            .then(|| b.report_axis_arc(&crate::chartdx::axes::display_zone()));
            (
                theme,
                (orders, draw_take_profit, show_position_age),
                (b.follow, b.live_resume_gen()),
                b.preview.as_ref().unwrap_or(&b.config).live_scope,
                prospective,
                candle_view,
                chart_graphics,
                chart_labels,
                arb_view,
                report_axis,
                !self.preview && self.num.is_none() && b.firetest.is_some(),
            )
        };
        // The cursor's mode badge is published by `sync_fig_visual` off the backend observer, which
        // runs on every backend notification: it appears on the keypress rather than on the next
        // repaint, and it costs no userdata rebuild — so nothing about it belongs here.
        let mut settings_changed = self
            .chart
            .set_order_book_width(self.settings_sig.chart_graphics.book_width_px)
            | self.chart.set_theme(theme)
            | self.chart.set_orders(orders_style.0)
            | self.chart.set_draw_take_profit(orders_style.1)
            | self.chart.set_show_position_age(orders_style.2)
            | self.chart.set_scale(self.scale)
            | self.chart.set_orderbook_enabled(self.orderbook_enabled)
            | self.chart.set_orderbook_only(self.orderbook_only)
            | self.chart.set_hvol_allowed(self.hvol_allowed())
            | self.chart.set_compare_lock_shown(self.compare_eligible)
            | self.chart.set_candle_view(candle_view)
            | self.chart.set_chart_graphics(chart_graphics)
            | self.chart.set_chart_labels(chart_labels)
            | self.chart.set_arb_view(arb_view)
            | self.chart.set_price_axis_pos(self.price_axis_pos)
            | self.chart.set_time_axis_visible(self.time_axis_visible)
            | self.chart.set_line_labels(self.line_labels)
            | self.chart.set_cursor_labels(self.cursor_labels)
            | self.chart.set_prospective_usd(prospective_usd)
            | self
                .chart
                .apply_live(live_scope, follow.0, follow.1, now_unix_ms());
        if let Some(axis) = report_axis {
            settings_changed |= self.chart.set_report_axis((*axis).clone());
            self.applied_report_axis_rev = Some(self.settings_sig.report_axis_rev);
        }
        // While compare lock is active, preserve the anchor's Y window, overriding scale each
        // frame. The engine's set_locked_y is idempotent and returns false when unchanged; the
        // panel's set_locked_y handles clearing the lock and restoring configured/automatic scale.
        if let Some((center, range)) = self.locked_y {
            settings_changed |= self.chart.set_locked_y(center, range);
        }
        if settings_changed {
            self.view_dirty = true;
        }
        self.sync_chart_text(cx);

        // Render path only publishes layout/settings dirtiness. Market data is pulled
        // by gpu_canvas.frame(); account/order overlays have their own narrow sync.
        if self.preview {
            if self.view_dirty {
                self.chart
                    .sync_orders_if_visible(&self.backend.read(cx).session, true);
                self.view_dirty = false;
            }
        } else if self.view_dirty {
            self.refresh_visible_overlays(cx);
        } else if self.camera_dirty {
            self.camera_dirty = false;
            self.sync_orders_if_visible(cx, false);
            // A zoom can move an `Auto` row's timeframe; a `Fixed` row's key ignores the camera.
            self.sync_auto_figures(cx);
        }

        // Snapshot visible pane layout once and reuse its rectangles for pane-positioned GPUI
        // overlays. The single-pane action overlay uses GPUI layout, while FireTest uses its canvas
        // bounds. Input hit testing receives the engine's current pane rectangles separately.
        let axis_panes = self.chart.axis_panes();
        self.input.pane_rects = self.chart.pane_rects();
        // Input hit testing takes the inputs `chartdx::pane_layout` needs and lets it derive the
        // effective axis position — including the hiding broom mode applies — rather than being
        // handed a pre-resolved one that only half the arithmetic knew about.
        self.input.price_axis_pos = self.price_axis_pos;
        self.input.orderbook_only = self.orderbook_only;
        self.input.order_book_width_px = self.settings_sig.chart_graphics.book_width_px;
        self.input.orderbook_enabled = self.orderbook_enabled;
        self.input.time_axis_visible = self.time_axis_visible;
        // The same zone the engine lays out: the tab's setting gated by this panel's role.
        self.input.hvol = self.hvol_zone_spec();
        // Place each corner close button on its graph pane in Main and AddToChart. Closing Main's
        // coin returns it to the logo. Convert pane-layout device pixels to slot logical pixels,
        // and collect these positions once for the overlay list.
        let close_btns: Vec<(usize, f32, f32)> = axis_panes
            .iter()
            .map(|(idx, rect, _)| (*idx, (rect.x + rect.w) / sf, rect.y / sf))
            .collect();
        // Cursor-only motion is handled by the chart-slot hitbox below. It updates retained
        // gpu_canvas cursor/readout directly and does not notify the GPUI tree.
        // Put the pin at the graph area's top-left plot edge, clear of the configured price-axis
        // gutter, only on TTL-enabled AddToChart panes. Pinning cancels automatic closure. Fields are
        // (idx, pinned, left_px, top_px). The gutter width is logical while pane rects use device px.
        // Pin/lock/broom buttons sit at the plot's LEFT edge, so offset only for a left-side axis.
        // With a right/hidden axis or broom mode, the plot begins at the slot edge with no offset.
        let left_axis = matches!(
            self.price_axis_pos,
            crate::persistence::chart_persist::PriceAxisPos::Left
        ) && !self.orderbook_only;
        let axis_off = |idx: usize| {
            if left_axis {
                self.pane_price_axis_width(idx)
            } else {
                0.0
            }
        };
        let pin_btns: Vec<(usize, bool, f32, f32)> = axis_panes
            .iter()
            .filter(|(idx, _, _)| self.chart.pane_is_pinnable(*idx))
            .map(|(idx, rect, _)| {
                (
                    *idx,
                    self.chart.pane_pinned(*idx),
                    rect.x / sf + axis_off(*idx),
                    rect.y / sf,
                )
            })
            .collect();
        // Show the compare-lock button beside the pin only for horizontal, compare-eligible tabs.
        // It is selected on the anchor. Clicking the active anchor requests comparison shutdown;
        // clicking another chart requests that the stack move it left and make it the price leader.
        let compare_anchor = self.is_compare_anchor;
        let compare_broom_on = self.compare_broom_on;
        let lock_btns: Vec<(usize, f32, f32)> = if self.compare_eligible {
            axis_panes
                .iter()
                .map(|(idx, rect, _)| (*idx, rect.x / sf + axis_off(*idx), rect.y / sf))
                .collect()
        } else {
            Vec::new()
        };
        // Show the broom only on the anchor beside its selected lock; it toggles book-only mode for
        // the anchor's neighbors.
        let broom_btns: Vec<(usize, f32, f32)> = if self.compare_eligible && compare_anchor {
            axis_panes
                .iter()
                .map(|(idx, rect, _)| (*idx, rect.x / sf + axis_off(*idx), rect.y / sf))
                .collect()
        } else {
            Vec::new()
        };
        // With a hidden order book, shade the right-side order control zone so users can distinguish
        // order-placement clicks from chart double-clicks that open Main. A visible book already
        // marks this area, so do not duplicate it. Neither does a book-only broom pane, whose book
        // covers the whole slot: there is no boundary left to draw. Tuple fields are
        // (idx, logical left, logical top, logical width, logical height), converted from axis_panes
        // device pixels by dividing by the window's factor `sf`, like the close buttons.
        // `!self.historical` for the reason the strip exists at all: it marks where an
        // order-placement click lands, and a historical viewer places no orders. Shading a strip
        // for a gesture that was just removed would leave the window still saying "trading here".
        let show_zone_marker = self.show_zone && !self.historical && !self.orderbook_drawn();
        let zone_markers: Vec<(usize, f32, f32, f32, f32)> = if show_zone_marker {
            axis_panes
                .iter()
                .map(|(idx, rect, _)| {
                    // The rectangle the CLICKS use, converted to logical pixels — shading anything
                    // else would promise a boundary the hit test does not honour.
                    let zone = self.control_zone_of(*rect);
                    (*idx, zone.x / sf, zone.y / sf, zone.w / sf, zone.h / sf)
                })
                .collect()
        } else {
            Vec::new()
        };
        // The market buttons — `Cancel Buy`, `Panic Sell`, the temporary-ban lock — are CAPTIONS
        // now, drawn by the chart's own text pass wherever the label configuration puts them.
        // This hands their state to that pass; the press on one is routed by the chart's input,
        // like every other gesture over the plot. See `market_actions`.
        self.sync_market_actions(cx);
        // News card: the live modifier state beats the cached flag, because GPUI delivers modifier
        // changes only along the focus path. Re-validate the hover first — the chart scrolls between
        // pointer events, so a mark can slide out from under a resting cursor.
        let news_ctrl = window.modifiers().secondary();
        self.revalidate_news_hover(cx);
        let news_card = self.news_card(sf, news_ctrl, palette, cx);
        // Warning badges: same re-validate (the chart scrolls between events); the card is Ctrl-gated
        // like the news card, reusing the same live modifier state.
        self.revalidate_warn_hover(cx);
        let warn_card = self.warn_card(sf, news_ctrl, palette, cx);
        // Trade arrows: same re-validate, and for a stronger reason — an arrow is anchored to a
        // PRICE, so it slides out from under a resting cursor on a Y auto-fit as well as on a
        // scroll. This card needs no modifier (see `trade_history_hover`).
        self.revalidate_trade_hover(cx);
        let trade_card = self.trade_hover_card(sf, palette, window, cx);
        // Auto lines: same re-validate — the price pass can take a line away from under a resting
        // cursor. Ctrl-gated like the news card (LinKvo, 19.11.2026): a pointer crossing lines
        // must not repaint GPUI, and only a held modifier asks for the card.
        self.revalidate_auto_hover(news_ctrl, cx);
        let auto_card = self.auto_hover_card(sf, news_ctrl, palette, cx);
        // Per-figure settings panel, opened from a right-click on a figure. Rendered here beside
        // the other overlays rather than as a context menu: it holds swatches and switches, which
        // a menu of text items cannot draw.
        let fig_settings = self.fig_settings.clone().and_then(|(target, at)| {
            let backend = self.backend.clone();
            crate::figstyle::render(
                &backend,
                &target,
                crate::figstyle::WorkspaceAuthority::Unscoped,
                at,
                cx,
            )
        });

        let show_empty_logo = axis_panes.is_empty();
        // The brand follows one switch wherever it is drawn; the cover under it does not. See
        // `design::empty_cover`.
        let empty_logo =
            show_empty_logo && crate::chart_tabs::empty_logo(&self.backend.read(cx).layout);
        // Only the states the user can ACT on are stated. A settled read — trades drawn, or none to
        // draw — is already visible as the arrows themselves, so a badge counting them spends the
        // row's width on a fact the chart is showing anyway, ahead of the live order figures that
        // nothing else states.
        // A chart wide enough to carry the badge states its history status. Gating on Main itself
        // would silence it on a detached or Custom full-window chart, where the chart IS the window
        // and a failed history read would otherwise be undiscoverable; gating on width silences it
        // exactly where it does not fit — a stack slot a few centimetres wide, showing a dozen
        // markets, whose badge would sit on top of the price.
        let status_fits = self.chart.slot_dev_size().0 >= HISTORY_STATUS_MIN_SLOT_W;
        let trade_status = if status_fits {
            self.report_trades.status.badge()
        } else {
            None
        };
        let trade_retry = status_fits && self.report_trades.status.offers_retry();
        let (slot_w, _) = self.chart.slot_dev_size();
        // Live open-order figures for the chart's active pane, assembled beside the closed-trade
        // badge above. The two share a row but nothing else: this reads the live session store,
        // that one a durable report snapshot.

        // Placeholder lockup width for this pane. The share and its bounds are brand geometry, so
        // they live with the artwork in `design`, not as three literals in a panel.
        let logo_w = ((slot_w as f32 / sf) * crate::design::CHART_LOGO_SLOT_SHARE).clamp(
            crate::design::CHART_LOGO_MIN_W,
            crate::design::CHART_LOGO_MAX_W,
        );
        div()
            .id("chart-slot")
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .relative()
            .when(interactive, |root| {
                root.track_focus(&self.focus)
                    // Over a draggable order line, whether hovered or actively dragged, use the vertical
                    // resize cursor because the line moves only along price (Y). Avoid separate grab/grabbing
                    // cursors; ns-resize communicates the one-dimensional motion more precisely. Over the
                    // START CROSS of an unfilled entry, use a pointer because clicking cancels the order.
                    .map(|this| {
                        if self.order_drag.is_some() {
                            this.cursor_ns_resize()
                        } else if let Some(hover) = self.order_hover {
                            if hover.cancel {
                                this.cursor_pointer()
                            } else {
                                this.cursor_ns_resize()
                            }
                        } else {
                            this
                        }
                    })
                    // Clicks and keys mark the chart as in use, which holds back its automatic closes.
                    // A timestamp only, never a repaint.
                    .capture_any_mouse_down(cx.listener(
                        |this: &mut ChartPanel, _: &MouseDownEvent, _, _| {
                            this.use_track.note_input(Instant::now());
                        },
                    ))
                    .capture_key_down(cx.listener(
                        |this: &mut ChartPanel, _: &KeyDownEvent, _, _| {
                            this.use_track.note_input(Instant::now());
                        },
                    ))
                    .on_scroll_wheel(cx.listener(render_input::scroll_wheel))
                    .on_pinch(cx.listener(render_input::pinch))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(render_input::mouse_down_left),
                    )
                    .on_mouse_up(MouseButton::Left, cx.listener(render_input::mouse_up_left))
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(render_input::mouse_up_left_out),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(render_input::mouse_down_right),
                    )
                    .on_mouse_up(
                        MouseButton::Right,
                        cx.listener(render_input::mouse_up_right),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(render_input::mouse_down_middle),
                    )
                    // The side buttons reach only gestures bound to `Mouse 4` / `Mouse 5`; one handler,
                    // which reads the direction off the event.
                    .on_mouse_down(
                        MouseButton::Navigate(NavigationDirection::Back),
                        cx.listener(render_input::mouse_down_side),
                    )
                    .on_mouse_down(
                        MouseButton::Navigate(NavigationDirection::Forward),
                        cx.listener(render_input::mouse_down_side),
                    )
                    .on_mouse_move(cx.listener(render_input::mouse_move))
                    .on_hover(cx.listener(render_input::hover))
                    // Ctrl gates the news-mark card. Without this the card would only appear after the
                    // pointer moved AGAIN, so pressing Ctrl while already parked on a ring did nothing.
                    .on_modifiers_changed(cx.listener(
                        |this: &mut ChartPanel, e: &ModifiersChangedEvent, _w, cx| {
                            this.note_news_modifiers(e.modifiers, cx);
                            this.note_warn_modifiers(e.modifiers, cx);
                            this.note_fig_modifiers(e.modifiers.secondary(), cx);
                        },
                    ))
            })
            // The own-pass engine synchronously obtains slot geometry from `GpuFrameInfo.bounds`
            // in `frame()`; see data_state::apply_slot_geometry. The first present therefore uses
            // the real slot, without expanding to a default size or lagging during reflow.
            .child(self.chart.canvas().text_under().absolute().size_full())
            // Transparent zones over the arbitrage venue NAMES, for one reason: a native cursor can
            // only be asked for during PAINT, so a hover handler cannot set it — a styled element
            // over the name can. They carry no click handler; the press is still routed by the
            // chart's own input, which is where every other chart gesture is decided.
            //
            // Rectangles come from what the LAST frame drew, which is a frame behind during a
            // resize. That is invisible for a cursor and would be wrong for a click, which is the
            // other reason the click is not handled here.
            .children(self.arb_cursor_zones())
            .children(self.filter_header_cursor_zones())
            .children(self.filter_line_cursor_zones(cx))
            // The market buttons: real controls, placed where the caption layout reserved room for
            // them. See `market_actions`.
            .children(self.action_buttons(cx))
            // Top-left status row. The container is hoisted out of the trade-history status so the
            // live order figures still appear while that durable read is Idle; it is rendered only
            // when at least one of the two sources produced something.
            .children(trade_status.is_some().then(|| {
                let entity = cx.entity();
                div()
                    .absolute()
                    .top(px(6.0))
                    .left(px(OVERLAY_LEFT_PX))
                    .flex()
                    .items_center()
                    .gap_1()
                    // Defensive only: the width budget already dropped anything that would not
                    // fit, so clipping here means the badge measurement under-estimated. It is
                    // the backstop for that estimate being an estimate, not a layout mode this
                    // row is meant to reach.
                    .overflow_hidden()
                    .children(trade_status)
                    .when(trade_retry, |this| {
                        this.child(
                            MoonButton::new("chart-trade-history-retry")
                                .label(t!("chart.trade_history.retry").to_string())
                                .variant(MoonButtonVariant::Ghost)
                                .on_click(move |_, _window, app| {
                                    entity.update(app, |this, cx| this.retry_trade_history(cx));
                                })
                                .render(),
                        )
                    })
            }))
            .when(show_empty_logo, |this| {
                // Cover the own pass with an opaque chart background in an empty slot so a stale
                // graph rendered beneath the GPUI scene does not show through. The COVER is not
                // optional — it is hiding something — and only the mark on it follows the switch;
                // both come from one builder so that cannot be got wrong here.
                this.child(
                    crate::design::empty_cover(cx, palette.chart_bg, empty_logo.then_some(logo_w))
                        .absolute(),
                )
            })
            .when(
                crate::chart_tabs::active::marked(
                    self.backend.read(cx),
                    window.window_handle().window_id(),
                    cx.entity_id(),
                ),
                |slot| {
                    slot.child(
                        div()
                            .absolute()
                            .top(px(0.))
                            .left(px(0.))
                            .w_full()
                            .h(px(1.))
                            .bg(rgb(palette.accent)),
                    )
                },
            )
            // FireTest targets the engine's plot, excluding the axes and order-book control zone.
            // Hovering a trading button legitimately renders its GPUI owner and is a different test.
            .children(probe_chart.then(|| {
                let backend = self.backend.clone();
                let chart = self.chart.data_handle();
                let entity = cx.entity();
                canvas(
                    move |bounds, _, _| bounds,
                    move |bounds, _, window, cx| {
                        let Some(plot) = entity.read(cx).local_plot_rect(0) else {
                            return;
                        };
                        // The probe is platform space: the storms add its rectangle to the
                        // window's screen origin or scale it by its factor, so content-space
                        // bounds go in multiplied by the content zoom, with the zoom taken out
                        // of the factor.
                        let zoom = window.content_zoom();
                        let platform_sf = window.scale_factor() / zoom;
                        let firetest_probe = crate::firetest::ChartProbe::new(
                            crate::window::windowing::window_hwnd(window),
                            f32::from(window.window_bounds().get_bounds().origin.x),
                            f32::from(window.window_bounds().get_bounds().origin.y),
                            f32::from(bounds.origin.x) * zoom + plot.x / platform_sf,
                            f32::from(bounds.origin.y) * zoom + plot.y / platform_sf,
                            plot.w / platform_sf,
                            plot.h / platform_sf,
                            platform_sf,
                        );
                        if let Some(probe) = firetest_probe {
                            backend.update(cx, |b, _| {
                                crate::firetest::observe_chart_probe(b, probe, chart.clone());
                            });
                        }
                    },
                )
                .absolute()
                .size_full()
            }))
            .children(zone_markers.into_iter().map(|(_idx, left, top, w, h)| {
                // Faintly shade the control zone while the order book is hidden, without a border line.
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(w))
                    .h(px(h))
                    .bg(rgba_from(palette.blue, 0.03))
            }))
            // News-mark card: above the chart, below every chart control (close/pin/lock/broom and
            // the action buttons), so it can never swallow a trading click's target.
            .children(news_card)
            .children(warn_card)
            .children(trade_card)
            .children(auto_card)
            .children(close_btns.into_iter().map(|(idx, right, top)| {
                let entity = cx.entity();
                let [x, y, w, h] = crate::design::chart_close_bounds(right, top, 1.0);
                let close = MoonButton::new(SharedString::from(format!("chart-close-{idx}")))
                    // Make the close glyph brighter and heavier than the former muted
                    // text_muted@0.78 Ghost foreground. `text_segment` supplies full `text` color
                    // and weight 700; backdrop and hover still follow Ghost (transparent by
                    // default, with a light hover background).
                    .text_segment("×", palette.text, 700.0)
                    .size(MoonSize::Xs)
                    .variant(MoonButtonVariant::Ghost)
                    // Use a 22×22 hit area to avoid missing into the book when closing charts quickly.
                    .bounds(MoonRect::new(x, y, w, h))
                    .on_click(move |_, _w, app| {
                        entity.update(app, |this, cx| this.remove_pane(idx, cx));
                    })
                    .render();
                crate::shell::editor::corner_control(close, cx)
            }))
            .children(pin_btns.into_iter().map(|(idx, pinned, left, top)| {
                // Top-left pin button: filled circle means pinned; outline means unpinned.
                let entity = cx.entity();
                MoonButton::new(SharedString::from(format!("chart-pin-{idx}")))
                    .label(if pinned { "●" } else { "○" })
                    .tooltip(
                        if pinned {
                            t!("chart.strip.unpin_tip")
                        } else {
                            t!("chart.strip.pin_tip")
                        }
                        .to_string(),
                    )
                    .size(MoonSize::Xs)
                    .variant(if pinned {
                        MoonButtonVariant::Blue
                    } else {
                        MoonButtonVariant::Ghost
                    })
                    .selected(pinned)
                    .bounds(MoonRect::new(
                        left + 3.0,
                        top + crate::design::CHART_CORNER_BTN_TOP,
                        crate::design::CHART_CORNER_BTN_SIZE,
                        crate::design::CHART_CORNER_BTN_SIZE,
                    ))
                    .on_click(move |_, _w, app| {
                        entity.update(app, |this, cx| this.toggle_pin(idx, cx));
                    })
                    .render()
            }))
            .children(lock_btns.into_iter().map(|(idx, left, top)| {
                // Lock to the right of the pin: click the anchor to disable comparison, or click a
                // non-anchor chart to move it first and make it the price leader.
                let entity = cx.entity();
                MoonButton::new(SharedString::from(format!("chart-lock-{idx}")))
                    .label("🔒")
                    .tooltip(
                        if compare_anchor {
                            t!("chart.strip.lock_anchor_tip")
                        } else {
                            t!("chart.strip.lock_tip")
                        }
                        .to_string(),
                    )
                    .size(MoonSize::Xs)
                    .variant(if compare_anchor {
                        MoonButtonVariant::Blue
                    } else {
                        MoonButtonVariant::Ghost
                    })
                    .selected(compare_anchor)
                    .bounds(MoonRect::new(
                        left + 21.0,
                        top + crate::design::CHART_CORNER_BTN_TOP,
                        crate::design::CHART_CORNER_BTN_SIZE,
                        crate::design::CHART_CORNER_BTN_SIZE,
                    ))
                    .on_click(move |_, _w, app| {
                        entity.update(app, |this, cx| this.request_compare_lock(cx));
                    })
                    .render()
            }))
            .children(broom_btns.into_iter().map(|(idx, left, top)| {
                // Broom to the right of the anchor's lock: toggle book-only neighbors.
                let entity = cx.entity();
                MoonButton::new(SharedString::from(format!("chart-broom-{idx}")))
                    .label("🧹")
                    .tooltip(
                        if compare_broom_on {
                            t!("chart.strip.broom_on_tip")
                        } else {
                            t!("chart.strip.broom_tip")
                        }
                        .to_string(),
                    )
                    .size(MoonSize::Xs)
                    .variant(if compare_broom_on {
                        MoonButtonVariant::Blue
                    } else {
                        MoonButtonVariant::Ghost
                    })
                    .selected(compare_broom_on)
                    .bounds(MoonRect::new(
                        left + 39.0,
                        top + crate::design::CHART_CORNER_BTN_TOP,
                        crate::design::CHART_CORNER_BTN_SIZE,
                        crate::design::CHART_CORNER_BTN_SIZE,
                    ))
                    .on_click(move |_, _w, app| {
                        entity.update(app, |this, cx| this.request_compare_broom(cx));
                    })
                    .render()
            }))
            // LAST of the overlays: the settings panel is opened deliberately and edits what is
            // under it, so a close/pin/broom button painting over its top rows — and taking the
            // clicks meant for them — would make it unusable exactly where a figure is easiest to
            // right-click, near the top of a pane.
            .children(fig_settings)
    }
}
