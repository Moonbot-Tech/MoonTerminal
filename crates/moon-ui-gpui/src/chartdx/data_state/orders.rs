//! Synchronizes session orders and order-line labels.

use super::*;
use moon_core::config::ChartLabelField;

use crate::chartdx::text::fmt_pct;

#[cfg(test)]
mod tests;

/// Signature of the zone buffer, which lives in the base cache: a change re-bakes it.
pub(in crate::chartdx) fn hash_order_zones(zones: &[moon_chart::layers::ZoneInstance]) -> u64 {
    let mut h = 0x9E37_79B9_7F4A_7C15u64 ^ zones.len() as u64;
    for z in zones {
        h = h.rotate_left(5) ^ z.price0.to_bits() as u64;
        h = h.rotate_left(7) ^ z.price1.to_bits() as u64;
        h = h.rotate_left(9) ^ z.t0_rel.to_bits() as u64;
        h = h.rotate_left(13) ^ z.t1_rel.to_bits() as u64;
        for c in z.color {
            h = h.rotate_left(11) ^ c.to_bits() as u64;
        }
    }
    h
}

impl ChartDataState {
    /// Synchronize order layers and retained trade geometry.
    pub(crate) fn sync_orders_from_session(
        &mut self,
        session: &SessionManager,
        force: bool,
    ) -> bool {
        let area = Rect {
            x: 0.0,
            y: 0.0,
            w: self.w as f32,
            h: self.h as f32,
        };
        let layout = self.container.borrow().layout(area);
        let now = now_unix_ms();
        // The entry-price notices age on the monotonic clock their receipt was stamped with.
        let now_instant = Instant::now();
        let mut entry_range_due: Option<Instant> = None;
        let mut st = self.render.borrow_mut();
        let mut container = self.container.borrow_mut();
        let mut pixels_changed = false;
        let mut base_changed = false;
        // A pane-count change, including removal of the last market, must dirty the base. Otherwise
        // the base cache keeps blitting the old chart through the empty slot because the logo is
        // transparent. This mirrors the check in sync_from_market_source.
        if st.panes.len() != container.pane_count() {
            pixels_changed = true;
            base_changed = true;
        }
        st.panes
            .resize_with(container.pane_count(), PaneRender::new);

        let labels_cfg = st.chart_labels.clone();
        // A shot needs the venue whether or not the user asked for a venue caption: it is drawn in
        // the CORE NAME's place, so the substitution has nothing to put there without it. Read once
        // here, beside the configuration it overrides, because both answers must hold for the whole
        // sync — a shot arming halfway through would otherwise caption some panes and not others.
        let shot = st.shot_caption_active();
        // A wide admitted set prints the exchange in the core-name caption, so that pane needs a
        // venue whether or not the user asked for a venue caption — the same reason a shot does.
        let history_wide = self
            .trade_history_cores
            .as_ref()
            .is_some_and(|cores| cores.admitted.len() > 1);
        // Whether this ENGINE draws a frozen picture rather than a live market. Engine-level, not
        // per-pane: the answer belongs to the engine a trade window owns, so it is the same for
        // every pane it holds and is resolved once for the whole sync. One predicate, shared with
        // the market-side gates — see `draws_live_market`.
        let frozen = !self.draws_live_market();
        // Both caption gates are answered ONCE for the sync, not per pane: they read the
        // configuration, which cannot change inside a sync, and a walk over sixteen rows of eight
        // captions per pane per order revision is real work for an answer that never differs.
        let wants_venue_cfg =
            shot || history_wide || labels_cfg.any_drawn(|f| f == ChartLabelField::Venue);
        // `!frozen` for the same reason the order lines below are emptied: these captions read the
        // core's CURRENT open position and the strategy behind it. Printed over a trade that closed
        // hours ago they are not stale, they are about a different thing entirely — and a caption
        // is read as describing the picture under it.
        let wants_position_cfg = !frozen
            && labels_cfg.any_drawn(|f| f.uses_pnl_basis() || f == ChartLabelField::OrderStrategy);
        // Which venues have a core behind them, for the column's dimming. Read ONCE for the sync,
        // like the caption gates beside it: it is a property of the connected cores, not of a pane,
        // and a walk per pane would repeat it for every chart in a stack.
        let arb_reachable: Vec<(u8, String)> =
            if labels_cfg.any_drawn(|f| f == ChartLabelField::ArbColumn) {
                {
                    session
                        .core_venues()
                        .values()
                        .map(|venue| (venue.id.code, venue.dex.clone()))
                        .collect()
                }
            } else {
                Default::default()
            };
        // The LATEST detect this core fired, which is a live event. Same argument as the position
        // captions above.
        let wants_detect_cfg = !frozen
            && labels_cfg.any_drawn(|f| {
                matches!(
                    f,
                    ChartLabelField::DetectStrategy | ChartLabelField::DetectMsg
                )
            });
        let wants_filters_cfg =
            !frozen && labels_cfg.any_drawn(|f| f == ChartLabelField::StrategyFilters);
        for (idx, _) in &layout {
            let Some(pane) = container.pane_mut(*idx) else {
                continue;
            };
            let pr = &mut st.panes[*idx];
            if pr.core != Some(pane.core) || pr.market != pane.market {
                *pr = PaneRender::new();
                pr.core = Some(pane.core);
                pr.market = pane.market.clone();
                pixels_changed = true;
                base_changed = true;
            }
            // Resolve the core name for the corner label here, where the session is available. It
            // changes only when the pane switches cores, so request presentation only on a change.
            let core_name = session
                .sessions()
                .iter()
                .find(|s| s.id == pane.core)
                .map(|s| s.name.clone())
                .unwrap_or_default();
            if pr.core_name != core_name {
                pr.core_name = core_name;
                pixels_changed = true;
            }
            // Owner pane of a widened set: the same `owner == pane` gate `pane_admits_record`
            // uses before a foreign trade may draw, and the set holds more than the owner. A
            // compare pane that does not own the request keeps its own name.
            let all_cores_count = self.trade_history_cores.as_ref().and_then(|cores| {
                (cores.owner == pane.core && cores.admitted.len() > 1)
                    .then_some(cores.admitted.len())
            });
            if pr.all_cores_count != all_cores_count {
                pr.all_cores_count = all_cores_count;
                pixels_changed = true;
            }
            // Caption inputs that only the SESSION can answer: the venue behind the core, the open
            // orders on this market and the strategy that placed the newest of them. Collected here
            // for the same reason the core name is — this is where the session is in hand — and
            // formatted only if the caption configuration actually asks for any of it.
            // Through the shared label helper, never a local spelling: naming a venue lives in one
            // place so the caption, the Orders picker and the detect card cannot disagree.
            // Gated on the configuration, answered once above: a caption nobody asked for must not
            // cost a venue lookup or a walk over the core's whole order array.
            // Two spellings on purpose. A shot takes the SECTION label, which is never empty: it
            // answers with the shared "not identified" wording for a core that has not finished
            // `BaseCheck`, and an empty string there would drop the caption altogether and leave a
            // picture with no attribution at all. A configured venue caption keeps `venue_label`,
            // which resolves to nothing when the venue cannot be named, because a caption the user
            // asked for should stay absent rather than print a placeholder on every frame.
            let venue = wants_venue_cfg
                .then(|| {
                    let venue = session.core_venues().get(&pane.core);
                    match shot {
                        true => Some(crate::controls::venue_section_label(venue)),
                        false => venue.map(crate::controls::venue_label),
                    }
                })
                .flatten()
                .unwrap_or_default();
            pr.venue = venue;
            let (basis, strategy) = wants_position_cfg
                .then(|| {
                    session.store().core(pane.core).map(|core_st| {
                        crate::chartdx::text::collect_open_stats(&core_st.orders, &pane.market)
                    })
                })
                .flatten()
                .unwrap_or_default();
            // Deliberately NOT `pixels_changed`: these move with every mark tick, while the caption
            // they feed is printed to two decimals. `refresh_pane_labels` below compares the
            // FORMATTED result and is the one that decides whether anything has to repaint.
            pr.label_basis = basis;
            pr.label_strategy = strategy;
            // The newest detect THIS core fired on THIS market, straight off the store's index —
            // the ring itself is two thousand rows and this runs per pane on every order revision.
            let (detect_strategy, detect_msg) = wants_detect_cfg
                .then(|| {
                    let core_st = session.store().core(pane.core)?;
                    let det = core_st.latest_detect.get(&pane.market)?;
                    Some((det.strat_name.clone(), det.msg.clone()))
                })
                .flatten()
                .unwrap_or_default();
            pr.label_arb_reachable = arb_reachable.clone();
            pr.label_detect_strategy = detect_strategy;
            pr.label_detect_msg = detect_msg;
            let filter_lines = if !wants_filters_cfg {
                Vec::new()
            } else {
                session
                    .store()
                    .core(pane.core)
                    .and_then(|core_st| core_st.chart_text.get(&pane.market).cloned())
                    .unwrap_or_default()
            };
            if pr.filter_lines != filter_lines {
                pr.filter_lines = filter_lines;
                pixels_changed = true;
            }
            let device_gen = pr.layers.device_gen();
            let device_lost = pr.last_device_gen != device_gen;
            // A respelled notation reaches the label text only through a rebuild, and no order
            // revision moves with it, so it forces one the way a lost device does.
            let notation = moon_core::util::fmt::notation();
            let respelled = pr.last_notation != notation;
            pr.last_notation = notation;
            if device_lost || respelled {
                pr.last_order_lines_rev = u64::MAX;
                pr.gpu_prepare_dirty = true;
                pixels_changed = true;
            }
            // The order-book ladder respells on the market path (`ladder_notation` there), which is
            // gated on `view_dirty`: wake it, or a quiet market keeps the old spelling.
            if respelled {
                self.view_dirty = true;
            }

            // An engine holding a FROZEN REPLAY draws no LIVE orders, and this is the only place
            // that can enforce it: the buttons and the click gestures are gone from the trade
            // window, but the order LAYER is built here, from the session store, for every pane
            // this engine owns. Left alone it would paint the user's current buy and sell lines,
            // their zones and their labels across a chart of a trade that closed hours ago — live
            // prices over past candles, which is not decoration but a wrong picture.
            //
            // Only the ORDER source is emptied. Figures, news marks, warning badges and — the whole
            // point of this window — the trade-history ARROWS ride the same userdata pass further
            // down and are untouched.
            //
            // `None` for the live chart is impossible here: `trade_replay` is set only on an engine
            // a trade window owns, so every other chart in the application takes the same branch it
            // always did.
            let no_orders = moon_core::session::order_lines::OrderLineStore::default();
            // ...unless the viewer was handed the trade's ARCHIVED lines: those are the orders of
            // the picture on screen, and they are drawn through this same pass.
            let frozen_orders = self.frozen_orders.clone();
            // Two style rules are written for a LIVE chart's leftovers and would delete the
            // subject here: a closed order's sell line is hidden by default (it reads as a price
            // the terminal still tracks), and the closed-order cap can be turned down to nothing.
            // On a frozen viewer the closed order IS the picture, so both are lifted. Rebuilt per
            // sync rather than kept, because a sync on such a viewer is rare and the copies are
            // small.
            let frozen_style = frozen.then(|| moon_core::config::OrdersStyle {
                max_closed_orders: u32::MAX,
                ..self.orders.clone()
            });
            // The fill arrow goes too, as in the live chart's archived pass below: the frozen
            // store draws only in the lines style now (`frozen_store_drawn`), where the exit
            // line starting at the fill already says the entry filled.
            let frozen_graphics = frozen.then_some(moon_core::config::ChartGraphicsCfg {
                hide_closed_sell_line: false,
                hide_entry_fill_arrow: true,
                ..self.chart_graphics
            });
            // In the "Moonbot lines" style a trade waiting for its report draws from the live
            // store and has to look like the archived ones beside it. Moonbot draws every
            // closed trade in full colour, so the live pass lifts those to active opacity. A
            // cancelled order stays under `closed_alpha`, the level the "closed/cancelled
            // visibility" slider owns — swapping the alpha for the whole pass lit those up too.
            // The fill arrow goes: in this style the exit line starts where the entry filled,
            // and Moonbot marks that point with nothing louder than a line end. And the exit line
            // STAYS: a Moonbot line pair is entry plus exit, which is how the archived pass below
            // draws every older trade, so the tab's "hide a closed order's sell line" cannot apply
            // to the trades of this pass either — or a trade would lose its exit the moment it
            // closed and grow it back on the next launch, from the archive. A cancelled order has
            // no exit line to keep: the store only ever steps a Sell line while the order holds a
            // position, and the core keys the sell side's server trace by the EXIT leg's own id,
            // which exists only once the entry filled — so lifting the switch shows nothing the
            // slider is meant to dim.
            let lines_style = !frozen && self.draws_trade_lines();
            // The frozen viewer's answer to the same style row: see `frozen_store_drawn`.
            let frozen_store_drawn = frozen && self.frozen_store_drawn();
            let lines_live_graphics = lines_style.then_some(moon_core::config::ChartGraphicsCfg {
                hide_closed_sell_line: false,
                hide_entry_fill_arrow: true,
                bright_closed_trades: true,
                ..self.chart_graphics
            });
            // Only live orders use this cache. Market sync reads the replay owner's settlement
            // band directly, without waiting for a session-order refresh to fit the deal.
            let order_price = match frozen {
                true => None,
                false => session
                    .store()
                    .core(pane.core)
                    .and_then(|core_st| core_st.order_lines.auto_fit_range(&pane.market)),
            };
            if pr.cached_order_price != order_price {
                pr.cached_order_price = order_price;
                self.view_dirty = true;
                pixels_changed = true;
            }

            let news_sig = self.news_sig();
            let warn_sig = self.warn_sig();
            let trade_history_sig = self.trade_history_sig(&pane.view);
            if let Some(core_st) = session.store().core(pane.core) {
                // The ONE order source both consumers below read. Emptied on a frozen engine, so
                // neither the geometry nor the labels can reach a live order.
                let order_lines = match frozen {
                    true if frozen_store_drawn => frozen_orders.as_deref().unwrap_or(&no_orders),
                    true => &no_orders,
                    false => &core_st.order_lines,
                };
                // What the arrows pass is told on a frozen viewer: the close instants of the
                // trades the store draws, so a trade the store holds loses the arrow of each
                // lined end and one it does not holds keeps both — see `archived_line_ends`.
                // Empty in the marks style: the store is not drawn, every trade keeps both.
                let frozen_closes: Option<Vec<f64>> =
                    frozen_store_drawn.then(|| self.frozen_closes(&pane.market, order_lines));
                // Which store's revision this pane compares against: see `order_signature`.
                let order_lines_rev = match frozen {
                    true => order_lines.rev,
                    false => core_st.order_lines_rev,
                };
                let orders_style = frozen_style.as_ref().unwrap_or(&self.orders);
                let graphics = frozen_graphics
                    .as_ref()
                    .or(lines_live_graphics.as_ref())
                    .unwrap_or(&self.chart_graphics);
                // Both are order-line state, so they follow the order lines out. Input to a
                // historical chart is already gated, but a hover or a drag left over from before
                // the replay attached must not privilege a label that is no longer drawn.
                let highlight_uid = self
                    .order_highlight
                    .and_then(|(core, uid)| (core == pane.core && !frozen).then_some(uid));
                let drag_preview = self
                    .order_drag_preview
                    .and_then(|(core, uid, kind, price)| {
                        (core == pane.core && !frozen).then_some((uid, kind, price))
                    });
                let drag_preview_sig =
                    drag_preview.map(|(uid, kind, price)| (uid, kind, price.to_bits()));
                let figures_sig = self.figures_sig();
                // The core's manual-entry price correction on THIS market (MoonBot 7.73 N2), read
                // from the pane's own core: a live notice, so a frozen viewer draws none, and the
                // book-only view has no plot to draw it on.
                let entry_range = (!frozen && !self.orderbook_only)
                    .then(|| {
                        super::entry_range::pane_entry_range(
                            &core_st.entry_price_notices,
                            &pane.market,
                            now_instant,
                        )
                    })
                    .flatten();
                let entry_range_sig = super::entry_range::entry_range_sig(entry_range.as_ref());
                let fee_pct = core_st.round_trip_fee_pct.unwrap_or(0.0) as f32;
                if let Some(range) = &entry_range {
                    entry_range_due = Some(entry_range_due.map_or(range.due, |d| d.min(range.due)));
                }
                // The position ages on the entry lines (#1402): which open orders hold a position,
                // and since when. Answered before the rebuild gate because it moves on a revision
                // of its own — see `refresh_position_fills` — and the captions alone follow it.
                let ages_moved = refresh_position_fills(
                    pr,
                    self.show_position_age && !frozen,
                    core_st.orders_table_rev,
                    &core_st.orders,
                    &pane.market,
                    || {
                        order_lines
                            .iter_open_market(&pane.market)
                            .any(|o| o.fill_pct > 0.0 || o.entry_fill_ms.is_some())
                    },
                );
                if force
                    || pr.last_order_lines_rev != order_lines_rev
                    || pr.last_archived_lines_rev != self.archived_lines_rev
                    || pr.last_core_lines_rev != core_st.order_line_snapshots_rev
                    || pr.last_overlay_rev != self.frozen_overlay_rev
                    || pr.last_order_strategies_rev != core_st.strategies_rev
                    || pr.last_order_schema_rev != core_st.schema_rev
                    || pr.last_order_highlight_uid != highlight_uid
                    || pr.last_order_drag_preview != drag_preview_sig
                    || pr.last_figures_sig != figures_sig
                    || pr.last_news_sig != news_sig
                    || pr.last_trade_history_sig != trade_history_sig
                    || pr.last_warn_sig != warn_sig
                    || pr.last_entry_range_sig != entry_range_sig
                    || pr.last_caption_fee != fee_pct.to_bits()
                {
                    // Retained buffers: taken out of the pane for the build, handed back after.
                    let mut scratch = std::mem::take(&mut pr.ud_scratch);
                    scratch.clear_live();
                    let crate::chartdx::UdScratch {
                        zones,
                        hlines,
                        segs,
                        markers,
                        arch_zones: archived_zones,
                        arch_hlines: archived_hlines,
                        arch_segs: archived_segs,
                        arch_markers: archived_markers,
                    } = &mut scratch;
                    let visible = self.visible_order_lines(
                        pr,
                        pane.core,
                        &pane.market,
                        order_lines,
                        orders_style.max_closed_orders as usize,
                    );
                    let no_partial_reports = std::collections::HashMap::new();
                    let session_reports = (!frozen).then(|| {
                        pr.report_twins
                            .as_ref()
                            .map_or(&no_partial_reports, |(_, twins)| &twins.partial)
                    });
                    moon_chart::build_order_geometry(
                        visible,
                        session_reports,
                        &core_st.strategies,
                        core_st.schema.as_ref(),
                        orders_style,
                        graphics,
                        self.draw_take_profit,
                        self.last_ppp,
                        highlight_uid,
                        drag_preview,
                        pane.view.epoch_ms,
                        now,
                        f32::NEG_INFINITY,
                        f32::INFINITY,
                        0.0,
                        zones,
                        hlines,
                        segs,
                        markers,
                    );
                    // The closed trades' Moonbot lines, in the "lines" trade style: a SECOND pass
                    // through the same geometry, using report dates even for trades that closed
                    // this session. The history and axis setters drop this cache outright.
                    let archived_key =
                        Some((self.archived_lines_rev, self.archived_graphics_bits()));
                    if lines_style && pr.archived_store_key != archived_key {
                        pr.archived_store_key = archived_key;
                        pr.archived_store = self
                            .archived_store_for_pane(pane.core, &pane.market)
                            .map(std::rc::Rc::new);
                    }
                    if lines_style && let Some(archived) = pr.archived_store.clone() {
                        let archived_graphics = moon_core::config::ChartGraphicsCfg {
                            hide_closed_sell_line: false,
                            hide_entry_fill_arrow: true,
                            ..self.chart_graphics
                        };
                        // Into buffers of its own, then appended: `build_order_geometry`
                        // CLEARS what it is handed before it draws, and handing it the live
                        // pass's buffers would erase every live order just drawn.
                        moon_chart::build_order_geometry(
                            archived.market_draw_orders(&pane.market, usize::MAX),
                            None,
                            &core_st.strategies,
                            core_st.schema.as_ref(),
                            &self.orders,
                            &archived_graphics,
                            self.draw_take_profit,
                            self.last_ppp,
                            None,
                            None,
                            pane.view.epoch_ms,
                            now,
                            f32::NEG_INFINITY,
                            f32::INFINITY,
                            0.0,
                            archived_zones,
                            archived_hlines,
                            archived_segs,
                            archived_markers,
                        );
                        zones.extend_from_slice(archived_zones);
                        hlines.extend_from_slice(archived_hlines);
                        segs.extend_from_slice(archived_segs);
                        markers.extend_from_slice(archived_markers);
                    }
                    // The order lines the core's chart still keeps on this market (MoonBot 7.73
                    // N5+): a THIRD pass of the same geometry, for what the live store does not
                    // draw — a buy moved and cancelled while the terminal was off, among others.
                    // Pale like the live pass's closed orders: they are closed orders. A live chart
                    // only; the tab's switch turns them off.
                    let core_snapshot = (!frozen && self.chart_graphics.core_order_lines)
                        .then(|| core_st.order_line_snapshots.get(&pane.market))
                        .flatten();
                    let core_key = core_snapshot.map(|_| {
                        (
                            core_st.order_line_snapshots_rev,
                            order_lines.market_uid_signature(&pane.market),
                            lines_style,
                        )
                    });
                    if pr.core_lines_key != core_key {
                        pr.core_lines_key = core_key;
                        pr.core_lines_store = core_snapshot.map(|snapshot| {
                            std::rc::Rc::new(
                                moon_core::session::order_lines::OrderLineStore::core_snapshot(
                                    snapshot,
                                    order_lines,
                                    // The archived pass draws the filled trades in this style.
                                    lines_style,
                                ),
                            )
                        });
                    }
                    if let Some(core_lines) = pr.core_lines_store.clone() {
                        // The core keeps its own count (50 buys and 50 sells); the tab's cap on
                        // the session's closed orders is not this layer's.
                        // The archived pass's buffers, reused: their content was appended above,
                        // and `build_order_geometry` clears what it is handed.
                        moon_chart::build_order_geometry(
                            core_lines.market_draw_orders(&pane.market, usize::MAX),
                            None,
                            &core_st.strategies,
                            core_st.schema.as_ref(),
                            &self.orders,
                            &self.chart_graphics,
                            self.draw_take_profit,
                            self.last_ppp,
                            None,
                            None,
                            pane.view.epoch_ms,
                            now,
                            f32::NEG_INFINITY,
                            f32::INFINITY,
                            0.0,
                            archived_zones,
                            archived_hlines,
                            archived_segs,
                            archived_markers,
                        );
                        zones.extend_from_slice(archived_zones);
                        hlines.extend_from_slice(archived_hlines);
                        segs.extend_from_slice(archived_segs);
                        markers.extend_from_slice(archived_markers);
                    }
                    // A frozen viewer's corridor and modelled trades, beside its store in either
                    // trade style: neither is an order of the trade.
                    if frozen && let Some(overlay) = self.frozen_overlay.as_deref() {
                        moon_chart::frozen_overlay::build_overlay_geometry(
                            overlay,
                            orders_style,
                            &self.chart_graphics,
                            self.last_ppp,
                            pane.view.epoch_ms,
                            zones,
                            segs,
                            markers,
                        );
                    }
                    // Add user figures through the same userdata layers after orders, placing them
                    // above order zones but below cursor markers. Their FILLS join the zone layer
                    // (drawn over the grid, under the candles) before `hash_order_zones` reads it —
                    // a fill that appears or moves must invalidate the base cache exactly like an
                    // order zone.
                    self.append_figure_geometry(
                        pane.core,
                        &pane.market,
                        pane.view.epoch_ms,
                        &mut moon_chart::figures::FigureBuffers {
                            zones,
                            hlines,
                            segs,
                            markers,
                            labels: &mut pr.figure_labels,
                        },
                    );
                    // News marks, then trade history, then warning badges ride the same layer
                    // after the orders, so none of them is hidden under an order line's cross.
                    // The order among these three is their stacking order, last one on top.
                    self.append_news_geometry(pane.view.epoch_ms, markers);
                    pr.trade_geometry = self.append_trade_history_geometry(
                        *idx,
                        pane.core,
                        &pane.view,
                        markers,
                        segs,
                        // Only the frozen viewer restricts the report lines to particular closes.
                        match frozen {
                            true => frozen_closes.as_deref(),
                            false => lines_style.then_some(&[]),
                        },
                        &mut pr.trade_source,
                    );
                    // Warning badges ride the same layer, after news.
                    self.append_warn_geometry(pane.view.epoch_ms, markers);
                    // The entry-price notice: its band joins the zones BEFORE the zone hash below
                    // (it lives in the base cache), and it goes in front of the auto segment, whose
                    // price-pass redraw cuts the buffers back to that segment's start and would
                    // otherwise drop it.
                    if let Some(range) = &entry_range {
                        let half = f64::from(pane.view.render_range) * 0.5;
                        let center = f64::from(pane.view.render_center);
                        super::entry_range::append_entry_range(
                            range,
                            &self.theme,
                            (center - half, center + half),
                            self.last_ppp,
                            zones,
                            hlines,
                            &mut pr.figure_labels,
                        );
                    }
                    // The chart's own auto figures LAST, so the price pass can redraw their
                    // segment alone (`auto_figures_sync::pane`), and BEFORE the zone hash below:
                    // a zone band is a fill in the base cache. Passive figures emit no readouts.
                    let mut no_labels = Vec::new();
                    self.append_auto_figure_geometry(
                        pane.core,
                        &pane.market,
                        pane.view.epoch_ms,
                        &mut moon_chart::figures::FigureBuffers {
                            zones,
                            hlines,
                            segs,
                            markers,
                            labels: &mut no_labels,
                        },
                        &mut pr.auto,
                    );
                    crate::chartdx::auto_figures_sync::pane::refresh_auto_captions(
                        &mut pr.auto,
                        pr.cached_last_price.map(f64::from),
                        now,
                        pr.price_tick.tick(),
                    );
                    let zone_sig = hash_order_zones(zones);
                    if pr.last_order_zone_sig != zone_sig {
                        pr.last_order_zone_sig = zone_sig;
                        base_changed = true;
                    }
                    crate::chartdx::trade_history_sync::set(
                        &mut pr.layers,
                        zones,
                        hlines,
                        segs,
                        markers,
                    );
                    pr.ud_scratch = scratch;
                    let (quote_usd, inverse) =
                        caption_money(self.market_source.as_ref(), pane.core, &pane.market);
                    if rebuild_pane_order_labels(
                        pr,
                        order_lines,
                        &pane.market,
                        &self.theme,
                        quote_usd,
                        inverse,
                        fee_pct,
                        drag_preview,
                        highlight_uid,
                        now,
                    ) {
                        self.view_dirty = true;
                    }
                    pr.last_order_lines_rev = order_lines_rev;
                    pr.last_archived_lines_rev = self.archived_lines_rev;
                    pr.last_core_lines_rev = core_st.order_line_snapshots_rev;
                    pr.last_overlay_rev = self.frozen_overlay_rev;
                    pr.last_order_strategies_rev = core_st.strategies_rev;
                    pr.last_order_schema_rev = core_st.schema_rev;
                    pr.last_order_lines_sync_ms = now;
                    pr.pending_order_gpu_rev = Some(order_lines_rev);
                    pr.last_order_highlight_uid = highlight_uid;
                    pr.last_order_drag_preview = drag_preview_sig;
                    pr.last_figures_sig = figures_sig;
                    pr.last_news_sig = news_sig;
                    pr.last_trade_history_sig = trade_history_sig;
                    pr.last_warn_sig = warn_sig;
                    pr.last_entry_range_sig = entry_range_sig;
                    pr.last_caption_fee = fee_pct.to_bits();
                    pr.gpu_prepare_dirty = true;
                    pixels_changed = true;
                } else if ages_moved {
                    // A fill the line store learned from a fast `OrderLines` batch reaches the row
                    // table only with the next `Orders` batch, and that batch moves no order-line
                    // revision: the line store already had it. So the ages catch up here, through
                    // the captions alone — the geometry did not move.
                    let (quote_usd, inverse) =
                        caption_money(self.market_source.as_ref(), pane.core, &pane.market);
                    if rebuild_pane_order_labels(
                        pr,
                        order_lines,
                        &pane.market,
                        &self.theme,
                        quote_usd,
                        inverse,
                        fee_pct,
                        drag_preview,
                        highlight_uid,
                        now,
                    ) {
                        self.view_dirty = true;
                    }
                    pixels_changed = true;
                }
            } else {
                // The pane's own core carries no data (removed or not yet connected). Orders and
                // figures go away with it, but news marks come from OTHER cores and stay, so this
                // branch still rebuilds them instead of clearing the layer outright.
                if force
                    || pr.last_order_lines_rev != u64::MAX
                    || pr.last_news_sig != news_sig
                    || pr.last_trade_history_sig != trade_history_sig
                    || pr.last_warn_sig != warn_sig
                {
                    if pr.last_order_zone_sig != 0 {
                        pr.last_order_zone_sig = 0;
                        base_changed = true;
                    }
                    // Trade history outlives its core: the replica is durable, so a pane whose core
                    // was removed still draws its closed trades — and their connectors, which is why
                    // this branch carries a real segment buffer rather than an empty slice.
                    let mut scratch = std::mem::take(&mut pr.ud_scratch);
                    scratch.clear_live();
                    let crate::chartdx::UdScratch { segs, markers, .. } = &mut scratch;
                    self.append_news_geometry(pane.view.epoch_ms, markers);
                    pr.trade_geometry = self.append_trade_history_geometry(
                        *idx,
                        pane.core,
                        &pane.view,
                        markers,
                        segs,
                        // No core, no order pass: nothing draws lines here, so the arrows stay.
                        None,
                        &mut pr.trade_source,
                    );
                    self.append_warn_geometry(pane.view.epoch_ms, markers);
                    crate::chartdx::trade_history_sync::set(
                        &mut pr.layers,
                        &[],
                        &[],
                        segs,
                        markers,
                    );
                    pr.ud_scratch = scratch;
                    pr.order_labels.clear();
                    pr.order_age_now_ms = None;
                    pr.order_age_fills.clear();
                    pr.order_age_table_rev = u64::MAX;
                    pr.order_label_order.clear();
                    pr.orderbook_labels.clear();
                    // Figure readouts live beside the order labels and must go with them: the
                    // text pass would otherwise keep drawing a label whose line is no longer there.
                    pr.figure_labels.clear();
                    // So do the auto lines, their captions and their hit records.
                    pr.auto.clear();
                    pr.last_order_lines_rev = u64::MAX;
                    pr.last_figures_sig = u64::MAX;
                    pr.last_order_lines_sync_ms = now;
                    pr.pending_order_gpu_rev = Some(u64::MAX);
                    pr.last_order_highlight_uid = None;
                    pr.last_order_drag_preview = None;
                    pr.last_news_sig = news_sig;
                    pr.last_trade_history_sig = trade_history_sig;
                    pr.last_warn_sig = warn_sig;
                    // The notice went with the zones and lines this branch emptied.
                    pr.last_entry_range_sig = 0;
                    pr.gpu_prepare_dirty = true;
                    pixels_changed = true;
                }
            }
            pr.last_device_gen = device_gen;
        }
        self.entry_range_due = entry_range_due;

        // Captions read both the session and the market, and this is the session half's revision.
        for (idx, _) in &layout {
            if st.refresh_pane_labels(*idx) {
                pixels_changed = true;
            }
        }
        if base_changed {
            st.base_dirty = true;
        }
        if pixels_changed {
            st.needs_present = true;
        }
        pixels_changed
    }
}

