//! DX11 foundation for chart own-pass rendering: shared GPU types whose layout matches HLSL plus
//! helpers for creating and uploading resources. Every layer (`combo`, `orderbook`, and others)
//! renders through these primitives.
//!
//! Shaders compile from an embedded string (`include_str!` to `D3DCompile`), not a disk file, so the
//! deployed binary is self-contained and needs no external .hlsl beside the executable.

use std::{
    ffi::{CString, c_void},
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

use gpui::RawGpuAccess;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::core::{Interface, PCSTR};

pub use super::types::{BlitParams, ChartCross, ChartViewGpu};

#[cfg(test)]
pub(super) mod test_support;

static DEBUG_FRAME_DUMP_DONE: AtomicBool = AtomicBool::new(false);
static DEBUG_FRAME_DUMP_SEEN: AtomicU64 = AtomicU64::new(0);
static DEBUG_COMBO_DUMP_DONE: AtomicBool = AtomicBool::new(false);

// ───────────────────────── GPU types (layout = HLSL) ─────────────────────────

// ───────────────────────── Shader compilation ─────────────────────────

/// Compile HLSL from an `include_str!`-embedded string into bytecode.
///
/// Panics with the compiler message on failure because these bundled shaders make compilation
/// errors build defects rather than recoverable runtime input.
pub fn compile_shader(src: &str, entry: &str, target: &str) -> ID3DBlob {
    let entry_c = CString::new(entry).unwrap();
    let target_c = CString::new(target).unwrap();
    let mut blob: Option<ID3DBlob> = None;
    let mut err: Option<ID3DBlob> = None;
    let r = unsafe {
        D3DCompile(
            src.as_ptr() as *const c_void,
            src.len(),
            PCSTR::null(),
            None,
            None,
            PCSTR(entry_c.as_ptr() as *const u8),
            PCSTR(target_c.as_ptr() as *const u8),
            0,
            0,
            &mut blob,
            Some(&mut err),
        )
    };
    if r.is_err() {
        let msg = err
            .as_ref()
            .map(|e| unsafe {
                std::ffi::CStr::from_ptr(e.GetBufferPointer() as *const i8)
                    .to_string_lossy()
                    .into_owned()
            })
            .unwrap_or_else(|| format!("{r:?}"));
        panic!("[chartdx] compile {entry} failed: {msg}");
    }
    blob.unwrap()
}

pub fn blob_bytes(blob: &ID3DBlob) -> &[u8] {
    unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize())
    }
}

pub fn make_vs(device: &ID3D11Device, src: &str, entry: &str) -> ID3D11VertexShader {
    let blob = compile_shader(src, entry, "vs_4_1");
    unsafe {
        let mut s = None;
        device
            .CreateVertexShader(blob_bytes(&blob), None, Some(&mut s))
            .unwrap();
        s.unwrap()
    }
}

pub fn make_ps(device: &ID3D11Device, src: &str, entry: &str) -> ID3D11PixelShader {
    let blob = compile_shader(src, entry, "ps_4_1");
    unsafe {
        let mut s = None;
        device
            .CreatePixelShader(blob_bytes(&blob), None, Some(&mut s))
            .unwrap();
        s.unwrap()
    }
}

// ───────────────────────── Buffers and resources ─────────────────────────

/// Create a DYNAMIC CPU-writable StructuredBuffer for `count` elements of `elem_size` bytes.
///
/// A buffer whose slots are rewritten IN PLACE uses [`create_structured_default`] instead.
pub fn create_structured(device: &ID3D11Device, elem_size: u32, count: u32) -> ID3D11Buffer {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: elem_size * count,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32,
        StructureByteStride: elem_size,
    };
    unsafe {
        let mut b = None;
        device.CreateBuffer(&desc, None, Some(&mut b)).unwrap();
        b.unwrap()
    }
}

/// Create a DEFAULT-usage StructuredBuffer for `count` elements of `elem_size` bytes.
///
/// For a buffer rewritten IN PLACE (a slot the GPU may still be reading): `UpdateSubresource` is
/// driver-versioned and hazard-safe, where `MAP_WRITE_NO_OVERWRITE` into a slot an in-flight draw
/// reads is undefined. Appends go through `create_structured` + `ring_write_no_overwrite` instead.
pub fn create_structured_default(
    device: &ID3D11Device,
    elem_size: u32,
    count: u32,
) -> ID3D11Buffer {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: elem_size * count,
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32,
        StructureByteStride: elem_size,
    };
    unsafe {
        let mut b = None;
        device.CreateBuffer(&desc, None, Some(&mut b)).unwrap();
        b.unwrap()
    }
}

