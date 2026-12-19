//! Backend-neutral GPU structs shared by DX11, Metal, and wgpu chart passes.
//! Also includes small builders and helpers that convert feed data into these GPU instances.

use moon_chart::layers::{LineInstance, MarkerInstance, SegInstance, ZoneInstance};
use moon_core::data::PriceLinePoint;
use moon_core::feed::{PricePoint, Tick};

/// Convert sRGB `[u8; 3]` to `[f32; 4]` with alpha one for cbuffer colors converted to linear by shaders.
pub fn rgb4(c: [u8; 3]) -> [f32; 4] {
    [
        c[0] as f32 / 255.0,
        c[1] as f32 / 255.0,
        c[2] as f32 / 255.0,
        1.0,
    ]
}

/// Convert sRGB `[u8; 3]` plus an opacity to `[f32; 4]`, clamping the alpha into 0..1.
///
/// Lives beside [`rgb4`] rather than in one consumer: it is the same conversion with the alpha
/// channel filled, and two callers in different modules had no shared home for it.
pub fn rgba3(rgb: [u8; 3], alpha: f32) -> [f32; 4] {
    let mut out = rgb4(rgb);
    out[3] = alpha.clamp(0.0, 1.0);
    out
}

/// Convert a packed `0xRRGGBB` palette token to the chart layers' sRGB channels.
///
/// `MoonPalette` stores colours packed; every chart layer takes them unpacked. One place does the
/// unpacking so a second caller cannot get the shifts subtly wrong.
pub fn accent_rgb4(accent: u32) -> [f32; 4] {
    rgb4(unpack_rgb(accent))
}

/// Split a packed `0xRRGGBB` token into its three channels.
///
/// The shifts themselves, so a caller that needs an ALPHA with them — a button's plate takes the
/// theme's colour at its own opacity — goes through the same three lines as [`accent_rgb4`] rather
/// than writing a fourth copy of them.
pub fn unpack_rgb(packed: u32) -> [u8; 3] {
    [(packed >> 16) as u8, (packed >> 8) as u8, packed as u8]
}

pub use moon_chart::layers::fill_cross_upload;

/// Fill the GPU LIQUIDATION trade-cross buffer from ticks.
///
/// Tick quantity is an absolute magnitude and side is stored separately. Every liquidation is
/// deliberately uploaded with `side = 2`, so the shader selects the liquidation color and the
/// volume pass skips it. Cross geometry matches ordinary trades.
pub fn fill_liq_upload(ticks: &[Tick], epoch_ms: f64, out: &mut Vec<ChartCross>) {
    out.clear();
    out.reserve(ticks.len());
    out.extend(ticks.iter().map(|t| ChartCross {
        time_rel: (t.time_ms - epoch_ms) as f32,
        price: t.price,
        side: 2,
        qty: t.qty.max(0.0),
    }));
}

/// Fill a last or mark price-line point buffer from `PricePoint`, discarding non-finite and
/// non-positive prices; a [`PricePoint::gap`] is kept as the GPU's gap point. `break_holes` as
/// in [`extend_price_upload`].
pub fn fill_price_upload(
    points: &[PricePoint],
    epoch_ms: f64,
    break_holes: bool,
    out: &mut Vec<PriceLinePoint>,
) {
    out.clear();
    extend_price_upload(points, epoch_ms, break_holes, out);
}

/// Longest step between two LIVE price-line points still drawn as one straight segment, in ms.
///
/// The core sends its whole price list about every two seconds, and both the live ring and the
/// core's archive keep every list, so a longer step is a stretch the terminal received nothing
/// for — the computer slept, the link was down — and a straight segment across it would draw a
/// move that never happened. Fifteen minutes: far past the live cadence, far short of a sleep.
const PRICE_LINE_HOLE_MS: f32 = 15.0 * 60_000.0;

