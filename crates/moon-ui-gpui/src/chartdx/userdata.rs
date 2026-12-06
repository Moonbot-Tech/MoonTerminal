//! UserData layer for user orders. It mutates retroactively when a user moves an order and its line
//! moves, so it is a separate event-redrawn layer rather than part of combo. It has three geometry
//! types ported from moon-chart order lines: horizontals for entry, stop, and liquidation; segments
//! for ladders; and markers for start/end crosses and nodes. `moon_chart::build_order_geometry`
//! builds logical `time_rel` and price geometry, which this layer converts to 16-byte-aligned GPU
//! structs and draws in an own-pass with the same chart transform. The view is `chart_area`, and
//! lines extend into the order-book zone.

use gpui::RawGpuAccess;
use moon_chart::layers::{LineInstance, MarkerInstance, SegInstance, ZoneInstance};
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;

use super::gpu::{
    ChartViewGpu, create_alpha_blend, create_dynamic_cb, create_srv, create_structured,
    device_changed, full_viewport, make_ps, make_vs, update_dynamic,
};
use super::types::{HLineGpu, MarkerGpu, SegGpu, ZoneGpu, hl_of, mk_of, seg_of, zone_of};
use super::userdata_diff::resync_mapped;

const HLSL: &str = include_str!("shaders/order_lines.hlsl");
const INITIAL_ZONE_BUFFER_CAPACITY: u32 = 64;
const INITIAL_HLINE_BUFFER_CAPACITY: u32 = 256;
const INITIAL_SEG_BUFFER_CAPACITY: u32 = 512;
const INITIAL_MARKER_BUFFER_CAPACITY: u32 = 512;
const INITIAL_CLUSTER_BUFFER_CAPACITY: u32 = 512;

struct UdPipe {
    zone_vs: ID3D11VertexShader,
    zone_ps: ID3D11PixelShader,
    hl_vs: ID3D11VertexShader,
    hl_ps: ID3D11PixelShader,
    seg_vs: ID3D11VertexShader,
    seg_ps: ID3D11PixelShader,
    mk_vs: ID3D11VertexShader,
    mk_ps: ID3D11PixelShader,
    blend: ID3D11BlendState,
    view_cb: ID3D11Buffer,
    zone_buf: ID3D11Buffer,
    zone_srv: ID3D11ShaderResourceView,
    zone_cap: u32,
    hl_buf: ID3D11Buffer,
    hl_srv: ID3D11ShaderResourceView,
    hl_cap: u32,
    seg_buf: ID3D11Buffer,
    seg_srv: ID3D11ShaderResourceView,
    seg_cap: u32,
    mk_buf: ID3D11Buffer,
    mk_srv: ID3D11ShaderResourceView,
    mk_cap: u32,
    cl_buf: ID3D11Buffer,
    cl_srv: ID3D11ShaderResourceView,
    cl_cap: u32,
    /// One slot: the current-price level (`moon_chart::price_level`).
    lv_buf: ID3D11Buffer,
    lv_srv: ID3D11ShaderResourceView,
}

#[derive(Default)]
struct Pending {
    zone: Vec<ZoneGpu>,
    hl: Vec<HLineGpu>,
    seg: Vec<SegGpu>,
    mk: Vec<MarkerGpu>,
}

