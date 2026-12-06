//! `WgpuLayers` draw methods and prepare pass for base/combo caches, cursor, and user layers.

use super::pipelines::{create_background_texture, create_pipelines};
use super::*;

impl WgpuLayers {
    pub fn render(
        &mut self,
        view: &ChartViewGpu,
        pane_bounds: [f32; 4],
        background_params: &BackgroundParams,
        grid_params: &GridParams,
        cursor_params: &CursorParams,
        readout_rects: &[ReadoutRect],
        orderbook_view: &ChartViewGpu,
        gpu: &RawGpuAccess,
    ) -> anyhow::Result<()> {
        let Some((device, queue, pass)) = (unsafe { borrow_wgpu_draw(gpu) }) else {
            anyhow::bail!("chart wgpu draw received empty wgpu raw gpu handles");
        };
        let _ = (background_params, grid_params);
        self.upload_frame_uniforms(
            device,
            queue,
            view,
            orderbook_view,
            background_params,
            grid_params,
            cursor_params,
            readout_rects,
        );
        self.prepare_bind_groups(device);
        let sc = scissor_rect(view, orderbook_view, gpu.width(), gpu.height());
        pass.set_scissor_rect(sc.0, sc.1, sc.2, sc.3);

        if self.base_cache.is_valid_for(gpu) {
            self.draw_cached_base(device, queue, pass, view, orderbook_view, gpu);
        } else {
            self.draw_base_layers(pass, sc);
            self.draw_cached_combo(device, queue, pass, view);
        }
        self.draw_price_lines_layer(pass);
        // Content excludes the axes; cursor readouts below intentionally include them.
        pass.set_scissor_rect(sc.0, sc.1, sc.2, sc.3);
        self.draw_user_layers(pass);
        let sc = bounds_scissor(pane_bounds, gpu.width(), gpu.height());
        pass.set_scissor_rect(sc.0, sc.1, sc.2, sc.3);
        self.draw_cursor_layer(pass, cursor_params, readout_rects);
        Ok(())
    }