/// [`fill_price_upload`] without the clear: appends the converted `points` to `out`.
///
/// With `break_holes`, a step longer than [`PRICE_LINE_HOLE_MS`] between two real points — the
/// last one already in `out` included, so an append breaks exactly where a full rebuild would —
/// gets a gap point in its middle. Only for the live chart: the trade window lays the price
/// file's lines over the rings, and inside a recorded stretch those keep a point per CHANGE, so a
/// long step there is a price that held. The window breaks its lines only at the stretches' edges
/// (`replay_prices.rs`); a hole in the ring part around them is still bridged there.
pub fn extend_price_upload(
    points: &[PricePoint],
    epoch_ms: f64,
    break_holes: bool,
    out: &mut Vec<PriceLinePoint>,
) {
    out.reserve(points.len());
    let mut prev = out
        .last()
        .filter(|p| break_holes && !p.is_gap())
        .map(|p| p.time_rel_ms);
    for p in points {
        // A gap passes through as one: the shaders draw nothing to it or from it.
        if !(p.is_gap() || (p.price.is_finite() && p.price > 0.0)) {
            continue;
        }
        let time_rel_ms = (p.time_ms - epoch_ms) as f32;
        match p.is_gap() {
            true => prev = None,
            false if break_holes => {
                if let Some(at) = prev.filter(|at| time_rel_ms - at > PRICE_LINE_HOLE_MS) {
                    out.push(PriceLinePoint {
                        time_rel_ms: (at + time_rel_ms) * 0.5,
                        price: moon_core::data::price_line::PRICE_LINE_GAP,
                    });
                }
                prev = Some(time_rel_ms);
            }
            false => {}
        }
        out.push(PriceLinePoint {
            time_rel_ms,
            price: p.price,
        });
    }
}

/// Shared trade-cross storage lets the optimized chart crate copy owned ring snapshots.
pub use moon_chart::layers::ChartCross;

/// One candle in the candle-layer GPU buffer, matching `Candle` in candles.hlsl.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct CandleGpu {
    pub t_open_rel: f32,
    pub open: f32,
    pub high: f32,
    pub low: f32,
    pub close: f32,
    /// This candle's turnover in the QUOTE currency, not base volume — the bottom volume band is
    /// its only consumer. The field keeps the generic name because the three shader counterparts
    /// call this ordered slot `volume`/`vol`; its position in the `repr(C)` record, rather than the
    /// Rust identifier, is the wire-layout contract shared by the backends.
    pub volume: f32,
    /// Candle-specific time frame in relative milliseconds; zero uses series `style.tf_rel_ms`.
    ///
    /// Higher time frames fill the history tail with wider, muted candles.
    pub tf_rel: f32,
}

/// One sample in the sides-band GPU buffer, matching `SideBucket` in side_volume.hlsl: the
/// rolling bought/sold sums at that moment, drawn over `tf_rel` — the sampling step.
///
/// Times are relative to the chart epoch like [`CandleGpu`]'s, and both amounts are QUOTE
/// turnover — the band is monetary, see `moon_chart::side_volume`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SideVolumeGpu {
    pub t_open_rel: f32,
    pub tf_rel: f32,
    pub buy: f32,
    pub sell: f32,
}

/// Most samples the sides band uploads: 512 KB of VRAM at 16 bytes per instance.
///
/// The samples are one per screen pixel (never finer than a second), so a read is the visible
/// window plus its prefetch in pixels — a few thousand; nothing ordinary reaches this. The cut is
/// made HERE, before any backend sees the buffer, so Windows, Linux and macOS draw the same set of
/// samples — the D3D layer's own cap is a second guard on the same number, not a different rule.
/// On overflow only the newest tail is kept; `side_volume_dropped` counts them.
pub const SIDE_VOLUME_CAPACITY: usize = 32_768;

/// Fill the sides-band GPU buffer from a bucket series, converting time relative to the epoch.
///
/// The source returns buckets in time order, so the newest tail is the slice's end.
///
/// Args:
///     buckets: Retained buckets, oldest first.
///     epoch_ms: The chart's epoch, unix milliseconds.
///     out: Reused buffer; cleared first.
pub fn fill_side_volume_upload(
    buckets: &[moon_core::market::SideVolumeBucket],
    epoch_ms: f64,
    out: &mut Vec<SideVolumeGpu>,
) {
    out.clear();
    let buckets = if buckets.len() > SIDE_VOLUME_CAPACITY {
        crate::diag::bump_by(
            &crate::diag::CHART_SIDE_VOLUME_DROPPED,
            (buckets.len() - SIDE_VOLUME_CAPACITY) as u64,
        );
        &buckets[buckets.len() - SIDE_VOLUME_CAPACITY..]
    } else {
        buckets
    };
    out.reserve(buckets.len());
    out.extend(buckets.iter().map(|b| SideVolumeGpu {
        t_open_rel: (b.t_open_ms as f64 - epoch_ms) as f32,
        tf_rel: b.tf_ms as f32,
        buy: b.buy_quote.max(0.0),
        sell: b.sell_quote.max(0.0),
    }));
}

/// One row in the horizontal-volume GPU buffer, matching `HvolRow` in hvol.hlsl: a price band
/// and what was bought and sold inside it over the profile's window, QUOTE turnover.
///
/// Prices are absolute, like the order book's levels: the row is placed against the pane view's
/// price mapping, and nothing about it is relative to the chart epoch.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct HvolRowGpu {
    pub price_lo: f32,
    pub price_hi: f32,
    pub buy: f32,
    pub sell: f32,
}