pub struct UserDataLayer {
    pipe: Option<UdPipe>,
    zone_count: u32,
    hl_count: u32,
    seg_count: u32,
    mk_count: u32,
    pending: Option<Pending>,
    /// Buffers of the last uploaded `Pending`, reused by the next `set` instead of reallocated.
    spare: Pending,
    /// CPU copy of the markers on the GPU, so a hover can rewrite a few of them and re-upload the
    /// marker buffer alone: the buffers are write-discard, with no in-place sub-range write.
    mk_cpu: Vec<MarkerGpu>,
    /// `mk_cpu` was patched after its upload and the marker buffer must be written again.
    mk_dirty: bool,
    /// A hover patch changed markers after the last `set`. The next `set` maps markers again
    /// even when the source instances match, because a full set replaces a patch.
    markers_patched: bool,
    /// Source instances last mapped into the zone buffer.
    last_zones: Vec<ZoneInstance>,
    /// Source instances last mapped into the horizontal-line buffer.
    last_hlines: Vec<LineInstance>,
    /// Source instances last mapped into the segment buffer.
    last_segs: Vec<SegInstance>,
    /// Source instances last mapped into the marker buffer.
    last_markers: Vec<MarkerInstance>,
    /// The trade clusters: discs the marker pipeline draws from a buffer of their own, so the tape
    /// moving never re-uploads the order geometry. Kept on the CPU to be written again whenever
    /// the pipe is rebuilt.
    cl_cpu: Vec<MarkerGpu>,
    cl_count: u32,
    /// `cl_cpu` changed, or the buffer under it was rebuilt, since the last upload.
    cl_dirty: bool,
    /// The current-price level, drawn by the horizontal-line pipeline from a one-slot buffer of
    /// its own, so a price that moves a row never re-uploads the order geometry. Kept on the CPU
    /// to be written again whenever the pipe is rebuilt.
    level: Option<HLineGpu>,
    /// `level` changed, or the buffer under it was rebuilt, since the last upload.
    level_dirty: bool,
    device_generation: u64,
}

impl UserDataLayer {
    pub fn new() -> Self {
        Self {
            pipe: None,
            zone_count: 0,
            hl_count: 0,
            seg_count: 0,
            mk_count: 0,
            pending: None,
            spare: Pending::default(),
            mk_cpu: Vec::new(),
            mk_dirty: false,
            markers_patched: false,
            last_zones: Vec::new(),
            last_hlines: Vec::new(),
            last_segs: Vec::new(),
            last_markers: Vec::new(),
            cl_cpu: Vec::new(),
            cl_count: 0,
            cl_dirty: false,
            level: None,
            level_dirty: false,
            device_generation: 0,
        }
    }

    /// Take the prepared clusters and return the previous buffer for background retirement.
    pub fn set_clusters(&mut self, clusters: Vec<MarkerGpu>) -> Vec<MarkerGpu> {
        let previous = std::mem::replace(&mut self.cl_cpu, clusters);
        self.cl_dirty = true;
        previous
    }

    /// Replace the current-price level; `None` draws none. The caller decides when it moved a
    /// row (`moon_chart::price_level::level_update`), so every call is an upload.
    pub fn set_level(&mut self, level: Option<&LineInstance>) {
        self.level = level.map(hl_of);
        self.level_dirty = true;
    }

    /// Upload all order geometry after an order or view mutation.
    ///
    /// An unchanged source leaves the buffers alone. A tail edit rewrites that tail. A hover
    /// patch is replaced, because this call is the whole union again.
    pub fn set(
        &mut self,
        zones: &[ZoneInstance],
        hlines: &[LineInstance],
        segs: &[SegInstance],
        markers: &[MarkerInstance],
    ) {
        // After a prepare, the marker mirror lives in `mk_cpu` and `spare.mk` is the previous
        // mirror. Swap them back so the edit below sees the buffer that was uploaded.
        let patched = self.markers_patched;
        let from_spare = self.pending.is_none();
        let mut p = self
            .pending
            .take()
            .unwrap_or_else(|| std::mem::take(&mut self.spare));
        if from_spare {
            std::mem::swap(&mut p.mk, &mut self.mk_cpu);
        }
        let mut changed = resync_mapped(zones, &mut self.last_zones, &mut p.zone, zone_of);
        changed |= resync_mapped(hlines, &mut self.last_hlines, &mut p.hl, hl_of);
        changed |= resync_mapped(segs, &mut self.last_segs, &mut p.seg, seg_of);
        if patched {
            p.mk.clear();
            p.mk.extend(markers.iter().map(mk_of));
            self.last_markers.clear();
            self.last_markers.extend_from_slice(markers);
            self.markers_patched = false;
            changed = true;
        } else {
            changed |= resync_mapped(markers, &mut self.last_markers, &mut p.mk, mk_of);
        }
        if !changed {
            if from_spare {
                std::mem::swap(&mut p.mk, &mut self.mk_cpu);
                self.spare = p;
            } else {
                self.pending = Some(p);
            }
            return;
        }
        self.pending = Some(p);
        // The full upload supersedes any patch still waiting.
        self.mk_dirty = false;
    }

