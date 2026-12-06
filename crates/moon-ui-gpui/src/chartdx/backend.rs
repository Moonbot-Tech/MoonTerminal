//! Platform GPU layer bundle. The chart orchestrator owns one `PlatformLayers`
//! per pane and feeds it backend-neutral data; this module maps that data to
//! the current native GPUI backend.

use moon_chart::layers::{LineInstance, MarkerInstance, SegInstance, ZoneInstance};
use moon_core::data::{LevelInstance, PriceLinePoint};

use super::types::{
    BackgroundParams, BookStyle, CandleGpu, CandleStyleGpu, ChartCross, ChartViewGpu, CursorParams,
    GridParams, HvolRowGpu, HvolStyleGpu, MarkerGpu, PriceStyleGpu, ReadoutRect, SideVolumeGpu,
    TickStyleGpu, VolumeStyleGpu,
};

#[cfg(target_os = "macos")]
use super::metal_backend::MetalLayers;
#[cfg(target_os = "linux")]
use super::wgpu_backend::WgpuLayers;

#[cfg(windows)]
use super::{
    background::{BACKGROUND_3DLOGO_PNG, BackgroundLayer},
    candles::CandleLayer,
    combo::ComboLayer,
    cursor::CursorLayer,
    grid::GridLayer,
    hvol::HvolLayer,
    orderbook::OrderBookLayer,
    readout::ReadoutLayer,
    side_volume::SideVolumeLayer,
    userdata::UserDataLayer,
};

#[cfg(windows)]
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView,
};

pub struct PlatformLayers {
    #[cfg(windows)]
    background: BackgroundLayer,
    #[cfg(windows)]
    candles: CandleLayer,
    /// The open candle's five-second path, drawn over its hidden body left of the raw dots.
    #[cfg(windows)]
    path_candles: CandleLayer,
    #[cfg(windows)]
    side_volume: SideVolumeLayer,
    #[cfg(windows)]
    hvol: HvolLayer,
    #[cfg(windows)]
    combo: ComboLayer,
    #[cfg(windows)]
    grid: GridLayer,
    #[cfg(windows)]
    cursor: CursorLayer,
    #[cfg(windows)]
    readout: ReadoutLayer,
    #[cfg(windows)]
    orderbook: OrderBookLayer,
    #[cfg(windows)]
    userdata: UserDataLayer,
    #[cfg(target_os = "linux")]
    wgpu: WgpuLayers,
    #[cfg(target_os = "macos")]
    metal: MetalLayers,
}

impl PlatformLayers {
    /// Whether the order book is drawn inside the cached base, so a book-only change must rebake
    /// that base. Metal keeps its book bitmap outside it and blits it on every present.
    pub const BOOK_IN_BASE: bool = !cfg!(target_os = "macos");

    /// Whether this backend retains the marker buffer so a hover can patch arrows in place.
    ///
    /// Returns:
    ///     `true` on DX11 and Metal, `false` on every backend whose `patch_markers` declines.
    pub const fn can_patch_markers() -> bool {
        cfg!(any(windows, target_os = "macos"))
    }

    /// Borrow tick candidates in a time window, including pending native uploads.
    /// All backends bound candidates by the ring's observed lateness before consumer predicates.
    pub(super) fn tick_samples(&self, from: f64, to: f64) -> impl Iterator<Item = &ChartCross> {
        #[cfg(windows)]
        {
            self.combo.tick_samples(from, to)
        }
        #[cfg(target_os = "linux")]
        {
            self.wgpu
                .tick_samples(from, to)
                .filter(move |c| f64::from(c.time_rel) >= from && f64::from(c.time_rel) <= to)
        }
        #[cfg(target_os = "macos")]
        {
            self.metal.tick_samples(from, to)
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            std::iter::empty()
        }
    }

    /// Own a bubble request's selected tape without per-row work in the unoptimized UI crate.
    pub(super) fn tick_snapshot(&self, from: f64, to: f64) -> Vec<ChartCross> {
        #[cfg(windows)]
        {
            self.combo.tick_snapshot(from, to)
        }
        #[cfg(target_os = "linux")]
        {
            self.wgpu.tick_snapshot(from, to)
        }
        #[cfg(target_os = "macos")]
        {
            self.metal.tick_snapshot(from, to)
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = (from, to);
            Vec::new()
        }
    }

