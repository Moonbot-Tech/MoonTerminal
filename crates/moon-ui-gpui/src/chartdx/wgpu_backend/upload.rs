//! Uniform/storage-buffer uploads and bind-group preparation for `WgpuLayers`.

use super::*;
use crate::chartdx::candle_window::{CandleUpload, CandleWindow};

impl WgpuLayers {
    /// Uploads shared geometry and styles, refreshing bindings when buffers are recreated.
    pub(super) fn upload_common(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view: &ChartViewGpu,
        orderbook_view: &ChartViewGpu,
        background_params: &BackgroundParams,
        grid_params: &GridParams,
        cursor_params: &CursorParams,
        book_style: &BookStyle,
    ) {
        let mut view = *view;
        view.volume_buy_inv = 1.0 / self.volume_buy_max.max(1e-6);
        view.volume_sell_inv = 1.0 / self.volume_sell_max.max(1e-6);
        let mut binds_dirty = false;
        binds_dirty |= self.bg_uniform.write(
            device,
            queue,
            "moon_chart_bg_uniform",
            wgpu::BufferUsages::UNIFORM,
            &[*background_params],
        );
        binds_dirty |= self.grid_uniform.write(
            device,
            queue,
            "moon_chart_grid_uniform",
            wgpu::BufferUsages::UNIFORM,
            &[*grid_params],
        );
        binds_dirty |= self.cursor_uniform.write(
            device,
            queue,
            "moon_chart_cursor_uniform",
            wgpu::BufferUsages::UNIFORM,
            &[*cursor_params],
        );
        binds_dirty |= self.readout_rect_buffer.write(
            device,
            queue,
            "moon_chart_readout_rects",
            wgpu::BufferUsages::STORAGE,
            &[] as &[ReadoutRect],
        );
        binds_dirty |= self.view_uniform.write(
            device,
            queue,
            "moon_chart_view_uniform",
            wgpu::BufferUsages::UNIFORM,
            &[view],
        );
        binds_dirty |= self.combo_view_uniform.write(
            device,
            queue,
            "moon_chart_combo_view_uniform",
            wgpu::BufferUsages::UNIFORM,
            &[view],
        );
        binds_dirty |= self.book_view_uniform.write(
            device,
            queue,
            "moon_chart_book_view_uniform",
            wgpu::BufferUsages::UNIFORM,
            &[*orderbook_view],
        );
        binds_dirty |= self.book_style_uniform.write(
            device,
            queue,
            "moon_chart_book_style_uniform",
            wgpu::BufferUsages::UNIFORM,
            &[*book_style],
        );
        if self.combo_buffers_dirty
            || self.cross_buffer.buffer.is_none()
            || self.tick_style_uniform.buffer.is_none()
        {
            if self.cross_buffer.buffer.is_some() && self.cross_upload_is_partial() {
                let mut recreated = false;
                for &(start, count) in &self.combo_dirty_ranges {
                    let end = start.saturating_add(count).min(self.crosses.len());
                    if start < end {
                        recreated |= self.cross_buffer.write_range(
                            device,
                            queue,
                            "moon_chart_crosses",
                            wgpu::BufferUsages::STORAGE,
                            start,
                            &self.crosses[start..end],
                            self.crosses.len(),
                        );
                    }
                }
                if recreated {
                    binds_dirty |= self.cross_buffer.write(
                        device,
                        queue,
                        "moon_chart_crosses",
                        wgpu::BufferUsages::STORAGE,
                        &self.crosses,
                    );
                }
            } else {
                binds_dirty |= self.cross_buffer.write(
                    device,
                    queue,
                    "moon_chart_crosses",
                    wgpu::BufferUsages::STORAGE,
                    &self.crosses,
                );
            }
            binds_dirty |= self.tick_style_uniform.write(
                device,
                queue,
                "moon_chart_tick_style",
                wgpu::BufferUsages::UNIFORM,
                &[self.tick_style],
            );
            self.combo_buffers_dirty = false;
            self.combo_upload_whole = false;
        }
        if self.price_line_buffers_dirty
            || self.last_line_buffer.buffer.is_none()
            || self.mark_line_buffer.buffer.is_none()
            || self.price_style_uniform.buffer.is_none()
        {
            binds_dirty |= self.last_line_buffer.write(
                device,
                queue,
                "moon_chart_last_line",
                wgpu::BufferUsages::STORAGE,
                &self.last_line,
            );
            binds_dirty |= self.mark_line_buffer.write(
                device,
                queue,
                "moon_chart_mark_line",
                wgpu::BufferUsages::STORAGE,
                &self.mark_line,
            );
            binds_dirty |= self.price_style_uniform.write(
                device,
                queue,
                "moon_chart_price_style",
                wgpu::BufferUsages::UNIFORM,
                &[self.price_style],
            );
            self.price_line_buffers_dirty = false;
        }
        if self.book_buffer_dirty || self.level_buffer.buffer.is_none() {
            binds_dirty |= self.level_buffer.write(
                device,
                queue,
                "moon_chart_book_levels",
                wgpu::BufferUsages::STORAGE,
                &self.levels,
            );
            self.book_buffer_dirty = false;
        }
        binds_dirty |= Self::upload_flagged(
            &mut self.zones_dirty,
            &mut self.zone_buffer,
            device,
            queue,
            "moon_chart_zones",
            &self.zones,
        );
        binds_dirty |= Self::upload_flagged(
            &mut self.hlines_dirty,
            &mut self.hline_buffer,
            device,
            queue,
            "moon_chart_hlines",
            &self.hlines,
        );
        binds_dirty |= Self::upload_flagged(
            &mut self.segs_dirty,
            &mut self.seg_buffer,
            device,
            queue,
            "moon_chart_segs",
            &self.segs,
        );
        binds_dirty |= Self::upload_flagged(
            &mut self.markers_dirty,
            &mut self.marker_buffer,
            device,
            queue,
            "moon_chart_markers",
            &self.markers,
        );
        if self.clusters_dirty || self.cluster_buffer.buffer.is_none() {
            binds_dirty |= self.cluster_buffer.write(
                device,
                queue,
                "moon_chart_clusters",
                wgpu::BufferUsages::STORAGE,
                &self.clusters,
            );
            self.clusters_dirty = false;
        }
        if self.price_level_dirty || self.price_level_buffer.buffer.is_none() {
            binds_dirty |= self.price_level_buffer.write(
                device,
                queue,
                "moon_chart_price_level",
                wgpu::BufferUsages::STORAGE,
                &self.price_level,
            );
            self.price_level_dirty = false;
        }
        binds_dirty |= Self::upload_candle_window(
            &mut self.candles,
            &mut self.candle_buffer,
            device,
            queue,
            "moon_chart_candles",
        );
        if self.candle_buffers_dirty
            || self.candle_style_uniform.buffer.is_none()
            || self.volume_style_uniform.buffer.is_none()
        {
            binds_dirty |= self.candle_style_uniform.write(
                device,
                queue,
                "moon_chart_candle_style",
                wgpu::BufferUsages::UNIFORM,
                &[self.candle_style],
            );
            binds_dirty |= self.volume_style_uniform.write(
                device,
                queue,
                "moon_chart_volume_style",
                wgpu::BufferUsages::UNIFORM,
                &[self.volume_style],
            );
            self.candle_buffers_dirty = false;
        }
        binds_dirty |= Self::upload_candle_window(
            &mut self.path_candles,
            &mut self.path_buffer,
            device,
            queue,
            "moon_chart_path",
        );
        if self.path_buffers_dirty || self.path_style_uniform.buffer.is_none() {
            binds_dirty |= self.path_style_uniform.write(
                device,
                queue,
                "moon_chart_path_style",
                wgpu::BufferUsages::UNIFORM,
                &[self.path_style],
            );
            self.path_buffers_dirty = false;
        }
        if self.side_buffer_dirty || self.side_buffer.buffer.is_none() {
            binds_dirty |= self.side_buffer.write(
                device,
                queue,
                "moon_chart_side_volume",
                wgpu::BufferUsages::STORAGE,
                &self.sides,
            );
            self.side_buffer_dirty = false;
        }
        if self.hvol_buffers_dirty
            || self.hvol_buffer.buffer.is_none()
            || self.hvol_style_uniform.buffer.is_none()
        {
            binds_dirty |= self.hvol_buffer.write(
                device,
                queue,
                "moon_chart_hvol",
                wgpu::BufferUsages::STORAGE,
                &self.hvol,
            );
            binds_dirty |= self.hvol_style_uniform.write(
                device,
                queue,
                "moon_chart_hvol_style",
                wgpu::BufferUsages::UNIFORM,
                &[self.hvol_style],
            );
            self.hvol_buffers_dirty = false;
        }
        if binds_dirty {
            self.prepared_binds = None;
        }
    }