    /// Rewrite markers in place by index and re-upload only the marker buffer.
    ///
    /// Args:
    ///     patches: `(marker index, new instance)` pairs, indices into the last `set` union.
    ///
    /// Returns:
    ///     Whether every index was in range and the patch was applied; nothing changes otherwise.
    pub fn patch_markers(&mut self, patches: &[(u32, MarkerInstance)]) -> bool {
        let target = match self.pending.as_mut() {
            Some(p) => &mut p.mk,
            None => &mut self.mk_cpu,
        };
        if patches.iter().any(|(ix, _)| *ix as usize >= target.len()) {
            return false;
        }
        for (ix, marker) in patches {
            target[*ix as usize] = mk_of(marker);
        }
        if self.pending.is_none() {
            self.mk_dirty = true;
        }
        self.markers_patched = true;
        #[cfg(test)]
        MARKER_PATCHES.with(|n| n.set(n.get() + 1));
        true
    }

    /// Create resources and upload pending geometry, replaying the visible union after device loss.
    pub fn prepare(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        gpu: &RawGpuAccess,
    ) {
        if device_changed(&mut self.device_generation, gpu) {
            self.pipe = None;
            if self.pending.is_none() {
                let mut retained = std::mem::take(&mut self.spare);
                // mk_cpu owns the latest hover patch; spare.mk is the previous marker allocation.
                std::mem::swap(&mut retained.mk, &mut self.mk_cpu);
                self.pending = Some(retained);
            }
        }
        if self.pipe.is_none() {
            // A fresh pipe holds empty buffers: the clusters' and the level's CPU copies go up
            // again below.
            self.cl_dirty = true;
            self.level_dirty = true;
            self.pipe = Some(Self::create_pipe(
                device,
                INITIAL_ZONE_BUFFER_CAPACITY,
                INITIAL_HLINE_BUFFER_CAPACITY,
                INITIAL_SEG_BUFFER_CAPACITY,
                INITIAL_MARKER_BUFFER_CAPACITY,
            ));
        }
        if let Some(p) = self.pending.take() {
            let zone_cap = next_buffer_cap(p.zone.len(), INITIAL_ZONE_BUFFER_CAPACITY);
            let hl_cap = next_buffer_cap(p.hl.len(), INITIAL_HLINE_BUFFER_CAPACITY);
            let seg_cap = next_buffer_cap(p.seg.len(), INITIAL_SEG_BUFFER_CAPACITY);
            let mk_cap = next_buffer_cap(p.mk.len(), INITIAL_MARKER_BUFFER_CAPACITY);
            let needs_resize = self.pipe.as_ref().is_none_or(|pipe| {
                pipe.zone_cap < zone_cap
                    || pipe.hl_cap < hl_cap
                    || pipe.seg_cap < seg_cap
                    || pipe.mk_cap < mk_cap
            });
            if needs_resize {
                self.pipe = Some(Self::create_pipe(device, zone_cap, hl_cap, seg_cap, mk_cap));
                self.cl_dirty = true;
                self.level_dirty = true;
            }
            let pipe = self.pipe.as_ref().unwrap();
            self.zone_count = upload_all(context, &pipe.zone_buf, &p.zone);
            self.hl_count = upload_all(context, &pipe.hl_buf, &p.hl);
            self.seg_count = upload_all(context, &pipe.seg_buf, &p.seg);
            self.mk_count = upload_all(context, &pipe.mk_buf, &p.mk);
            let mut p = p;
            std::mem::swap(&mut self.mk_cpu, &mut p.mk);
            self.spare = p;
            self.mk_dirty = false;
        } else if self.mk_dirty
            && let Some(pipe) = self.pipe.as_ref()
        {
            // Same length as the last upload, so the buffer already fits it.
            self.mk_count = upload_all(context, &pipe.mk_buf, &self.mk_cpu);
            self.mk_dirty = false;
        }
        if self.cl_dirty
            && let Some(pipe) = self.pipe.as_mut()
        {
            let cap = next_buffer_cap(self.cl_cpu.len(), INITIAL_CLUSTER_BUFFER_CAPACITY);
            if pipe.cl_cap < cap {
                let buf = create_structured(device, std::mem::size_of::<MarkerGpu>() as u32, cap);
                pipe.cl_srv = create_srv(device, &buf);
                pipe.cl_buf = buf;
                pipe.cl_cap = cap;
            }
            self.cl_count = upload_all(context, &pipe.cl_buf, &self.cl_cpu);
            self.cl_dirty = false;
        }
        if self.level_dirty
            && let Some(pipe) = self.pipe.as_ref()
        {
            if let Some(level) = self.level {
                update_dynamic(context, &pipe.lv_buf, &[level]);
            }
            self.level_dirty = false;
        }
    }