/// Most rows the horizontal volumes upload: 256 KB of VRAM at 16 bytes per instance.
///
/// What is uploaded is the zone's SAMPLES — one per device pixel of its height, so a few
/// thousand at the very most on a tall display. The cut is made HERE, before any backend sees the
/// buffer, so every platform draws the same rows. On overflow the rows farthest from the middle
/// are dropped and `hvol_dropped` counts them.
pub const HVOL_CAPACITY: usize = 16_384;

/// Fill the horizontal-volume GPU buffer from a profile.
///
/// Args:
///     rows: Profile rows, sorted by price.
///     out: Reused buffer; cleared first.
pub fn fill_hvol_upload(rows: &[moon_core::market::PriceProfileRow], out: &mut Vec<HvolRowGpu>) {
    out.clear();
    let rows = if rows.len() > HVOL_CAPACITY {
        crate::diag::bump_by(
            &crate::diag::CHART_HVOL_DROPPED,
            (rows.len() - HVOL_CAPACITY) as u64,
        );
        let start = (rows.len() - HVOL_CAPACITY) / 2;
        &rows[start..start + HVOL_CAPACITY]
    } else {
        rows
    };
    out.reserve(rows.len());
    out.extend(rows.iter().map(|r| HvolRowGpu {
        price_lo: r.price_lo,
        price_hi: r.price_hi,
        buy: r.buy_quote.max(0.0),
        sell: r.sell_quote.max(0.0),
    }));
}

/// Instances of the horizontal volumes' backdrop pass: the zone's fill and its four border edges.
/// Every backend draws the same five; a backend drawing fewer leaves an edge unpainted.
pub const HVOL_BG_INSTANCES: u32 = 5;

/// Horizontal-volume style constants: cbuffer `HvolStyle` at b1 in hvol.hlsl,
/// `@group(0) @binding(1)` in native_hvol.wgsl, and `[[buffer(3)]]` in chart_native.metal.
///
/// Every member is a `[f32; 4]` for the reason [`PriceStyleGpu`] gives. Six of them: the member
/// count is pinned by `theme_contract` against the three shader structs. The zone travels HERE
/// rather than as a third `ChartViewGpu`: the rows are placed against the PANE view's price
/// mapping (the zone shares the plot's top and height), and only their horizontal extent is the
/// zone's own.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct HvolStyleGpu {
    /// The zone in physical pixels: `x`, `y`, `w`, `h`. A zero width draws nothing.
    pub zone: [f32; 4],
    /// Bought rgb + opacity — the bottom band's own colour and opacity.
    pub buy: [f32; 4],
    /// Sold rgb + opacity — likewise.
    pub sell: [f32; 4],
    /// Zone backdrop rgb + opacity, drawn under the rows in every mode (Moonbot's `transparent`
    /// is about the captions' plates, not the zone).
    pub bg: [f32; 4],
    /// Zone frame rgb + opacity, drawn with the backdrop.
    pub border: [f32; 4],
    /// `x` 1 laid over the plot (no backdrop or frame, rows grow from the zone's LEFT edge
    /// rightward), 0 carved out beside it (rows grow from the RIGHT edge, the plot side, leftward,
    /// as the reference draws them) - `y` 1 stacked (sold after bought), 0 overlaid -
    /// `z` 1/visible_max, quantized - `w` border thickness in physical px.
    pub m: [f32; 4],
}

impl HvolStyleGpu {
    /// Whether the zone is laid over the plot rather than carved out beside it (`m.x`).
    pub fn is_overlay(&self) -> bool {
        self.m[0] >= 0.5
    }
}

/// Price-line style constants: cbuffer `PriceStyle` at b1 in crosses.hlsl,
/// `@group(0) @binding(2)` in native_price.wgsl, and `[[buffer(2)]]` in chart_native.metal.
///
/// Every member is a `[f32; 4]` on purpose. A bare `f32` or `[f32; 2]` is exactly where HLSL's
/// 16-byte straddle rule, WGSL's vec4 alignment and MSL's C rules stop agreeing, and nothing in
/// this repository compiles a shader, so that disagreement would be silent.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct PriceStyleGpu {
    /// Last-price line, rgb + alpha.
    pub last: [f32; 4],
    /// Mark-price line, rgb + alpha.
    pub mark: [f32; 4],
    /// `x` is the line HALF-width in physical pixels; the rest is padding to 16 bytes.
    pub m: [f32; 4],
}