/// Bring a pane's position fills (#1402) up to date, reporting whether they changed.
///
/// The fills ride the ROW TABLE (`orders_table_rev`), not the order-line store the rest of the
/// label sync follows: the store also learns from the fast `OrderLines` batches, which leave the
/// table as it was. Caching per table revision does two jobs. It is the catch-up for a fill the
/// store saw first — the table batch that brings it moves no order-line revision, and this is what
/// notices it. And it keeps the frames of an order drag or hover, which force a sync per pointer
/// move, from re-walking the core's rows when nothing in them moved.
///
/// The walk itself happens only when the table moved AND `holds_fill` says the store holds an open
/// order on this market that filled at all; with no position there it could only come back empty.
/// The store is never behind the table (an `Orders` batch updates the store before it replaces the
/// table), so an empty answer cached on that gate is caught up by the next table revision.
///
/// Args:
///     pr: The pane whose cache this is.
///     wanted: The switch is on and the chart is live; off clears the fills outright.
///     table_rev: The core's current row-table revision.
///     rows: The core's order rows.
///     market: The pane's market.
///     holds_fill: Whether the store holds a filled open order on `market`, asked lazily.
///
/// Returns:
///     Whether the fills differ from the ones the pane's captions were last built from.
fn refresh_position_fills(
    pr: &mut PaneRender,
    wanted: bool,
    table_rev: u64,
    rows: &[moon_core::feed::OrderRow],
    market: &str,
    holds_fill: impl FnOnce() -> bool,
) -> bool {
    if !wanted {
        // Forget the revision too, so turning the switch back on reads the rows afresh.
        pr.order_age_table_rev = u64::MAX;
        let changed = !pr.order_age_fills.is_empty();
        pr.order_age_fills.clear();
        return changed;
    }
    if pr.order_age_table_rev == table_rev {
        return false;
    }
    pr.order_age_table_rev = table_rev;
    let fills = match holds_fill() {
        true => crate::chartdx::text::position_fills(rows, market),
        false => Vec::new(),
    };
    let changed = fills != pr.order_age_fills;
    pr.order_age_fills = fills;
    changed
}