    /// Draw order zones and figure fills over the grid and under the candles.
    ///
    /// NOT before the grid, however much a background range belongs at the bottom: unless a photo
    /// backdrop supplies the background, the grid pass paints it across the plot's whole rect and
    /// erases whatever sits between the background layer and itself. The caller owns that
    /// ordering; this only says which pass it is.
    pub fn render_zones(
        &mut self,
        view: &ChartViewGpu,
        context: &ID3D11DeviceContext,
        rtv: &ID3D11RenderTargetView,
        gpu: &RawGpuAccess,
    ) {
        if self.zone_count == 0 {
            return;
        }
        let Some(pipe) = self.pipe.as_ref() else {
            return;
        };
        update_dynamic(context, &pipe.view_cb, &[*view]);
        let vp = full_viewport(gpu);
        // Zones belong to the base bake. CHART_USER_DRAW counts the separate overlay pass once
        // per pane on every backend, regardless of how many primitive buffers it contains.
        unsafe {
            context.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            context.RSSetViewports(Some(&[vp]));
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetConstantBuffers(0, Some(&[Some(pipe.view_cb.clone())]));
            context.OMSetBlendState(&pipe.blend, None, 0xFFFFFFFF);
            context.VSSetShaderResources(1, Some(&[Some(pipe.zone_srv.clone())]));
            context.VSSetShader(&pipe.zone_vs, None);
            context.PSSetShader(&pipe.zone_ps, None);
            context.DrawInstanced(6, self.zone_count, 0, 0);
        }
    }

    /// Draw order lines, traces, and markers above the grid.
    ///
    /// `view` uses the same `chart_area` transform as combo. Lines extend into the order-book zone,
    /// and the caller sets the scissor.
    pub fn render_lines(
        &mut self,
        view: &ChartViewGpu,
        context: &ID3D11DeviceContext,
        rtv: &ID3D11RenderTargetView,
        gpu: &RawGpuAccess,
    ) {
        if self.hl_count == 0
            && self.seg_count == 0
            && self.mk_count == 0
            && self.cl_count == 0
            && self.level.is_none()
        {
            return;
        }
        let Some(pipe) = self.pipe.as_ref() else {
            return;
        };
        update_dynamic(context, &pipe.view_cb, &[*view]);
        let vp = full_viewport(gpu);
        unsafe {
            context.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            context.RSSetViewports(Some(&[vp]));
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetConstantBuffers(0, Some(&[Some(pipe.view_cb.clone())]));
            context.OMSetBlendState(&pipe.blend, None, 0xFFFFFFFF);
            // The trade clusters go first: over the candles, under every order line and marker.
            if self.cl_count > 0 {
                context.VSSetShaderResources(1, Some(&[Some(pipe.cl_srv.clone())]));
                context.VSSetShader(&pipe.mk_vs, None);
                context.PSSetShader(&pipe.mk_ps, None);
                context.DrawInstanced(6, self.cl_count, 0, 0);
            }
            // The current-price level over the candles and the clusters, under every order line:
            // a reading aid, never in front of what the user can act on.
            if self.level.is_some() {
                context.VSSetShaderResources(1, Some(&[Some(pipe.lv_srv.clone())]));
                context.VSSetShader(&pipe.hl_vs, None);
                context.PSSetShader(&pipe.hl_ps, None);
                context.DrawInstanced(6, 1, 0, 0);
            }
            if self.hl_count > 0 {
                context.VSSetShaderResources(1, Some(&[Some(pipe.hl_srv.clone())]));
                context.VSSetShader(&pipe.hl_vs, None);
                context.PSSetShader(&pipe.hl_ps, None);
                context.DrawInstanced(6, self.hl_count, 0, 0);
            }
            if self.seg_count > 0 {
                context.VSSetShaderResources(1, Some(&[Some(pipe.seg_srv.clone())]));
                context.VSSetShader(&pipe.seg_vs, None);
                context.PSSetShader(&pipe.seg_ps, None);
                context.DrawInstanced(6, self.seg_count, 0, 0);
            }
            if self.mk_count > 0 {
                context.VSSetShaderResources(1, Some(&[Some(pipe.mk_srv.clone())]));
                context.VSSetShader(&pipe.mk_vs, None);
                context.PSSetShader(&pipe.mk_ps, None);
                context.DrawInstanced(6, self.mk_count, 0, 0);
            }
        }
    }