    /// `base_sc` is the pass's own scissor, restored after the horizontal volumes draw under the
    /// scissor of their zone alone: carved out, the zone sits LEFT of the plot, outside the
    /// plot-to-book span the other layers are clipped to, and widening that span for every layer
    /// would let a candle or a cross at the plot's edge spill into the axis gutter beside it; laid
    /// over the plot, the zone's own scissor is what keeps the rows inside their strip.
    fn draw_base_layers(&self, pass: &mut wgpu::RenderPass<'_>, base_sc: (u32, u32, u32, u32)) {
        let pipelines = self.pipelines.as_ref().unwrap();
        let binds = self.prepared_binds.as_ref().unwrap();
        crate::diag::bump(&crate::diag::CHART_BG_DRAW);
        draw_pipeline(pass, &pipelines.background, &binds.bg, 6, 1);
        crate::diag::bump(&crate::diag::CHART_GRID_DRAW);
        draw_pipeline(pass, &pipelines.grid, &binds.grid, 6, 1);
        // Zones come AFTER the grid: the grid pass paints the plot's background across its whole
        // rect (`native_grid.wgsl`, alpha = `g_bg_alpha`, which is 1 whenever the photo backdrop is
        // off — its default), so a band drawn before it is erased. Unconditional on purpose: with a
        // backdrop the grid draws lines only, and a fill over them is what every charting package
        // does. Still below the candles, which is where a band belongs.
        if !self.zones.is_empty() {
            draw_pipeline(
                pass,
                &pipelines.zone,
                &binds.zone,
                6,
                self.zones.len() as u32,
            );
        }
        // The horizontal volumes BEFORE the candles, like the bottom band: laid over the plot they
        // must sit under the bodies and the crosses; carved out beside it the order is moot, as
        // nothing else draws in their zone. After the grid for the reason the zones are.
        if self.hvol_style.zone[2] >= 1.0 {
            crate::diag::bump(&crate::diag::CHART_HVOL_DRAW);
            let (l, t, w, h) = base_sc;
            let zone_sc = bounds_scissor(self.hvol_style.zone, l + w, t + h);
            pass.set_scissor_rect(zone_sc.0, zone_sc.1, zone_sc.2, zone_sc.3);
            draw_pipeline(
                pass,
                &pipelines.hvol_bg,
                &binds.hvol,
                6,
                crate::chartdx::types::HVOL_BG_INSTANCES,
            );
            if !self.hvol.is_empty() {
                draw_pipeline(
                    pass,
                    &pipelines.hvol_rows,
                    &binds.hvol,
                    12,
                    self.hvol.len() as u32,
                );
            }
            pass.set_scissor_rect(l, t, w, h);
        }
        // Candles render beneath trade crosses; combo is blitted over the base cache.
        if !self.candles.is_empty() {
            // The band draws BEFORE the bodies so the candles sit on top. The shader culls the
            // candles past the split boundary, and the sides layer below draws the band's scale
            // bracket for both halves.
            if self.volume_style.m[0] >= 0.5 {
                crate::diag::bump(&crate::diag::CHART_CANDLE_VOLUME_DRAW);
                // Hills read `candles[iid + 1]`, so they take one instance fewer.
                let bars = self.candles.len().saturating_sub(1);
                if bars > 0 {
                    draw_pipeline(pass, &pipelines.volume_bars, &binds.candle, 6, bars as u32);
                }
            }
            crate::diag::bump(&crate::diag::CHART_CANDLE_DRAW);
            draw_pipeline(
                pass,
                &pipelines.candles,
                &binds.candle,
                18,
                self.candles.len() as u32,
            );
        }
        // The open candle's mini-candle path over its hidden body; no volume band of its own.
        if !self.path_candles.is_empty() {
            draw_pipeline(
                pass,
                &pipelines.candles,
                &binds.path,
                18,
                self.path_candles.len() as u32,
            );
        }
        // The bought/sold half AFTER the candle layer: it covers the candle band's bucket that
        // straddles the split boundary, and draws the shared scale whether or not samples exist.
        if self.volume_style.m3[0] >= 0.5 {
            crate::diag::bump(&crate::diag::CHART_SIDE_VOLUME_DRAW);
            if !self.sides.is_empty() {
                draw_pipeline(
                    pass,
                    &pipelines.side_volume,
                    &binds.side,
                    12,
                    self.sides.len() as u32,
                );
            }
            draw_pipeline(
                pass,
                &pipelines.side_scale,
                &binds.side,
                6,
                moon_chart::volume_bars::VOLUME_SCALE_INSTANCES,
            );
        }
        crate::diag::bump(&crate::diag::CHART_BOOK_DRAW);
        draw_pipeline(pass, &pipelines.book_bg, &binds.book, 6, 1);
        if !self.levels.is_empty() {
            draw_pipeline(
                pass,
                &pipelines.book_bars,
                &binds.book,
                6,
                self.levels.len() as u32,
            );
        }
    }

    /// Draw one overlay pass; the diagnostic counts passes, not populated primitive buffers.
    fn draw_user_layers(&self, pass: &mut wgpu::RenderPass<'_>) {
        crate::diag::bump(&crate::diag::CHART_USER_DRAW);
        let pipelines = self.pipelines.as_ref().unwrap();
        let binds = self.prepared_binds.as_ref().unwrap();
        // The trade clusters go first: over the candles, under every order line and marker.
        if !self.clusters.is_empty() {
            draw_pipeline(
                pass,
                &pipelines.marker,
                &binds.cluster,
                6,
                self.clusters.len() as u32,
            );
        }
        // The current-price level over the candles and the clusters, under every order line.
        if !self.price_level.is_empty() {
            draw_pipeline(
                pass,
                &pipelines.hline,
                &binds.price_level,
                6,
                self.price_level.len() as u32,
            );
        }
        if !self.hlines.is_empty() {
            draw_pipeline(
                pass,
                &pipelines.hline,
                &binds.hline,
                6,
                self.hlines.len() as u32,
            );
        }
        if !self.segs.is_empty() {
            draw_pipeline(pass, &pipelines.seg, &binds.seg, 6, self.segs.len() as u32);
        }
        if !self.markers.is_empty() {
            draw_pipeline(
                pass,
                &pipelines.marker,
                &binds.marker,
                6,
                self.markers.len() as u32,
            );
        }
    }

