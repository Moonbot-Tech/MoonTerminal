//! Chart panel attach operations.

use super::*;

impl ChartPanel {
    /// Main stack mode scrolls the list of chart tiles. The chart itself must not consume wheel
    /// events there, otherwise the outer ScrollBox cannot move.
    pub fn set_main_stack_scroll(&mut self, enabled: bool) {
        self.main_stack_scroll = enabled;
    }

    /// Draw a frozen trade replay on this panel instead of the live market source.
    ///
    /// Used only by the trade-detail window, which owns its panel outright. Every other panel
    /// leaves the engine's replay slot empty and keeps the live path unchanged.
    ///
    /// Args:
    ///     series: The frozen series, or `None` to return this panel to the live source.
    ///     cx: Panel context.
    pub(crate) fn attach_trade_replay(
        &mut self,
        series: Option<std::rc::Rc<moon_core::market::trade_replay::TradeReplaySeries>>,
        cx: &mut Context<Self>,
    ) {
        self.chart.set_trade_replay(series);
        self.view_dirty = true;
        cx.notify();
    }

    /// Hand this panel the price file's recorded Last and Mark lines for the replay it draws, or
    /// take them away.
    ///
    /// Used only by the trade-detail window, beside `attach_trade_replay`.
    ///
    /// Args:
    ///     lines: The recorded lines over the replay's window, or `None` for the rings alone.
    ///     cx: Panel context.
    pub(crate) fn attach_stored_prices(
        &mut self,
        lines: Option<std::rc::Rc<moon_core::market::price_recorder::StoredPriceLines>>,
        cx: &mut Context<Self>,
    ) {
        self.chart.set_stored_prices(lines);
        self.view_dirty = true;
        cx.notify();
    }

    /// Hand this panel the archived order lines of the trade it shows, or take them away.
    ///
    /// The window's third publication beside the replay and the trade history, reaching the engine
    /// this panel owns and nothing else, for the reason the other two do.
    ///
    /// Args:
    ///     store: The lines, already built by `OrderLineStore::archived`, or `None` for no orders.
    ///     fit_range: The price band the auto-Y fit must include beside the visible prices, or
    ///         `None` to fit the prices alone.
    ///     cx: Panel context.
    pub(crate) fn attach_frozen_orders(
        &mut self,
        store: Option<std::rc::Rc<moon_core::session::order_lines::OrderLineStore>>,
        fit_range: Option<(f32, f32)>,
        cx: &mut Context<Self>,
    ) {
        self.chart.set_frozen_orders(store, fit_range);
        self.view_dirty = true;
        cx.notify();
    }

    /// Hand this panel what its frozen picture draws beside the archived lines — the entry
    /// corridor, modelled trades — or take it away.
    ///
    /// Args:
    ///     overlay: What to draw, or `None` for nothing.
    ///     cx: Panel context.
    pub(crate) fn attach_frozen_overlay(
        &mut self,
        overlay: Option<std::rc::Rc<moon_chart::frozen_overlay::FrozenOverlay>>,
        cx: &mut Context<Self>,
    ) {
        self.chart.set_frozen_overlay(overlay);
        self.view_dirty = true;
        cx.notify();
    }

    /// Hand this panel the archived lines its frozen store was built from, by `ReportUID`.
    ///
    /// The trade window's companion to [`Self::attach_frozen_orders`]: the store is what the
    /// order pass DRAWS, this map is what the arrows pass ASKS — which end of a trade has a line,
    /// so the arrow of that end is not drawn on top of it (`archived_line_ends`). A live chart
    /// fills the same map from the resolver in `trace_lines`; a historical viewer never runs that
    /// path and has to be handed it.
    ///
    /// Args:
    ///     lines: The resolved lines by `ReportUID`, subject and drawn neighbours alike.
    ///     cx: Panel context.
    pub(crate) fn attach_archived_lines(
        &mut self,
        lines: std::rc::Rc<
            std::collections::HashMap<i64, std::sync::Arc<[moon_core::feed::ArchivedOrderTrace]>>,
        >,
        cx: &mut Context<Self>,
    ) {
        if self.chart.set_archived_lines(lines) {
            self.view_dirty = true;
            cx.notify();
        }
    }

    /// Hand this panel the closed trade its captions describe.
    ///
    /// The window's second publication, beside the replay and the trade history: those two put the
    /// PICTURE on the chart, this one puts the trade's own facts into the captions beside it. Like
    /// them it reaches the engine this panel owns and nothing else, so a live chart is structurally
    /// incapable of printing a trade it was never handed.
    ///
    /// Args:
    ///     labels: The trade's already-resolved strings, or `None` to describe no trade.
    ///     cx: Panel context.
    pub(crate) fn attach_trade_labels(
        &mut self,
        labels: Option<std::rc::Rc<crate::chartdx::TradeLabels>>,
        cx: &mut Context<Self>,
    ) {
        if !self.chart.set_trade_labels(labels) {
            return;
        }
        self.view_dirty = true;
        cx.notify();
    }

    /// Place the viewport on an absolute millisecond interval.
    ///
    /// The same primitive the Report's main-chart focus already uses; exposed so the trade window
    /// can frame the interval its rows actually cover without reaching into the engine itself.
    ///
    /// Args:
    ///     from_ms: Interval start in Unix milliseconds.
    ///     to_ms: Interval end in Unix milliseconds.
    ///     padding_fraction: Breathing room added on each side. Zero when the caller has already
    ///         built its own context into the interval, which is what the trade window does -
    ///         adding more here would push the frame past the edges its data was fetched for.
    pub(crate) fn show_time_range(&mut self, from_ms: i64, to_ms: i64, padding_fraction: f32) {
        self.chart
            .show_time_range(from_ms as f64, to_ms as f64, padding_fraction);
        self.view_dirty = true;
    }

