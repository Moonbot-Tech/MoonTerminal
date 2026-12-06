//! `WgpuLayers` layer data: combo ring, price lines, order book, user data, and volume scale.

use super::*;
use crate::chartdx::types::CandleGpu;
use crate::chartdx::userdata_diff::{UserdataDirty, replace_pod};

impl WgpuLayers {
    /// Creates empty GPU resources with retained default appearance.
    pub fn new() -> Self {
        Self {
            device_generation: 0,
            format: None,
            pipelines: None,
            background_texture: None,
            prepared_binds: None,
            base_cache: BaseCache::default(),
            combo_texture: None,
            combo_dirty_ranges: Vec::new(),
            crosses: Vec::new(),
            cross_head: 0,
            cross_count: 0,
            tick_time_order: moon_chart::tick_volume::TickTimeOrder::default(),
            last_line: Vec::new(),
            mark_line: Vec::new(),
            combo_capacity: MIN_COMBO_CAPACITY,
            price_line_capacity: MIN_COMBO_CAPACITY,
            candles: CandleWindow::new(usize::MAX),
            candle_style: CandleStyleGpu::default(),
            path_candles: CandleWindow::new(usize::MAX),
            path_style: CandleStyleGpu::default(),
            sides: Vec::new(),
            hvol: Vec::new(),
            hvol_style: HvolStyleGpu::default(),
            levels: Vec::new(),
            zones: Vec::new(),
            hlines: Vec::new(),
            segs: Vec::new(),
            markers: Vec::new(),
            clusters: Vec::new(),
            clusters_dirty: true,
            price_level: Vec::new(),
            price_level_dirty: true,
            volume_buy_max: 1e-6,
            volume_sell_max: 1e-6,
            bg_uniform: BufferSlot::default(),
            grid_uniform: BufferSlot::default(),
            cursor_uniform: BufferSlot::default(),
            readout_rect_buffer: BufferSlot::default(),
            view_uniform: BufferSlot::default(),
            combo_view_uniform: BufferSlot::default(),
            book_view_uniform: BufferSlot::default(),
            book_style_uniform: BufferSlot::default(),
            cross_buffer: BufferSlot::default(),
            last_line_buffer: BufferSlot::default(),
            mark_line_buffer: BufferSlot::default(),
            price_style_uniform: BufferSlot::default(),
            tick_style_uniform: BufferSlot::default(),
            price_style: PriceStyleGpu::default(),
            tick_style: TickStyleGpu::default(),
            level_buffer: BufferSlot::default(),
            zone_buffer: BufferSlot::default(),
            hline_buffer: BufferSlot::default(),
            seg_buffer: BufferSlot::default(),
            marker_buffer: BufferSlot::default(),
            cluster_buffer: BufferSlot::default(),
            price_level_buffer: BufferSlot::default(),
            candle_buffer: BufferSlot::default(),
            candle_style_uniform: BufferSlot::default(),
            path_buffer: BufferSlot::default(),
            path_style_uniform: BufferSlot::default(),
            volume_style_uniform: BufferSlot::default(),
            volume_style: VolumeStyleGpu::default(),
            side_buffer: BufferSlot::default(),
            hvol_buffer: BufferSlot::default(),
            hvol_style_uniform: BufferSlot::default(),
            combo_buffers_dirty: true,
            combo_upload_whole: true,
            price_line_buffers_dirty: true,
            book_buffer_dirty: true,
            zones_dirty: true,
            hlines_dirty: true,
            segs_dirty: true,
            markers_dirty: true,
            candle_buffers_dirty: true,
            path_buffers_dirty: true,
            side_buffer_dirty: true,
            hvol_buffers_dirty: true,
        }
    }

    /// Replaces the horizontal volumes' samples when they are retaken.
    ///
    /// The zone resides in the base cache, so this invalidates it for rebaking.
    pub fn set_hvol(&mut self, data: Vec<HvolRowGpu>) {
        self.hvol = data;
        self.hvol_buffers_dirty = true;
        self.base_cache.valid = false;
    }