/// The USD rate a pane's order captions price their sizes with, and whether the market counts
/// contracts (coin-margined).
///
/// The quantity unit is asked for only when there is a rate: it decides nothing but which price
/// turns a size into dollars, and without a rate the captions print the size itself. That keeps a
/// second source lookup off the rebuild of a market priced in no known currency.
///
/// Args:
///     source: The market source, absent before the terminal hands it over.
///     core: The pane's core.
///     market: The pane's market.
///
/// Returns:
///     `(rate, inverse)`; `inverse` is false whenever the unit is not known.
fn caption_money(
    source: Option<&MarketDataSource>,
    core: CoreId,
    market: &str,
) -> (Option<f64>, bool) {
    let Some(source) = source else {
        return (None, false);
    };
    let rate = source.quote_usd_rate(core, market);
    let inverse = rate.is_some()
        && matches!(
            source.market_quantity_unit(core, market),
            Some(moon_core::market::MarketQuantityUnit::Contracts(_))
        );
    (rate, inverse)
}

/// Rebuild one pane's order-line captions from the store and its cached position fills.
///
/// Shared by the full order rebuild and the captions-only catch-up of the position ages, so the two
/// cannot build the captions differently.
///
/// Returns:
///     Whether the pane has sell-line depth captions, which the book path must measure — the
///     caller wakes it.
// One argument per fact the captions need, as in `build_order_labels` below.
#[allow(clippy::too_many_arguments)]
fn rebuild_pane_order_labels(
    pr: &mut PaneRender,
    store: &moon_core::session::order_lines::OrderLineStore,
    market: &str,
    theme: &ChartTheme,
    quote_usd: Option<f64>,
    inverse: bool,
    fee_pct: f32,
    drag_preview: Option<(u64, LineKind, f32)>,
    highlight_uid: Option<u64>,
    now_ms: f64,
) -> bool {
    let age_now_ms = crate::chartdx::text::order_age_clock(now_ms as i64);
    build_order_labels(
        &mut pr.order_labels,
        &mut pr.orderbook_labels,
        store,
        market,
        theme,
        quote_usd,
        inverse,
        fee_pct,
        drag_preview,
        highlight_uid,
        &pr.order_age_fills,
        age_now_ms,
    );
    // The caption clock steps this pane's ages only while one is there to step.
    pr.order_age_now_ms = pr
        .order_labels
        .iter()
        .any(|l| l.age.is_some())
        .then_some(age_now_ms);
    rebuild_order_label_order(&mut pr.order_label_order, &pr.order_labels);
    // The rebuilt labels carry no volume yet. Measuring it here would take the market-source lock
    // on a path that deliberately avoids it (`quote_usd_rate`), so ask the book path for it with
    // the `u64::MAX` sentinel and wake that path — gated on `view_dirty`, it would never run on a
    // quiet market. Only worth either when the pane actually has sell lines.
    if pr.orderbook_labels.is_empty() {
        return false;
    }
    pr.last_label_book_rev = u64::MAX;
    true
}