/// Trade-tick constants: `TickStyle` at b2 in crosses.hlsl, `@group(0) @binding(2)`
/// in native_crosses.wgsl, and `[[buffer(2)]]` in chart_native.metal.
/// Four vec4 members keep offsets 0/16/32/48 and size 64 identical across shader languages.
/// Explicit alignment preserves the 16-byte uniform contract; alpha remains owned by each pass.
#[repr(C, align(16))]
#[derive(Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct TickStyleGpu {
    /// Buy sRGB colour; the fourth channel is unused.
    pub buy: [f32; 4],
    /// Sell sRGB colour; the fourth channel is unused.
    pub sell: [f32; 4],
    /// Liquidation sRGB colour; the fourth channel is unused.
    pub liq: [f32; 4],
    /// `x` is `1` while this pane's trade bubbles are drawn — the clusters layer draws the trades
    /// then and the cross pass culls them, keeping the liquidations — and `0` otherwise, bubble
    /// mode included while the view has no usable X scale; the rest is padding.
    pub shape: [f32; 4],
}

impl Default for TickStyleGpu {
    /// Preserves dark colour defaults before the first theme upload.
    fn default() -> Self {
        Self {
            buy: rgb4([47, 168, 92]),
            sell: rgb4([255, 142, 90]),
            liq: rgb4([255, 255, 0]),
            shape: [0.0; 4],
        }
    }
}

/// Candle-layer style constants matching cbuffer `CandleStyle` at b1 in candles.hlsl.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct CandleStyleGpu {
    pub up: [f32; 4],
    pub down: [f32; 4],
    pub neutral: [f32; 4],
    /// Bucket width in relative milliseconds.
    pub tf_rel_ms: f32,
    /// Trade-zone start in relative milliseconds; `f32::MAX` means no zone.
    pub zone_start_rel: f32,
    /// Mode: zero is filled, one is outline, and two is outline in the zone.
    pub mode: f32,
    /// Outline thickness in physical pixels.
    pub outline_px: f32,
    pub wicks_in_zone: f32,
    pub neutral_in_zone: f32,
    pub fill_alpha: f32,
    /// Hidden-candle zone start in relative milliseconds; `f32::MAX` disables hiding.
    ///
    /// Candles at or beyond this boundary do not render, except the outlined current candle
    /// identified by `open_path_rel`; closed-candle hiding keeps its existing semantics.
    pub hide_start_rel: f32,
    /// Current candle to outline when its finer path is resident; MAX disables it.
    pub open_path_rel: f32,
    /// Keeps the uniform's final register aligned identically on every backend.
    pub path_pad: [f32; 3],
}

/// Bottom candle-volume style: cbuffer `VolumeStyle` at b2 in candles.hlsl,
/// `@group(0) @binding(3)` in native_candles.wgsl, and `[[buffer(3)]]` in chart_native.metal.
///
/// All-`[f32; 4]` for the same packing reason as [`PriceStyleGpu`].
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct VolumeStyleGpu {
    /// Rising-bucket colour, rgb + the band opacity.
    pub up: [f32; 4],
    /// Falling-bucket colour, rgb + the band opacity.
    pub down: [f32; 4],
    /// Scale-bracket colour, rgb + alpha.
    pub scale: [f32; 4],
    /// `x` style (0 off, 2 hills; 1 was the retired bars style and is never uploaded) - `y` band
    /// height as a fraction of the plot -
    /// `z` 1/visible_max, quantized - `w` the second reference line's height over the maximum,
    /// 0..1: the visible average, or one half with the sides switch on.
    pub m: [f32; 4],
    /// `x` unused, once a fixed band-height cap - `y` unused, once the retired bars style's max
    /// bar width - `z` scale-bracket stem and tick thickness in physical px - `w` the bracket
    /// stem's SIGNED inset in physical px: from the plot's left edge when non-negative, from its
    /// right edge when negative (`moon_chart::volume_bars::scale_bracket_signed_inset`).
    ///
    /// `x` and `y` are kept rather than repacked: the wire layout of this struct is pinned by
    /// `theme_contract`, and shifting two live fields to reclaim dead slots would rewrite every
    /// shader's member list for nothing.
    pub m2: [f32; 4],
    /// The bought/sold switch (`ChartGraphicsCfg::candle_volume_sides`): `x` 0 off, 1 overlaid,
    /// 2 stacked - `y` where the split history begins, relative ms (candles from there on are
    /// culled, the sides layer draws instead) - `z` the rolling interval, relative ms (a candle's
    /// turnover is read as `vol × z / tf` so both halves share `m.z`) - `w` the scale bracket's
    /// tick length in physical px.
    ///
    /// The candle half keeps its own up/down colours with the switch on: the reader asked for the
    /// same picture as without it, only continued into the split where the history allows.
    pub m3: [f32; 4],
}