    fn create_pipe(
        device: &ID3D11Device,
        zone_cap: u32,
        hl_cap: u32,
        seg_cap: u32,
        mk_cap: u32,
    ) -> UdPipe {
        let zone_cap = zone_cap.max(1);
        let hl_cap = hl_cap.max(1);
        let seg_cap = seg_cap.max(1);
        let mk_cap = mk_cap.max(1);
        let hl_buf = create_structured(device, std::mem::size_of::<HLineGpu>() as u32, hl_cap);
        let zone_buf = create_structured(device, std::mem::size_of::<ZoneGpu>() as u32, zone_cap);
        let seg_buf = create_structured(device, std::mem::size_of::<SegGpu>() as u32, seg_cap);
        let mk_buf = create_structured(device, std::mem::size_of::<MarkerGpu>() as u32, mk_cap);
        let cl_cap = INITIAL_CLUSTER_BUFFER_CAPACITY;
        let cl_buf = create_structured(device, std::mem::size_of::<MarkerGpu>() as u32, cl_cap);
        let lv_buf = create_structured(device, std::mem::size_of::<HLineGpu>() as u32, 1);
        UdPipe {
            zone_vs: make_vs(device, HLSL, "zone_vertex"),
            zone_ps: make_ps(device, HLSL, "zone_fragment"),
            hl_vs: make_vs(device, HLSL, "hline_vertex"),
            hl_ps: make_ps(device, HLSL, "hline_fragment"),
            seg_vs: make_vs(device, HLSL, "seg_vertex"),
            seg_ps: make_ps(device, HLSL, "seg_fragment"),
            mk_vs: make_vs(device, HLSL, "marker_vertex"),
            mk_ps: make_ps(device, HLSL, "marker_fragment"),
            blend: create_alpha_blend(device),
            view_cb: create_dynamic_cb(device, std::mem::size_of::<ChartViewGpu>() as u32),
            zone_srv: create_srv(device, &zone_buf),
            zone_cap,
            hl_srv: create_srv(device, &hl_buf),
            hl_cap,
            seg_srv: create_srv(device, &seg_buf),
            seg_cap,
            mk_srv: create_srv(device, &mk_buf),
            mk_cap,
            cl_srv: create_srv(device, &cl_buf),
            cl_cap,
            lv_srv: create_srv(device, &lv_buf),
            lv_buf,
            zone_buf,
            hl_buf,
            seg_buf,
            mk_buf,
            cl_buf,
        }
    }
}

#[cfg(test)]
thread_local! {
    static MARKER_PATCHES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Marker patches applied on this thread since the last call; resets the count.
#[cfg(test)]
#[allow(dead_code)] // read by the prover's before/after measurement
pub(crate) fn take_marker_patches() -> u64 {
    MARKER_PATCHES.with(|n| n.replace(0))
}

fn upload_all<T: Copy>(context: &ID3D11DeviceContext, buf: &ID3D11Buffer, data: &[T]) -> u32 {
    if !data.is_empty() {
        update_dynamic(context, buf, data);
    }
    data.len() as u32
}

fn next_buffer_cap(len: usize, floor: u32) -> u32 {
    (len as u32).max(1).max(floor).next_power_of_two()
}

#[cfg(test)]
mod tests;