    /// Time of the oldest trade cross the pane holds, relative ms, or `None` with none held.
    ///
    /// The ring yields its rows oldest first; liquidations share it and are skipped, because the
    /// open candle's path is folded from trades alone.
    pub(super) fn oldest_trade_rel(&self) -> Option<f32> {
        self.tick_samples(f64::NEG_INFINITY, f64::INFINITY)
            .find(|c| c.side < 2)
            .map(|c| c.time_rel)
    }

    /// Return individual quote amounts without changing the native band's base-quantity scale.
    pub(super) fn nearby_tick_volumes(
        &self,
        from: f32,
        to: f32,
    ) -> [Option<moon_chart::tick_volume::TickVolumeRange>; 2] {
        moon_chart::tick_volume::nearby_ticks(
            self.tick_samples(f64::from(from), f64::from(to)).map(|c| {
                (
                    c.time_rel,
                    c.side,
                    moon_chart::tick_volume::quote_notional(c.price, c.qty),
                )
            }),
            from,
            to,
        )
    }

    pub fn new() -> Self {
        Self {
            #[cfg(windows)]
            background: BackgroundLayer::new(BACKGROUND_3DLOGO_PNG),
            #[cfg(windows)]
            candles: CandleLayer::new(),
            #[cfg(windows)]
            path_candles: CandleLayer::with_capacity(super::candles::PATH_CAPACITY),
            #[cfg(windows)]
            side_volume: SideVolumeLayer::new(),
            #[cfg(windows)]
            hvol: HvolLayer::new(),
            #[cfg(windows)]
            combo: ComboLayer::new(),
            #[cfg(windows)]
            grid: GridLayer::new(),
            #[cfg(windows)]
            cursor: CursorLayer::new(),
            #[cfg(windows)]
            readout: ReadoutLayer::new(),
            #[cfg(windows)]
            orderbook: OrderBookLayer::new(),
            #[cfg(windows)]
            userdata: UserDataLayer::new(),
            #[cfg(target_os = "linux")]
            wgpu: WgpuLayers::new(),
            #[cfg(target_os = "macos")]
            metal: MetalLayers::new(),
        }
    }

    pub fn device_gen(&self) -> u64 {
        #[cfg(windows)]
        {
            return self.combo.device_gen();
        }
        #[allow(unreachable_code)]
        0
    }