/// Fill the candle GPU buffer from a series, converting time relative to the epoch.
///
/// `tf_ms` is the parallel per-candle time-frame array; an empty array uses the series time frame for
/// every candle. Higher time frames fill the history tail at their own widths.
pub fn fill_candle_upload(
    candles: &[moon_core::market::ChartCandle],
    tf_ms: &[f32],
    epoch_ms: f64,
    out: &mut Vec<CandleGpu>,
) {
    out.clear();
    extend_candle_upload(candles, tf_ms, epoch_ms, out);
}

/// [`fill_candle_upload`] without the clear: appends the converted `candles` to `out`, so a changed
/// tail can be re-applied to a retained list. `tf_ms` is indexed relative to `candles`.
pub fn extend_candle_upload(
    candles: &[moon_core::market::ChartCandle],
    tf_ms: &[f32],
    epoch_ms: f64,
    out: &mut Vec<CandleGpu>,
) {
    out.reserve(candles.len());
    out.extend(candles.iter().enumerate().map(|(i, c)| CandleGpu {
        t_open_rel: (c.t_open_ms - epoch_ms) as f32,
        open: c.open,
        high: c.high,
        low: c.low,
        close: c.close,
        volume: c.quote_volume,
        tf_rel: tf_ms.get(i).copied().unwrap_or(0.0),
    }));
}

// ── GPU cross ring: shared backend helpers ───────────────────────────────────
// The functions below serve DX11 combo, Metal, and wgpu backends. The compiled subset depends on the
// platform because other backends are excluded, so some functions appear unused on each OS and need
// targeted `#[allow(dead_code)]`. This is NOT dead code; removal would break other platforms.
#[allow(dead_code)]
pub fn cross_append_ranges(start: usize, len: usize, capacity: usize) -> [(usize, usize); 2] {
    if len == 0 || capacity == 0 {
        return [(0, 0), (0, 0)];
    }
    let start = start.min(capacity - 1);
    let first = len.min(capacity - start);
    let second = len.saturating_sub(first);
    [(start, first), (0, second)]
}

/// Queue the ring runs an append of `append_len` rows at `head` wrote for an incremental bake.
/// Returns `false`, queuing nothing, when the queued runs would reach the whole ring: a later run
/// would then overwrite a queued slot and draw it twice, so only a full bake can draw them.
#[allow(dead_code)]
pub fn queue_appended_ranges(
    pending: &mut Vec<(usize, usize)>,
    head: usize,
    append_len: usize,
    capacity: usize,
) -> bool {
    let queued: usize = pending.iter().map(|&(_, count)| count).sum();
    if queued.saturating_add(append_len) >= capacity {
        return false;
    }
    pending.extend(
        cross_append_ranges(head, append_len, capacity)
            .into_iter()
            .filter(|&(_, count)| count > 0),
    );
    true
}

#[allow(dead_code)]
pub fn evicted_cross_ranges(
    head: usize,
    count: usize,
    capacity: usize,
    append_len: usize,
) -> [(usize, usize); 2] {
    if append_len == 0 || capacity == 0 || count == 0 {
        return [(0, 0), (0, 0)];
    }
    let count = count.min(capacity);
    let append_len = append_len.min(capacity);
    if count == capacity {
        return cross_append_ranges(head, append_len, capacity);
    }
    let evicted = count.saturating_add(append_len).saturating_sub(capacity);
    if evicted == 0 {
        [(0, 0), (0, 0)]
    } else {
        [(0, evicted.min(count)), (0, 0)]
    }
}

#[allow(dead_code)]
pub fn cross_volume_max<'a>(crosses: impl IntoIterator<Item = &'a ChartCross>) -> (f32, f32) {
    let mut buy = 1e-6f32;
    let mut sell = 1e-6f32;
    for c in crosses {
        match c.side {
            0 => buy = buy.max(c.qty),
            1 => sell = sell.max(c.qty),
            _ => {} // side >= 2 liquidations have no volume bars and do not affect scale
        }
    }
    (buy, sell)
}

#[allow(dead_code)]
pub fn update_cross_volume_max(max: &mut (f32, f32), data: &[ChartCross]) -> bool {
    let before = *max;
    for c in data {
        match c.side {
            0 => max.0 = max.0.max(c.qty),
            1 => max.1 = max.1.max(c.qty),
            _ => {} // side >= 2 liquidations are excluded from volume scale
        }
    }
    before != *max
}

#[allow(dead_code)]
pub fn ranges_touch_volume_max(
    crosses: &[ChartCross],
    ranges: &[(usize, usize); 2],
    volume_max: (f32, f32),
) -> bool {
    for &(start, count) in ranges {
        let end = start.saturating_add(count).min(crosses.len());
        for c in &crosses[start.min(end)..end] {
            if (c.side == 0 && c.qty >= volume_max.0) || (c.side == 1 && c.qty >= volume_max.1) {
                return true;
            }
        }
    }
    false
}