    /// Uploads one userdata buffer when its flag is set or the GPU buffer does not exist yet.
    ///
    /// Args:
    ///     dirty: Set by `set_userdata` for this layer. Cleared once the bytes are queued.
    ///     slot: The GPU buffer for that layer.
    ///     data: The CPU mirror `set_userdata` kept.
    ///
    /// Returns:
    ///     Whether the GPU buffer was recreated, so bind groups must be rebuilt.
    fn upload_flagged<T: bytemuck::Pod>(
        dirty: &mut bool,
        slot: &mut BufferSlot,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
        data: &[T],
    ) -> bool {
        if !*dirty && slot.buffer.is_some() {
            return false;
        }
        let recreated = slot.write(device, queue, label, wgpu::BufferUsages::STORAGE, data);
        *dirty = false;
        recreated
    }

    /// Whether the cross upload may copy only `combo_dirty_ranges` into an existing buffer,
    /// rather than the whole ring a reset or damaging append left owed.
    pub(super) fn cross_upload_is_partial(&self) -> bool {
        !self.combo_upload_whole && !self.combo_dirty_ranges.is_empty()
    }

    /// Uploads the candle window's pending range. A lost buffer rewrites every retained row.
    ///
    /// Args:
    ///     window: CPU mirror that knows which slots a tail patch dirtied.
    ///     slot: The GPU storage buffer those rows live in.
    ///
    /// Returns:
    ///     Whether the GPU buffer was recreated.
    fn upload_candle_window(
        window: &mut CandleWindow,
        slot: &mut BufferSlot,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
    ) -> bool {
        if slot.buffer.is_none() {
            window.invalidate_gpu();
        }
        let (upload, rows, _dropped) = window.take_upload();
        match upload {
            CandleUpload::None => {
                if slot.buffer.is_none() {
                    slot.write(device, queue, label, wgpu::BufferUsages::STORAGE, rows)
                } else {
                    false
                }
            }
            CandleUpload::Full => {
                slot.write(device, queue, label, wgpu::BufferUsages::STORAGE, rows)
            }
            CandleUpload::Range { first, len } => {
                let end = first.saturating_add(len).min(rows.len());
                let recreated = if first < end {
                    slot.write_range(
                        device,
                        queue,
                        label,
                        wgpu::BufferUsages::STORAGE,
                        first,
                        &rows[first..end],
                        rows.len(),
                    )
                } else {
                    slot.buffer.is_none()
                };
                if recreated {
                    slot.write(device, queue, label, wgpu::BufferUsages::STORAGE, rows);
                    true
                } else {
                    false
                }
            }
        }
    }