    /// Idempotently sets the horizontal volumes' zone, colours, kind and normalisation.
    pub fn set_hvol_style(&mut self, style: HvolStyleGpu) {
        if self.hvol_style != style {
            self.hvol_style = style;
            self.hvol_buffers_dirty = true;
            self.base_cache.valid = false;
        }
    }

    /// Replaces the sides band's bucket set when its series is re-read.
    ///
    /// The band resides in the base cache, so this invalidates it for rebaking.
    pub fn set_side_volume(&mut self, data: Vec<SideVolumeGpu>) {
        self.sides = data;
        self.side_buffer_dirty = true;
        self.base_cache.valid = false;
    }

    /// Replaces the complete candle set when the series revision changes.
    ///
    /// Candles reside in the base cache, so this invalidates it for rebaking. The GPU buffer
    /// itself is uploaded from the window, which may be a full write or a tail range.
    pub fn set_candles(&mut self, data: &[CandleGpu]) {
        self.candles.set(data);
        self.base_cache.valid = false;
    }

    /// Re-applies the composed list's tail from `from` on. Only those slots are uploaded.
    ///
    /// Candles reside in the base cache, so a tail that changed pixels still rebakes the image.
    /// The upload is the range the window reports, the same rule as DX11 and Metal.
    pub fn patch_candles(&mut self, from: usize, full: &[CandleGpu]) {
        self.candles.patch(from, full);
        self.base_cache.valid = false;
    }

    /// Replaces the open candle's mini-candle path. Lives in the base cache, which is rebaked.
    pub fn set_path_candles(&mut self, data: &[CandleGpu]) {
        self.path_candles.set(data);
        self.base_cache.valid = false;
    }

    /// Appends the path's newly folded mini-candles. Only those slots are uploaded.
    pub fn patch_path_candles(&mut self, from: usize, full: &[CandleGpu]) {
        self.path_candles.patch(from, full);
        self.base_cache.valid = false;
    }

    /// Idempotently updates the path layer's style.
    pub fn set_path_style(&mut self, style: CandleStyleGpu) {
        self.path_candles.set_style_tf(style.tf_rel_ms);
        if self.path_style != style {
            self.path_style = style;
            self.path_buffers_dirty = true;
            self.base_cache.valid = false;
        }
    }

    /// Idempotently updates candle-layer mode, zone, colors, and outline style.
    pub fn set_candle_style(&mut self, style: CandleStyleGpu) {
        self.candles.set_style_tf(style.tf_rel_ms);
        if self.candle_style != style {
            self.candle_style = style;
            self.candle_buffers_dirty = true;
            self.base_cache.valid = false;
        }
    }

    pub fn set_combo_capacity(&mut self, combo_capacity: usize, price_line_capacity: usize) {
        let combo_capacity = sanitize_capacity(combo_capacity);
        let price_line_capacity = sanitize_capacity(price_line_capacity);
        if self.combo_capacity == combo_capacity && self.price_line_capacity == price_line_capacity
        {
            return;
        }
        let ordered = ordered_cross_ring(
            &self.crosses,
            self.cross_head,
            self.cross_count,
            self.combo_capacity,
        );
        self.combo_capacity = combo_capacity;
        self.price_line_capacity = price_line_capacity;
        reset_cross_ring(
            &mut self.crosses,
            &mut self.cross_head,
            &mut self.cross_count,
            self.combo_capacity,
            &ordered,
        );
        self.refresh_tick_time_order();
        if self.crosses.len() < self.combo_capacity {
            self.crosses
                .resize(self.combo_capacity, ChartCross::zeroed());
        }
        if self.last_line.len() > self.price_line_capacity {
            self.last_line = tail_vec(&self.last_line, self.price_line_capacity);
        }
        if self.mark_line.len() > self.price_line_capacity {
            self.mark_line = tail_vec(&self.mark_line, self.price_line_capacity);
        }
        self.recalc_volume_scale();
        self.combo_buffers_dirty = true;
        self.price_line_buffers_dirty = true;
        self.combo_texture = None;
        self.combo_dirty_ranges.clear();
        self.combo_upload_whole = true;
    }