#[allow(dead_code)]
pub fn ranges_have_entries(ranges: &[(usize, usize); 2]) -> bool {
    ranges.iter().any(|&(_, count)| count > 0)
}

#[cfg(test)]
mod tests;

#[allow(dead_code)]
pub fn ordered_cross_ring(
    buf: &[ChartCross],
    head: usize,
    count: usize,
    capacity: usize,
) -> Vec<ChartCross> {
    let capacity = capacity.max(1);
    let count = count.min(capacity).min(buf.len());
    if count == 0 {
        return Vec::new();
    }
    let start = if count == capacity {
        head % capacity
    } else {
        0
    };
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let idx = (start + i) % capacity;
        if let Some(cross) = buf.get(idx) {
            out.push(*cross);
        }
    }
    out
}

/// Also used by the DX11 price-line ring.
#[allow(dead_code)] // each backend compiles its own subset of these ring helpers
pub fn reset_cross_ring<T: Copy>(
    buf: &mut Vec<T>,
    head: &mut usize,
    count: &mut usize,
    capacity: usize,
    data: &[T],
) {
    let capacity = capacity.max(1);
    let start = data.len().saturating_sub(capacity);
    buf.clear();
    buf.extend_from_slice(&data[start..]);
    *count = buf.len();
    *head = *count % capacity;
}

/// Also used by the DX11 price-line ring.
#[allow(dead_code)] // each backend compiles its own subset of these ring helpers
pub fn append_cross_ring<T: Copy + bytemuck::Zeroable>(
    buf: &mut Vec<T>,
    head: &mut usize,
    count: &mut usize,
    capacity: usize,
    data: &[T],
) {
    let capacity = capacity.max(1);
    if data.is_empty() {
        return;
    }
    if data.len() >= capacity {
        reset_cross_ring(buf, head, count, capacity, data);
        return;
    }
    if buf.len() < capacity {
        buf.resize(capacity, T::zeroed());
    }
    for cross in data {
        buf[*head] = *cross;
        *head = (*head + 1) % capacity;
        *count = (*count + 1).min(capacity);
    }
}

/// Chronological index range of a physical tick ring's rows that may lie in `[from, to]`,
/// widened by the ring's `max_lateness` evidence; the slot layout itself is untouched.
#[allow(dead_code)] // each backend compiles its own subset of these ring helpers
pub fn ring_time_range(
    ring: &[ChartCross],
    head: usize,
    count: usize,
    capacity: usize,
    max_lateness: f64,
    (from, to): (f64, f64),
) -> std::ops::Range<usize> {
    let capacity = capacity.max(1);
    let count = count.min(capacity).min(ring.len());
    let origin = if count == capacity {
        head % capacity
    } else {
        0
    };
    moon_chart::tick_volume::tick_time_range(count, max_lateness, from, to, |index| {
        ring[(origin + index) % capacity].time_rel
    })
}

/// Physical slot runs a full bake over the time `span` draws, in ascending slot (draw) order so
/// overlapping ticks blend as in an unculled draw.
#[allow(dead_code)] // each backend compiles its own subset of these ring helpers
pub fn ring_span_runs(
    ring: &[ChartCross],
    head: usize,
    count: usize,
    capacity: usize,
    max_lateness: f64,
    span: (f64, f64),
) -> [(usize, usize); 2] {
    let count = count.min(capacity.max(1)).min(ring.len());
    moon_chart::tick_volume::tick_slot_runs(
        ring_time_range(ring, head, count, capacity, max_lateness, span),
        head,
        count,
        capacity.max(1),
    )
}

/// Non-empty row slices of the ring `runs`, in the order given, each clamped to the ring.
#[allow(dead_code)] // each backend compiles its own subset of these ring helpers
pub fn ring_run_slices<'a>(
    ring: &'a [ChartCross],
    runs: &[(usize, usize)],
) -> Vec<&'a [ChartCross]> {
    runs.iter()
        .map(|&(start, count)| {
            let end = start.saturating_add(count).min(ring.len());
            &ring[start.min(end)..end]
        })
        .filter(|rows| !rows.is_empty())
        .collect()
}