    fn ensure_combo_texture(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        tex_w: u32,
        tex_h: u32,
        generation: u64,
    ) {
        let recreate = self
            .combo_texture
            .as_ref()
            .is_none_or(|tex| tex.w != tex_w || tex.h != tex_h || tex.generation != generation);
        if recreate {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("moon_chart_combo_cache"),
                size: wgpu::Extent3d {
                    width: tex_w,
                    height: tex_h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.combo_texture = Some(ComboTexture {
                _texture: texture,
                view,
                bind_group: None,
                blit_uniform: BufferSlot::default(),
                w: tex_w,
                h: tex_h,
                generation,
                bake_t0: 0.0,
                last_baked_head: usize::MAX,
                last_time_to_px: 0.0,
                last_price_to_px: 0.0,
                last_view_price0: 0.0,
                last_marker_half: 0.0,
                last_volume_alpha: f32::NAN,
                valid: false,
            });
        }
    }

    fn prepare_combo_cache(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        gpu: &RawGpuAccess,
        format: wgpu::TextureFormat,
        view: &ChartViewGpu,
    ) -> bool {
        if self.cross_count == 0 {
            return false;
        }
        let bw = view.bounds[2];
        let bh = view.bounds[3];
        if bw <= 0.0 || bh <= 0.0 {
            return false;
        }
        let margin_px = (bw * 0.2).max(128.0);
        let tex_w = (bw + margin_px).round().max(1.0) as u32;
        let tex_h = bh.round().max(1.0) as u32;
        self.ensure_combo_texture(device, format, tex_w, tex_h, gpu.device_generation());

        let (need_full, bake_t0, combo_view) = {
            let tex = self.combo_texture.as_mut().unwrap();
            if tex.last_time_to_px != view.time_to_px
                || tex.last_price_to_px != view.price_to_px
                || tex.last_view_price0 != view.view_price0
                || tex.last_marker_half != view.marker_half
                || tex.last_volume_alpha != view.volume_alpha
            {
                tex.valid = false;
            }

            let u_left_px = (view.view_time0 - tex.bake_t0) * view.time_to_px;
            let need_full = !tex.valid || u_left_px < 0.0 || u_left_px > margin_px;
            let bake_t0 = if need_full {
                texel_aligned_time0(view.view_time0, view.time_to_px)
            } else {
                tex.bake_t0
            };
            (need_full, bake_t0, tex.view.clone())
        };
        if !need_full && self.combo_dirty_ranges.is_empty() {
            return false;
        }
        let bake_view = ChartViewGpu {
            bounds: [0.0, 0.0, tex_w as f32, tex_h as f32],
            resolution: [tex_w as f32, tex_h as f32],
            time_to_px: view.time_to_px,
            view_time0: bake_t0,
            price_to_px: view.price_to_px,
            view_price0: view.view_price0,
            marker_half: view.marker_half,
            pad: 0.0,
            volume_buy_inv: 1.0 / self.volume_buy_max.max(1e-6),
            volume_sell_inv: 1.0 / self.volume_sell_max.max(1e-6),
            volume_alpha: view.volume_alpha,
            _pad2: 0.0,
        };
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("moon_chart_combo_cache_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &combo_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if need_full {
                            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                        } else {
                            wgpu::LoadOp::Load
                        },
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            pass.set_scissor_rect(0, 0, tex_w, tex_h);
            if need_full {
                self.draw_combo_layers(device, queue, &mut pass, bake_view, 0, self.cross_count);
            } else {
                let ranges = std::mem::take(&mut self.combo_dirty_ranges);
                for (start, count) in ranges {
                    if count > 0 {
                        self.draw_combo_layers(device, queue, &mut pass, bake_view, start, count);
                    }
                }
            }
        }
        let tex = self.combo_texture.as_mut().unwrap();
        if need_full {
            tex.bake_t0 = bake_t0;
            tex.last_time_to_px = view.time_to_px;
            tex.last_price_to_px = view.price_to_px;
            tex.last_view_price0 = view.view_price0;
            tex.last_marker_half = view.marker_half;
            tex.last_volume_alpha = view.volume_alpha;
            tex.valid = true;
            self.combo_dirty_ranges.clear();
            crate::diag::bump(&crate::diag::CHART_COMBO_BAKE);
        }
        tex.last_baked_head = self.cross_head;
        true
    }

    fn draw_combo_layers(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'_>,
        view: ChartViewGpu,
        start: usize,
        count: usize,
    ) {
        let recreated = self.combo_view_uniform.write(
            device,
            queue,
            "moon_chart_combo_view_uniform",
            wgpu::BufferUsages::UNIFORM,
            &[view],
        );
        if recreated || self.prepared_binds.is_none() {
            self.prepared_binds = None;
            self.prepare_bind_groups(device);
        }
        let pipelines = self.pipelines.as_ref().unwrap();
        let binds = self.prepared_binds.as_ref().unwrap();
        if count > 0 {
            crate::diag::bump(&crate::diag::CHART_COMBO_DRAW);
            draw_pipeline_range(pass, &pipelines.volume, &binds.cross, 6, start, count);
        }
        if count > 0 {
            crate::diag::bump(&crate::diag::CHART_COMBO_DRAW);
            draw_pipeline_range(pass, &pipelines.crosses, &binds.cross, 6, start, count);
        }
    }