/// Builds market order-line labels for the text layer: size at the buy line, percentage from entry
/// plus sell quantity at the sell line, and stop percentage at the stop line. Long versus short
/// determines whether labels appear above or below the line, matching Moonbot category E. Only
/// open orders receive labels; closed or completed orders do not. Order identity and interaction
/// flags let the CPU text pass preserve the active order's captions during row arbitration.
///
/// The entry line of an order named in `position_fills` states how long it has held its position
/// instead of the bare tag — `12м 03с [4]` (#1402) — spelled against `age_now_ms` and re-spelled
/// from then on by the caption clock (`text::step_order_ages`).
///
/// `inverse` says the market counts contracts (coin-margined): its exit size is coins at the ENTRY,
/// so the take-profit caption prices it at the entry to show the contracts' fixed USD value.
// Twelve arguments, and they are separate facts a label needs: the two sinks, the store and
// market it reads, the theme it colours from, the rate and unit it converts with, the two pointer
// states (`drag_preview`, `highlight_uid`) that decide which labels are privileged, the position fills
// with the clock their ages are read against. Bundling them would invent a type for one call site.
// `build_order_geometry` next door carries the same allow.
#[allow(clippy::too_many_arguments)]
fn build_order_labels(
    out: &mut Vec<OrderLabel>,
    book_out: &mut Vec<OrderBookLabel>,
    store: &moon_core::session::order_lines::OrderLineStore,
    market: &str,
    theme: &ChartTheme,
    quote_usd: Option<f64>,
    inverse: bool,
    fee_pct: f32,
    drag_preview: Option<(u64, LineKind, f32)>,
    highlight_uid: Option<u64>,
    position_fills: &[(u64, i64)],
    age_now_ms: i64,
) {
    // Both line captions read the price move from the entry less the round-trip commission, as
    // Moonbot's chart does. Moonbot also multiplies the sell line by the leverage under its "use
    // leverage for TP"; the terminal ignores that switch everywhere (decided 2026-12-01), so a
    // take profit reads the same on every core.
    out.clear();
    book_out.clear();
    let mut orders: Vec<_> = store.iter_open_market(market).collect();
    orders.sort_by_key(|o| o.seq);
    for o in orders {
        let preview = drag_preview
            .filter(|(uid, _, price)| *uid == o.uid && price.is_finite() && *price > 0.0);
        let line_price = |kind: LineKind| {
            preview
                .filter(|(_, preview_kind, _)| *preview_kind == kind)
                .map(|(_, _, price)| price)
                .or_else(|| o.lines[kind as usize].current_price())
        };
        let line_forced =
            |kind: LineKind| preview.is_some_and(|(_, preview_kind, _)| preview_kind == kind);
        // The flags are functions of the LINE and the order, so the caller names the line and not
        // the flags: `force` is "this is the leg being dragged", `highlighted` is "this order is
        // under the pointer", and `pinned` is `line_is_pinned`'s answer for it — the same one the
        // geometry and the hit test get.
        let mut push = |kind: LineKind,
                        price: f32,
                        text: String,
                        above: bool,
                        color: u32,
                        priority: u8,
                        age: Option<crate::chartdx::text::OrderAge>| {
            if price.is_finite() && price > 0.0 && !text.is_empty() {
                out.push(OrderLabel {
                    uid: o.uid,
                    price,
                    text,
                    above,
                    color,
                    priority,
                    force: line_forced(kind),
                    interacting: preview.is_some() || highlight_uid == Some(o.uid),
                    highlighted: highlight_uid == Some(o.uid),
                    pinned: moon_chart::order_geometry::line_is_pinned(o, kind),
                    age,
                    age_drawn: false,
                });
            }
        };
        let buy = line_price(LineKind::Buy);
        let sell = line_price(LineKind::Sell);
        let stop = line_price(LineKind::Stop);
        let short = o.is_short;
        // Put the chart order number on each line's primary label to associate an order's buy,
        // sell, and stop lines, for example "$X [10]", "-5% [10]", and stop "-3% [10]".
        let tag = if o.chart_num > 0 {
            format!("[{}]", o.chart_num)
        } else {
            String::new()
        };
        let with_tag = |text: String| {
            if tag.is_empty() {
                text
            } else {
                format!("{text} {tag}")
            }
        };
        // How long this order has held its position, when it holds one with a stated fill. Taken
        // from the rows rather than the store's `entry_fill_ms`, which floors the fill to the
        // creation and folds a future one to "now": the age must be the caption's figure for the
        // same order, not a start this terminal made up.
        let age = position_fills
            .iter()
            .find(|(uid, _)| *uid == o.uid)
            .map(|&(_, since_ms)| crate::chartdx::text::OrderAge {
                since_ms,
                tag: tag.clone(),
            });
        // For an order holding a position, "age [N]" — see `age` above. For an unfilled buy entry,
        // place "size [N]" on one line so the number and size do not overlap on the same side. For
        // a filled entry, show only [N]. Entry text is always white, independent of line color and
        // order side.
        if let Some(bp) = buy {
            let text = if let Some(age) = &age {
                crate::chartdx::text::order_age_text(age, age_now_ms)
            } else if o.fill_pct <= 0.0 && o.size > 0.0 {
                let amount = match quote_usd {
                    Some(rate) if rate > 0.0 => fmt_usd(o.size as f64 * bp as f64 * rate),
                    _ => fmt_amount(o.size),
                };
                with_tag(amount)
            } else {
                tag.clone()
            };
            push(
                LineKind::Buy,
                bp,
                text,
                !short,
                ORDER_LABEL_NEUTRAL,
                PRIO_BUY,
                age,
            );
        }
        // For a sell line, show profit percentage from entry using a sign-dependent color and the
        // dollar-notional sell size (remaining * sell price * rate; at the entry on a coin-margined
        // market, see below) on the opposite side, matching Moonbot. The primary percentage is always drawn; the remaining caption uses YTextFill.
        if let Some(sp) = sell {
            if sp.is_finite() && sp > 0.0 {
                book_out.push(OrderBookLabel {
                    uid: o.uid,
                    interacting: preview.is_some() || highlight_uid == Some(o.uid),
                    price: sp,
                    short,
                    notional: None,
                });
            }
            if let Some(bp) = buy
                && bp > 0.0
            {
                let pct = signed_pct(sp, bp, short) - fee_pct;
                push(
                    LineKind::Sell,
                    sp,
                    with_tag(fmt_pct(pct)),
                    short,
                    pct_color(theme, pct),
                    PRIO_SELL_PCT,
                    None,
                );
            }
            let remaining = o.exit_size();
            if remaining > 0.0 && sp > 0.0 {
                // A coin-margined exit size is coins at the ENTRY (contracts × contract value /
                // entry, #1593), so the entry turns it back into the contracts' fixed USD value;
                // the take would read a profitable take as a bigger order. The STORED entry, not a
                // dragged preview: the contracts do not change while the line moves. An order with
                // no entry yet was converted at the take, so the take prices it back.
                let notional_price = if inverse {
                    o.lines[LineKind::Buy as usize]
                        .current_price()
                        .filter(|p| p.is_finite() && *p > 0.0)
                        .unwrap_or(sp)
                } else {
                    sp
                };
                let amount = match quote_usd {
                    Some(rate) if rate > 0.0 => {
                        fmt_usd(remaining as f64 * notional_price as f64 * rate)
                    }
                    _ => fmt_amount(remaining),
                };
                push(
                    LineKind::Sell,
                    sp,
                    amount,
                    !short,
                    side_color(theme, short),
                    PRIO_SELL_SIZE,
                    None,
                );
            }
        }
        // Show stop percentage from the buy price above the line for shorts and below for longs.
        // The primary label bypasses YTextFill, matching the Delphi stop-loss label block.
        if let (Some(stp), Some(bp)) = (stop, buy)
            && bp > 0.0
        {
            // Less the round-trip commission, as Moonbot's stop caption.
            let pct = signed_pct(stp, bp, short) - fee_pct;
            push(
                LineKind::Stop,
                stp,
                with_tag(fmt_pct(pct)),
                short,
                pct_color(theme, pct),
                PRIO_STOP_PCT,
                None,
            );
        }
    }
}