    /// The absolute interval on this panel's plot, Unix milliseconds: what is drawn, or what a
    /// framing request is about to show. `None` before the panel has either.
    pub(crate) fn shown_time_range(&self) -> Option<(f64, f64)> {
        let plot = self.local_plot_rect(0)?;
        self.chart
            .with_container(|container| container.pane(0)?.view.shown_range(plot.w))
    }

    /// The price window `(centre, range)` the reader drew the plot to by hand; `None` while the
    /// scale is what fits it.
    pub(crate) fn price_window_by_hand(&self) -> Option<(f32, f32)> {
        self.chart
            .with_container(|container| container.pane(0).map(|pane| pane.view.manual_price))
            .filter(|&by_hand| by_hand)
            .and_then(|_| self.y_window())
    }

    /// Where this panel's plot is, in window pixels; `None` before it was drawn.
    pub(crate) fn plot_in_window(&self) -> Option<Bounds<Pixels>> {
        let plot = self.local_plot_rect(0)?;
        let (origin, scale, zoom) = self.chart_origin_logical()?;
        // From the slot's own device pixels to the chart's logical ones, and on to the window's.
        let to = |at: f32, from: f32| px((from + at / scale) / zoom);
        Some(Bounds::new(
            point(to(plot.x, origin.0), to(plot.y, origin.1)),
            size(px(plot.w / scale / zoom), px(plot.h / scale / zoom)),
        ))
    }

    /// Move the time origin under the plot when the plot has gone too far from it to be drawn
    /// evenly ([`moon_chart::view::ChartView::epoch_too_far`]). A frozen viewer over a long period
    /// is walked from one end to the other and zoomed to seconds at each.
    pub(crate) fn keep_epoch_near(&mut self, cx: &mut Context<Self>) {
        let Some(plot) = self.local_plot_rect(0) else {
            return;
        };
        let epoch_ms = self.chart.with_container(|container| {
            let view = &container.pane(0)?.view;
            let (from_ms, to_ms) = view.shown_range(plot.w)?;
            view.epoch_too_far(plot.w)
                .then(|| ((from_ms + to_ms) / 2.0).round())
        });
        if let Some(epoch_ms) = epoch_ms {
            self.chart.set_epoch(epoch_ms);
            self.view_dirty = true;
            cx.notify();
        }
    }

    /// Release every live market reference this panel took, without dropping the panel.
    ///
    /// The trade window calls this when it closes: a frozen viewer must not leave the application
    /// subscribed to a market it opened only to look at the past.
    ///
    /// Args:
    ///     cx: Application context.
    pub(crate) fn release_market_refs(&mut self, cx: &mut App) {
        self.release_all_market_refs(cx);
    }

    pub(crate) fn sync_orders_if_visible(&mut self, cx: &mut Context<Self>, force: bool) {
        if !self.scene_visible {
            return;
        }
        {
            let b = self.backend.read(cx);
            self.data_sig = self.chart.notify_signature(&b.session);
            self.chart.sync_orders_if_visible(&b.session, force);
        }
        // The view may have moved: the trades nearest the right edge are a different set now.
        // Rate-limited inside, so a pan costs one ranking every few hundred milliseconds at most.
        self.request_trace_lines(false, cx);
        // A market that just appeared in a pane, or a core that just came back: ask its kept lines.
        self.request_core_order_lines(cx);
        if self.clear_settled_order_drag_preview(cx) && self.apply_order_visual(cx) {
            cx.notify();
        }
        self.arm_entry_range_timer(cx);
    }

    /// Wait for the nearest entry-price notice's next fade step or its expiry, then sync once.
    ///
    /// A notice changes with nothing but the clock, and a quiet market may send no backend
    /// notification for its whole three seconds; without this the fade would stall and the
    /// notice outlive its time. One wait per chart, for the deadline the last order rebuild
    /// recorded: the wake re-syncs, which records the next deadline, and after the expiry there is
    /// none, so the chart goes back to zero wakes. A hidden scene arms nothing — its sync does not
    /// run, so its recorded deadline would never move — and the sync that runs when it is shown
    /// again records a fresh one. A deadline that passed between the rebuild and this call (or a
    /// wake that came a hair early) still arms, at once: the next wake then finds the step changed
    /// and rebuilds, so a visible notice can never freeze mid-fade.
    pub(super) fn arm_entry_range_timer(&mut self, cx: &mut Context<Self>) {
        let due = self.chart.entry_range_due().filter(|_| self.scene_visible);
        if due == self.entry_range_armed {
            return;
        }
        // Dropping the previous task cancels its wait.
        self.entry_range_task = None;
        self.entry_range_armed = None;
        let Some(due) = due else {
            return;
        };
        let delay = due
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1));
        self.entry_range_armed = Some(due);
        self.entry_range_task = Some(cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            executor.timer(delay).await;
            let _ = cx.update(|cx| {
                this.update(cx, |this, cx| {
                    this.entry_range_task = None;
                    this.entry_range_armed = None;
                    this.sync_orders_if_visible(cx, false);
                })
                .is_ok()
            });
        }));
    }
}