    fn draw_price_lines_layer(&self, pass: &mut wgpu::RenderPass<'_>) {
        let pipelines = self.pipelines.as_ref().unwrap();
        let binds = self.prepared_binds.as_ref().unwrap();
        if self.last_line.len() > 1 {
            crate::diag::bump(&crate::diag::CHART_COMBO_DRAW);
            draw_pipeline(
                pass,
                &pipelines.price_last,
                &binds.last,
                6,
                (self.last_line.len() - 1) as u32,
            );
        }
        if self.mark_line.len() > 1 {
            crate::diag::bump(&crate::diag::CHART_COMBO_DRAW);
            draw_pipeline(
                pass,
                &pipelines.price_mark,
                &binds.mark,
                6,
                (self.mark_line.len() - 1) as u32,
            );
        }
    }

    fn draw_cached_combo(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'_>,
        view: &ChartViewGpu,
    ) {
        let Some(tex) = self.combo_texture.as_mut() else {
            return;
        };
        if !tex.valid || view.bounds[2] <= 0.0 || view.bounds[3] <= 0.0 {
            return;
        }
        let u_left_px = ((view.view_time0 - tex.bake_t0) * view.time_to_px)
            .round()
            .clamp(0.0, (tex.w as f32 - view.bounds[2]).max(0.0));
        let params = BackgroundParams {
            dst: view.bounds,
            resolution: view.resolution,
            uv_off: [u_left_px / tex.w as f32, 0.0],
            uv_scale: [view.bounds[2] / tex.w as f32, 1.0],
            opacity: 1.0,
            _pad: 0.0,
            bg: [0.0, 0.0, 0.0, 0.0],
        };
        let pipelines = self.pipelines.as_ref().unwrap();
        let bind = tex.prepare_blit_bind_group(
            device,
            queue,
            &pipelines.bg_layout,
            &pipelines.point_sampler,
            params,
        );
        crate::diag::bump(&crate::diag::CHART_BASE_BLIT);
        draw_pipeline(pass, &pipelines.blit, bind, 6, 1);
    }

    fn draw_cursor_layer(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        cursor_params: &CursorParams,
        readout_rects: &[ReadoutRect],
    ) {
        let pipelines = self.pipelines.as_ref().unwrap();
        let binds = self.prepared_binds.as_ref().unwrap();
        if cursor_params.enabled > 0.0 {
            crate::diag::bump(&crate::diag::CHART_CURSOR_DRAW);
            draw_pipeline(pass, &pipelines.cursor, &binds.cursor, 12, 1);
        }
        if !readout_rects.is_empty() {
            draw_pipeline(
                pass,
                &pipelines.readout_rect,
                &binds.readout,
                6,
                readout_rects.len() as u32,
            );
        }
    }

    fn draw_cached_base(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'_>,
        view: &ChartViewGpu,
        orderbook_view: &ChartViewGpu,
        gpu: &RawGpuAccess,
    ) {
        let pipelines = self.pipelines.as_ref().unwrap();
        // The blit alone reaches across the horizontal-volume zone: the base pass's own clip stays
        // plot-to-book, so a candle or a price line at the plot's edge cannot spill into a zone or
        // the axis gutter beside it — the zone's rows are drawn under their own scissor.
        let blit_sc = blit_scissor(
            view,
            orderbook_view,
            self.hvol_style.zone,
            gpu.width(),
            gpu.height(),
        );
        pass.set_scissor_rect(blit_sc.0, blit_sc.1, blit_sc.2, blit_sc.3);
        let dst = [
            blit_sc.0 as f32,
            blit_sc.1 as f32,
            blit_sc.2 as f32,
            blit_sc.3 as f32,
        ];
        let w = gpu.width().max(1) as f32;
        let h = gpu.height().max(1) as f32;
        let params = BackgroundParams {
            dst,
            resolution: [w, h],
            uv_off: [dst[0] / w, dst[1] / h],
            uv_scale: [dst[2] / w, dst[3] / h],
            opacity: 1.0,
            _pad: 0.0,
            bg: [0.0, 0.0, 0.0, 1.0],
        };
        let bind = self.base_cache.prepare_blit_bind_group(
            device,
            queue,
            &pipelines.bg_layout,
            &pipelines.sampler,
            params,
        );
        crate::diag::bump(&crate::diag::CHART_BASE_BLIT);
        draw_pipeline(pass, &pipelines.background, bind, 6, 1);
        let sc = scissor_rect(view, orderbook_view, gpu.width(), gpu.height());
        pass.set_scissor_rect(sc.0, sc.1, sc.2, sc.3);
    }