/// Byte `left` and `right` of the `D3D11_BOX` covering `len` elements from `first_elem`; `None`
/// when either does not fit in `u32`.
pub(crate) fn upload_box(first_elem: u32, len: u32, elem_size: u32) -> Option<(u32, u32)> {
    let left = first_elem.checked_mul(elem_size)?;
    let right = first_elem.checked_add(len)?.checked_mul(elem_size)?;
    Some((left, right))
}

/// Write `data` into a DEFAULT buffer from element `first_elem` on, through `UpdateSubresource`.
///
/// Immediate context only (a deferred context needs the source pointer pre-offset by the box origin
/// on drivers without command-list support).
pub fn update_default_range<T: Copy>(
    context: &ID3D11DeviceContext,
    buffer: &ID3D11Buffer,
    first_elem: u32,
    data: &[T],
) {
    if data.is_empty() {
        return;
    }
    let Some((left, right)) = upload_box(
        first_elem,
        data.len() as u32,
        std::mem::size_of::<T>() as u32,
    ) else {
        debug_assert!(false, "D3D11 box exceeds u32");
        return;
    };
    let dst = D3D11_BOX {
        left,
        top: 0,
        front: 0,
        right,
        bottom: 1,
        back: 1,
    };
    unsafe {
        context.UpdateSubresource(buffer, 0, Some(&dst), data.as_ptr() as *const _, 0, 0);
    }
}

pub fn create_srv(device: &ID3D11Device, buffer: &ID3D11Buffer) -> ID3D11ShaderResourceView {
    unsafe {
        let mut v = None;
        device
            .CreateShaderResourceView(buffer, None, Some(&mut v))
            .unwrap();
        v.unwrap()
    }
}

pub fn create_dynamic_cb(device: &ID3D11Device, size: u32) -> ID3D11Buffer {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: size,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..Default::default()
    };
    unsafe {
        let mut b = None;
        device.CreateBuffer(&desc, None, Some(&mut b)).unwrap();
        b.unwrap()
    }
}

/// Create the standard `(src.a, 1-src.a)` alpha blend shared by crosses, lines, and bars.
pub fn create_alpha_blend(device: &ID3D11Device) -> ID3D11BlendState {
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0].BlendEnable = true.into();
    desc.RenderTarget[0].BlendOp = D3D11_BLEND_OP_ADD;
    desc.RenderTarget[0].BlendOpAlpha = D3D11_BLEND_OP_ADD;
    desc.RenderTarget[0].SrcBlend = D3D11_BLEND_SRC_ALPHA;
    desc.RenderTarget[0].SrcBlendAlpha = D3D11_BLEND_ONE;
    desc.RenderTarget[0].DestBlend = D3D11_BLEND_INV_SRC_ALPHA;
    desc.RenderTarget[0].DestBlendAlpha = D3D11_BLEND_ONE;
    desc.RenderTarget[0].RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
    unsafe {
        let mut s = None;
        device.CreateBlendState(&desc, Some(&mut s)).unwrap();
        s.unwrap()
    }
}

/// Create the blend for a texture whose RGB was premultiplied by an earlier alpha pass.
///
/// Combo baking draws translucent volumes and lines into a transparent texture with ordinary alpha
/// blending, so texture RGB already contains `src.rgb * src.a`. Compositing that texture into the
/// backbuffer must use `(1, 1-src.a)`; applying alpha twice would make volume nearly disappear.
pub fn create_premultiplied_alpha_blend(device: &ID3D11Device) -> ID3D11BlendState {
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0].BlendEnable = true.into();
    desc.RenderTarget[0].BlendOp = D3D11_BLEND_OP_ADD;
    desc.RenderTarget[0].BlendOpAlpha = D3D11_BLEND_OP_ADD;
    desc.RenderTarget[0].SrcBlend = D3D11_BLEND_ONE;
    desc.RenderTarget[0].SrcBlendAlpha = D3D11_BLEND_ONE;
    desc.RenderTarget[0].DestBlend = D3D11_BLEND_INV_SRC_ALPHA;
    desc.RenderTarget[0].DestBlendAlpha = D3D11_BLEND_ONE;
    desc.RenderTarget[0].RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
    unsafe {
        let mut s = None;
        device.CreateBlendState(&desc, Some(&mut s)).unwrap();
        s.unwrap()
    }
}