    pub fn reset_combo(&mut self, data: Vec<ChartCross>) {
        reset_cross_ring(
            &mut self.crosses,
            &mut self.cross_head,
            &mut self.cross_count,
            self.combo_capacity,
            &data,
        );
        self.tick_time_order =
            moon_chart::tick_volume::TickTimeOrder::for_reset(&self.crosses, self.cross_count);
        if self.crosses.len() < self.combo_capacity {
            self.crosses
                .resize(self.combo_capacity, ChartCross::zeroed());
        }
        self.recalc_volume_scale();
        self.combo_buffers_dirty = true;
        if let Some(tex) = self.combo_texture.as_mut() {
            tex.valid = false;
        }
        self.combo_dirty_ranges.clear();
        self.combo_upload_whole = true;
    }

    pub fn append_combo(&mut self, data: &[ChartCross]) {
        if data.is_empty() {
            return;
        }
        let before_scale = (self.volume_buy_max, self.volume_sell_max);
        let old_head = self.cross_head;
        let old_count = self.cross_count;
        let full_reset = data.len() >= self.combo_capacity;
        let evicted_ranges =
            evicted_cross_ranges(old_head, old_count, self.combo_capacity, data.len());
        let evicted_any = ranges_have_entries(&evicted_ranges);
        let evicted_scale_max =
            ranges_touch_volume_max(&self.crosses, &evicted_ranges, before_scale);
        append_cross_ring(
            &mut self.crosses,
            &mut self.cross_head,
            &mut self.cross_count,
            self.combo_capacity,
            data,
        );
        if full_reset {
            self.refresh_tick_time_order();
        } else {
            self.tick_time_order.extend(data.iter().map(|c| c.time_rel));
        }
        if self.crosses.len() < self.combo_capacity {
            self.crosses
                .resize(self.combo_capacity, ChartCross::zeroed());
        }
        if full_reset || evicted_scale_max {
            self.recalc_volume_scale();
        } else {
            self.update_volume_scale(data);
        }
        self.combo_buffers_dirty = true;
        if full_reset || evicted_any || before_scale != (self.volume_buy_max, self.volume_sell_max)
        {
            if let Some(tex) = self.combo_texture.as_mut() {
                tex.valid = false;
            }
            self.combo_dirty_ranges.clear();
            self.combo_upload_whole = true;
        } else {
            let appended = data.len().min(self.combo_capacity);
            for (start, count) in cross_append_ranges(old_head, appended, self.combo_capacity) {
                if count > 0 {
                    self.combo_dirty_ranges.push((start, count));
                }
            }
        }
    }

    /// Idempotently sets the bottom-volume band style.
    pub fn set_volume_style(&mut self, style: VolumeStyleGpu) {
        if self.volume_style != style {
            self.volume_style = style;
            self.candle_buffers_dirty = true;
            // The band is drawn in the BASE pass, so a style change with no cache
            // invalidation would not appear until something else forced a rebake.
            self.base_cache.valid = false;
        }
    }

    /// Updates tick colours and invalidates history baked with the previous style.
    pub fn set_tick_style(&mut self, style: TickStyleGpu) {
        if self.tick_style != style {
            self.tick_style = style;
            self.combo_buffers_dirty = true;
            if let Some(tex) = self.combo_texture.as_mut() {
                tex.valid = false;
            }
        }
    }

    /// Idempotently sets the price-line colours and half-width.
    pub fn set_price_style(&mut self, style: PriceStyleGpu) {
        if self.price_style != style {
            self.price_style = style;
            self.price_line_buffers_dirty = true;
        }
    }