    pub fn prepare(
        &mut self,
        view: &ChartViewGpu,
        background_params: &BackgroundParams,
        grid_params: &GridParams,
        cursor_params: &CursorParams,
        orderbook_view: &ChartViewGpu,
        book_style: &BookStyle,
        gpu: &RawGpuAccess,
        rebuild_base: bool,
    ) -> anyhow::Result<()> {
        let Some((device, queue, encoder, format)) = (unsafe { borrow_wgpu_prepare(gpu) }) else {
            anyhow::bail!("chart wgpu prepare received empty wgpu raw gpu handles");
        };
        if self.device_generation != gpu.device_generation() || self.format != Some(format) {
            self.device_generation = gpu.device_generation();
            self.format = Some(format);
            self.reset_gpu_objects();
            self.pipelines = Some(create_pipelines(device, format));
            self.background_texture = Some(create_background_texture(device, queue));
        }
        self.upload_common(
            device,
            queue,
            view,
            orderbook_view,
            background_params,
            grid_params,
            cursor_params,
            book_style,
        );
        self.prepare_bind_groups(device);
        let combo_changed = self.prepare_combo_cache(device, queue, encoder, gpu, format, view);
        if rebuild_base || combo_changed || self.base_cache.needs_rebuild(gpu) {
            self.rebuild_base_cache(device, queue, encoder, gpu, format, view, orderbook_view)?;
        }
        Ok(())
    }

    fn rebuild_base_cache(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        gpu: &RawGpuAccess,
        format: wgpu::TextureFormat,
        view: &ChartViewGpu,
        orderbook_view: &ChartViewGpu,
    ) -> anyhow::Result<()> {
        let base_view = self.base_cache.ensure_texture(device, gpu, format).clone();
        let sc = scissor_rect(view, orderbook_view, gpu.width(), gpu.height());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("moon_chart_base_cache_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &base_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            pass.set_scissor_rect(sc.0, sc.1, sc.2, sc.3);
            self.draw_base_layers(&mut pass, sc);
            self.draw_cached_combo(device, queue, &mut pass, view);
        }
        self.base_cache.valid = true;
        crate::diag::bump(&crate::diag::CHART_BASE_BAKE);
        Ok(())
    }
}

fn draw_pipeline(
    pass: &mut wgpu::RenderPass<'_>,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
    vertices: u32,
    instances: u32,
) {
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.draw(0..vertices, 0..instances);
}

fn draw_pipeline_range(
    pass: &mut wgpu::RenderPass<'_>,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
    vertices: u32,
    first_instance: usize,
    instances: usize,
) {
    let first = first_instance as u32;
    let last = first_instance.saturating_add(instances) as u32;
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.draw(0..vertices, first..last);
}

/// Borrow MoonUI's GPU objects for this prepare call.
///
/// # Safety
/// The objects must originate from the same wgpu package as this consumer. The lockfile
/// contract test checks both dependency edges; matching API versions alone is insufficient.
unsafe fn borrow_wgpu_prepare<'a>(
    gpu: &RawGpuAccess,
) -> Option<(
    &'a wgpu::Device,
    &'a wgpu::Queue,
    &'a mut wgpu::CommandEncoder,
    wgpu::TextureFormat,
)> {
    let RawGpuAccess::Wgpu(gpu) = gpu else {
        return None;
    };
    // All fields are contractually non-null NonNull<c_void>; obtain each raw pointer with `.as_ptr()`.
    Some((
        unsafe { &*(gpu.device.as_ptr() as *const wgpu::Device) },
        unsafe { &*(gpu.queue.as_ptr() as *const wgpu::Queue) },
        unsafe { &mut *(gpu.command_encoder.as_ptr() as *mut wgpu::CommandEncoder) },
        unsafe { *(gpu.render_target_format.as_ptr() as *const wgpu::TextureFormat) },
    ))
}