/// Create an offscreen BGRA8 RT+SRV texture for the combo or order-book layer.
///
/// These layers rebake for changes in data, Y transform, style, size, or device generation as
/// applicable. During an outer `BaseCache` rebuild their SRVs are composited into that cache;
/// `BaseCache` is what blits to the backbuffer on each present. The returned texture must remain
/// alive because its RTV and SRV reference it. This helper centralizes code formerly duplicated by
/// combo and order book.
pub fn create_cache_texture(
    device: &ID3D11Device,
    tex_w: u32,
    tex_h: u32,
) -> (
    ID3D11Texture2D,
    ID3D11RenderTargetView,
    ID3D11ShaderResourceView,
) {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: tex_w,
        Height: tex_h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let tex = unsafe {
        let mut o = None;
        device.CreateTexture2D(&desc, None, Some(&mut o)).unwrap();
        o.unwrap()
    };
    let rtv = unsafe {
        let mut o = None;
        device
            .CreateRenderTargetView(&tex, None, Some(&mut o))
            .unwrap();
        o.unwrap()
    };
    let srv = unsafe {
        let mut o = None;
        device
            .CreateShaderResourceView(&tex, None, Some(&mut o))
            .unwrap();
        o.unwrap()
    };
    (tex, rtv, srv)
}

/// Create a point-sampled clamp sampler for one-to-one combo blits.
pub fn create_point_sampler(device: &ID3D11Device) -> ID3D11SamplerState {
    let d = D3D11_SAMPLER_DESC {
        Filter: D3D11_FILTER_MIN_MAG_MIP_POINT,
        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
        ComparisonFunc: D3D11_COMPARISON_NEVER,
        MaxLOD: f32::MAX,
        ..Default::default()
    };
    unsafe {
        let mut o = None;
        device.CreateSamplerState(&d, Some(&mut o)).unwrap();
        o.unwrap()
    }
}

// ───────────────────────── Uploads ─────────────────────────

/// Rewrite the full `[0..data.len())` buffer range with `MAP_WRITE_DISCARD`.
pub fn update_dynamic<T: Copy>(context: &ID3D11DeviceContext, buffer: &ID3D11Buffer, data: &[T]) {
    unsafe {
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        if context
            .Map(buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut m))
            .is_ok()
        {
            std::ptr::copy_nonoverlapping(data.as_ptr(), m.pData as *mut T, data.len());
            context.Unmap(buffer, 0);
        }
    }
}

/// Append through a wrapping ring with `MAP_WRITE_NO_OVERWRITE` without resetting GPU work.
///
/// Returns whether the rows reached the buffer. A refused map leaves the buffer as it was, and
/// the caller — which has already advanced its ring counters — must re-upload from its CPU
/// mirror or the slots it counts as filled draw stale rows: crosses that never appear, while
/// every full reset draws fine. The refusal is logged ONCE per process with its HRESULT, since
/// a per-frame line on a permanently refusing device would drown the log.
pub fn ring_write_no_overwrite<T: Copy>(
    context: &ID3D11DeviceContext,
    buffer: &ID3D11Buffer,
    head: u32,
    cap: u32,
    data: &[T],
) -> bool {
    let n = data.len() as u32;
    unsafe {
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        if let Err(error) = context.Map(buffer, 0, D3D11_MAP_WRITE_NO_OVERWRITE, 0, Some(&mut m)) {
            static REPORTED: std::sync::Once = std::sync::Once::new();
            REPORTED.call_once(|| {
                log::warn!(
                    "chart: MAP_WRITE_NO_OVERWRITE refused on a dynamic ring buffer ({error}); \
                     falling back to full re-uploads"
                );
            });
            return false;
        }
        let dst = m.pData as *mut T;
        if head + n <= cap {
            std::ptr::copy_nonoverlapping(data.as_ptr(), dst.add(head as usize), n as usize);
        } else {
            let first = (cap - head) as usize;
            std::ptr::copy_nonoverlapping(data.as_ptr(), dst.add(head as usize), first);
            std::ptr::copy_nonoverlapping(data.as_ptr().add(first), dst, n as usize - first);
        }
        context.Unmap(buffer, 0);
    }
    true
}