    pub fn set_combo_capacity(&mut self, cross_capacity: usize, price_line_capacity: usize) {
        #[cfg(windows)]
        self.combo.set_capacity(cross_capacity, price_line_capacity);
        #[cfg(target_os = "linux")]
        self.wgpu
            .set_combo_capacity(cross_capacity, price_line_capacity);
        #[cfg(target_os = "macos")]
        self.metal
            .set_combo_capacity(cross_capacity, price_line_capacity);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = (cross_capacity, price_line_capacity);
        }
    }

    pub fn reset_combo(&mut self, data: Vec<ChartCross>) {
        #[cfg(windows)]
        self.combo.reset(data);
        #[cfg(target_os = "linux")]
        self.wgpu.reset_combo(data);
        #[cfg(target_os = "macos")]
        self.metal.reset_combo(data);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = data;
        }
    }

    /// Whether a throttled order-book bake is due, so a frame must prepare it.
    ///
    /// Both cached-book backends own this deadline; wgpu currently draws levels without a throttle.
    pub fn book_bake_due(&self, now: std::time::Instant) -> bool {
        #[cfg(windows)]
        {
            self.orderbook.bake_due(now)
        }
        #[cfg(target_os = "macos")]
        {
            self.metal.book_bake_due(now)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = now;
            false
        }
    }

    /// Whether the combo layer holds deferred eviction damage whose full rebake is due.
    ///
    /// DX11 and Metal defer eviction damage; every other backend has nothing pending.
    pub fn combo_eviction_rebake_due(&self, now: std::time::Instant) -> bool {
        #[cfg(windows)]
        {
            self.combo.eviction_rebake_due(now)
        }
        #[cfg(target_os = "macos")]
        {
            self.metal.eviction_rebake_due(now)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = now;
            false
        }
    }

    pub fn append_combo(&mut self, data: &[ChartCross]) {
        #[cfg(windows)]
        self.combo.append(data);
        #[cfg(target_os = "linux")]
        self.wgpu.append_combo(data);
        #[cfg(target_os = "macos")]
        self.metal.append_combo(data);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = data;
        }
    }

    /// Whether appending these rows can change a cached combo bitmap.
    ///
    /// DX11 and Metal ask their combo bakes, which know both bake spans. wgpu
    /// reports damage, so it keeps the previous unconditional repaint.
    ///
    /// Args:
    ///     data: Rows about to be appended.
    ///
    /// Returns:
    ///     `false` only when DX11 or Metal can prove neither cached span is touched.
    pub fn combo_append_touches_cached_span(&self, data: &[ChartCross]) -> bool {
        #[cfg(windows)]
        {
            self.combo.append_touches_cached_span(data)
        }
        #[cfg(target_os = "macos")]
        {
            self.metal.append_touches_cached_span(data)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = data;
            true
        }
    }

    /// Fully replaces the layer's candle set from the whole composed list.
    pub fn set_candles(&mut self, data: &[CandleGpu]) {
        #[cfg(windows)]
        self.candles.set(data);
        #[cfg(target_os = "linux")]
        self.wgpu.set_candles(data);
        #[cfg(target_os = "macos")]
        self.metal.set_candles(data);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = data;
        }
    }

    /// Re-applies the whole composed list's tail from `from` on. Every backend uploads only those
    /// slots; a window that moved falls back to a full set inside the backend.
    pub fn patch_candles(&mut self, from: usize, full: &[CandleGpu]) {
        #[cfg(windows)]
        self.candles.patch(from, full);
        #[cfg(target_os = "linux")]
        self.wgpu.patch_candles(from, full);
        #[cfg(target_os = "macos")]
        self.metal.patch_candles(from, full);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = from;
            self.set_candles(full);
        }
    }

    /// Fully replaces the open candle's mini-candle path.
    pub fn set_path_candles(&mut self, data: &[CandleGpu]) {
        #[cfg(windows)]
        self.path_candles.set(data);
        #[cfg(target_os = "linux")]
        self.wgpu.set_path_candles(data);
        #[cfg(target_os = "macos")]
        self.metal.set_path_candles(data);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = data;
        }
    }

    /// Re-applies the path's tail from `from` on: newly folded mini-candles only.
    pub fn patch_path_candles(&mut self, from: usize, full: &[CandleGpu]) {
        #[cfg(windows)]
        self.path_candles.patch(from, full);
        #[cfg(target_os = "linux")]
        self.wgpu.patch_path_candles(from, full);
        #[cfg(target_os = "macos")]
        self.metal.patch_path_candles(from, full);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = from;
            self.set_path_candles(full);
        }
    }

    /// Idempotently sets the path layer's style (the candle style without zones).
    pub fn set_path_style(&mut self, style: CandleStyleGpu) {
        #[cfg(windows)]
        self.path_candles.set_style(style);
        #[cfg(target_os = "linux")]
        self.wgpu.set_path_style(style);
        #[cfg(target_os = "macos")]
        self.metal.set_path_style(style);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = style;
        }
    }

    /// Idempotently sets the candle layer's mode, zone, colors, and outline style.
    pub fn set_candle_style(&mut self, style: CandleStyleGpu) {
        #[cfg(windows)]
        self.candles.set_style(style);
        #[cfg(target_os = "linux")]
        self.wgpu.set_candle_style(style);
        #[cfg(target_os = "macos")]
        self.metal.set_candle_style(style);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = style;
        }
    }

    /// Fully replaces the sides band's bucket set when its series was re-read.
    pub fn set_side_volume(&mut self, data: Vec<SideVolumeGpu>) {
        #[cfg(windows)]
        self.side_volume.set(data);
        #[cfg(target_os = "linux")]
        self.wgpu.set_side_volume(data);
        #[cfg(target_os = "macos")]
        self.metal.set_side_volume(data);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = data;
        }
    }

    /// Fully replaces the horizontal volumes' row set when the profile moved.
    pub fn set_hvol(&mut self, data: Vec<HvolRowGpu>) {
        #[cfg(windows)]
        self.hvol.set(data);
        #[cfg(target_os = "linux")]
        self.wgpu.set_hvol(data);
        #[cfg(target_os = "macos")]
        self.metal.set_hvol(data);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = data;
        }
    }

    /// Idempotently sets the horizontal volumes' zone, colours, kind and normalisation.
    pub fn set_hvol_style(&mut self, style: HvolStyleGpu) {
        #[cfg(windows)]
        self.hvol.set_style(style);
        #[cfg(target_os = "linux")]
        self.wgpu.set_hvol_style(style);
        #[cfg(target_os = "macos")]
        self.metal.set_hvol_style(style);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = style;
        }
    }

    /// Idempotently sets the bottom-volume band style, height, opacity and normalisation.
    ///
    /// One struct for both band layers: the style id in it decides whether the candle layer or the
    /// sides layer draws, so they can never both draw or both stay silent.
    pub fn set_volume_style(&mut self, style: VolumeStyleGpu) {
        #[cfg(windows)]
        self.candles.set_volume_style(style);
        #[cfg(windows)]
        self.side_volume.set_style(style);
        #[cfg(target_os = "linux")]
        self.wgpu.set_volume_style(style);
        #[cfg(target_os = "macos")]
        self.metal.set_volume_style(style);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = style;
        }
    }

    /// Idempotently sets the last/mark price-line colours and thickness.
    pub fn set_price_style(&mut self, style: PriceStyleGpu) {
        #[cfg(windows)]
        self.combo.set_price_style(style);
        #[cfg(target_os = "linux")]
        self.wgpu.set_price_style(style);
        #[cfg(target_os = "macos")]
        self.metal.set_price_style(style);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = style;
        }
    }

    /// Idempotently sets the trade-tick colours and invalidates baked history.
    pub fn set_tick_style(&mut self, style: TickStyleGpu) {
        #[cfg(windows)]
        self.combo.set_tick_style(style);
        #[cfg(target_os = "linux")]
        self.wgpu.set_tick_style(style);
        #[cfg(target_os = "macos")]
        self.metal.set_tick_style(style);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = style;
        }
    }

    /// Appends newly drained points to the price lines. DX11 and Metal upload only those; wgpu
    /// takes the full lines, exactly as a set.
    pub fn append_price_lines(
        &mut self,
        last_new: &[PriceLinePoint],
        mark_new: &[PriceLinePoint],
        last_full: &[PriceLinePoint],
        mark_full: &[PriceLinePoint],
    ) {
        #[cfg(windows)]
        {
            let _ = (last_full, mark_full);
            self.combo.append_price_lines(last_new, mark_new);
        }
        #[cfg(target_os = "macos")]
        {
            let _ = (last_full, mark_full);
            self.metal.append_price_lines(last_new, mark_new);
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = (last_new, mark_new);
            self.set_price_lines(last_full, mark_full);
        }
    }

    pub fn set_price_lines(&mut self, last: &[PriceLinePoint], mark: &[PriceLinePoint]) {
        #[cfg(windows)]
        self.combo.set_price_lines(last, mark);
        #[cfg(target_os = "linux")]
        self.wgpu.set_price_lines(last, mark);
        #[cfg(target_os = "macos")]
        self.metal.set_price_lines(last, mark);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = (last, mark);
        }
    }

    /// Queue order-book levels; `immediate` bakes them this frame on backends that throttle.
    pub fn set_orderbook(&mut self, levels: &[LevelInstance], immediate: bool) {
        #[cfg(windows)]
        self.orderbook.set(levels, immediate);
        #[cfg(target_os = "linux")]
        self.wgpu.set_orderbook(levels.to_vec());
        #[cfg(target_os = "macos")]
        self.metal.set_orderbook(levels, immediate);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = levels;
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        let _ = immediate;
    }

    /// Vertical margin the order-book bitmap bakes beyond the zone; zero where the backend
    /// rebakes on every window change.
    pub fn book_v_margin_px(&self, bh: f32) -> f32 {
        #[cfg(windows)]
        {
            super::orderbook::book_v_margin_px(bh)
        }
        #[cfg(target_os = "macos")]
        {
            super::metal_backend::book_v_margin_px(bh)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = bh;
            0.0
        }
    }

    /// Rewrite already-uploaded userdata markers by index, without a full `set_userdata`.
    ///
    /// DX11 and Metal retain a CPU copy of the marker buffer. wgpu answers `false`, and the
    /// caller then rebuilds the whole union as before.
    ///
    /// Returns:
    ///     Whether the patch was applied.
    pub fn patch_markers(&mut self, patches: &[(u32, MarkerInstance)]) -> bool {
        #[cfg(windows)]
        {
            self.userdata.patch_markers(patches)
        }
        #[cfg(target_os = "macos")]
        {
            self.metal.patch_markers(patches)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = patches;
            false
        }
    }

    /// Replace the trade clusters, drawn with the marker glyph under the order geometry and
    /// uploaded on their own so the moving tape never re-uploads the orders. Conversion is done
    /// by the background job; return the previous buffer for release away from the UI thread.
    pub fn set_clusters(&mut self, clusters: Vec<MarkerGpu>) -> Vec<MarkerGpu> {
        #[cfg(windows)]
        {
            self.userdata.set_clusters(clusters)
        }
        #[cfg(target_os = "linux")]
        {
            self.wgpu.set_clusters(clusters)
        }
        #[cfg(target_os = "macos")]
        {
            self.metal.set_clusters(clusters)
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = clusters;
            Vec::new()
        }
    }

    /// Replace the current-price level (#1497), `None` for none. Every backend draws it with its
    /// horizontal-line pipeline from a one-slot buffer of its own, over the base blit, so neither
    /// the order geometry nor the base cache is touched. When it changes is decided once, in
    /// `moon_chart::price_level::level_update`.
    pub fn set_price_level(&mut self, level: Option<&LineInstance>) {
        #[cfg(windows)]
        self.userdata.set_level(level);
        #[cfg(target_os = "linux")]
        self.wgpu.set_price_level(level);
        #[cfg(target_os = "macos")]
        self.metal.set_price_level(level);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = level;
        }
    }

    pub fn set_userdata(
        &mut self,
        zones: &[ZoneInstance],
        hlines: &[LineInstance],
        segs: &[SegInstance],
        markers: &[MarkerInstance],
    ) {
        #[cfg(windows)]
        self.userdata.set(zones, hlines, segs, markers);
        #[cfg(target_os = "linux")]
        self.wgpu.set_userdata(zones, hlines, segs, markers);
        #[cfg(target_os = "macos")]
        self.metal.set_userdata(zones, hlines, segs, markers);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = (zones, hlines, segs, markers);
        }
    }

    /// Prepare native layers and report a changed book bitmap embedded in the outer base cache.
    #[cfg(windows)]
    pub fn prepare_d3d(
        &mut self,
        view: &ChartViewGpu,
        orderbook_view: &ChartViewGpu,
        book_style: &BookStyle,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        gpu: &gpui::RawGpuAccess,
    ) -> bool {
        self.candles.prepare(device, context, gpu);
        self.path_candles.prepare(device, context, gpu);
        self.side_volume.prepare(device, context, gpu);
        self.hvol.prepare(device, context, gpu);
        self.combo.prepare(view, device, context, gpu);
        let book_changed = self
            .orderbook
            .prepare(orderbook_view, book_style, device, context, gpu);
        self.userdata.prepare(device, context, gpu);
        book_changed
    }

    #[cfg(target_os = "linux")]
    pub fn prepare_wgpu(
        &mut self,
        view: &ChartViewGpu,
        background_params: &BackgroundParams,
        grid_params: &GridParams,
        cursor_params: &CursorParams,
        orderbook_view: &ChartViewGpu,
        book_style: &BookStyle,
        gpu: &gpui::RawGpuAccess,
        rebuild_base: bool,
    ) -> anyhow::Result<()> {
        self.wgpu.prepare(
            view,
            background_params,
            grid_params,
            cursor_params,
            orderbook_view,
            book_style,
            gpu,
            rebuild_base,
        )
    }

    #[cfg(target_os = "macos")]
    pub fn prepare_metal(
        &mut self,
        view: &ChartViewGpu,
        background_params: &BackgroundParams,
        grid_params: &GridParams,
        cursor_params: &CursorParams,
        orderbook_view: &ChartViewGpu,
        book_style: &BookStyle,
        gpu: &gpui::RawGpuAccess,
        rebuild_base: bool,
    ) -> anyhow::Result<()> {
        self.metal.prepare(
            view,
            background_params,
            grid_params,
            cursor_params,
            orderbook_view,
            book_style,
            gpu,
            rebuild_base,
        )
    }

    #[cfg(target_os = "linux")]
    pub fn needs_base_cache(&self, gpu: &gpui::RawGpuAccess) -> bool {
        self.wgpu.needs_base_cache(gpu)
    }

    #[cfg(target_os = "macos")]
    pub fn needs_base_cache(&self, gpu: &gpui::RawGpuAccess) -> bool {
        self.metal.needs_base_cache(gpu)
    }

    #[cfg(windows)]
    pub fn render_base_d3d(
        &mut self,
        view: &ChartViewGpu,
        background_params: &BackgroundParams,
        grid_params: &GridParams,
        orderbook_view: &ChartViewGpu,
        _book_style: &BookStyle,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        rtv: &ID3D11RenderTargetView,
        gpu: &gpui::RawGpuAccess,
        panel_clip: [f32; 4],
    ) {
        // Per-layer draw counters: bump each layer once per presentation.
        crate::diag::bump(&crate::diag::CHART_BG_DRAW);
        self.background
            .render(background_params, device, context, rtv, gpu);
        crate::diag::bump(&crate::diag::CHART_GRID_DRAW);
        self.grid.render(grid_params, device, context, rtv, gpu);
        // Zones come AFTER the grid, not before it: the grid pass paints the plot's background
        // across its whole rect (`grid.hlsl`, alpha = `g_bg_alpha`, which is 1 whenever the photo
        // backdrop is off — its default), so anything drawn between the background layer and the
        // grid is erased. Measured: an order zone drawn before the grid never reached the screen.
        // Unconditional on purpose — with a backdrop the grid draws lines only, and a fill over
        // them is what every charting package does. Still below the candles, where a band belongs.
        self.userdata.render_zones(view, context, rtv, gpu);
        // The horizontal volumes BEFORE the candles, like the bottom band: laid over the plot they
        // must sit under the bodies and the crosses; carved out beside it the order is moot, as
        // nothing else draws in their zone.
        self.hvol.render(view, context, rtv, gpu, panel_clip);
        // Draw candles below trade crosses; the combo layer is blitted on top.
        crate::diag::bump(&crate::diag::CHART_CANDLE_DRAW);
        self.candles.render(view, context, rtv, gpu, panel_clip);
        self.path_candles
            .render(view, context, rtv, gpu, panel_clip);
        // The bought/sold half AFTER the candle layer: it covers the candle band's bucket that
        // straddles the split boundary, and its translucent fill over a body is the reference
        // terminal's look too.
        self.side_volume.render(view, context, rtv, gpu, panel_clip);
        crate::diag::bump(&crate::diag::CHART_COMBO_DRAW);
        self.combo.render(view, context, rtv, gpu, panel_clip);
        crate::diag::bump(&crate::diag::CHART_BOOK_DRAW);
        self.orderbook
            .render(orderbook_view, context, rtv, gpu, panel_clip);
        // The bench has no trade ring, so on it the sides band is what says "something drew".
        if self.combo.has_data() || self.side_volume.has_data() {
            super::gpu::debug_dump_rtv_once(device, context, rtv);
        }
    }

    #[cfg(windows)]
    pub fn render_userdata_lines_d3d(
        &mut self,
        view: &ChartViewGpu,
        context: &ID3D11DeviceContext,
        rtv: &ID3D11RenderTargetView,
        gpu: &gpui::RawGpuAccess,
    ) {
        crate::diag::bump(&crate::diag::CHART_USER_DRAW);
        self.userdata.render_lines(view, context, rtv, gpu);
    }

    #[cfg(windows)]
    pub fn render_cursor_d3d(
        &mut self,
        cursor_params: &CursorParams,
        readout_rects: &[ReadoutRect],
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        rtv: &ID3D11RenderTargetView,
        gpu: &gpui::RawGpuAccess,
    ) {
        if cursor_params.enabled > 0.0 {
            crate::diag::bump(&crate::diag::CHART_CURSOR_DRAW);
        }
        self.cursor.render(cursor_params, device, context, rtv, gpu);
        self.readout
            .render(readout_rects, device, context, rtv, gpu);
    }

    #[cfg(target_os = "linux")]
    pub fn render_wgpu(
        &mut self,
        view: &ChartViewGpu,
        pane_bounds: [f32; 4],
        background_params: &BackgroundParams,
        grid_params: &GridParams,
        cursor_params: &CursorParams,
        readout_rects: &[ReadoutRect],
        orderbook_view: &ChartViewGpu,
        gpu: &gpui::RawGpuAccess,
    ) -> anyhow::Result<()> {
        self.wgpu.render(
            view,
            pane_bounds,
            background_params,
            grid_params,
            cursor_params,
            readout_rects,
            orderbook_view,
            gpu,
        )
    }

    #[cfg(target_os = "macos")]
    pub fn render_metal(
        &mut self,
        view: &ChartViewGpu,
        pane_bounds: [f32; 4],
        background_params: &BackgroundParams,
        grid_params: &GridParams,
        cursor_params: &CursorParams,
        readout_rects: &[ReadoutRect],
        orderbook_view: &ChartViewGpu,
        gpu: &gpui::RawGpuAccess,
    ) -> anyhow::Result<()> {
        self.metal.render(
            view,
            pane_bounds,
            background_params,
            grid_params,
            cursor_params,
            readout_rects,
            orderbook_view,
            gpu,
        )
    }
}