/// Thin a dense full bake over `runs` to what its bitmap can show, gathering the kept rows into
/// `out` in original draw order. Returns `false`, leaving `out` untouched, when the span is too
/// sparse to reduce and the raw runs should draw instead.
#[allow(dead_code)] // each backend compiles its own subset of these ring helpers
pub fn lod_bake_rows(
    ring: &[ChartCross],
    runs: [(usize, usize); 2],
    cols: &moon_chart::tick_volume::BakeColumns,
    cross_pass: bool,
    pick: &mut moon_chart::tick_volume::LodPick,
    out: &mut Vec<ChartCross>,
) -> bool {
    let rows_in_span = runs.iter().map(|&(_, count)| count).sum();
    if !moon_chart::tick_volume::lod_applies(rows_in_span, cols.width_px) {
        return false;
    }
    let span_rows = runs
        .into_iter()
        .flat_map(|(start, count)| start..start + count)
        .map(|slot| {
            let c = &ring[slot];
            (slot as u32, c.time_rel, c.price, c.side, c.qty)
        });
    let picked = if cross_pass {
        moon_chart::tick_volume::reduce_crosses(span_rows, cols, pick);
        &pick.cross
    } else {
        moon_chart::tick_volume::reduce_volume(span_rows, cols, pick);
        &pick.volume
    };
    out.clear();
    out.extend(picked.iter().map(|&slot| ring[slot as usize]));
    true
}

/// Chart transform uniform. Keep field order in sync with HLSL/MSL/WGSL.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ChartViewGpu {
    pub bounds: [f32; 4],
    pub resolution: [f32; 2],
    pub time_to_px: f32,
    pub view_time0: f32,
    pub price_to_px: f32,
    pub view_price0: f32,
    pub marker_half: f32,
    /// The base view's right-edge time; the DX11 candle layer and the combo layer (`combo.rs`
    /// `run_view`, and its price lines) override it with an instance offset on local copies.
    pub pad: f32,
    pub volume_buy_inv: f32,
    pub volume_sell_inv: f32,
    pub volume_alpha: f32,
    pub _pad2: f32,
}

impl ChartViewGpu {
    /// Content may reach the book, but never the price/time gutters or a carved volume zone.
    /// Cursor readouts and axis labels deliberately keep the enclosing pane instead.
    pub fn content_clip(&self, book: &Self) -> [f32; 4] {
        [
            self.bounds[0],
            self.bounds[1],
            (self.bounds[0] + self.bounds[2]).max(book.bounds[0] + book.bounds[2]),
            self.bounds[1] + self.bounds[3],
        ]
    }
}

/// Quad blit/background uniform.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct BlitParams {
    pub dst: [f32; 4],
    pub resolution: [f32; 2],
    pub uv_off: [f32; 2],
    pub uv_scale: [f32; 2],
    pub pad: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct BackgroundParams {
    pub dst: [f32; 4],
    pub resolution: [f32; 2],
    pub uv_off: [f32; 2],
    pub uv_scale: [f32; 2],
    pub opacity: f32,
    pub _pad: f32,
    pub bg: [f32; 4],
}