    pub fn set_price_lines(&mut self, last: &[PriceLinePoint], mark: &[PriceLinePoint]) {
        self.last_line = tail_vec(last, self.price_line_capacity);
        self.mark_line = tail_vec(mark, self.price_line_capacity);
        self.price_line_buffers_dirty = true;
    }

    pub fn set_orderbook(&mut self, levels: Vec<LevelInstance>) {
        self.levels = levels;
        self.book_buffer_dirty = true;
        self.base_cache.valid = false;
    }

    pub fn set_userdata(
        &mut self,
        zones: &[ZoneInstance],
        hlines: &[LineInstance],
        segs: &[SegInstance],
        markers: &[MarkerInstance],
    ) {
        let zones_changed = replace_pod(&mut self.zones, zones.iter().map(zone_of).collect());
        let hlines_changed = replace_pod(&mut self.hlines, hlines.iter().map(hl_of).collect());
        let segs_changed = replace_pod(&mut self.segs, segs.iter().map(seg_of).collect());
        let markers_changed = replace_pod(&mut self.markers, markers.iter().map(mk_of).collect());
        // A second identical call must not clear a flag the GPU has not uploaded yet.
        self.zones_dirty |= zones_changed;
        self.hlines_dirty |= hlines_changed;
        self.segs_dirty |= segs_changed;
        self.markers_dirty |= markers_changed;
        // Zones are the only userdata inside the baked base. The predicate lives in
        // `UserdataDirty::base_stale` so a line or marker edit cannot grow a second copy.
        let dirty = UserdataDirty {
            zones: zones_changed,
            hlines: hlines_changed,
            segs: segs_changed,
            markers: markers_changed,
        };
        if dirty.base_stale() {
            self.base_cache.valid = false;
        }
    }

    /// Take the prepared clusters and return the previous buffer for background retirement.
    ///
    /// Clusters are drawn over the blit every frame, so a new set does not rebake the base.
    pub fn set_clusters(&mut self, clusters: Vec<MarkerGpu>) -> Vec<MarkerGpu> {
        let previous = std::mem::replace(&mut self.clusters, clusters);
        self.clusters_dirty = true;
        previous
    }

    /// Replace the current-price level; `None` draws none. Drawn over the blit every frame, so a
    /// new level does not rebake the base.
    pub fn set_price_level(&mut self, level: Option<&LineInstance>) {
        self.price_level.clear();
        self.price_level.extend(level.map(hl_of));
        self.price_level_dirty = true;
    }

    pub fn needs_base_cache(&self, gpu: &RawGpuAccess) -> bool {
        self.base_cache.needs_rebuild(gpu)
    }

    /// Drops device resources while retaining the configured appearance for reupload.
    pub(super) fn reset_gpu_objects(&mut self) {
        self.pipelines = None;
        self.background_texture = None;
        self.prepared_binds = None;
        self.base_cache = BaseCache::default();
        self.bg_uniform = BufferSlot::default();
        self.grid_uniform = BufferSlot::default();
        self.cursor_uniform = BufferSlot::default();
        self.readout_rect_buffer = BufferSlot::default();
        self.view_uniform = BufferSlot::default();
        self.combo_view_uniform = BufferSlot::default();
        self.book_view_uniform = BufferSlot::default();
        self.book_style_uniform = BufferSlot::default();
        self.cross_buffer = BufferSlot::default();
        self.last_line_buffer = BufferSlot::default();
        self.mark_line_buffer = BufferSlot::default();
        self.level_buffer = BufferSlot::default();
        self.zone_buffer = BufferSlot::default();
        self.hline_buffer = BufferSlot::default();
        self.seg_buffer = BufferSlot::default();
        self.marker_buffer = BufferSlot::default();
        self.cluster_buffer = BufferSlot::default();
        self.price_level_buffer = BufferSlot::default();
        self.candle_buffer = BufferSlot::default();
        self.candle_style_uniform = BufferSlot::default();
        self.path_buffer = BufferSlot::default();
        self.path_style_uniform = BufferSlot::default();
        self.path_buffers_dirty = true;
        self.volume_style_uniform = BufferSlot::default();
        self.side_buffer = BufferSlot::default();
        self.hvol_buffer = BufferSlot::default();
        self.hvol_style_uniform = BufferSlot::default();
        self.price_style_uniform = BufferSlot::default();
        self.tick_style_uniform = BufferSlot::default();
        self.candles.invalidate_gpu();
        self.path_candles.invalidate_gpu();
        self.combo_buffers_dirty = true;
        self.price_line_buffers_dirty = true;
        self.book_buffer_dirty = true;
        self.zones_dirty = true;
        self.hlines_dirty = true;
        self.segs_dirty = true;
        self.markers_dirty = true;
        self.candle_buffers_dirty = true;
        self.side_buffer_dirty = true;
        self.hvol_buffers_dirty = true;
    }