    pub(super) fn upload_frame_uniforms(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view: &ChartViewGpu,
        orderbook_view: &ChartViewGpu,
        background_params: &BackgroundParams,
        grid_params: &GridParams,
        cursor_params: &CursorParams,
        readout_rects: &[ReadoutRect],
    ) {
        let mut view = *view;
        view.volume_buy_inv = 1.0 / self.volume_buy_max.max(1e-6);
        view.volume_sell_inv = 1.0 / self.volume_sell_max.max(1e-6);
        let mut binds_dirty = false;
        binds_dirty |= self.bg_uniform.write(
            device,
            queue,
            "moon_chart_bg_uniform",
            wgpu::BufferUsages::UNIFORM,
            &[*background_params],
        );
        binds_dirty |= self.grid_uniform.write(
            device,
            queue,
            "moon_chart_grid_uniform",
            wgpu::BufferUsages::UNIFORM,
            &[*grid_params],
        );
        binds_dirty |= self.cursor_uniform.write(
            device,
            queue,
            "moon_chart_cursor_uniform",
            wgpu::BufferUsages::UNIFORM,
            &[*cursor_params],
        );
        binds_dirty |= self.readout_rect_buffer.write(
            device,
            queue,
            "moon_chart_readout_rects",
            wgpu::BufferUsages::STORAGE,
            readout_rects,
        );
        binds_dirty |= self.view_uniform.write(
            device,
            queue,
            "moon_chart_view_uniform",
            wgpu::BufferUsages::UNIFORM,
            &[view],
        );
        binds_dirty |= self.book_view_uniform.write(
            device,
            queue,
            "moon_chart_book_view_uniform",
            wgpu::BufferUsages::UNIFORM,
            &[*orderbook_view],
        );
        if binds_dirty {
            self.prepared_binds = None;
        }
    }