// ───────────────────────── Utilities ─────────────────────────

/// Device-loss guard shared by all own-pass layers: return `true` and update `seen`
/// when the GPU device generation changes. Each calling layer resets its own resources and counters
/// because reset sets differ; combo also increments `device_gen`, so only this check is shared.
pub fn device_changed(seen: &mut u64, gpu: &RawGpuAccess) -> bool {
    let generation = gpu.device_generation();
    if *seen != generation {
        *seen = generation;
        true
    } else {
        false
    }
}

/// Return the full backbuffer viewport using hook pixels; layers set it before backbuffer draws.
pub fn full_viewport(gpu: &RawGpuAccess) -> D3D11_VIEWPORT {
    D3D11_VIEWPORT {
        TopLeftX: 0.0,
        TopLeftY: 0.0,
        Width: gpu.width() as f32,
        Height: gpu.height() as f32,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    }
}

/// Wrap `RawGpuAccess` hook pointers as borrowed COM interfaces, then clone them into owned
/// windows-rs handles. Each clone performs `AddRef` and releases its reference on drop; the raw hook
/// pointers themselves are valid only for the callback duration. Returns `None` when the hook is
/// empty, such as on a non-D3D11 backend or device-loss frame.
pub fn borrow_d3d(
    gpu: &RawGpuAccess,
) -> Option<(ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView)> {
    let RawGpuAccess::D3d11(gpu) = gpu else {
        return None;
    };
    unsafe {
        let device = ID3D11Device::from_raw_borrowed(&gpu.device.as_ptr())?.clone();
        let context = ID3D11DeviceContext::from_raw_borrowed(&gpu.context.as_ptr())?.clone();
        let rtv = ID3D11RenderTargetView::from_raw_borrowed(&gpu.render_target.as_ptr())?.clone();
        Some((device, context, rtv))
    }
}

/// Debug-only DX11 readback: dumps the current render target to PNG once when
/// `MOON_CHART_DUMP_FRAME` is set. This captures the renderer output directly,
/// unlike desktop screenshots that can miss transparent/own-pass windows.
#[cfg(windows)]
pub fn debug_dump_rtv_once(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    rtv: &ID3D11RenderTargetView,
) {
    if DEBUG_FRAME_DUMP_DONE.swap(true, Ordering::Relaxed) {
        return;
    }
    let Some(path) = std::env::var_os("MOON_CHART_DUMP_FRAME").map(PathBuf::from) else {
        DEBUG_FRAME_DUMP_DONE.store(false, Ordering::Relaxed);
        return;
    };
    if path.as_os_str().is_empty() {
        DEBUG_FRAME_DUMP_DONE.store(false, Ordering::Relaxed);
        return;
    }
    let after = std::env::var("MOON_CHART_DUMP_FRAME_AFTER")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(1)
        .max(1);
    let seen = DEBUG_FRAME_DUMP_SEEN.fetch_add(1, Ordering::Relaxed) + 1;
    if seen < after {
        DEBUG_FRAME_DUMP_DONE.store(false, Ordering::Relaxed);
        return;
    }
    if let Err(error) = debug_dump_rtv_png(device, context, rtv, &path) {
        log::warn!(
            "{}",
            moon_core::applog::redact::file_failure(&error, "chartdx frame dump failed")
        );
    } else {
        log::info!("chartdx frame dumped");
    }
}

#[cfg(windows)]
fn debug_dump_rtv_png(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    rtv: &ID3D11RenderTargetView,
    path: &std::path::Path,
) -> anyhow::Result<()> {
    let resource = unsafe { rtv.GetResource()? };
    let texture: ID3D11Texture2D = resource.cast()?;
    debug_dump_texture_png(device, context, &texture, path)
}

/// Debug-only readback of the offscreen Combo cache texture.
#[cfg(windows)]
pub fn debug_dump_combo_texture_once(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
) {
    if DEBUG_COMBO_DUMP_DONE.swap(true, Ordering::Relaxed) {
        return;
    }
    let Some(path) = std::env::var_os("MOON_CHART_DUMP_COMBO").map(PathBuf::from) else {
        DEBUG_COMBO_DUMP_DONE.store(false, Ordering::Relaxed);
        return;
    };
    if path.as_os_str().is_empty() {
        DEBUG_COMBO_DUMP_DONE.store(false, Ordering::Relaxed);
        return;
    }
    if let Err(error) = debug_dump_texture_png(device, context, texture, &path) {
        log::warn!(
            "{}",
            moon_core::applog::redact::file_failure(&error, "chartdx combo dump failed")
        );
    } else {
        log::info!("chartdx combo dumped");
    }
}