    /// Copy bounded candidates through optimized chart code, retaining wgpu's exact predicate.
    pub(in crate::chartdx) fn tick_snapshot(&self, from: f64, to: f64) -> Vec<ChartCross> {
        let mut samples = moon_chart::tick_volume::snapshot_crosses(
            &self.crosses,
            self.cross_head,
            self.cross_count,
            self.combo_capacity,
            None,
            &[],
            self.tick_time_order.max_lateness(),
            from,
            to,
        );
        samples.retain(|c| f64::from(c.time_rel) >= from && f64::from(c.time_rel) <= to);
        samples
    }

    /// Borrow conservative time-window candidates, preserving pending-ring chronology and ties.
    /// PlatformLayers keeps the exact final predicate, as it did before bounding this scan.
    pub(in crate::chartdx) fn tick_samples(
        &self,
        from: f64,
        to: f64,
    ) -> impl Iterator<Item = &ChartCross> {
        let samples = moon_chart::tick_volume::pending_ring(
            &self.crosses,
            self.cross_head,
            self.cross_count,
            self.combo_capacity,
            None,
            &[],
        );
        let range = moon_chart::tick_volume::tick_time_range(
            samples.len(),
            self.tick_time_order.max_lateness(),
            from,
            to,
            |index| {
                moon_chart::tick_volume::pending_ring_at(
                    &self.crosses,
                    self.cross_head,
                    self.cross_count,
                    self.combo_capacity,
                    None,
                    &[],
                    index,
                )
                .time_rel
            },
        );
        samples.skip(range.start).take(range.len())
    }

    /// Replaced storage rebuilds lateness evidence; appends extend it just like the other backends.
    fn refresh_tick_time_order(&mut self) {
        let mut order = moon_chart::tick_volume::TickTimeOrder::default();
        order.extend(
            moon_chart::tick_volume::pending_ring(
                &self.crosses,
                self.cross_head,
                self.cross_count,
                self.combo_capacity,
                None,
                &[],
            )
            .map(|c| c.time_rel),
        );
        self.tick_time_order = order;
    }

    fn recalc_volume_scale(&mut self) {
        let (buy, sell) = cross_volume_max(self.crosses.iter().take(self.cross_count));
        self.volume_buy_max = buy;
        self.volume_sell_max = sell;
    }

    fn update_volume_scale(&mut self, data: &[ChartCross]) {
        let mut max = (self.volume_buy_max, self.volume_sell_max);
        update_cross_volume_max(&mut max, data);
        self.volume_buy_max = max.0;
        self.volume_sell_max = max.1;
    }
}

fn tail_vec<T: Clone>(data: &[T], cap: usize) -> Vec<T> {
    let start = data.len().saturating_sub(cap);
    data[start..].to_vec()
}

fn sanitize_capacity(capacity: usize) -> usize {
    capacity.max(MIN_COMBO_CAPACITY)
}
