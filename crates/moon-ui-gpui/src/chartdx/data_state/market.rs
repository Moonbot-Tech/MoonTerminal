//! Synchronizes market history, the order book, and automatic Y scaling.

use std::time::{Duration, Instant};

use moon_core::config::{SpanAnchor as LabelAnchor, VolumeSpanKey};
use moon_core::market::{
    LiqSpanReadout, MarketFiguresReadout, PriceLineUpdate, VolumeAt, VolumeSpan, VolumeSpanReadout,
};

use super::orders::refresh_orderbook_label_notionals;
use super::*;
use crate::chartdx::types::TickStyleGpu;

mod candle_apply;
mod cursor_volumes;
mod spans;
mod window;

pub(crate) use candle_apply::{CandleApply, apply_candle_read, apply_price_line};
pub(in crate::chartdx) use spans::read_volume_sets;
use spans::{merge_readouts, resolve_span_keys, same_period_set, volume_sample_timeframe_bound};
use window::{
    ARB_READ_PERIOD_MS, HVOL_RECHECK_MS, WindowPull, apply_window_pull, book_instances_stale,
    candles_disabled, chart_history_floor_ms, hide_start_rel, price_fit_window_changed,
    retained_caption_due,
};

impl ChartDataState {
    /// Pull market rows and refresh price, book and pending live trade-time estimates.
    pub(crate) fn sync_from_market_source(
        &mut self,
        source: &MarketDataSource,
        prepared_sig: Option<u64>,
    ) {
        let volume_revision = source.volume_prepared_revision();
        let volume_changed = volume_revision != self.last_volume_prepared_rev;
        let area = Rect {
            x: 0.0,
            y: 0.0,
            w: self.w as f32,
            h: self.h as f32,
        };
        let layout = self.container.borrow().layout(area);
        let now = now_unix_ms();
        // What the recheck periods below compare: their time has to pass whatever the chart shows.
        let recheck_ms = moon_chart::paint::now_unix_ms() as i64;
        let retry_now = Instant::now();
        let res = [self.w as f32, self.h as f32];
        let mut st = self.render.borrow_mut();
        let mut container = self.container.borrow_mut();
        let mut pixels_changed = false;
        // Sell-line depth labels live in the TEXT layer, so a re-measure needs a present but not
        // the base re-bake `pixels_changed` promotes to.
        let mut text_changed = false;
        // Order-book levels, window or style: a base re-bake only where the book lives in the base.
        let mut book_changed = false;
        // Read the two per-tab uniform fields once for the whole sync: `view_gpu` is called for the
        // plot AND the order-book glass, and the cull margin has to be computed from the same
        // marker scale the shader will use, or trades disappear a frame before their glyph reaches
        // the edge. They come from `chart_graphics` rather than the theme because they are per chart
        // TAB; `set_chart_graphics` has already normalized them.
        let marker_scale = self.chart_graphics.marker_scale;
        // Likewise per-tab-only: the band's style id is clamped once, not per pane. The band's
        // remaining fields stay in the loop because they fold in per-pane statistics. The clamp
        // stays even though `set_chart_graphics` normalizes on store: this is the drawing path's
        // own idempotent clamp, which `normalize_chart_graphics` explicitly keeps — and it reads
        // BOTH fields, because the band is one switch and either field alone is a half-state.
        let sides_on = moon_chart::volume_bars::volume_band_on(
            self.chart_graphics.candle_volume_style,
            self.chart_graphics.candle_volume_sides,
        );
        let volume_style_id = moon_chart::volume_bars::clamp_volume_style(
            self.chart_graphics.candle_volume_style,
            self.chart_graphics.candle_volume_sides,
        );
        let view_style = view::ViewStyle {
            marker_scale,
            // The band is the per-trade bars' own data regrouped, so the two would draw the same
            // prints twice at the same edge; the band switches the bars off by decision, and
            // leaves the reader's opacity setting untouched for when it is off. A replay draws
            // the band or nothing: the bars were the only volume its viewer had before the band
            // learned to read the replay, and the reader asked for them to go.
            volume_alpha: if sides_on || self.trade_replay.is_some() {
                0.0
            } else {
                self.chart_graphics.trade_volume_alpha
            },
        };
        // Price-line colours and thickness. `price_line_px` is LOGICAL, and the shaders offset by
        // a HALF width either side of the centre line, so the device scale and the halving both
        // happen exactly once, here. Hoisted out of the per-pane loop below for the same reason
        // `view_style` is: all their inputs come from persisted appearance configuration or DPI,
        // so a multi-pane chart would otherwise rebuild identical structs once per pane per sync.
        let next_price_style = PriceStyleGpu {
            last: rgba3(self.theme.price_line, self.theme.price_line_alpha),
            mark: rgba3(self.theme.mark_line, self.theme.mark_line_alpha),
            m: [
                (self.theme.price_line_px * self.last_ppp * 0.5).max(0.25),
                0.0,
                0.0,
                0.0,
            ],
        };
        // The current-price level (#1497): the switch, gated once for the sync on a chart that has a
        // current price at all — a frozen replay or a historical chart shows a past market, where a
        // level labelled «current» would be a wrong picture — and its colour, the price line's.
        let price_level_on = self.chart_graphics.price_level_line && self.draws_live_market();
        let price_level_color = rgba3(self.theme.price_line, self.theme.price_line_alpha);
        // Where the level prints its price; `None` keeps the dash bare.
        let price_level_spot = self.chart_graphics.price_level_label;
        // The level is drawn over the base blit, so its change needs a present but never the base
        // re-bake `pixels_changed` promotes to.
        let mut overlay_changed = false;
        // `shape` is per PANE — whether its clusters are drawn — and is set beside them below.
        let next_tick_style = TickStyleGpu {
            buy: rgb4(self.theme.tick_buy),
            sell: rgb4(self.theme.tick_sell),
            liq: rgb4(self.theme.tick_liq),
            shape: [0.0; 4],
        };
        #[cfg(windows)]
        {
            let next_bg_color = rgb4(self.theme.bg);
            if st.window_bg_color != next_bg_color {
                st.window_bg_color = next_bg_color;
                pixels_changed = true;
            }
        }
        let was_active: Vec<bool> = st.panes.iter().map(|pane| pane.active).collect();
        if st.panes.len() != container.pane_count() {
            pixels_changed = true;
        }
        st.panes
            .resize_with(container.pane_count(), PaneRender::new);
        for pr in &mut st.panes {
            pr.active = false;
        }
        for (idx, rect) in &layout {
            // Read the pin rule before the &mut borrow below: `is_pinnable` takes &self and cannot be
            // called while `pane_mut`'s borrow is live.
            let pinnable = container.is_pinnable(*idx);
            let Some(pane) = container.pane_mut(*idx) else {
                continue;
            };
            let pr = &mut st.panes[*idx];
            if !was_active.get(*idx).copied().unwrap_or(false) {
                pixels_changed = true;
                pr.gpu_prepare_dirty = true;
            }
            if !pr.is_of(pane) {
                *pr = PaneRender::of(pane);
                pixels_changed = true;
            }
            let next_pane_bounds = [
                self.origin.0 + rect.x,
                self.origin.1 + rect.y,
                rect.w.max(1.0),
                rect.h.max(1.0),
            ];
            if pr.pane_bounds != next_pane_bounds {
                pr.pane_bounds = next_pane_bounds;
                pixels_changed = true;
            }
            let device_gen = pr.layers.device_gen();
            let device_lost = pr.last_device_gen != device_gen;
            if device_lost {
                pr.last_book_rev = u64::MAX;
                pr.last_order_lines_rev = u64::MAX;
                pr.gpu_prepare_dirty = true;
                pixels_changed = true;
            }
            let areas = pane_layout(
                *rect,
                crate::chartdx::BookLayout {
                    only: self.orderbook_only,
                    enabled: self.orderbook_enabled,
                    width_px: self.order_book_width_px,
                },
                self.time_axis_visible,
                self.price_axis_pos,
                self.hvol_zone_spec(),
                self.last_ppp,
                pane.price_axis_width,
            );
            let (chart_area, glass_area, hvol_area) = (areas.plot, areas.glass, areas.hvol);
            let plot_h = chart_area.h;
            pane.view
                .apply_opening_window(moon_chart::view::remembered_zoom_window());
            pane.view
                .ensure_default_window(chart_area.w, self.present_rate_hz, self.default_x_ppm);
            // A framing request asked for outside a prepared frame lands HERE, at the first width
            // that is real, and lands again whenever that width changes. `chart_area.w` is the same
            // value `ensure_default_window` above and `visible_x` below are given, so the applied
            // scale and the window read back cannot disagree. The view rejects the one-pixel width
            // this layout reports before the first present, and the order-book-only case the
            // comment below describes, on its own minimum-width guard.
            if pane.view.apply_frame_request(chart_area.w) {
                pixels_changed = true;
            }
            // The live edge runs on the core's trade clock, not the local one: a lagging PC clock would
            // otherwise leave the newest ticks past the edge and under the order book at deep zoom.
            let newest_trade = source
                .latest_trade_ms(pane.core, &pane.market)
                .map(|ms| ms as f64);
            pane.view
                .set_live_offset_ms(pr.live_clock.observe(newest_trade, now));
            // Prepare is the only place that knows the anchor, the scale AND the width at once, so
            // the future ceiling is re-applied here rather than in each mutator that can break it.
            // Not while the pane shows only its order book: `chart_w` is floored at 1 px there, and
            // a ceiling computed from a one-pixel window would drag a view framed ahead of now onto
            // the live edge and lose the framed interval on a mode toggle.
            if !pr.orderbook_only {
                pane.view.clamp_future_anchor(now, chart_area.w);
            }
            pane.view.follow_edge(pane.view.live_edge_ms(now), now);
            let (view_time0, window_ms) = pane.view.visible_x(chart_area.w);
            let cam_px = ((pane.view.right_time_ms - pane.view.epoch_ms)
                * pane.view.px_per_ms.max(1e-9) as f64)
                .round() as i64;
            let marker_margin =
                view::cross_cull_margin_physical_px(&pane.view, self.last_ppp, marker_scale)
                    / pane.view.px_per_ms.max(moon_chart::view::MIN_PX_PER_MS);
            let history_prefetch = (window_ms * 0.20).max(marker_margin);
            // The LEFT edge gets a floor; the right edge and the prefetch itself do not. Widening
            // the prefetch would also widen `pan_budget_px` below, which is a different decision
            // about when to reset; the right edge keeps its existing normal prefetch.
            let history_from =
                view_time0 - history_prefetch.max(chart_history_floor_ms(self.candle_view));
            let history_to = view_time0 + window_ms + history_prefetch;
            let price_window = (view_time0, view_time0 + window_ms);
            let price_scan_key = (view_time0, window_ms, pane.view.px_per_ms);
            // Subpixel follow motion cannot justify another full retained-history scan.
            // Width and zoom remain independent invalidators, even with a fixed right anchor.
            let price_window_changed =
                price_fit_window_changed(pr.price_scan_window, price_scan_key);
            let source_revs = source.market_revisions(pane.core, &pane.market);
            // The corner caption's ticker, resolved HERE rather than while drawing: the draw runs
            // per frame and this takes the source lock and a snapshot.
            //
            // The retry key mixes ONLY provider, generation and meta — deliberately not
            // `combined_signature()`, which also folds `history` and `book`. Those bump on every
            // trade and every book tick, so keying on them would re-resolve the label on every
            // sync of a live market: the source lock and a snapshot clone back in the hot loop,
            // which is what moving this out of the draw was for. `meta` alone is not enough
            // either: its counters are per provider and `set_provider_map` drops them wholesale,
            // so a provider election could hand back the number the pane already cached.
            let catalog_key = source_revs.map(|revs| {
                let mut key = mix_sig(0xcbf29ce4_84222325u64, revs.provider);
                key = mix_sig(key, revs.generation);
                mix_sig(key, revs.meta)
            });
            if !pr.ticker_resolved || catalog_key.is_some_and(|key| pr.ticker_catalog_key != key) {
                // No provider yet: read what the NAME supports so the caption is never blank, and
                // stay unresolved so the catalog still gets its turn.
                // The quote currency comes out of the SAME label: resolving it separately would
                // take the source lock a second time for a value already in hand.
                let label = match catalog_key {
                    Some(key) => {
                        pr.ticker_catalog_key = key;
                        pr.ticker_resolved = true;
                        source.market_label(pane.core, &pane.market)
                    }
                    None => MarketLabel::from_name(&pane.market, Exchange::Unknown),
                };
                let ticker = label.pair();
                if pr.quote != label.quote {
                    pr.quote = label.quote.clone();
                }
                // The core's own name for the coin, from the same label: the favourites list is
                // matched against it, and resolving it separately would take the source lock twice
                // for a value already in hand.
                if pr.coin != label.coin {
                    pr.coin = label.coin.clone();
                }
                if pr.ticker != ticker {
                    pr.ticker = ticker;
                    // The caption is part of the frame, so a corrected ticker has to reach one:
                    // without this it waits for an unrelated repaint, which on a quiet market can
                    // be a long time.
                    pixels_changed = true;
                }
            }
            let source_generation = source_revs.map(|revs| revs.generation).unwrap_or(0);
            let source_generation_changed = source_generation != pr.source_generation;
            // The core's chart archive was merged, prepending history OLDER than every cursor this
            // pane holds. A wake is not enough: an incremental drain starts at the cursor and can
            // never reach behind it, so this forces a full window re-read exactly once per archive.
            let source_archive = source_revs.map(|revs| revs.archive).unwrap_or(0);
            let source_archive_changed = source_archive != pr.source_archive;
            let replay_retry_due = self.trade_replay.is_some()
                && replay_price_retry_due(pr.replay_prices_retry_at, retry_now);
            if self.trade_replay.is_none() {
                pr.replay_prices_retry_at = None;
            }
            let mut history_source_sig =
                history_signature(source_revs, self.trade_replay.is_some());
            if self.trade_replay.is_none() {
                history_source_sig =
                    mix_sig(history_source_sig, pr.history_cursor.cache_completions());
                // The venue top-up lands and re-asks without moving any core revision; this term
                // gets the read that picks it up on a quiet market too.
                history_source_sig =
                    mix_sig(history_source_sig, pr.history_cursor.venue_fill_wake(now));
            }
            if self.trade_replay.is_none() && self.candle_view.tf_ms() > 60_000 {
                history_source_sig = mix_sig(history_source_sig, (now / 60_000.0) as u64);
            }
            let history_source_changed = history_source_sig != pr.source_history_sig;
            // Changing the Liquidations toggle reuploads combo to add or remove liquidation crosses.
            let liq_toggle_changed = pr.liquidations_enabled != self.chart_graphics.liquidations;
            pr.liquidations_enabled = self.chart_graphics.liquidations;
            // Each price line follows its own switch, and a flip has to reach the upload branch
            // below, which only a history read does: the two used to ride in `CandleViewCfg` and
            // force the reset through `candle_cfg_changed`; from `ChartGraphicsCfg` they force it
            // here, the way the liquidations switch beside them does.
            let price_lines = (
                self.chart_graphics.last_price_line,
                self.chart_graphics.mark_price_line,
            );
            // A new epoch invalidates the mirrored lines' relative times: re-read them whole, the
            // same way a toggle does — once per change, so a market without price rows does not
            // force a reset every frame. An unknown epoch forces only when a mirror holds points.
            let price_epoch_moved = if pr.price_line_epoch.is_finite() {
                pr.price_line_epoch != pane.view.epoch_ms
            } else {
                !(pr.last_line_rows.is_empty() && pr.mark_line_rows.is_empty())
            };
            if price_epoch_moved {
                pr.price_line_epoch = pane.view.epoch_ms;
            }
            let price_lines_toggle_changed =
                pr.applied_price_lines != price_lines || price_epoch_moved;
            pr.applied_price_lines = price_lines;
            // Candle/trade-zone configuration changes, including timeframe or K, require a
            // history reset. Moving the current bucket does too for a numeric zone, because the
            // last-K window has advanced and old crosses must be removed. The bucket advances
            // only once per timeframe, measured in minutes, so resets are infrequent. Max does
            // not slide with the clock: its left edge is the oldest retained trade, and the
            // read recopies only when that trade leaves its bucket. Resetting on the clock
            // would rebuild the series every timeframe even while the retained edge held still.
            let candle_cfg = self.candle_view;
            let candle_tf_ms = candle_cfg.tf_ms();
            // Only the fields the read actually consumes may buy a reset; the popup's style
            // checkboxes and the MoonShot corridor must not. See `CandleViewCfg::history_inputs`,
            // which owns that policy next to the struct it governs. The pane stores the already
            // neutralized value, so the comparison costs nothing extra per sync.
            let candle_history_inputs = candle_cfg.history_inputs();
            let candle_cfg_changed = pr.applied_candle_cfg != candle_history_inputs;
            pr.applied_candle_cfg = candle_history_inputs;
            // Mode None is a pure tick chart: do not build or draw candles, and do not restrict
            // crosses to a trade zone. Passing params=None below keeps trades across the full window.
            let candles_off = candles_disabled()
                || candle_cfg.mode == moon_core::market::candles::CANDLE_MODE_OFF;
            let now_zone_bucket = (now / candle_tf_ms as f64).floor() as i64;
            let zone_bucket_changed = !candles_off
                && candle_cfg.trade_candles > 0
                && !moon_core::market::candles::is_candle_zone_max(candle_cfg.trade_candles)
                && pr.last_zone_bucket != now_zone_bucket;
            pr.last_zone_bucket = now_zone_bucket;
            if device_lost {
                // A new device has an empty candle layer, invalidating the delivered revision.
                pr.last_candle_rev = u64::MAX;
                pr.candle_rows.clear();
                pr.volume_samples.clear();
                pr.volume_samples_max_tf = 0.0;
                pr.candle_rows_epoch = f64::NAN;
                pr.candle_resync = false;
            }
            // A pane panned off the live edge needs its coverage re-established, and only a reset
            // does it. Two invariants ride on it, and neither survives dropping it. (A third used
            // to: the read parked its follow-up cursor at now, leaving the ring with a hole between
            // the window's right edge and now. The read now parks the cursor at that edge, so the
            // drain fills the stretch itself — `history.rs`, the reset arm.)
            //   * the candle series no longer re-clips to the current window on a pan reset: it is
            //     anchored on its own floor one span left of the window, so its left edge cannot
            //     move RIGHT of `resident_left_rel` between resets.
            //   * a pane parked in the past keeps appending live trades into a fixed-capacity ring,
            //     evicting the historical crosses it is displaying.
            // What it does NOT need is a reset per camera pixel, which is what a drag used to cost:
            // ~100 a second, each re-copying the window, rebuilding the series, re-draining both
            // price lines and re-uploading the whole combo ring. Every read already fetches
            // `history_prefetch` beyond both edges, so the pane stays covered until the camera has
            // panned further than that slack — which is exactly the condition below, in the units
            // the invariant is written in. `history_from` cannot express it: as an f32 offset from
            // the process epoch its ULP reaches ~8 ms within a day, so a one-pixel pan need not
            // change the value at all. `cam_px` is exact, and it also folds in zoom, which moves
            // the camera without moving time.
            // Spend the prefetch, but not the marker margin inside it: a cross whose glyph straddles
            // the visible edge has to stay in the buffer, so the budget stops one margin short. A
            // pane too narrow for any slack (an order-book-only pane floors `chart_w` at 1 px) gets
            // a zero budget and the old per-pixel behaviour, which is the correct degradation.
            let panned_off_edge = !pane.view.is_live(now) && price_window_changed;
            let pan_budget_px = (history_prefetch - marker_margin).max(0.0) as f64
                * pane.view.px_per_ms.max(1e-9) as f64;
            let pan_reset_due = panned_off_edge
                && (cam_px.saturating_sub(pr.pan_reset_cam_px).unsigned_abs() as f64)
                    >= pan_budget_px;
            let force_history_reset = device_lost
                || source_generation_changed
                || source_archive_changed
                || liq_toggle_changed
                || price_lines_toggle_changed
                || candle_cfg_changed
                || zone_bucket_changed
                || pr.resident_left_rel.is_nan()
                // Coverage runs out when the VISIBLE left edge leaves the fetched range, not when
                // the requested one moves at all. `resident_left_rel` is stamped to `history_from`,
                // which already carries a whole prefetch, so comparing `history_from` against it —
                // as this did — fired on every single pixel of a pan into the past and left that
                // drag direction paying the full per-pixel reset. The margin keeps the glyph
                // overhang, exactly as in the pan budget above.
                || view_time0 - marker_margin < pr.resident_left_rel
                || pan_reset_due;
            // Drawn zone edge for the once-a-second geometry log. The shader edge is
            // computed again after this sync's read, because Max can upload a wider cross
            // buffer than the oldest trade we knew at the start of the frame. Numeric K is
            // the opening of bucket N-K+1; K=0 is infinity, which suppresses crosses. Max
            // is the open of the bucket holding the oldest resident trade, or infinity when
            // nothing is retained. The READ bound stays separate: using the drawn edge as
            // the read bound would freeze the window on last frame's oldest trade.
            let epoch_ms = pane.view.epoch_ms;
            let trades_zone_rel = moon_core::market::candles::trade_zone_start_rel(
                candle_cfg.trade_candles,
                now,
                candle_tf_ms,
                epoch_ms,
                pr.combo_left_rel,
            );
            let trades_read_from = moon_core::market::candles::trades_read_from_rel(
                candle_cfg.trade_candles,
                now,
                candle_tf_ms,
                epoch_ms,
            );
            // The hide-candles zone makes the last N buckets trade-only. This shader boundary does
            // not alter data and moves once per bucket; the style update below picks it up on the
            // next synchronization.
            let hide_start_rel = hide_start_rel(
                candle_cfg.hide_candles,
                now,
                candle_tf_ms,
                pane.view.epoch_ms,
                pr.combo_left_rel,
            );
            // Diagnose X geometry for gaps between the plot and order book after zooming out. Once
            // per second per panel, log the window, anchor, and latest data to distinguish a camera
            // whose right edge drifted from now from data whose ticks or candles legitimately end earlier.
            if chart_market_diag_enabled()
                && chart_market_diag_due(format!("xgeom:{}:{}:{}", pane.core, pane.market, idx))
            {
                let epoch = pane.view.epoch_ms;
                let last_tick_rel = pr
                    .history_buffers
                    .ticks
                    .last()
                    .map(|t| t.time_ms - epoch)
                    .unwrap_or(f64::NAN);
                let last_candle_rel = pr
                    .history_buffers
                    .candles
                    .last()
                    .map(|c| c.t_open_ms - epoch)
                    .unwrap_or(f64::NAN);
                chart_market_diag(format!(
                    "xgeom pane={} market={} now_rel={:.0} right_rel={:.0} follow={} \
                     ppm={:.6} window_ms={:.0} view_time0={:.0} chart_w={:.0} \
                     right_edge_rel={:.0} now_frac={:.2} last_tick_rel={:.0} \
                     last_candle_rel={:.0} zone_rel={:.0} hide_rel={:.0}",
                    idx,
                    pane.market,
                    now - epoch,
                    pane.view.right_time_ms - epoch,
                    pane.view.follow,
                    pane.view.px_per_ms,
                    window_ms,
                    view_time0,
                    chart_area.w,
                    view_time0 as f64 + window_ms as f64,
                    ((now - epoch) - view_time0 as f64) / window_ms.max(1.0) as f64,
                    last_tick_rel,
                    last_candle_rel,
                    trades_zone_rel,
                    hide_start_rel,
                ));
            }
            let candle_params = moon_core::market::CandleReadParams {
                tf_ms: candle_tf_ms,
                trades_from_rel_ms: trades_read_from,
                // The hard trade limit was removed at the user's request; ring capacity is the actual bound.
                // Keep the field in the read protocol for future use.
                trades_limit: usize::MAX,
                shipped_revision: pr.last_candle_rev,
                series_reset: source_generation_changed
                    || source_archive_changed
                    || candle_cfg_changed
                    || pr.resident_left_rel.is_nan(),
            };
            if candles_off && pr.last_candle_rev != u64::MAX {
                pr.figure_snap.clear_candles();
                pr.layers.set_candles(&[]);
                pr.clear_path();
                pr.last_candle_rev = u64::MAX;
                pr.candle_rows.clear();
                pr.volume_samples.clear();
                pr.volume_samples_max_tf = 0.0;
                pr.candle_rows_epoch = f64::NAN;
                pr.candle_resync = false;
                pr.gpu_prepare_dirty = true;
                pixels_changed = true;
            }
            // Trades switched off: reads stop feeding the open candle's path, so what the pane
            // still holds of it goes here.
            if candle_cfg_changed && candle_cfg.trade_candles == 0 {
                pr.clear_path();
                pr.gpu_prepare_dirty = true;
                pixels_changed = true;
            }
            let candle_params_opt = (!candles_off).then_some(&candle_params);
            let scan_price = force_history_reset
                || price_window_changed
                || (!pane.view.is_live(now) && history_source_changed);
            let price_scan = scan_price.then_some(price_window);
            // Automatic Y refits on every camera pixel, so a panning pane reads even when the pan
            // budget has not run out: the price scan keeps its own windowed buffer and follows
            // `scan_price` alone, independently of `force_reset`. Reading without resetting is what
            // makes the budget affordable — those pixels still get a fitted Y and an incremental
            // drain, they just do not re-upload the world.
            let read_history = history_source_changed
                || force_history_reset
                || price_window_changed
                || pr.candle_resync
                || replay_retry_due;
            let mut history = if read_history {
                let read_timer = crate::diag::timer();
                // Replay candles and prints stay frozen. Price lines come from retained archive
                // history, clipped to that replay; late archive answers trigger this read again.
                let history = match self.trade_replay.as_ref() {
                    Some(series) => {
                        let mut read = pr.replay_ticks.read(
                            series,
                            pane.view.epoch_ms,
                            (history_from, history_to),
                            price_scan,
                            candle_params_opt,
                            &mut pr.history_buffers,
                        );
                        let price_window = (
                            series
                                .window
                                .from_ms
                                .max((epoch_ms + f64::from(history_from)).round() as i64),
                            series
                                .window
                                .to_ms
                                .min((epoch_ms + f64::from(history_to)).round() as i64),
                        );
                        let price_read = source.read_replay_price_lines(
                            pane.core,
                            &pane.market,
                            price_window,
                            &mut pr.history_buffers,
                            &mut pr.history_cursor,
                        );
                        read.price_line_capacity = price_read.map_or(1, |read| read.capacity);
                        // The rings start empty on every run; the price file is what gives a
                        // trade older than this run its lines.
                        if let Some(stored) = self.stored_prices.as_deref() {
                            read.price_line_capacity = read.price_line_capacity.max(
                                moon_core::market::overlay_stored_price_lines(
                                    price_window,
                                    stored,
                                    &mut pr.history_buffers,
                                ),
                            );
                        }
                        pr.replay_prices_retry_at = next_replay_price_retry(price_read, retry_now);
                        Some(read)
                    }
                    None => source.read_chart_history_into(
                        pane.core,
                        &pane.market,
                        pane.view.epoch_ms,
                        history_from,
                        history_to,
                        force_history_reset,
                        price_scan,
                        candle_params_opt,
                        &mut pr.history_cursor,
                        &mut pr.history_buffers,
                    ),
                };
                crate::diag::record_us(&crate::diag::CHART_HISTORY_READ_US, read_timer);
                if force_history_reset && let Some(started) = read_timer {
                    crate::diag::bump_by(
                        &crate::diag::CHART_HISTORY_RESET_MS,
                        started.elapsed().as_millis().max(1) as u64,
                    );
                }
                history
            } else {
                None
            };
            if read_history {
                pr.source_history_sig = history_source_sig;
                pr.source_generation = source_generation;
                // Live reads consume an archive edge only after reading. Replay reads can
                // still lack provider readers; their independent deadline keeps them pending.
                if history.is_some() {
                    pr.source_archive = source_archive;
                }
            }
            let capacity_changed = history.as_ref().is_some_and(|h| {
                (h.combo_capacity > 0 && h.combo_capacity != pr.combo_cross_capacity)
                    || (h.price_line_capacity > 0
                        && h.price_line_capacity != pr.combo_price_line_capacity)
            });
            // A replay always answers `combo_reset`, so this capacity re-read is unreachable for
            // one; the arm is written anyway rather than left to `source`, because a future change
            // to that guard must not silently send a replay pane back to the live source.
            if capacity_changed && history.as_ref().is_some_and(|h| !h.combo_reset) {
                let read_timer = crate::diag::timer();
                history = match self.trade_replay.as_ref() {
                    Some(series) => Some(pr.replay_ticks.read(
                        series,
                        pane.view.epoch_ms,
                        (history_from, history_to),
                        price_scan,
                        candle_params_opt,
                        &mut pr.history_buffers,
                    )),
                    None => source.read_chart_history_into(
                        pane.core,
                        &pane.market,
                        pane.view.epoch_ms,
                        history_from,
                        history_to,
                        true,
                        price_scan,
                        candle_params_opt,
                        &mut pr.history_cursor,
                        &mut pr.history_buffers,
                    ),
                };
                crate::diag::record_us(&crate::diag::CHART_HISTORY_READ_US, read_timer);
                if let Some(started) = read_timer {
                    crate::diag::bump_by(
                        &crate::diag::CHART_HISTORY_RESET_MS,
                        started.elapsed().as_millis().max(1) as u64,
                    );
                }
            }
            // The sides band's samples, on the history's own cadence: re-read when the retained
            // history MOVED (a trade batch) or the fetched range was reset, when the interval or
            // the sampling step moved — a zoom under `Auto` or a popup pick changes the sums
            // without any new data — and when the visible window leaves the range last read (a
            // pan, or the follow camera consuming the prefetch). NOT on every read: in follow
            // mode the price-fit read runs on
            // every camera pixel, and keying on it re-shipped the whole series and re-baked the
            // base texture sixty times a second on a chart that sat still (measured on the bench:
            // `side_volume_upload_len` 134 k/s, `base_bake` 59/s). A replay pane answers from its
            // own prints and bars (`TradeReplaySeries::side_volume_into`). Off, the resident
            // series is dropped once and the layer emptied, so the next switch-on starts from
            // nothing rather than a stale window.
            // The rolling interval follows the VISIBLE span (Moonbot's Auto table) and the
            // sampling step follows the pixel, so either moving is a re-read: a coarser interval
            // sums more, a coarser step draws fewer samples.
            let logical_px_per_ms = pane.view.px_per_ms / self.last_ppp.max(1e-6);
            let (side_tf_ms, side_step_ms) = if sides_on {
                let step = moon_chart::side_volume::sample_step_ms(logical_px_per_ms);
                // Never narrower than the step — the series widens it the same way so no print
                // falls between two samples — and this is the interval the readout names.
                let tf = moon_chart::side_volume::effective_tf_ms(
                    self.chart_graphics.candle_volume_tf_s,
                    f64::from(window_ms),
                )
                .max(step);
                (tf, step)
            } else {
                (0, 0)
            };
            let side_key_moved = pr.side_tf_ms != side_tf_ms || pr.side_step_ms != side_step_ms;
            let side_data_moved = volume_changed
                || history.is_some() && (history_source_changed || force_history_reset);
            // The band's own range: the VISIBLE window plus the same prefetch the history read
            // carries — not `history_from`, whose candle floor reaches days back and would sample
            // a two-day series at one step per pixel for a chart showing an hour (measured: 35 k
            // samples a read). The range is remembered, and the visible window leaving it — a pan,
            // or the follow camera consuming the prefetch — is a re-read of its own.
            let side_window = (
                (pane.view.epoch_ms + f64::from(view_time0 - history_prefetch)).floor() as i64,
                (pane.view.epoch_ms + f64::from(view_time0 + window_ms + history_prefetch)).ceil()
                    as i64,
            );
            let visible_abs = (
                (pane.view.epoch_ms + f64::from(view_time0)).floor() as i64,
                (pane.view.epoch_ms + f64::from(view_time0 + window_ms)).ceil() as i64,
            );
            let side_range_moved =
                sides_on && (visible_abs.0 < pr.side_range.0 || visible_abs.1 > pr.side_range.1);
            if sides_on && (side_data_moved || side_key_moved || side_range_moved) {
                let window = side_window;
                // Read into the spare buffer and ship only what DIFFERS from the resident
                // series: the retained history moves on every trade batch, but a batch that
                // touched no bucket in this window — or the bench's synthetic feed, whose ticks
                // never reach the split at all — must not re-upload the series and re-bake the
                // base texture (measured before this compare: 140 k buckets/s on the bench).
                let mut fresh = std::mem::take(&mut pr.side_scratch);
                let side_timer = crate::diag::timer();
                // A frozen replay answers from its own prints and bars, exactly as the history
                // read above does; the live arm is untouched.
                let read = match self.trade_replay.as_ref() {
                    Some(series) => {
                        series.side_volume_into(side_tf_ms, side_step_ms, window, &mut fresh);
                        true
                    }
                    None => source
                        .side_volume_buckets(
                            pane.core,
                            &pane.market,
                            side_tf_ms,
                            side_step_ms,
                            window,
                            &mut fresh,
                        )
                        .inspect(|&ready| {
                            if !ready {
                                // A cold/archive seed completes independently of feed revisions.
                                // Keep asking until the whole band is ready, even on a quiet core.
                                pr.side_range = (i64::MAX, i64::MIN);
                            }
                        })
                        .unwrap_or(false),
                };
                if read {
                    let moved = side_key_moved || fresh != pr.side_samples;
                    pr.side_tf_ms = side_tf_ms;
                    pr.side_step_ms = side_step_ms;
                    pr.side_range = window;
                    if moved {
                        std::mem::swap(&mut pr.side_samples, &mut fresh);
                        // Only the tail the upload keeps stays resident, so the band's scale and
                        // the cursor readout describe exactly the buckets on screen.
                        let excess = pr
                            .side_samples
                            .len()
                            .saturating_sub(crate::chartdx::types::SIDE_VOLUME_CAPACITY);
                        if excess > 0 {
                            pr.side_samples.drain(..excess);
                        }
                        fill_side_volume_upload(
                            &pr.side_samples,
                            pane.view.epoch_ms,
                            &mut pr.side_upload,
                        );
                        crate::diag::bump_by(
                            &crate::diag::CHART_SIDE_VOLUME_UPLOAD_LEN,
                            pr.side_upload.len() as u64,
                        );
                        pr.layers
                            .set_side_volume(std::mem::take(&mut pr.side_upload));
                        pr.gpu_prepare_dirty = true;
                        pixels_changed = true;
                    }
                }
                pr.side_scratch = fresh;
                crate::diag::record_us(&crate::diag::CHART_SIDE_VOLUME_READ_US, side_timer);
            } else if !sides_on && pr.side_tf_ms != 0 {
                // Off: the resident buckets describe a window this pane no longer draws. Cleared
                // once; the width mark at zero is also what makes the switch-on re-read them.
                pr.side_tf_ms = 0;
                pr.side_step_ms = 0;
                pr.side_range = (i64::MAX, i64::MIN);
                pr.side_samples.clear();
                pr.layers.set_side_volume(Vec::new());
                pr.gpu_prepare_dirty = true;
                pixels_changed = true;
            }
            let last_price = if let Some(history) = history {
                let ticks = if self.trade_replay.is_some() {
                    pr.replay_ticks.ticks()
                } else {
                    &pr.history_buffers.ticks
                };
                if scan_price {
                    pr.cached_tick_price = history.tick_price_range;
                    pr.price_scan_window = Some(price_scan_key);
                }
                let last_price = history.last_price;
                if capacity_changed || history.combo_reset {
                    pr.combo_cross_capacity = history.combo_capacity;
                    let lines_cap_changed =
                        pr.combo_price_line_capacity != history.price_line_capacity;
                    pr.combo_price_line_capacity = history.price_line_capacity;
                    pr.layers
                        .set_combo_capacity(history.combo_capacity, history.price_line_capacity);
                    // A new line capacity empties the DX11 rings; hand them the mirrors again.
                    if lines_cap_changed {
                        pr.layers
                            .set_price_lines(&pr.last_line_rows, &pr.mark_line_rows);
                    }
                }
                if history.combo_reset {
                    crate::diag::bump_by(
                        &crate::diag::CHART_HISTORY_RESET_ROWS,
                        (ticks.len()
                            + pr.history_buffers.last_points.len()
                            + pr.history_buffers.mark_points.len()) as u64,
                    );
                    fill_cross_upload(ticks, pane.view.epoch_ms, &mut pr.cross_upload);
                    crate::diag::bump_by(
                        &crate::diag::CHART_COMBO_UPLOAD_LEN,
                        pr.cross_upload.len() as u64,
                    );
                    pr.layers.reset_combo(std::mem::take(&mut pr.cross_upload));
                    pr.cluster_generation = pr.cluster_generation.wrapping_add(1);
                    pr.cluster_dirty = true;
                    // A full range read covers the requested left edge even when the first
                    // real trade is newer than that edge. Using the first tick as the resident
                    // left boundary makes a fresh live chart reset every frame while the
                    // 60s window extends into empty pre-connect history.
                    pr.resident_left_rel = history_from;
                    // Where the trade crosses ACTUALLY begin, as opposed to where the read asked
                    // them to. A freshly connected market has no trade history at all until the
                    // core streams some, and the hide-candles zone below refuses to blank a bucket
                    // that has no crosses to replace it. Re-stamped on every full range read; an
                    // incremental drain returns just the live edge, so it only fills a NaN (below).
                    pr.combo_left_rel = history.combo_left_rel_ms.unwrap_or(f32::NAN);
                    // Restart the pan budget from the reset that ACTUALLY happened, whatever raised
                    // it. Stamping back where the decision was made would also credit a frame whose
                    // read returned nothing, and would miss the capacity-driven re-read that resets
                    // without the pane having asked for it.
                    pr.pan_reset_cam_px = cam_px;
                    pr.gpu_prepare_dirty = true;
                    pixels_changed = true;
                } else if !ticks.is_empty() {
                    fill_cross_upload(ticks, pane.view.epoch_ms, &mut pr.cross_upload);
                    crate::diag::bump_by(
                        &crate::diag::CHART_COMBO_UPLOAD_LEN,
                        pr.cross_upload.len() as u64,
                    );
                    let damage = pr.layers.combo_append_touches_cached_span(&pr.cross_upload);
                    pr.layers.append_combo(&pr.cross_upload);
                    pr.cluster_dirty = true;
                    // The first crosses this pane ever received may arrive through the live drain
                    // rather than a full read: a chart opened on a market whose ring the core has
                    // not streamed yet resets on nothing, and only later batches carry rows. The
                    // hide-candles zone below keys on this value and stays disabled while it is
                    // NaN — with filled candles that paints candle bodies over crosses of the same
                    // colour, and nothing re-stamps it until the next reset. Close the NaN from
                    // the drain; a later reset re-stamps it anyway.
                    if pr.combo_left_rel.is_nan()
                        && let Some(left) = history.combo_left_rel_ms
                    {
                        pr.combo_left_rel = left;
                    }
                    pr.gpu_prepare_dirty = true;
                    pixels_changed |= damage;
                }
                // Append liquidation-trade crosses with side=2 to the same combo ring. Ring order
                // does not affect placement because the shader uses time_rel. On combo_reset the
                // source supplies the full visible range; otherwise it supplies only the new live
                // edge. The per-panel toggle suppresses appends, and changing it forces the reset
                // above to remove existing liquidation crosses.
                if pr.liquidations_enabled && !pr.history_buffers.liquidations.is_empty() {
                    fill_liq_upload(
                        &pr.history_buffers.liquidations,
                        pane.view.epoch_ms,
                        &mut pr.liq_upload,
                    );
                    let damage = pr.layers.combo_append_touches_cached_span(&pr.liq_upload);
                    pr.layers.append_combo(&pr.liq_upload);
                    pr.gpu_prepare_dirty = true;
                    pixels_changed |= damage;
                }
                // A live trade batch usually changes only the last candle, so the source ships
                // just the changed tail and `candle_rows` is patched in place; a rebuild ships the
                // whole list. `candle_upload_len` counts the rows actually shipped.
                if history.candles_changed {
                    let upload_timer = crate::diag::timer();
                    crate::diag::bump_by(
                        &crate::diag::CHART_CANDLE_UPLOAD_LEN,
                        pr.history_buffers.candles.len() as u64,
                    );
                    // The bottom band's samples ride along, in QUOTE-currency turnover, so its
                    // bars and labels are monetary amounts in this market.
                    let applied = apply_candle_read(
                        &mut pr.candle_rows,
                        &mut pr.volume_samples,
                        &mut pr.candle_rows_epoch,
                        history.candles_patch_from,
                        &pr.history_buffers.candles,
                        &pr.history_buffers.candle_tf_ms,
                        pane.view.epoch_ms,
                        candle_tf_ms as f64,
                    );
                    match applied {
                        CandleApply::Full => {
                            pr.figure_snap.set_candles(&pr.candle_rows);
                            pr.layers.set_candles(&pr.candle_rows);
                            // Which of these very candles are the ring's alone: shipped with the
                            // full emit, so the mark and the candles share one series revision.
                            pr.range_only_opens
                                .clone_from(&pr.history_buffers.range_only_opens);
                            pr.deep_history = history.deep_present;
                        }
                        CandleApply::Patch(from) => {
                            pr.figure_snap.patch_candles(from, &pr.candle_rows);
                            pr.layers.patch_candles(from, &pr.candle_rows);
                        }
                        CandleApply::Rejected => {}
                    }
                    if matches!(applied, CandleApply::Rejected) {
                        pr.last_candle_rev = u64::MAX;
                        pr.candle_resync = true;
                    } else {
                        // The bound only widens the sorted lookup. A patch keeps a removed
                        // maximum until the next full replacement, which cannot drop a pixel.
                        pr.volume_samples_max_tf = volume_sample_timeframe_bound(
                            &pr.volume_samples,
                            &applied,
                            pr.volume_samples_max_tf,
                        );
                        crate::diag::record_us(&crate::diag::CHART_CANDLE_UPLOAD_US, upload_timer);
                        pr.last_candle_rev = history.candles_revision;
                        pr.candle_resync = false;
                        pr.gpu_prepare_dirty = true;
                        pixels_changed = true;
                    }
                }
                // A cache reply or full combo read composes the open candle's finer prefix and
                // mini-candles. Ordinary live reads append only newly folded mini-candles.
                // Minis waiting under crosses the pane still holds settle here too, as those
                // crosses leave the ring on a read that brings no new mini.
                if !candles_off
                    && (history.path_update != PriceLineUpdate::None
                        || history.path_prefix_changed
                        || pr.path_placed < pr.path_minis.len())
                {
                    let epoch = pane.view.epoch_ms;
                    let hide_rel = moon_core::market::candles::hide_zone_start_rel(
                        candle_cfg.hide_candles,
                        now,
                        candle_tf_ms,
                        epoch,
                        pr.combo_left_rel,
                    );
                    let open_ms = moon_core::market::candles::bucket_open_ms(now, candle_tf_ms);
                    let path_start_ms = open_ms.min(epoch + f64::from(hide_rel));
                    if history.path_prefix_changed {
                        pr.path_prefix.clone_from(&pr.history_buffers.path_prefix);
                    }
                    if history.path_update == PriceLineUpdate::Replace {
                        pr.path_minis.clear();
                    }
                    // Every copied mini is kept: one reaching under a cross waits below instead of
                    // being dropped for good.
                    if history.path_update != PriceLineUpdate::None {
                        pr.path_minis
                            .extend_from_slice(&pr.history_buffers.path_minis);
                    }
                    let replace = history.path_update == PriceLineUpdate::Replace
                        || history.path_prefix_changed;
                    // The path ends where the pane's OWN trade crosses begin, not where the client
                    // ring does: the pane's ring also has room for the liquidations, so it can hold
                    // trades the client has already folded into minis, and a mini placed there
                    // would lie over them. With no trade cross held, a full read paths up to now
                    // and an append places everything it has.
                    let dots_left_ms = pr
                        .layers
                        .oldest_trade_rel()
                        .map(|rel| epoch + f64::from(rel))
                        .unwrap_or(if replace { now } else { f64::INFINITY });
                    let prev_mid = if replace {
                        pr.path_rows.clear();
                        None
                    } else {
                        pr.path_last_mid
                    };
                    let from = pr.path_rows.len();
                    pr.path_bars.clear();
                    let prev_mid = if replace {
                        let end_ms = pr
                            .path_minis
                            .iter()
                            .find(|m| m.t_open_ms >= open_ms)
                            .map_or(dots_left_ms, |m| m.t_open_ms)
                            .min(dots_left_ms);
                        moon_chart::open_candle_path::place_prefix(
                            pr.path_prefix.minutes.as_deref(),
                            &pr.path_prefix.five,
                            &pr.path_prefix.ring,
                            (open_ms, end_ms),
                            candle_tf_ms,
                            epoch,
                            &mut pr.path_bars,
                        )
                    } else {
                        prev_mid
                    };
                    let first_waiting = if replace {
                        0
                    } else {
                        pr.path_placed.min(pr.path_minis.len())
                    };
                    let waiting = &pr.path_minis[first_waiting..];
                    let ready = moon_chart::open_candle_path::ready_minis(waiting, dots_left_ms);
                    // The settled ones plus the next, which fixes the last settled bar's width;
                    // the rest are not walked while they wait.
                    pr.path_last_mid = moon_chart::open_candle_path::place_path(
                        &waiting[..(ready + 1).min(waiting.len())],
                        path_start_ms,
                        dots_left_ms,
                        epoch,
                        prev_mid,
                        &mut pr.path_bars,
                    );
                    pr.path_placed = first_waiting + ready;
                    if replace {
                        // Hidden closed buckets can precede the current bucket's cache prefix.
                        // Keep the combined layer chronological for backend binary searches.
                        pr.path_bars
                            .sort_by(|a, b| a.t_open_rel.total_cmp(&b.t_open_rel));
                        let mut previous = None;
                        for bar in &mut pr.path_bars {
                            let mid = (bar.low + bar.high) * 0.5;
                            bar.rising = previous.is_none_or(|p| mid >= p);
                            previous = Some(mid);
                        }
                        pr.path_last_mid = previous;
                    }
                    // An append's first bar is the successor the last uploaded bar was drawn
                    // without: cut that bar at its open, or the two overlap (`place_path`).
                    let mut patch_from = from;
                    if !replace
                        && let Some(first) = pr.path_bars.first()
                        && let Some(last) = pr.path_rows.last_mut()
                    {
                        let fitted = moon_chart::open_candle_path::fit_before(
                            last.t_open_rel,
                            last.tf_rel,
                            first.t_open_rel,
                        );
                        if fitted != last.tf_rel {
                            last.tf_rel = fitted;
                            patch_from = from - 1;
                        }
                    }
                    pr.path_rows.extend(pr.path_bars.iter().map(path_bar_gpu));
                    if replace {
                        pr.layers.set_path_candles(&pr.path_rows);
                    } else if pr.path_rows.len() > patch_from {
                        pr.layers.patch_path_candles(patch_from, &pr.path_rows);
                    }
                    if replace || pr.path_rows.len() > patch_from {
                        pr.gpu_prepare_dirty = true;
                        pixels_changed = true;
                    }
                }
                if history.price_lines_changed {
                    // Each price line follows its OWN toggle, so one can be drawn without the
                    // other. Flipping either forces a history reset (`price_lines_toggle_changed`)
                    // and reaches this branch; a disabled line uploads an empty buffer rather than
                    // a stale one, because the layer keeps whatever it was last given. A live row
                    // arrives as an append and only it travels to the GPU; a combo reset alone
                    // leaves the lines as they are.
                    let cap = history.price_line_capacity.max(1);
                    let epoch = pane.view.epoch_ms;
                    // An append against mirrors of another epoch is dropped; a NaN epoch then
                    // forces the full re-read on the next frame.
                    let stale_append = pr.price_line_epoch != epoch
                        && (history.last_line == PriceLineUpdate::Append
                            || history.mark_line == PriceLineUpdate::Append);
                    // A live chart's line breaks across a stretch nothing arrived for; the trade
                    // window's recorded stretches hold their price between changes, so a long step
                    // there is no hole, and the window breaks only at their edges.
                    let break_holes = self.trade_replay.is_none();
                    let (last_ship, last_from) = apply_price_line(
                        &mut pr.last_line_rows,
                        history.last_line,
                        &pr.history_buffers.last_points,
                        self.chart_graphics.last_price_line,
                        break_holes,
                        cap,
                        epoch,
                        pr.price_line_epoch,
                    );
                    let (mark_ship, mark_from) = apply_price_line(
                        &mut pr.mark_line_rows,
                        history.mark_line,
                        &pr.history_buffers.mark_points,
                        self.chart_graphics.mark_price_line,
                        break_holes,
                        cap,
                        epoch,
                        pr.price_line_epoch,
                    );
                    pr.price_line_epoch = if stale_append { f64::NAN } else { epoch };
                    let replace = last_ship == PriceLineUpdate::Replace
                        || mark_ship == PriceLineUpdate::Replace;
                    let append = last_ship == PriceLineUpdate::Append
                        || mark_ship == PriceLineUpdate::Append;
                    if replace {
                        crate::diag::bump_by(
                            &crate::diag::CHART_PRICE_LINE_UPLOAD_LEN,
                            (pr.last_line_rows.len() + pr.mark_line_rows.len()) as u64,
                        );
                        pr.layers
                            .set_price_lines(&pr.last_line_rows, &pr.mark_line_rows);
                    } else if append {
                        let last_new: &[PriceLinePoint] = if last_ship == PriceLineUpdate::Append {
                            &pr.last_line_rows[last_from..]
                        } else {
                            &[]
                        };
                        let mark_new: &[PriceLinePoint] = if mark_ship == PriceLineUpdate::Append {
                            &pr.mark_line_rows[mark_from..]
                        } else {
                            &[]
                        };
                        crate::diag::bump_by(
                            &crate::diag::CHART_PRICE_LINE_UPLOAD_LEN,
                            (last_new.len() + mark_new.len()) as u64,
                        );
                        pr.layers.append_price_lines(
                            last_new,
                            mark_new,
                            &pr.last_line_rows,
                            &pr.mark_line_rows,
                        );
                    }
                    if replace || append {
                        pr.gpu_prepare_dirty = true;
                        pixels_changed = true;
                    }
                }
                if chart_market_diag_enabled()
                    && chart_market_diag_due(format!("combo:{}:{}:{}", pane.core, pane.market, idx))
                {
                    chart_market_diag(format!(
                        "pane={} core={} market={} provider={} rev={} reset={} ticks={} \
                         price_lines={} clipped={} caught_up={} scan_price={} \
                         window=[{:.1},{:.1}] resident_left={:.1} last_price={:?} bounds={:?}",
                        idx,
                        pane.core,
                        pane.market,
                        history.provider,
                        history.revision,
                        history.combo_reset,
                        ticks.len(),
                        history.price_lines_changed,
                        history.clipped,
                        history.caught_up,
                        scan_price,
                        view_time0,
                        view_time0 + window_ms,
                        pr.resident_left_rel,
                        history.last_price,
                        pr.view.bounds
                    ));
                }
                pr.cached_last_price = last_price;
                last_price
            } else if read_history {
                if pr.resident_left_rel.is_finite() {
                    pr.layers.reset_combo(Vec::new());
                    pr.cluster_generation = pr.cluster_generation.wrapping_add(1);
                    pr.cluster_dirty = true;
                    pr.last_line_rows.clear();
                    pr.mark_line_rows.clear();
                    pr.layers.set_price_lines(&[], &[]);
                    pr.figure_snap.clear_candles();
                    pr.layers.set_candles(&[]);
                    pr.clear_path();
                    pr.last_candle_rev = u64::MAX;
                    pr.candle_rows.clear();
                    pr.range_only_opens.clear();
                    pr.deep_history = false;
                    pr.volume_samples.clear();
                    pr.volume_samples_max_tf = 0.0;
                    pr.candle_rows_epoch = f64::NAN;
                    pr.candle_resync = false;
                    pr.history_cursor.reset();
                    pr.resident_left_rel = f32::NAN;
                    pr.pan_reset_cam_px = i64::MIN;
                    pr.cached_tick_price = None;
                    pr.cached_last_price = None;
                    // A different market is a different price entirely: the new one has had no data
                    // in this pane yet and must fit its reference until it does.
                    pr.saw_window_data = false;
                    pr.gpu_prepare_dirty = true;
                    pixels_changed = true;
                }
                if scan_price {
                    pr.cached_tick_price = None;
                    pr.price_scan_window = Some(price_scan_key);
                }
                let latest = source.latest_price(pane.core, &pane.market).ok();
                pr.cached_last_price = latest;
                latest
            } else {
                pr.cached_last_price
            };
            let tick_price = pr.cached_tick_price;
            // Use best bid and ask as the order-book autofocus anchor. This is an O(1) read under a
            // short lock; build the full book below after the visible window is established.
            let book_top = source.with_orderbook_view(pane.core, &pane.market, |data| {
                data.and_then(|(book, _)| book.best_bid_ask())
            });
            let book_mid = book_top.map(|(bid, ask)| (bid + ask) * 0.5);
            // With no trades, center on the order book: use its midpoint as the center anchor and
            // last-price fallback, and construct a visible band guaranteed to include best bid and
            // ask for wide HIP-3 spreads. Keep it at least +/-BOOK_FOCUS_HALF to prevent excessive
            // zoom on narrow spreads. When tick_price is present, omit this band and let real ticks
            // determine the range.
            let book_focus =
                tick_price
                    .is_none()
                    .then_some(book_top)
                    .flatten()
                    .map(|(bid, ask)| {
                        let mid = (bid + ask) * 0.5;
                        let min_half = mid.abs() * BOOK_FOCUS_HALF_FRAC;
                        (bid.min(mid - min_half), ask.max(mid + min_half))
                    });
            let last_price = last_price.or(book_mid);
            // Use trades, or otherwise the order-book midpoint, as the cursor label's percentage
            // reference. Without this fallback, HIP markets with a book but no trades lost the label.
            pr.cached_last_price = last_price;
            // Split by MEANING, not by convenience: ticks and order lines are drawn inside the
            // window, while the last price and the book band only have to stay on screen. Unioning
            // the two left the fit unable to tell "no data here" from "data here", which is what
            // made a view panned off the data rescale to a reference that is not in it.
            // Live orders are BOUNDED: a distant target would otherwise drag the whole
            // pane to itself and squeeze the candles into a corner. `admit_order_band` fits the
            // candles first and admits the order span only inside a bounded expansion of them; the
            // rule and the reason it is a fraction of the CANDLE span live with the function.
            // Settled replay prices are essential content, rather than distant live targets.
            // Read the owner's band directly so it also works before any session order sync.
            let window_data = if self.trade_replay.is_some() {
                moon_chart::view::fit_band(tick_price, self.frozen_fit_range, true)
            } else {
                moon_chart::view::admit_order_band(tick_price, pr.cached_order_price)
            };
            let reference = union_range(last_price.map(|p| (p, p)), book_focus);
            // A pane that has NEVER had data of its own has no scale to keep, so it goes on fitting
            // the reference until something real arrives — otherwise a chart opened while the
            // toolbar's Live is already off, or a market with a book and no trades, would sit on the
            // constructor's zero centre forever. MONOTONE on purpose: the test cannot be "does the
            // view know a price", because the very first fit gives it one and would switch the
            // fallback off after a single frame, latching the pane onto that first hairline band.
            pr.saw_window_data |= window_data.is_some();
            let use_reference = pane.view.follow || !pr.saw_window_data;
            let visible_price = moon_chart::view::fit_band(window_data, reference, use_reference);
            pane.view.update_y(now, plot_h, visible_price, last_price);
            // The current Y-scale badge beside the corner label: the measured window in every price
            // mode, a pinned step included.
            let next_badge = scale_badge_pct(&pane.view);
            if pr.scale_badge != next_badge {
                pr.scale_badge = next_badge;
                pixels_changed = true;
            }
            // The time counterpart, off the same plot width the axis labels are laid out on. Pulled
            // here with the Y badge, so every zoom path — wheel, super zoom, pinch, synced panes —
            // reaches it without a repaint source of its own.
            // A book-only pane has a one-pixel plot and no time span worth stating.
            let next_time = if pr.orderbook_only {
                None
            } else {
                time_scale_ms(&pane.view, chart_area.w)
            };
            if pr.time_scale_ms != next_time {
                pr.time_scale_ms = next_time;
                pixels_changed = true;
            }
            let area_win = Rect {
                x: self.origin.0 + chart_area.x,
                y: self.origin.1 + chart_area.y,
                w: chart_area.w,
                h: chart_area.h,
            };
            // `view_gpu` cannot fill `pad`: the live-edge extent spans the plot AND the order-book
            // glass, which is layout it does not see. It has to be stamped HERE, before the
            // comparison — it used to be written in a separate block further down, so the field
            // ping-ponged between `view_gpu`'s 0.0 and this value on every single sync. That made
            // `pr.view != next_view` permanently true, so every active pane set `pixels_changed`
            // unconditionally and the base texture was rebuilt on every sync forever. Measured at
            // idle on one chart: 25 full base rebuilds a second with nothing on screen moving.
            let mut next_view =
                view::view_gpu(&pane.view, area_win, res, self.last_ppp, view_style);
            next_view.pad = view_time0
                + (chart_area.w + glass_area.w)
                    / pane.view.px_per_ms.max(moon_chart::view::MIN_PX_PER_MS);
            if pr.view != next_view {
                pr.view = next_view;
                pr.gpu_prepare_dirty = true;
                pixels_changed = true;
            }
            // The level follows `last_price` — the number the «Цена» caption prints — and is
            // re-uploaded only when the pixel row it lands on moves under the view just set: a
            // trade inside the same row, or a mouse move, costs one comparison here.
            let wanted_level = moon_chart::price_level::wanted_level(
                price_level_on && !self.orderbook_only,
                last_price,
                price_level_color,
                self.last_ppp,
            );
            // The caption's price, formatted further down once this sync has refreshed the tick.
            let caption_price = wanted_level
                .filter(|_| price_level_spot != moon_core::config::PriceLevelLabel::None)
                .map(|level| level.price);
            let level_rows = moon_chart::price_level::PriceRows {
                top: pr.view.bounds[1],
                bottom: pr.view.bounds[1] + pr.view.bounds[3],
                view_price0: pr.view.view_price0,
                price_to_px: pr.view.price_to_px,
            };
            if let Some(next) = moon_chart::price_level::level_update(
                pr.price_level.as_ref(),
                wanted_level,
                level_rows,
            ) {
                pr.price_level = next;
                pr.layers.set_price_level(next.as_ref());
                pr.gpu_prepare_dirty = true;
                overlay_changed = true;
            }
            pr.epoch_ms = pane.view.epoch_ms;
            pr.right_margin_frac = pane.view.right_margin_frac;
            // The camera walks only while the anchor does: a per-chart Pause (#688) stops the
            // clock with `follow` still set, and the own-pass must stop with it.
            pr.follow = pane.view.is_live(now);
            pr.last_edge_px = ((pane.view.right_time_ms - pane.view.epoch_ms)
                * pane.view.px_per_ms.max(1e-9) as f64)
                .round() as i64;
            let (bg_uv_off, bg_uv_scale) = cover_uv(chart_area.w, chart_area.h, 1.0);
            let background_opacity = if CHART_PHOTO_BACKGROUND_ENABLED {
                self.theme.background_opacity.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let next_background_params = BackgroundParams {
                dst: pr.view.bounds,
                resolution: res,
                uv_off: bg_uv_off,
                uv_scale: bg_uv_scale,
                opacity: background_opacity,
                _pad: 0.0,
                bg: rgb4(self.theme.bg),
            };
            if pr.background_params != next_background_params {
                pr.background_params = next_background_params;
                pixels_changed = true;
            }
            let next_grid_params = GridParams {
                bounds: pr.view.bounds,
                resolution: res,
                n_vert: GRID_N_VERT,
                n_horiz: GRID_N_HORIZ,
                _pad0: 0.0,
                _pad1: 0.0,
                grid_alpha: self.theme.grid_alpha,
                bg_alpha: if background_opacity > 0.0 { 0.0 } else { 1.0 },
                bg: rgb4(self.theme.bg),
                grid_col: rgb4(self.theme.grid),
            };
            if pr.grid_params != next_grid_params {
                pr.grid_params = next_grid_params;
                pixels_changed = true;
            }
            let glass_win = Rect {
                x: self.origin.0 + glass_area.x,
                y: self.origin.1 + glass_area.y,
                w: glass_area.w,
                h: glass_area.h,
            };
            let next_orderbook_view =
                view::view_gpu(&pane.view, glass_win, res, self.last_ppp, view_style);
            if pr.orderbook_view != next_orderbook_view {
                pr.orderbook_view = next_orderbook_view;
                pr.gpu_prepare_dirty = true;
                pixels_changed = true;
            }
            // Horizontal volumes: turnover by price over a trailing window, in the zone the layout
            // reserved. The profile lives on the source's own slow clock (one to five seconds), so
            // a call here is a lock and a revision compare unless something moved: the retained
            // history (a trade batch), the request (window, row width), or the clock — the window
            // ends NOW, so a quiet market's rows still slide out of it. NOT per frame: the base
            // texture holds the zone, and a re-upload is a rebake.
            let hvol_on = self.hvol_zone_spec().is_some()
                && hvol_area.w >= 1.0
                && self.trade_replay.is_none();
            let hvol_window = hvol_on.then(|| {
                moon_chart::hvol::effective_window(
                    self.chart_graphics.hvol_tf_s,
                    f64::from(window_ms),
                )
            });
            if hvol_on {
                // Moonbot's `PriceFrame` is a ROLLING window over price, the horizontal twin of the
                // vertical band's `TimeFrame`: a percentage of a reference price that follows the
                // market only past a band — re-binning the whole profile on every print is what
                // the band prevents. The tick is read with it: one snapshot read per move. The
                // bins the profile is kept at are the tick or a sixteenth of the window, and the
                // zone draws the rolling sums over those bins, one per pixel of its height.
                let last = pr
                    .cached_last_price
                    .map(f64::from)
                    .filter(|p| p.is_finite() && *p > 0.0)
                    .unwrap_or(0.0);
                if moon_chart::hvol::ref_price_moved(pr.hvol_ref_price, last) {
                    pr.hvol_ref_price = last;
                    pr.hvol_price_step = source.price_step(pane.core, &pane.market);
                }
                let price_window = moon_chart::hvol::window_width(
                    self.chart_graphics.hvol_price_frame_pct,
                    pr.hvol_ref_price,
                    pr.hvol_price_step,
                )
                .unwrap_or(0.0);
                let row_width = if price_window > 0.0 {
                    moon_chart::hvol::bin_width(price_window, pr.hvol_price_step)
                } else {
                    0.0
                };
                let key_moved = pr.hvol_window != hvol_window || pr.hvol_row_width != row_width;
                let data_moved = volume_changed || history_source_changed || force_history_reset;
                let clock_due = recheck_ms.saturating_sub(pr.hvol_read_ms) >= HVOL_RECHECK_MS;
                // Whether the resident bins changed this sync, so the samples must be retaken.
                let mut bins_moved = false;
                if row_width > 0.0 && (key_moved || data_moved || clock_due) {
                    let hvol_timer = crate::diag::timer();
                    let seen = if key_moved { 0 } else { pr.hvol_rev };
                    let mut fresh = std::mem::take(&mut pr.hvol_rows);
                    // The clock AND the key are stamped on the ASK, not on the answer: a market
                    // whose provider, client or history is not there yet answers `None`, and
                    // stamping only a success would leave both moved and put that pane on the
                    // per-frame clock until the core showed up.
                    pr.hvol_read_ms = recheck_ms;
                    pr.hvol_window = hvol_window;
                    pr.hvol_row_width = row_width;
                    if let Some(window) = hvol_window {
                        match source.price_profile(
                            pane.core,
                            &pane.market,
                            window,
                            row_width,
                            seen,
                            &mut fresh,
                        ) {
                            // No provider, client or history yet: keep what is resident and ask
                            // again on the clock rather than blank the zone — and forget the
                            // resident revision, so the answer that does come is copied whatever
                            // number the new entry happens to stamp it with.
                            None => pr.hvol_rev = 0,
                            Some(rev) if rev != seen => {
                                pr.hvol_rev = rev;
                                bins_moved = true;
                            }
                            Some(_) => {}
                        }
                    }
                    pr.hvol_rows = fresh;
                    crate::diag::record_us(&crate::diag::CHART_HVOL_READ_US, hvol_timer);
                }
                // The samples: retaken when the bins, the window or the Y camera moved — a price
                // zoom or a pan is a new grid, and in follow mode the auto-fit moves the grid
                // with the price. That is a pass over the zone's height plus the bins, and an
                // upload of at most the zone's height in rows; the base is rebaked on a camera
                // move regardless, so this adds no bake of its own.
                let grid = moon_chart::hvol::SampleGrid {
                    price_top: f64::from(pr.view.view_price0)
                        + f64::from(pr.view.bounds[3]) / f64::from(pr.view.price_to_px.max(1e-9)),
                    px_per_price: f64::from(pr.view.price_to_px),
                    // Rounded UP, like every layer's scissor: a fractional last pixel gets a
                    // sample rather than a gap at the zone's floor.
                    height_px: hvol_area.h.max(0.0).ceil() as u32,
                };
                let window_moved = pr.hvol_price_window != price_window;
                if bins_moved || window_moved || pr.hvol_grid != Some(grid) {
                    pr.hvol_price_window = price_window;
                    pr.hvol_grid = Some(grid);
                    moon_chart::hvol::rolling_samples(
                        &pr.hvol_rows,
                        price_window,
                        grid,
                        &mut pr.hvol_samples,
                    );
                    fill_hvol_upload(&pr.hvol_samples, &mut pr.hvol_upload);
                    crate::diag::bump_by(
                        &crate::diag::CHART_HVOL_UPLOAD_LEN,
                        pr.hvol_upload.len() as u64,
                    );
                    pr.layers.set_hvol(std::mem::take(&mut pr.hvol_upload));
                    pr.gpu_prepare_dirty = true;
                    pixels_changed = true;
                }
                // Withheld until the window is known, as the read itself is: a caption naming
                // `0.00%` on the first sync would print a window nothing is summed over. And
                // withheld for good by the tab's switch, the same way, so the text pass has one
                // question to ask. Diffed, like the readout side below: the switch changes the
                // caption with no data behind it, and an unconditional store would leave the
                // press invisible until something else repainted. A data-driven change lands
                // with the bins' own `pixels_changed`, or — when the reference price crosses
                // its band without moving the tick-rounded window — as one present for the new
                // figure the caption prints, which is what a changed caption needs; the band's
                // hysteresis keeps that rare.
                let caption = hvol_window
                    .filter(|_| price_window > 0.0 && !self.chart_graphics.hvol_hide_captions)
                    .map(|w| {
                        (
                            moon_chart::hvol::window_seconds(w),
                            moon_chart::hvol::price_frame_pct_of(price_window, pr.hvol_ref_price),
                        )
                    });
                if pr.hvol_caption != caption {
                    pr.hvol_caption = caption;
                    text_changed = true;
                }
            } else if pr.hvol_window.is_some() || !pr.hvol_rows.is_empty() {
                // Off, or nowhere to draw: drop the resident bins and samples once and empty the
                // layer, so the next switch-on starts from nothing rather than a stale profile.
                pr.hvol_rows.clear();
                pr.hvol_samples.clear();
                pr.hvol_grid = None;
                pr.hvol_rev = 0;
                pr.hvol_window = None;
                pr.hvol_row_width = 0.0;
                pr.hvol_price_window = 0.0;
                pr.hvol_caption = None;
                pr.layers.set_hvol(Vec::new());
                pr.gpu_prepare_dirty = true;
                pixels_changed = true;
            }
            // The samples are scaled against the longest one on screen — every sample is on
            // screen by construction, one per pixel of the zone (the fractional last one at most
            // a pixel past its floor).
            pr.hvol_stats = hvol_on
                .then(|| {
                    moon_chart::hvol::visible_row_max(
                        &pr.hvol_samples,
                        f32::NEG_INFINITY,
                        f32::INFINITY,
                        self.chart_graphics.hvol_stacked,
                    )
                })
                .flatten();
            let next_hvol_style = if hvol_on {
                // The bottom band's own colours AND opacity: the reference draws its two volume
                // indicators alike, and the reader sets one opacity for both.
                let alpha = self.chart_graphics.candle_volume_alpha;
                HvolStyleGpu {
                    zone: [
                        self.origin.0 + hvol_area.x,
                        self.origin.1 + hvol_area.y,
                        hvol_area.w,
                        hvol_area.h,
                    ],
                    buy: rgba3(self.theme.candle_up, alpha),
                    sell: rgba3(self.theme.candle_down, alpha),
                    // The zone keeps its fill and frame in both modes, as the reference draws
                    // them; `transparent` is about the captions' plates, below. Its own theme
                    // colour: it used to borrow the order book's spread background, and a reader
                    // who wanted the two apart had no way to get it.
                    bg: rgba3(self.theme.hvol_bg, 1.0),
                    border: rgba3(self.theme.grid, self.theme.grid_alpha),
                    m: [
                        // Laid over the plot: the layout above already left the plot whole and
                        // put the zone on its left edge; this tells the shaders and the user-layer
                        // clip the same thing.
                        f32::from(u8::from(self.chart_graphics.hvol_overlay)),
                        f32::from(u8::from(self.chart_graphics.hvol_stacked)),
                        // Quantized for the reason the band's is: the live row grows with every
                        // print, and this struct is the diff gate on a cached texture.
                        pr.hvol_stats
                            .map(|max| moon_chart::volume_bars::quantize_inv_max(1.0 / max))
                            .unwrap_or(0.0),
                        self.last_ppp.max(1.0),
                    ],
                }
            } else {
                HvolStyleGpu::default()
            };
            // Both are read by the text pass alone, so a change is a present without a base
            // rebake — `text_changed`, not `pixels_changed`. Diffed: an unconditional store would
            // leave a popup press on either invisible until something else repainted.
            let readout_left = self.chart_graphics.hvol_side.is_left();
            let plates = !self.chart_graphics.hvol_side.is_transparent();
            if pr.hvol_readout_left != readout_left || pr.hvol_plates != plates {
                pr.hvol_readout_left = readout_left;
                pr.hvol_plates = plates;
                text_changed = true;
            }
            if pr.hvol_style != next_hvol_style {
                pr.hvol_style = next_hvol_style;
                pr.layers.set_hvol_style(next_hvol_style);
                pr.gpu_prepare_dirty = true;
                pixels_changed = true;
            }
            // Candle-layer colors come from the theme; mode, zone, and outline come from the config.
            // Recompute from the oldest trade this sync just stamped. The locals above were
            // for the diagnostic and still name the previous edge; `view_dirty` is cleared
            // on the way out, so a quiet market would otherwise keep ordinary candles over
            // the crosses uploaded in this same read.
            let trades_zone_rel = moon_core::market::candles::trade_zone_start_rel(
                candle_cfg.trade_candles,
                now,
                candle_tf_ms,
                pane.view.epoch_ms,
                pr.combo_left_rel,
            );
            let hide_start_rel = moon_core::market::candles::hide_zone_start_rel(
                candle_cfg.hide_candles,
                now,
                candle_tf_ms,
                pane.view.epoch_ms,
                pr.combo_left_rel,
            );
            let open_ms = moon_core::market::candles::bucket_open_ms(now, candle_tf_ms);
            let open_rel = (open_ms - pane.view.epoch_ms) as f32;
            let has_open_path = pr
                .path_rows
                .last()
                .is_some_and(|r| r.t_open_rel >= open_rel)
                || (pr.combo_left_rel.is_finite() && newest_trade.is_some_and(|t| t >= open_ms));
            let next_candle_style = CandleStyleGpu {
                up: rgb4(self.theme.candle_up),
                down: rgb4(self.theme.candle_down),
                neutral: rgb4(self.theme.candle_neutral),
                tf_rel_ms: candle_tf_ms as f32,
                zone_start_rel: if trades_zone_rel.is_finite() {
                    trades_zone_rel
                } else {
                    f32::MAX
                },
                mode: candle_cfg.mode.min(2) as f32,
                outline_px: (candle_cfg.outline_px * self.last_ppp).max(1.0),
                wicks_in_zone: candle_cfg.wicks_in_zone as u8 as f32,
                neutral_in_zone: candle_cfg.neutral_in_zone as u8 as f32,
                fill_alpha: self.theme.candle_fill_alpha.clamp(0.05, 1.0),
                hide_start_rel,
                // A current candle inside the hidden zone stays hidden: its path alone shows.
                open_path_rel: if self.trade_replay.is_none()
                    && has_open_path
                    && open_rel < hide_start_rel
                {
                    open_rel
                } else {
                    f32::MAX
                },
                path_pad: [0.0; 3],
            };
            // The path layer draws the user's candle style without any zone: an outline style
            // (or the combo, outlined in its trade zone) outlines the mini-candles, a filled style
            // fills them, so the stretch reads like the bodies around it.
            let next_path_style = CandleStyleGpu {
                // Per-instance widths carry the real duration; 5m is the widest fallback and
                // keeps the shaders from mistaking a 1m path bar for foreign-timeframe history.
                tf_rel_ms: 300_000.0,
                zone_start_rel: f32::MAX,
                hide_start_rel: f32::MAX,
                open_path_rel: f32::MAX,
                mode: next_candle_style.mode.min(1.0),
                ..next_candle_style
            };
            // Closed ordinary candles lose their path once per bucket. Hidden closed candles
            // retain the existing mini-candle behavior.
            let path_start_rel = hide_start_rel.min(open_rel);
            if !pr.path_rows.is_empty() && pr.path_start_rel != path_start_rel {
                pr.path_start_rel = path_start_rel;
                let keep_from = pr
                    .path_rows
                    .partition_point(|r| r.t_open_rel < path_start_rel);
                let minis_before = pr.path_minis.len();
                pr.path_minis
                    .retain(|m| m.t_open_ms >= pane.view.epoch_ms + f64::from(path_start_rel));
                // The dropped minis are the oldest, so they leave the placed count first.
                pr.path_placed = pr
                    .path_placed
                    .saturating_sub(minis_before - pr.path_minis.len());
                if keep_from > 0 {
                    pr.path_rows.drain(..keep_from);
                    if pr.path_rows.is_empty() {
                        pr.path_last_mid = None;
                    }
                    pr.layers.set_path_candles(&pr.path_rows);
                    pr.gpu_prepare_dirty = true;
                    pixels_changed = true;
                }
            }
            if pr.path_style != next_path_style {
                pr.path_style = next_path_style;
                pr.layers.set_path_style(next_path_style);
                pr.gpu_prepare_dirty = true;
                pixels_changed = true;
            }
            if pr.candle_style != next_candle_style {
                pr.candle_style = next_candle_style;
                pr.layers.set_candle_style(next_candle_style);
                pr.gpu_prepare_dirty = true;
                pixels_changed = true;
            }
            if pr.price_style != next_price_style {
                pr.price_style = next_price_style;
                pr.layers.set_price_style(next_price_style);
                pr.gpu_prepare_dirty = true;
                pixels_changed = true;
            }
            // Bottom volume band. The window is the VISIBLE one, not the prefetched
            // `history_from`/`history_to`: those reach past both edges, and a max taken over them
            // would scale the band against candles the user cannot see.
            //
            // `view_time0` is relative to the chart epoch while `ChartCandle::t_open_ms` is
            // absolute, hence the epoch added back here.
            let vol_from = view_time0 as f64 + pane.view.epoch_ms;
            let vol_to = vol_from + window_ms as f64;
            let stacked = self.chart_graphics.candle_volume_stacked;
            // The band is one LINEAR scale shared by two halves: the split's rolling sums from
            // where the trade history begins, and before that the candle turnover read as an
            // interval figure (`visible_interval_max`). One maximum over both, and the second
            // reference line sits half-way — so the `avg` slot carries HALF the maximum, the
            // figure the label prints there, and `m[3]` is that ratio. Off, there are no stats
            // and the uniform below stays at its default, which the shaders read as no band.
            let side_boundary_ms = pr
                .side_samples
                .first()
                .map(|b| b.t_open_ms as f64)
                .unwrap_or(f64::INFINITY);
            pr.volume_stats = if sides_on {
                let split = moon_chart::side_volume::visible_side_max(
                    &pr.side_samples,
                    vol_from,
                    vol_to,
                    stacked,
                );
                // The interval computed THIS sync, not the one the last successful read was
                // stamped with: with the switch on and no read landed yet (client or snapshot
                // momentarily absent) the stamp is still zero, and the candle half must keep
                // drawing from what it has rather than go dark with the split.
                let history = moon_chart::volume_bars::visible_interval_max_sorted(
                    &pr.volume_samples,
                    pr.volume_samples_max_tf,
                    vol_from,
                    vol_to,
                    side_tf_ms as f64,
                    side_boundary_ms,
                );
                match (split, history) {
                    (None, None) => None,
                    (a, b) => Some(a.unwrap_or(0.0).max(b.unwrap_or(0.0))),
                }
                .filter(|max| *max > 0.0)
                .map(|max| moon_chart::VolumeStats {
                    max,
                    avg: max * 0.5,
                })
            } else {
                None
            };
            pr.volume_scale_right = self.chart_graphics.candle_volume_scale_right;
            pr.labels_over_volume = self.chart_graphics.candle_volume_labels_over;
            let next_volume_style = match pr.volume_stats {
                // Nothing visible, or every visible bucket empty: draw no band rather than
                // normalise against a zero maximum.
                None => VolumeStyleGpu::default(),
                // The candle BODY colours stay on the theme; only the opacity, the scale colour and
                // the band height are per tab.
                Some(stats) => VolumeStyleGpu {
                    up: rgba3(
                        self.theme.candle_up,
                        self.chart_graphics.candle_volume_alpha,
                    ),
                    down: rgba3(
                        self.theme.candle_down,
                        self.chart_graphics.candle_volume_alpha,
                    ),
                    scale: rgba3(
                        self.chart_graphics.candle_volume_scale,
                        self.chart_graphics.candle_volume_alpha,
                    ),
                    m: [
                        volume_style_id as f32,
                        moon_chart::volume_bars::clamp_band_fraction(
                            self.chart_graphics.candle_volume_height,
                        ),
                        // BOTH quantized, and both for the same reason: the live-edge bucket's
                        // volume grows with every print, so exact values here differ on every
                        // frame. The band lives in the CACHED base texture and this struct is the
                        // diff gate, so one raw field is enough to rebake that texture
                        // continuously while the chart sits still.
                        moon_chart::volume_bars::quantize_inv_max(1.0 / stats.max),
                        moon_chart::volume_bars::quantize_ratio(stats.avg / stats.max),
                    ],
                    // Logical pixels scaled by the device ratio exactly once, here.
                    m2: [
                        // Once the band-height cap; the height fraction alone decides that now.
                        0.0,
                        // Once the widest bar of the retired bars style.
                        0.0,
                        moon_chart::volume_bars::VOLUME_SCALE_LINE_PX * self.last_ppp,
                        // Where the scale bracket stands: the text pass places the labels from
                        // the same rule, so a stem and its label cannot drift apart.
                        moon_chart::volume_bars::scale_bracket_signed_inset(
                            self.chart_graphics.candle_volume_scale_right,
                        ) * self.last_ppp,
                    ],
                    // The switch: kind, where the split history begins (relative ms; +inf while
                    // no sample is resident, so the candle half keeps drawing everywhere), and
                    // the interval the candle half is read against.
                    m3: [
                        if sides_on {
                            1.0 + f32::from(u8::from(stacked))
                        } else {
                            0.0
                        },
                        if side_boundary_ms.is_finite() {
                            (side_boundary_ms - pane.view.epoch_ms) as f32
                        } else {
                            f32::MAX
                        },
                        side_tf_ms as f32,
                        moon_chart::volume_bars::VOLUME_SCALE_TICK_PX * self.last_ppp,
                    ],
                },
            };
            if pr.volume_style != next_volume_style {
                pr.volume_style = next_volume_style;
                pr.layers.set_volume_style(next_volume_style);
                pr.gpu_prepare_dirty = true;
                pixels_changed = true;
            }
            // Store the pane's order-book-only flag for gating the corner label in render_state/text.
            // Order-book-only mode forces the book on even when the Order Book toggle is cleared.
            pr.orderbook_only = self.orderbook_only;
            // Any corner button on this pane: the lock is panel-wide, the pin is per-pane.
            pr.corner_buttons = self.compare_lock_shown || pinnable;
            // Store the effective axis position, including forced hiding in book-only mode, for labels.
            pr.price_axis_pos = areas.axis_pos;
            pr.time_axis_visible = self.time_axis_visible;
            pr.prospective_usd = self.prospective_usd;
            let orderbook_on = self.orderbook_enabled || self.orderbook_only;
            pr.orderbook_enabled = orderbook_on;
            // The ladder's grid for this sync: the tab's book kind, the market's tick, and the step
            // the zoom allows. `None` draws Moonbot's glass — the kind is bars, the tick is not
            // known yet, or no readable step exists at this zoom.
            let ladder_wanted = orderbook_on
                && self.chart_graphics.book_kind == moon_core::config::BookKind::Ladder;
            let bubbles = self.chart_graphics.trade_kind == moon_core::config::TradeKind::Bubbles;
            // The exchange's tick is asked for until it arrives, at most once a retry period, with
            // the book's own spacing standing in meanwhile; `LadderTick` holds the rules. The ladder
            // and trade clusters bucket by it; visible price labels also need its precision.
            if pr.price_tick.due(recheck_ms) {
                let previous_tick = pr.price_tick.tick();
                let exact = source.price_tick(pane.core, &pane.market);
                pr.price_tick.record(recheck_ms, exact, || {
                    // Labels have a magnitude fallback; only grid consumers need to scan the book.
                    if !ladder_wanted && !bubbles {
                        return None;
                    }
                    source.with_orderbook_view(pane.core, &pane.market, |data| {
                        data.and_then(|(book, _)| book.infer_tick())
                    })
                });
                text_changed |= pr.price_tick.tick() != previous_tick;
            }
            // The level's caption prints its price at the axis' precision — the tick just
            // refreshed, so a tick arriving on this sync reaches the caption on this sync too.
            // Formatted here, on the sync, rather than in the per-frame text pass. A new text — a
            // trade the precision can see — or a new home asks for one present; an unchanged one
            // asks for nothing.
            let wanted_caption = caption_price.map(|price| {
                (
                    price_level_spot,
                    moon_chart::axes::format_price(price, pr.price_tick.tick()),
                )
            });
            if pr.price_level_caption != wanted_caption {
                pr.price_level_caption = wanted_caption;
                overlay_changed = true;
            }
            let ladder_grid = if ladder_wanted {
                let min_row_px = crate::chartdx::text::label_line_px(self.theme.label_font_delta)
                    * self.last_ppp;
                pr.price_tick.tick().and_then(|tick| {
                    moon_chart::ladder::row_step(tick, pr.orderbook_view.price_to_px, min_row_px)
                        .map(|step| moon_core::data::LadderGrid { tick, step })
                })
            } else {
                None
            };
            // The highlight lives in the text layer only, so a changed threshold or colour asks for
            // a present and nothing else.
            if pr.ladder_big_pct != self.chart_graphics.ladder_big_pct {
                pr.ladder_big_pct = self.chart_graphics.ladder_big_pct;
                text_changed = true;
            }
            if pr.ladder_big_color != self.chart_graphics.ladder_big_color {
                pr.ladder_big_color = self.chart_graphics.ladder_big_color;
                text_changed = true;
            }
            // The crosshair's places live in the text layer too.
            if pr.cursor_labels != self.chart_graphics.cursor_labels {
                pr.cursor_labels = self.chart_graphics.cursor_labels;
                text_changed = true;
            }
            // A new grid is a new picture: rebuild and bake now rather than on the next revision.
            // So is a new number notation: the ladder bakes its volumes into text (#1390).
            let notation = moon_core::util::fmt::notation();
            let ladder_grid_changed =
                pr.ladder_grid != ladder_grid || pr.ladder_notation != notation;
            // The rebuild rides on the flag, not on resetting `last_book_rev`: the clean-up paths
            // below read `u64::MAX` as "nothing uploaded" and would leave the old rows in the layer.
            if ladder_grid_changed {
                pr.ladder_grid = ladder_grid;
                pr.ladder_notation = notation;
                pr.ladder_rows.clear();
                pr.ladder_labels.clear();
                pr.ladder_max_notional = 0.0;
            }
            // When the order book is disabled for this window, neither build nor upload levels and
            // clear any that already exist.
            if !orderbook_on {
                if pr.last_book_rev != u64::MAX {
                    pr.layers.set_orderbook(&[], false);
                    pr.last_book_rev = u64::MAX;
                    pr.last_book_lo = f32::NAN;
                    pr.last_book_hi = f32::NAN;
                    pr.last_book_emit = (f32::NAN, f32::NAN);
                    pr.last_book_range = f32::NAN;
                    pr.gpu_prepare_dirty = true;
                    book_changed = true;
                }
                pr.orderbook_levels.clear();
                pr.forget_book_figures();
            } else {
                source.with_orderbook_view(pane.core, &pane.market, |data| {
                    if let Some((book, book_rev)) = data {
                        // Retain live book boundaries for the zone's ask/spread/bid three-color background.
                        pr.book_best = book.best_bid_ask();
                        let min_range =
                            moon_chart::view::ChartView::min_range(pane.view.render_center);
                        let half = pane.view.render_range.max(min_range) * 0.5;
                        let (lo, hi) = (
                            pane.view.render_center - half,
                            pane.view.render_center + half,
                        );
                        let mut diag_levels_len = None;
                        // Levels are emitted over the book bitmap's vertical margin too, so a pan
                        // inside it moves the baked bitmap instead of rebuilding the instances.
                        let book_bh = pr.orderbook_view.bounds[3];
                        let px_per_price = pr.orderbook_view.price_to_px;
                        let margin_price = if px_per_price > 0.0 {
                            pr.layers.book_v_margin_px(book_bh) / px_per_price
                        } else {
                            0.0
                        };
                        if ladder_grid_changed
                            || book_instances_stale(
                                pr.last_book_rev,
                                pr.last_book_emit,
                                pr.last_book_range,
                                (pr.last_book_lo, pr.last_book_hi),
                                book_rev,
                                pane.view.render_range,
                                lo,
                                hi,
                                margin_price,
                            )
                        {
                            crate::diag::bump(&crate::diag::CHART_BOOK_LEVEL_BUILD);
                            let emit = (lo - margin_price, hi + margin_price);
                            // A move out of the emitted window or a zoom must show at once; a
                            // revision alone stays behind the book bitmap's data throttle.
                            let window_rebuilt = ladder_grid_changed
                                || !(lo >= pr.last_book_emit.0)
                                || !(hi <= pr.last_book_emit.1)
                                || pr.last_book_range.to_bits() != pane.view.render_range.to_bits();
                            if let Some(grid) = ladder_grid {
                                book.build_ladder(grid, emit.0, emit.1, &mut pr.ladder_rows);
                                pr.ladder_max_notional = moon_core::data::ladder_instances(
                                    &pr.ladder_rows,
                                    lo,
                                    hi,
                                    &mut pr.book_scratch,
                                );
                                crate::chartdx::text::format_ladder_labels(
                                    &pr.ladder_rows,
                                    grid.tick,
                                    &mut pr.ladder_labels,
                                );
                            } else {
                                book.build_instances_normalized(
                                    (lo, hi),
                                    emit,
                                    &mut pr.book_scratch,
                                );
                            }
                            diag_levels_len = Some(pr.book_scratch.len());
                            pr.layers.set_orderbook(&pr.book_scratch, window_rebuilt);
                            pr.last_book_rev = book_rev;
                            pr.last_book_emit = emit;
                            pr.last_book_range = pane.view.render_range;
                            pr.gpu_prepare_dirty = true;
                            book_changed = true;
                        }
                        if pr.last_book_lo != lo
                            || pr.last_book_hi != hi
                            || diag_levels_len.is_some()
                        {
                            // Keep a CPU copy of the visible book for cursor-volume labels, whose
                            // level always sits at the cursor and is therefore on screen anyway.
                            book.collect_visible_depth(lo, hi, &mut pr.orderbook_levels);
                            pr.last_book_lo = lo;
                            pr.last_book_hi = hi;
                            pr.gpu_prepare_dirty = true;
                            book_changed = true;
                        }
                        // The sell-line depth label reads the WHOLE book, so its figure spans
                        // price to the line and must not shrink when part of that span leaves the
                        // viewport. That also means panning cannot change it: gate the re-sum on
                        // the book revision alone. The order path asks for a re-measure of labels
                        // it rebuilt by resetting the revision to `u64::MAX`.
                        //
                        // Measuring an empty book is safe: `side_notional_toward` answers `None`
                        // for a side it does not carry, so the labels stay unmeasured instead of
                        // claiming zero glass. `MarketStore::reset` installs an empty view the
                        // moment a market opens, so `Some(book)` alone does not mean data arrived.
                        if !pr.orderbook_labels.is_empty() && pr.last_label_book_rev != book_rev {
                            refresh_orderbook_label_notionals(&mut pr.orderbook_labels, book);
                            pr.last_label_book_rev = book_rev;
                            text_changed = true;
                        }
                        if chart_market_diag_enabled()
                            && chart_market_diag_due(format!(
                                "book:{}:{}:{}",
                                pane.core, pane.market, idx
                            ))
                        {
                            chart_market_diag(format!(
                                "pane={} core={} market={} book_rev={} book_len={} levels={:?} \
                                 y=[{lo:.8},{hi:.8}] center={:.8} range={:.8} book_bounds={:?}",
                                idx,
                                pane.core,
                                pane.market,
                                book_rev,
                                book.len(),
                                diag_levels_len,
                                pane.view.render_center,
                                pane.view.render_range,
                                pr.orderbook_view.bounds
                            ));
                        }
                    } else {
                        pr.forget_book_figures();
                        if pr.last_book_rev != u64::MAX {
                            pr.layers.set_orderbook(&[], false);
                            pr.orderbook_levels.clear();
                            pr.last_book_rev = u64::MAX;
                            pr.last_book_lo = f32::NAN;
                            pr.last_book_hi = f32::NAN;
                            pr.last_book_emit = (f32::NAN, f32::NAN);
                            pr.last_book_range = f32::NAN;
                            pr.gpu_prepare_dirty = true;
                            book_changed = true;
                        }
                    }
                });
            }
            // Build the order-book style after reading the book so it carries live bid/ask boundaries
            // for the three-color background above ask, inside the spread, and below bid.
            // No `orderbook_on` filter: `forget_book_figures` clears `book_best` when the book
            // goes away, so the field never outlives the book it came from.
            let book_edges = pr.book_best;
            // A ladder's rows are level lines as tall as a row, one pixel short so adjacent rows
            // stay apart; every row shares the height, which is what lets one uniform carry it.
            let level_height = match pr.ladder_grid {
                Some(grid) => {
                    ((grid.row_height() * f64::from(pr.orderbook_view.price_to_px)) as f32 - 1.0)
                        .max(1.0)
                }
                None => self.theme.book_level_width.max(0.0),
            };
            let next_book_style = BookStyle {
                book_bg: rgb4(self.theme.book_bg),
                bid: rgb4(self.theme.book_bid),
                ask: rgb4(self.theme.book_ask),
                level_bid: self.theme.resolved_book_level(true),
                level_ask: self.theme.resolved_book_level(false),
                level: [
                    self.theme.book_level_alpha.clamp(0.0, 1.0),
                    level_height,
                    0.0,
                    0.0,
                ],
                bg_ask: rgb4(self.theme.book_bg_ask),
                bg_bid: rgb4(self.theme.book_bg_bid),
                edges: match book_edges {
                    Some((bid, ask)) => [ask, bid, 1.0, 0.0],
                    None => [0.0; 4],
                },
            };
            if pr.book_style != next_book_style {
                pr.book_style = next_book_style;
                pr.gpu_prepare_dirty = true;
                book_changed = true;
            }
            // Trade clusters, sized from the plot's own transform now that it is current.
            let cluster_input = {
                let buy = rgb4(self.theme.tick_buy);
                let sell = rgb4(self.theme.tick_sell);
                super::clusters::ClusterInputs {
                    enabled: bubbles,
                    tick: pr.price_tick.tick(),
                    view: pr.view,
                    epoch_ms: pane.view.epoch_ms,
                    ppp: self.last_ppp,
                    merge_ms: self.chart_graphics.trade_merge_ms,
                    small_pct: self.chart_graphics.trade_small_pct,
                    buy: [buy[0], buy[1], buy[2]],
                    sell: [sell[0], sell[1], sell[2]],
                }
            };
            // The userdata layer draws over the base on every backend, so new discs ask for a
            // present and no rebake.
            if super::clusters::sync_clusters(pr, &cluster_input, retry_now) {
                pr.gpu_prepare_dirty = true;
                text_changed = true;
            }
            // The trades step aside for the bubbles only while the bubbles are drawn: a view with
            // no usable X scale keeps its crosses rather than showing an empty tape.
            let tick_style = TickStyleGpu {
                shape: [if pr.cluster_on { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
                ..next_tick_style
            };
            if pr.tick_style != tick_style {
                pr.tick_style = tick_style;
                pr.layers.set_tick_style(tick_style);
                pr.gpu_prepare_dirty = true;
                pixels_changed = true;
            }
            pr.last_device_gen = device_gen;
            pr.active = true;
        }
        // Caption inputs that come from the market snapshot. The readout is only READ when a
        // caption actually asks for it: `market_ticker` takes the source lock and a versioned
        // snapshot, and this sync runs on market revisions — which on a busy coin is several times
        // a second, per pane.
        use moon_core::config::ChartLabelField as LabelField;
        // Whether this engine draws the LIVE market rather than a frozen replay. Every caption
        // gate below is ANDed with it, so a trade-detail window reads none of these snapshots.
        //
        // Not an optimization — a correctness rule, and the same one `orders.rs` already applies to
        // the position and detect captions: funding, the coin's deltas, the book, what traded in
        // the last minute and the arbitrage column all describe the market RIGHT NOW, and a caption
        // is read as describing the picture under it. Over a trade that closed hours ago they are
        // not stale figures, they are figures about a different thing. Gated here, at the read,
        // rather than at the draw, so the window does not pay for snapshots it must not print.
        let live = self.draws_live_market();
        let wants_deltas = live
            && st
                .chart_labels
                .any_drawn(|f| matches!(f, LabelField::Delta1h | LabelField::Delta24h));
        // The market-wide background and funding travel together: one snapshot read answers both,
        // so the gate is their union rather than a flag each.
        let wants_context = live
            && st.chart_labels.any_drawn(|f| {
                matches!(
                    f,
                    LabelField::ExchangeDelta1h
                        | LabelField::ExchangeDelta24h
                        | LabelField::BtcDelta1h
                        | LabelField::BtcDelta24h
                        | LabelField::BtcDelta72h
                        | LabelField::Funding
                        | LabelField::FundingIn
                )
            });
        // The quote side, the venue's caps, the coin's tags and the EXCHANGE's own position: one
        // readout, two snapshots, gated as a union like the context above.
        let wants_figures = live
            && st.chart_labels.any_drawn(|f| {
                matches!(
                    f,
                    LabelField::CoinTags
                        | LabelField::Bid
                        | LabelField::Ask
                        | LabelField::Spread
                        | LabelField::MarkPrice
                        | LabelField::MarkDelta
                        | LabelField::PriceStep
                        | LabelField::Volume24h
                        | LabelField::MaxLeverage
                        | LabelField::MaxOrder
                        | LabelField::ExchPosSize
                        | LabelField::LiqPrice
                        | LabelField::Leverage
                        | LabelField::MarginMode
                        | LabelField::SessionPnl
                        | LabelField::SessionProfit
                        | LabelField::CoinBalance
                )
            });
        // Inside the readout above but gated apart, because valuing it walks the catalogue for the
        // core's base-currency rate. A modern core states this counter for EVERY market — zero
        // included — so its own presence gates nothing, and a chart drawing only a Bid would pay
        // that walk per pane on every revision.
        let wants_session = live
            && st
                .chart_labels
                .any_drawn(|f| f == LabelField::SessionProfit);
        let wants_admitted_money = self.wants_admitted_money();
        // Its own gate rather than a share of the one above: this readout walks the retained trade
        // buckets and the 5-minute candle ring, so a chart that prints a spread and no window
        // figure must not pay for that walk on every market revision.
        let wants_windows = live && st.chart_labels.any_drawn(|f| f == LabelField::WindowDelta);
        // Which PERIODS the volume captions ask for, deduplicated: two modules reading the same
        // minute are one read, and a chart printing none of them collects nothing at all. The set
        // is tiny — one or two — so it is a vector rather than a set. The ANCHOR travels with each:
        // the same minute measured at the live edge and around the pointer are two periods.
        let wanted_keys = if live {
            st.chart_labels.volume_spans()
        } else {
            Vec::new()
        };
        // On a trade window the measuring captions are answered by the pointer path from the
        // replay (`sync_replay_cursor_volumes`), and what it files is left alone below. A frozen
        // chart without a replay keeps the old rule: nothing is read, anything held is dropped.
        let replay_owns_volumes = !live && self.trade_replay.is_some();
        // The arbitrage column, on its own gate AND its own clock. The readout asks the core venue
        // by venue — each call takes the market lock — so it is read a few times a second rather
        // than on every revision, which on a busy coin is several times that. A column of prices is
        // read by eye; the reference terminal repaints it no faster either.
        let wants_arb = live && st.chart_labels.any_drawn(|f| f == LabelField::ArbColumn);
        let arb_now_ms = recheck_ms;
        // The clock only advances while something counts down with it, and it is quantized so an
        // idle chart re-formats its captions when the printed figure moves rather than once per
        // market revision. The rule lives on the configuration — see `countdown_clock_ms` — because
        // the frame path ticks the same clock and the two must not drift.
        let countdown_now_ms = st
            .chart_labels
            .countdown_clock_ms(st.chart_tf_ms, now as i64)
            .unwrap_or(0);
        for (idx, _) in &layout {
            // The market name is cloned only when a caption is actually going to read the snapshot;
            // this loop runs per pane on every market revision.
            let readout = wants_deltas
                .then(|| {
                    let target = st
                        .panes
                        .get(*idx)
                        .and_then(|pr| pr.core.map(|core| (core, pr.market.clone())))?;
                    source.market_ticker(target.0, &target.1)
                })
                .flatten();
            // Resolved once for the three readouts below rather than per readout: each clones the
            // market name, and this loop runs per pane on every market revision.
            let target = (wants_context
                || wants_figures
                || wants_windows
                || wants_arb
                || !wanted_keys.is_empty())
            .then(|| {
                st.panes
                    .get(*idx)
                    .and_then(|pr| pr.core.map(|core| (core, pr.market.clone())))
            })
            .flatten();
            let context = target
                .as_ref()
                .filter(|_| wants_context)
                .and_then(|(core, market)| source.market_context(*core, market));
            let figures = target
                .as_ref()
                .filter(|_| wants_figures)
                .and_then(|(core, market)| {
                    let owner = source.market_figures(*core, market, wants_session);
                    let widened = self.trade_history_cores.as_ref().filter(|cores| {
                        wants_admitted_money && cores.owner == *core && cores.admitted.len() > 1
                    });
                    let Some(cores) = widened else {
                        return owner;
                    };
                    let mut owner = owner.unwrap_or_default();
                    if owner.base_currency.is_none() {
                        owner.base_currency = source.traded_quote(*core);
                    }
                    Some(sum_admitted_session_figures(
                        owner,
                        cores
                            .admitted
                            .iter()
                            .filter(|admitted| **admitted != *core)
                            .filter_map(|admitted| {
                                source.market_figures(*admitted, market, wants_session)
                            }),
                    ))
                });
            // Same clock as the volume captions below: `market_windows` walks retained buckets,
            // and a busy coin revises several times a second. Hold the last readout inside the
            // period; a new market reads immediately.
            let windows = if !wants_windows {
                WindowPull::Off
            } else if let Some((core, market)) = target.as_ref() {
                let due = st.panes.get(*idx).is_none_or(|pr| {
                    retained_caption_due(
                        pr.label_windows_read_ms,
                        arb_now_ms,
                        &pr.label_windows_market,
                        market,
                    )
                });
                if due {
                    WindowPull::Read {
                        market: market.clone(),
                        value: source.market_windows(*core, market),
                    }
                } else {
                    WindowPull::Hold
                }
            } else {
                WindowPull::Read {
                    market: String::new(),
                    value: None,
                }
            };
            // The pointer's own moment on THIS pane, quantized so a pixel of mouse travel is not a
            // new period. `None` on every pane the pointer is not over, which is what makes a
            // measuring caption there print its dash.
            let cursor_ms = wanted_keys
                .iter()
                .any(|key| key.anchor == LabelAnchor::Cursor)
                .then(|| st.pane_cursor_unix_ms(*idx))
                .flatten();
            let wanted_spans = resolve_span_keys(&wanted_keys, cursor_ms);
            // On the arbitrage column's clock, and for the same reason: a span longer than the
            // protocol's own rolling buckets is answered by walking retained rows, and nobody reads
            // a volume figure faster than a few times a second. The whole SET is refreshed or none
            // of it is, so the sides and their total on one chart always describe one instant.
            let volumes = target
                .as_ref()
                .filter(|_| !wanted_spans.is_empty())
                .filter(|(_, market)| {
                    st.panes.get(*idx).is_none_or(|pr| {
                        pr.label_volume_market != *market
                            // Compared as a SET: the pointer path files its own periods back
                            // alongside the live-edge ones, and an order that happened to differ
                            // would look like a changed configuration and skip the throttle.
                            || !same_period_set(&pr.label_volume_spans, &wanted_spans)
                            || arb_now_ms - pr.label_volume_read_ms >= ARB_READ_PERIOD_MS
                    })
                })
                .map(|(core, market)| {
                    // Measured rather than assumed: this is the one path in the caption sync that
                    // can walk retained rows, and `volume_read_us` is what says whether it is what
                    // a reader felt while dragging the chart.
                    let (rows, liq) =
                        read_volume_sets(source, *core, market, &wanted_keys, cursor_ms);
                    (market.clone(), rows, liq)
                });
            let arb = target
                .as_ref()
                .filter(|_| wants_arb)
                .filter(|(_, market)| {
                    st.panes.get(*idx).is_none_or(|pr| {
                        // The throttle applies to the SAME market only: a pane that just switched
                        // coins reads immediately, or it would show the previous coin's prices for
                        // as long as the period lasts.
                        pr.label_arb_market != *market
                            || arb_now_ms - pr.label_arb_read_ms >= ARB_READ_PERIOD_MS
                    })
                })
                .map(|(core, market)| {
                    (
                        market.clone(),
                        source.market_arb(*core, market).unwrap_or_default(),
                    )
                });
            if let Some(pr) = st.panes.get_mut(*idx) {
                if let Some((market, arb)) = arb {
                    pr.label_arb = arb;
                    pr.label_arb_read_ms = arb_now_ms;
                    pr.label_arb_market = market;
                } else if !wants_arb && !pr.label_arb.is_empty() {
                    // The column was switched off: drop what it held, or the quotes would sit in
                    // the pane forever and come back stale the moment it is switched on again.
                    pr.label_arb.clear();
                    pr.label_arb_read_ms = 0;
                    pr.label_arb_market.clear();
                }
                // A trade window's measuring captions belong to the pointer path, which answers
                // them from the replay (`sync_replay_cursor_volumes`); this path reads nothing there
                // and must not reset or clear what that path filed, or every market revision would
                // put the window's figures back to a dash until the mouse moved.
                if !replay_owns_volumes {
                    pr.label_cursor_ms = cursor_ms;
                }
                if let Some((market, rows, liq)) = volumes {
                    pr.label_volumes = rows;
                    pr.label_liquidations = liq;
                    pr.label_volume_read_ms = arb_now_ms;
                    pr.label_volume_market = market;
                    pr.label_volume_spans.clear();
                    pr.label_volume_spans.extend_from_slice(&wanted_spans);
                } else if !replay_owns_volumes
                    && wanted_spans.is_empty()
                    && !pr.label_volumes.is_empty()
                {
                    // Switched off, like the column above: held figures would come back stale the
                    // moment a volume caption was switched on again.
                    pr.label_volumes.clear();
                    pr.label_liquidations.clear();
                    pr.label_volume_read_ms = 0;
                    pr.label_volume_market.clear();
                    pr.label_volume_spans.clear();
                }
                pr.delta_1h = readout.map(|r| r.delta_1h_pct);
                pr.delta_24h = readout.map(|r| r.delta_24h_pct);
                pr.label_context = context;
                pr.label_figures = figures;
                apply_window_pull(
                    &mut pr.label_windows,
                    &mut pr.label_windows_read_ms,
                    &mut pr.label_windows_market,
                    windows,
                    arb_now_ms,
                );
                pr.label_now_ms = countdown_now_ms;
            }
            // Captions are formatted HERE, on a revision. The frame path formats them too, but
            // only for the countdown captions and only when their quantized clock moves — see
            // `ChartDataState::tick_countdown_captions`.
            if st.refresh_pane_labels(*idx) {
                text_changed = true;
            }
        }
        for (idx, was_active) in was_active.into_iter().enumerate() {
            if was_active && !st.panes.get(idx).is_some_and(|pr| pr.active) {
                pixels_changed = true;
            }
        }
        let mut prev_cursor_params = std::mem::take(&mut st.cursor_params_scratch);
        prev_cursor_params.clear();
        prev_cursor_params.extend(st.panes.iter().map(|pr| pr.cursor_params));
        st.sync_cursor_params();
        let cursor_changed = (st.cursor.is_some() || st.ghost_price.is_some())
            && st
                .panes
                .iter()
                .zip(prev_cursor_params.iter())
                .any(|(pr, prev)| pr.cursor_params != *prev);
        st.cursor_params_scratch = prev_cursor_params;
        if pixels_changed || (book_changed && PlatformLayers::BOOK_IN_BASE) {
            st.base_dirty = true;
        }
        if pixels_changed || cursor_changed || text_changed || book_changed || overlay_changed {
            st.needs_present = true;
        }
        drop(container);
        drop(st);
        self.last_prepared_market_sig =
            prepared_sig.unwrap_or_else(|| self.source_market_signature(source));
        self.view_dirty = false;
        self.last_volume_prepared_rev = volume_revision;
        // Last, with the panes' prices fresh: the auto lines' kept set, sides, events and captions
        // follow the price. Gated inside on the price having moved.
        self.auto_figures_on_price();
    }
}

/// Sum the two account-money caption figures over admitted cores in the owner's base currency.
///
/// `core_pnl` remains in that base currency, while `session` has already been valued in USDT by
/// `market_figures`; both still require a matching base so a coin-margined core is never mixed into
/// a stablecoin owner's total. A missing figure contributes nothing rather than becoming zero.
///
/// Args:
///     owner: The pane's own readout, whose other figures and base currency are preserved.
///     admitted: Readouts from the other cores in the existing admitted-history set.
///
/// Returns:
///     The owner readout with only `core_pnl` and `session` replaced by their compatible sums.
fn sum_admitted_session_figures(
    mut owner: MarketFiguresReadout,
    admitted: impl IntoIterator<Item = MarketFiguresReadout>,
) -> MarketFiguresReadout {
    let mut core_pnl = owner.core_pnl;
    let mut session = owner.session;
    for other in admitted {
        let same_unit = match (&owner.base_currency, &other.base_currency) {
            (Some(owner), Some(other)) => owner.trim().eq_ignore_ascii_case(other.trim()),
            _ => false,
        };
        if !same_unit {
            continue;
        }
        if let Some(value) = other.core_pnl {
            core_pnl = Some(core_pnl.unwrap_or(0.0) + value);
        }
        if let Some(value) = other.session {
            session = Some(session.unwrap_or(0.0) + value);
        }
    }
    owner.core_pnl = core_pnl;
    owner.session = session;
    owner
}

#[cfg(test)]
mod tests;

/// Frozen replay lines follow provider changes and archive merges, never live tick metadata.
fn history_signature(revisions: Option<moon_core::market::MarketRevisions>, replay: bool) -> u64 {
    let mut sig = 0xcbf29ce4_84222325u64;
    if let Some(revs) = revisions {
        sig = mix_sig(sig, revs.provider);
        sig = mix_sig(sig, revs.generation);
        if replay {
            sig = mix_sig(sig, revs.archive);
        } else {
            sig = mix_sig(sig, revs.history);
            sig = mix_sig(sig, revs.meta);
        }
    }
    sig
}

/// Retry local readiness at its deadline even when a quiet replay's source signature is stable.
pub(super) fn replay_price_retry_due(retry_at: Option<Instant>, now: Instant) -> bool {
    retry_at.is_some_and(|at| now >= at)
}

/// Missing readers remain pending even when their archive revision already matches the cache.
fn next_replay_price_retry(
    read: Option<moon_core::market::ReplayPriceLinesRead>,
    now: Instant,
) -> Option<Instant> {
    read.map_or(Some(now + Duration::from_millis(250)), |read| read.retry_at)
}

/// One placed mini-candle as a candle instance: the range is the body (open and close are its
/// ends, ordered by direction so the layer colours it), no volume, and its actual duration.
fn path_bar_gpu(bar: &moon_chart::open_candle_path::PathBar) -> CandleGpu {
    let (open, close) = if bar.rising {
        (bar.low, bar.high)
    } else {
        (bar.high, bar.low)
    };
    CandleGpu {
        t_open_rel: bar.t_open_rel,
        open,
        high: bar.high,
        low: bar.low,
        close,
        volume: 0.0,
        tf_rel: bar.duration_ms,
    }
}