#[cfg(windows)]
fn debug_dump_texture_png(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
    path: &std::path::Path,
) -> anyhow::Result<()> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe {
        texture.GetDesc(&mut desc);
    }
    if desc.Width == 0 || desc.Height == 0 {
        anyhow::bail!("empty render target {}x{}", desc.Width, desc.Height);
    }

    let staging_desc = D3D11_TEXTURE2D_DESC {
        Width: desc.Width,
        Height: desc.Height,
        MipLevels: 1,
        ArraySize: 1,
        Format: desc.Format,
        SampleDesc: desc.SampleDesc,
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut staging = None;
    unsafe {
        device.CreateTexture2D(&staging_desc, None, Some(&mut staging))?;
    }
    let staging: ID3D11Texture2D =
        staging.ok_or_else(|| anyhow::anyhow!("staging texture is null"))?;
    let source_resource: ID3D11Resource = texture.cast()?;
    let staging_resource: ID3D11Resource = staging.cast()?;
    unsafe {
        context.CopyResource(&staging_resource, &source_resource);
    }

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe {
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
    }
    let result = (|| -> anyhow::Result<()> {
        let width = desc.Width as usize;
        let height = desc.Height as usize;
        let row_pitch = mapped.RowPitch as usize;
        let src = mapped.pData as *const u8;
        let mut rgba = vec![0u8; width * height * 4];
        for y in 0..height {
            let row = unsafe { std::slice::from_raw_parts(src.add(y * row_pitch), width * 4) };
            for x in 0..width {
                let si = x * 4;
                let di = (y * width + x) * 4;
                rgba[di] = row[si + 2];
                rgba[di + 1] = row[si + 1];
                rgba[di + 2] = row[si];
                rgba[di + 3] = row[si + 3];
            }
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        image::save_buffer(
            path,
            &rgba,
            desc.Width,
            desc.Height,
            image::ColorType::Rgba8,
        )?;
        Ok(())
    })();
    unsafe {
        context.Unmap(&staging, 0);
    }
    result
}

// ───────────────────────── Scissor clipping ─────────────────────────

/// Create a scissor-enabled rasterizer by copying GPUI's default and enabling `ScissorEnable`.
///
/// GPUI renders with scissoring disabled, so own-pass must set its state to keep price-positioned
/// order-book bars and order lines from spilling outside the plot onto toolbars or scales. Restore
/// GPUI state after the pass; see the callback in `mod.rs`.
pub fn create_scissor_rasterizer(device: &ID3D11Device) -> ID3D11RasterizerState {
    let desc = D3D11_RASTERIZER_DESC {
        FillMode: D3D11_FILL_SOLID,
        CullMode: D3D11_CULL_NONE,
        FrontCounterClockwise: false.into(),
        DepthBias: 0,
        DepthBiasClamp: 0.0,
        SlopeScaledDepthBias: 0.0,
        DepthClipEnable: true.into(),
        ScissorEnable: true.into(),
        MultisampleEnable: true.into(),
        AntialiasedLineEnable: false.into(),
    };
    unsafe {
        let mut s = None;
        device.CreateRasterizerState(&desc, Some(&mut s)).unwrap();
        s.unwrap()
    }
}

/// Set a window-pixel scissor rectangle and the scissor rasterizer.
///
/// The rectangle is the layer drawing area, including the panel plot and order book; rasterization
/// discards everything outside it.
pub fn set_scissor(
    context: &ID3D11DeviceContext,
    rs: &ID3D11RasterizerState,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
) {
    unsafe {
        context.RSSetState(Some(rs));
    }
    set_scissor_rect(context, l, t, r, b);
}

/// Update only the scissor rectangle without changing rasterizer state.
pub fn set_scissor_rect(context: &ID3D11DeviceContext, l: f32, t: f32, r: f32, b: f32) {
    let rect = RECT {
        left: l.floor() as i32,
        top: t.floor() as i32,
        right: r.ceil() as i32,
        bottom: b.ceil() as i32,
    };
    unsafe {
        context.RSSetScissorRects(Some(&[rect]));
    }
}