impl Default for BackgroundParams {
    fn default() -> Self {
        Self {
            dst: [0.0, 0.0, 1.0, 1.0],
            resolution: [1.0, 1.0],
            uv_off: [0.0, 0.0],
            uv_scale: [1.0, 1.0],
            opacity: 0.0,
            _pad: 0.0,
            bg: [0.0, 0.0, 0.0, 1.0],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GridParams {
    pub bounds: [f32; 4],
    pub resolution: [f32; 2],
    /// Number of static vertical width divisions, independent of time.
    pub n_vert: f32,
    /// Number of static horizontal height divisions, independent of price.
    pub n_horiz: f32,
    /// Reserved, formerly `price_to_px` or `view_price0`.
    ///
    /// Keep it zero so price movement does not invalidate the static grid.
    pub _pad0: f32,
    pub _pad1: f32,
    pub grid_alpha: f32,
    pub bg_alpha: f32,
    pub bg: [f32; 4],
    pub grid_col: [f32; 4],
}

/// Native cursor/crosshair overlay. Coordinates are physical window pixels.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct CursorParams {
    /// Combined chart+book area: x, y, w, h.
    pub bounds: [f32; 4],
    pub resolution: [f32; 2],
    pub cursor: [f32; 2],
    pub color: [f32; 4],
    pub thickness: f32,
    pub enabled: f32,
    pub _pad: [f32; 2],
}

/// Native cursor readout chip background. Coordinates are physical window pixels.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ReadoutRect {
    pub dst: [f32; 4],
    pub bg: [f32; 4],
    pub border: [f32; 4],
    /// x = border width in px.
    pub m: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
/// Order-book uniforms, packed as 16-byte rows identically in HLSL, WGSL and Metal.
pub struct BookStyle {
    /// Spread-gap background between best bid and ask, or the entire zone without a book.
    pub book_bg: [f32; 4],
    pub bid: [f32; 4],
    pub ask: [f32; 4],
    /// Resolved bid level-line sRGB colour.
    pub level_bid: [f32; 4],
    /// Resolved ask level-line sRGB colour.
    pub level_ask: [f32; 4],
    /// x = level-line opacity, y = level-line height in physical px.
    pub level: [f32; 4],
    /// Ask-half background above the best ask.
    pub bg_ask: [f32; 4],
    /// Bid-half background below the best bid.
    pub bg_bid: [f32; 4],
    /// `x` is best ask price, `y` is best bid price, and `z` indicates book presence as zero or one.
    pub edges: [f32; 4],
}

impl Default for BookStyle {
    /// Preserve the bootstrap wall and automatic level colours until theme upload.
    fn default() -> Self {
        Self {
            book_bg: [0.0745, 0.0784, 0.0863, 1.0],
            bid: [0.1294, 0.5137, 0.1922, 1.0],
            ask: [1.0, 0.4980, 0.3137, 1.0],
            level_bid: [0.1294 * 1.25, 0.5137 * 1.25, 0.1922 * 1.25, 1.0],
            level_ask: [1.0, 0.4980 * 1.25, 0.3137 * 1.25, 1.0],
            level: [0.5, 1.5, 0.0, 0.0],
            bg_ask: [0.0745, 0.0784, 0.0863, 1.0],
            bg_bid: [0.0745, 0.0784, 0.0863, 1.0],
            edges: [0.0; 4],
        }
    }
}

impl BookStyle {
    /// Compare without live bid and ask edges.
    ///
    /// Every non-edge style field is compared: the book or spread background, bid and ask fill RGBA
    /// including opacity, level colours, opacity and thickness, and ask and bid region backgrounds.
    /// A change to any of them requires an immediate rebake; live edges use the throttled bake.
    pub fn eq_ignore_edges(&self, other: &Self) -> bool {
        self.book_bg == other.book_bg
            && self.bid == other.bid
            && self.ask == other.ask
            && self.level_bid == other.level_bid
            && self.level_ask == other.level_ask
            && self.level == other.level
            && self.bg_ask == other.bg_ask
            && self.bg_bid == other.bg_bid
    }
}

pub fn cover_uv(dst_w: f32, dst_h: f32, img_aspect: f32) -> ([f32; 2], [f32; 2]) {
    let dst_aspect = dst_w.max(1.0) / dst_h.max(1.0);
    if img_aspect > dst_aspect {
        let u = (dst_aspect / img_aspect).clamp(0.0, 1.0);
        ([(1.0 - u) * 0.5, 0.0], [u, 1.0])
    } else {
        let v = (img_aspect / dst_aspect).clamp(0.0, 1.0);
        ([0.0, (1.0 - v) * 0.5], [1.0, v])
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct HLineGpu {
    pub color: [f32; 4],
    pub m: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ZoneGpu {
    pub color: [f32; 4],
    pub m: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SegGpu {
    pub pts: [f32; 4],
    pub color: [f32; 4],
    pub m: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MarkerGpu {
    pub color: [f32; 4],
    pub pos: [f32; 4],
    pub m: [f32; 4],
}

// Convert order-line instances from `moon_chart::layers` into 16-byte-aligned GPU structs. Shared by
// DX11 userdata, Metal, and wgpu backends after removing their former duplication.
pub fn hl_of(h: &LineInstance) -> HLineGpu {
    HLineGpu {
        color: h.color,
        m: [h.price, h.style, h.thickness, 0.0],
    }
}

pub fn zone_of(z: &ZoneInstance) -> ZoneGpu {
    ZoneGpu {
        color: z.color,
        m: [z.price0, z.price1, z.t0_rel, z.t1_rel],
    }
}

pub fn seg_of(s: &SegInstance) -> SegGpu {
    SegGpu {
        pts: [s.t0_rel, s.p0, s.t1_rel, s.p1],
        color: s.color,
        // m.w carries the pin flag: the seg shaders clamp a `SEG_CLAMP_PLOT` segment's endpoints
        // into the plot instead of letting an off-band price take it off screen.
        m: [s.thickness, s.pattern, s.extend, s.clamp],
    }
}

pub fn mk_of(m: &MarkerInstance) -> MarkerGpu {
    MarkerGpu {
        color: m.color,
        pos: [m.t_rel, m.price, m.size, m.thickness],
        // m.y carries the anchor mode: the shaders read `pos.y` as a price or, when it is set, as
        // an offset above the plot's bottom edge. m.z/m.w slice the news gem into tag-coloured
        // wedges (one instance per wedge); every other marker passes 0 of 1.
        m: [m.shape, m.anchor, m.sector, m.sectors],
    }
}