fn rgb_u32(c: [u8; 3]) -> u32 {
    ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | c[2] as u32
}

/// Returns a level's signed percentage from entry with order side applied. Long values retain their
/// sign, while short values are inverted so a level above entry is negative. This keeps profit green
/// and loss red for either side: a short sell below entry is positive and a stop above it is negative.
fn signed_pct(level: f32, entry: f32, short: bool) -> f32 {
    let raw = (level - entry) / entry * 100.0;
    if short { -raw } else { raw }
}

/// Selects the positive size-label color for longs and the negative color for shorts.
fn side_color(theme: &ChartTheme, short: bool) -> u32 {
    if short {
        rgb_u32(theme.label_negative)
    } else {
        rgb_u32(theme.label_positive)
    }
}

/// Selects the positive color for nonnegative percentages and the negative color otherwise.
fn pct_color(theme: &ChartTheme, v: f32) -> u32 {
    if v >= 0.0 {
        rgb_u32(theme.label_positive)
    } else {
        rgb_u32(theme.label_negative)
    }
}

/// Formats an order-line size: at most two places below a thousand, the shared label form above.
///
/// Below a thousand the label form keeps five significant digits (`49.744`), one more than an
/// order line has room for beside its `[N]` tag, so the line keeps its own cut there: `50`,
/// `49.74`. From a thousand up — including a figure the two places round up to one (`999.996`) —
/// the unit is the one every other surface prints (`1 k`, `1.23 k`).
fn fmt_size_2dp(v: f64) -> String {
    if moon_core::util::fmt::round_to(v.abs(), 2).unwrap_or(v.abs()) >= 1000.0 {
        return moon_core::util::fmt::short(v, moon_core::util::fmt::Form::Label);
    }
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn fmt_amount(v: f32) -> String {
    fmt_size_2dp(v as f64)
}

fn rebuild_order_label_order(order: &mut Vec<usize>, labels: &[OrderLabel]) {
    order.clear();
    order.extend(0..labels.len());
    order.sort_by_key(|&ix| labels[ix].priority);
}

/// Marks every sell-line depth label unmeasured, for a pane with no book to measure against: the
/// market view went away with the core, or the order book was switched off.
///
/// The label's visibility follows the figure, so leaving the last measurement standing would keep
/// a number on screen describing glass that is no longer drawn or received.
pub(in crate::chartdx) fn clear_orderbook_label_notionals(labels: &mut [OrderBookLabel]) {
    for label in labels.iter_mut() {
        label.notional = None;
    }
}

/// Measures each sell line's order-book volume against the LIVE book, matching Moonbot.
///
/// Reads the whole book rather than the pane's visible slice (`orderbook_levels`): the label
/// answers how much glass sits between price and the line, which is a property of the market, and
/// the visible slice made that figure change as the user panned.
///
/// A side the book does not carry stays `None` and draws nothing. An empty view is installed the
/// moment a market opens, so measuring it would put a green `0` — "no glass to clear" — under
/// every sell line before any data arrives.
pub(super) fn refresh_orderbook_label_notionals(
    labels: &mut [OrderBookLabel],
    book: &moon_core::data::OrderBookModel,
) {
    for label in labels.iter_mut() {
        // A long's sell line clears the asks below it; a short's clears the bids above it.
        let asks = !label.short;
        label.notional = book.side_notional_toward(label.price, asks);
    }
}

/// Formats a dollar amount through [`fmt_size_2dp`], for example 1234 as "$1.23 k".
fn fmt_usd(v: f64) -> String {
    format!("${}", fmt_size_2dp(v))
}