/// Borrow MoonUI's active render pass, under the same package and lifetime contract as prepare.
///
/// # Safety
/// The producer and consumer must use the same wgpu package, and the pass must remain active
/// for the borrow. Neither the pass nor the device/queue references may escape the draw call.
unsafe fn borrow_wgpu_draw<'a>(
    gpu: &RawGpuAccess,
) -> Option<(
    &'a wgpu::Device,
    &'a wgpu::Queue,
    &'a mut wgpu::RenderPass<'a>,
)> {
    let RawGpuAccess::Wgpu(gpu) = gpu else {
        return None;
    };
    // render_pass is Option<NonNull<c_void>> and remains None during prepare before a pass exists.
    let render_pass = gpu.render_pass?;
    Some((
        unsafe { &*(gpu.device.as_ptr() as *const wgpu::Device) },
        unsafe { &*(gpu.queue.as_ptr() as *const wgpu::Queue) },
        unsafe { &mut *(render_pass.as_ptr() as *mut wgpu::RenderPass<'a>) },
    ))
}

/// The base pass's clip: from the plot's left edge to the book's right one. Deliberately NOT
/// widened to the horizontal-volume zone: the layers under it cull only loosely at the plot's
/// edges, and a wider clip would let a candle or a price line spill into the zone or the axis
/// gutter. The zone's own rows draw under their own scissor, and the cached base is blitted
/// under [`blit_scissor`], which does take the zone in.
fn scissor_rect(
    view: &ChartViewGpu,
    orderbook_view: &ChartViewGpu,
    width: u32,
    height: u32,
) -> (u32, u32, u32, u32) {
    let clip = view.content_clip(orderbook_view);
    let (l, w) = scissor_span(clip[0], clip[2], width);
    let (t, h) = scissor_span(clip[1], clip[3], height);
    (l, t, w, h)
}

/// A scissor over `bounds` (`[x, y, w, h]`), kept inside a `width` x `height` target.
pub(super) fn bounds_scissor(bounds: [f32; 4], width: u32, height: u32) -> (u32, u32, u32, u32) {
    let (l, w) = scissor_span(bounds[0], bounds[0] + bounds[2], width);
    let (t, h) = scissor_span(bounds[1], bounds[1] + bounds[3], height);
    (l, t, w, h)
}

/// One axis of a scissor: the span `lo..hi` as `(start, len)`, at least one pixel long and
/// wholly inside `0..limit`.
///
/// The start is pulled in to `limit - 1` too, not only the end: a pane can lie at or past the
/// target's edge — a panel touching the right or bottom edge, or, on X11, a window dragged
/// larger while MoonUI still draws into the surface of the old size (its deferred surface
/// rebuild). Clamping the end alone into `start + 1..limit` would then ask `f32::clamp` for a
/// minimum above its maximum, which panics inside the frame; DX11's `bounds_clip` met the same
/// crash. wgpu also rejects a scissor reaching past its target, so the rect must stay inside.
fn scissor_span(lo: f32, hi: f32, limit: u32) -> (u32, u32) {
    let limit = limit.max(1);
    let start = (lo.floor().max(0.0) as u32).min(limit - 1);
    let end = (hi.ceil().max(0.0) as u32).clamp(start + 1, limit);
    (start, end - start)
}

/// The cached base's blit clip: [`scissor_rect`] widened to take in the horizontal-volume zone
/// where it sits outboard of the plot or the book — the zone bakes into the same texture, and a
/// blit clipped to the plot-to-book span would leave it baked and never shown.
fn blit_scissor(
    view: &ChartViewGpu,
    orderbook_view: &ChartViewGpu,
    hvol_zone: [f32; 4],
    width: u32,
    height: u32,
) -> (u32, u32, u32, u32) {
    let (l, t, w, h) = scissor_rect(view, orderbook_view, width, height);
    if hvol_zone[2] < 1.0 {
        return (l, t, w, h);
    }
    let zone_l = hvol_zone[0].floor().max(0.0) as u32;
    let zone_r = (hvol_zone[0] + hvol_zone[2])
        .ceil()
        .clamp(0.0, width.max(1) as f32) as u32;
    let l2 = l.min(zone_l);
    let r2 = (l + w).max(zone_r).max(l2 + 1);
    (l2, t, r2 - l2, h)
}