    fn bind_uniform<'a>(
        &'a self,
        device: &wgpu::Device,
        layout: &'a wgpu::BindGroupLayout,
        uniform: &'a BufferSlot,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("moon_chart_uniform_bind"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.binding(),
            }],
        })
    }

    /// Bind group for one price line: the view uniform, its point buffer, and the shared style.
    ///
    /// Deliberately not `bind_view_storage`: `price_layout` carries a third entry, and a bind
    /// group built against the two-entry layout would be rejected at creation.
    fn bind_price<'a>(
        &'a self,
        device: &wgpu::Device,
        layout: &'a wgpu::BindGroupLayout,
        points: &'a BufferSlot,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("moon_chart_price_bind"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.view_uniform.binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: points.binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.price_style_uniform.binding(),
                },
            ],
        })
    }

    /// Binds the combo view, crosses, and tick style using the three-entry cross layout.
    /// A bind group using the shared two-entry layout would be rejected at creation.
    fn bind_cross<'a>(
        &'a self,
        device: &wgpu::Device,
        layout: &'a wgpu::BindGroupLayout,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("moon_chart_cross_bind"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.combo_view_uniform.binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.cross_buffer.binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.tick_style_uniform.binding(),
                },
            ],
        })
    }

    fn bind_view_storage<'a>(
        &'a self,
        device: &wgpu::Device,
        layout: &'a wgpu::BindGroupLayout,
        uniform: &'a BufferSlot,
        storage: &'a BufferSlot,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("moon_chart_view_storage_bind"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: storage.binding(),
                },
            ],
        })
    }

    fn bind_readout(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("moon_chart_readout_bind"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: self.readout_rect_buffer.binding(),
            }],
        })
    }

    /// Rebuilds bind groups using each pass-specific uniform layout.
    pub(super) fn prepare_bind_groups(&mut self, device: &wgpu::Device) {
        let pipelines = self.pipelines.as_ref().unwrap();
        let bg = self.background_texture.as_ref().unwrap();
        let bg_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("moon_chart_bg_bind"),
            layout: &pipelines.bg_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.bg_uniform.binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&bg.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&pipelines.sampler),
                },
            ],
        });
        let grid_bind = self.bind_uniform(device, &pipelines.grid_layout, &self.grid_uniform);
        let cursor_bind = self.bind_uniform(device, &pipelines.cursor_layout, &self.cursor_uniform);
        let readout_bind = self.bind_readout(device, &pipelines.readout_layout);
        let cross_bind = self.bind_cross(device, &pipelines.cross_layout);
        let last_bind = self.bind_price(device, &pipelines.price_layout, &self.last_line_buffer);
        let mark_bind = self.bind_price(device, &pipelines.price_layout, &self.mark_line_buffer);
        let book_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("moon_chart_book_bind"),
            layout: &pipelines.book_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.book_view_uniform.binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.book_style_uniform.binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.level_buffer.binding(),
                },
            ],
        });
        // The path rides the candle layout; its volume uniform is the candle band's, never drawn.
        let path_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("moon_chart_path_bind"),
            layout: &pipelines.candle_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.view_uniform.binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.path_style_uniform.binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.path_buffer.binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.volume_style_uniform.binding(),
                },
            ],
        });
        let candle_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("moon_chart_candle_bind"),
            layout: &pipelines.candle_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.view_uniform.binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.candle_style_uniform.binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.candle_buffer.binding(),
                },
                // Paired with `uniform_entry(3, ..)` on `candle_layout`. A layout entry without its
                // bind-group entry, or the reverse, is rejected at bind-group creation - on Linux
                // only, which is the one platform this tree cannot build.
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.volume_style_uniform.binding(),
                },
            ],
        });
        // Paired with `side_layout`: view, the SAME VolumeStyle uniform the candle bind carries,
        // and the bucket storage.
        let side_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("moon_chart_side_bind"),
            layout: &pipelines.side_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.view_uniform.binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.volume_style_uniform.binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.side_buffer.binding(),
                },
            ],
        });
        // Paired with `hvol_layout`: the pane view, the HvolStyle uniform and the row storage.
        let hvol_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("moon_chart_hvol_bind"),
            layout: &pipelines.hvol_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.view_uniform.binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.hvol_style_uniform.binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.hvol_buffer.binding(),
                },
            ],
        });
        let zone_bind = self.bind_view_storage(
            device,
            &pipelines.view_storage_layout,
            &self.view_uniform,
            &self.zone_buffer,
        );
        let hline_bind = self.bind_view_storage(
            device,
            &pipelines.view_storage_layout,
            &self.view_uniform,
            &self.hline_buffer,
        );
        let seg_bind = self.bind_view_storage(
            device,
            &pipelines.view_storage_layout,
            &self.view_uniform,
            &self.seg_buffer,
        );
        let marker_bind = self.bind_view_storage(
            device,
            &pipelines.view_storage_layout,
            &self.view_uniform,
            &self.marker_buffer,
        );
        let cluster_bind = self.bind_view_storage(
            device,
            &pipelines.view_storage_layout,
            &self.view_uniform,
            &self.cluster_buffer,
        );
        let price_level_bind = self.bind_view_storage(
            device,
            &pipelines.view_storage_layout,
            &self.view_uniform,
            &self.price_level_buffer,
        );
        self.prepared_binds = Some(PreparedBindGroups {
            bg: bg_bind,
            grid: grid_bind,
            cursor: cursor_bind,
            readout: readout_bind,
            cross: cross_bind,
            last: last_bind,
            mark: mark_bind,
            book: book_bind,
            candle: candle_bind,
            path: path_bind,
            side: side_bind,
            hvol: hvol_bind,
            zone: zone_bind,
            hline: hline_bind,
            seg: seg_bind,
            marker: marker_bind,
            cluster: cluster_bind,
            price_level: price_level_bind,
        });
    }
}
