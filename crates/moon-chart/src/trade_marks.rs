//! Closed-trade history geometry: action arrows and connectors to the first and last exits.
//!
//! # The encoding
//!
//! Three independent channels, one meaning each — the readability of a dense chart rests on not
//! spending two of them on the same fact:
//!
//! - **colour** is the SIDE of the trade: long green, short red;
//! - **shape** is the ACTION: an arrow UP is a buy, an arrow DOWN is a sell. A long therefore
//!   opens with an up arrow and closes with a down arrow, and a short does the opposite;
//! - **position** is entry versus exit, joined by the connector so the pair reads as one trade.
//!
//! Profit and loss is deliberately NOT drawn. Colour is already spent on the side, and a second
//! colour axis on a 4 px glyph is unreadable; the figure belongs in the hover card instead.
//!
//! # Why the geometry lives here
//!
//! `moon-ui-gpui` is a binary crate with no `[lib]`, so nothing there can be reached from a test —
//! its invariants can only be grepped as text. Everything with an oracle worth asserting therefore
//! lives in this crate, exactly as [`crate::news_marks`] already does, and `chartdx` keeps only the
//! adapter that filters by core, rebases the epoch and resolves theme colours.
//!
//! # Sizing
//!
//! Every constant below is in LOGICAL pixels and is multiplied by the device scale exactly once, at
//! the point of use. Sizes are deliberately NOT derived from the view: a marker that grew with zoom
//! is what made the previous design collapse into blobs.
//!
//! The arrow size and the connector thickness ARE user-settable, through the chart toolbar's
//! graphics popup, and arrive per call in [`TradeGeometryCtx`] — a per-tab setting (with a
//! `layout.toml` default) that is still independent of zoom. It is deliberately NOT the `orders.toml` one:
//! `marker_size`/`knot_size` there belong to order lines, and making one slider move both
//! surfaces is exactly what this layer refused to do.

mod fills;

pub use fills::{ExitFill, FADED_ALPHA, FillSpan, avg_outside_minute, complete_fills, piece_pnl};
use moon_core::config::ChartGraphicsCfg;

use crate::layers::{
    MARKER_SHAPE_ARROW_DOWN, MARKER_SHAPE_ARROW_UP, MarkerInstance, SEG_CLAMP_NONE,
    SEG_EXTEND_NONE, SEG_PATTERN_DASH, SegInstance, rgb_with_alpha as rgba,
};

/// Half height of an arrow, in logical px. The apex sits ON the trade's price and the body hangs
/// away from it, so this is also how far the glyph reaches clear of the candle.
///
/// Sized by eye against a live chart: the first pass at 4.0 read as too faint next to a candle
/// wick. It stays well under the 7.0 the superseded cross used, because that size is what made
/// dense fills merge into blobs.
pub const ARROW_HALF_H: f32 = 6.0;
/// Half width of an arrow, in logical px. Carried in `MarkerInstance::thickness`, which is the
/// convention the news gem and the warning badge already use for a non-square glyph. Kept at three
/// quarters of the height so the triangle reads as an arrowhead rather than a squat wedge.
pub const ARROW_HALF_W: f32 = 4.5;
/// Thickness of the entry-to-exit connector, in logical px.
pub const CONNECTOR_THICKNESS: f32 = 3.0;

/// Smallest accepted arrow-size multiplier.
///
/// Floored rather than left open because the three shaders clamp the drawn half-extents with
/// `max(pos.z, 1.0)` in PHYSICAL px while [`hit_trade_marks`] has no such clamp: below this the
/// glyph would stop shrinking and the region that responds to it would not. At 0.4 the smaller
/// half-extent is `ARROW_HALF_W * 0.4 = 1.8` logical px, which stays above one physical px for
/// every device scale the terminal runs at.
pub const ARROW_SCALE_MIN: f32 = 0.4;
/// Largest accepted arrow-size multiplier. Past this a cluster of ten swallows the pane.
pub const ARROW_SCALE_MAX: f32 = 3.0;
/// Smallest accepted connector thickness, in logical px.
pub const CONNECTOR_THICKNESS_MIN: f32 = 0.5;
/// Largest accepted connector thickness, in logical px.
pub const CONNECTOR_THICKNESS_MAX: f32 = 8.0;

/// Smallest accepted trade-marker size multiplier.
///
/// It is 0.2 because that is ALREADY the floor the drawing path applies — `marker_half_physical_px`
/// in `chartdx::view` multiplies by `cfg_marker_scale.max(0.2)`. Normalizing to anything higher would
/// silently rewrite a valid stored value that renders correctly today, which is the exact failure
/// this crate's one-clamp-one-authority rule exists to prevent.
pub const MARKER_SCALE_MIN: f32 = 0.2;
/// Largest accepted trade-marker size multiplier. Shares [`ARROW_SCALE_MAX`]'s ceiling: past it a
/// dense cluster of trades swallows the pane, and the two multipliers COMPOUND.
pub const MARKER_SCALE_MAX: f32 = 3.0;

/// Clamp a configured trade-marker size multiplier into the drawable range.
///
/// Distinct from [`clamp_arrow_scale`] on purpose: that one sizes the closed-trade HISTORY arrows,
/// this one the live trade crosses, and the two MULTIPLY rather than substitute.
///
/// Args:
///     scale: Configured multiplier; a non-finite value means an unusable config.
///
/// Returns:
///     The multiplier within `[MARKER_SCALE_MIN, MARKER_SCALE_MAX]`, or the shipped default when it
///     is not finite.
pub fn clamp_marker_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(MARKER_SCALE_MIN, MARKER_SCALE_MAX)
    } else {
        ChartGraphicsCfg::default().marker_scale
    }
}

/// Clamp a configured opacity into `0..=1`.
///
/// One helper for both volume opacities, because an opacity has no range of its own to argue about.
/// The fallback is passed in rather than assumed: the per-trade bars and the per-candle band ship
/// with different defaults.
///
/// Args:
///     alpha: Configured opacity; a non-finite value means an unusable config.
///     fallback: The value to use when `alpha` is not finite.
///
/// Returns:
///     `alpha` within `0..=1`, or `fallback`.
pub fn clamp_volume_alpha(alpha: f32, fallback: f32) -> f32 {
    if alpha.is_finite() {
        alpha.clamp(0.0, 1.0)
    } else {
        fallback
    }
}

/// Clamp a configured arrow-size multiplier into the drawable range.
///
/// The ONE definition, called from BOTH the drawing path and the hit test: the setting comes from
/// a hand-editable `layout.toml`, and clamping it differently on the two paths is precisely how the
/// glyph and its hit area drift apart (see [`hit_trade_marks`]).
///
/// Args:
///     scale: Configured multiplier; a non-finite value means an unusable config.
///
/// Returns:
///     The multiplier within `[ARROW_SCALE_MIN, ARROW_SCALE_MAX]`, or the shipped default `1.3`
///     when it is not finite.
pub fn clamp_arrow_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(ARROW_SCALE_MIN, ARROW_SCALE_MAX)
    } else {
        1.3
    }
}

/// Bring a configured [`ChartGraphicsCfg`] into its drawable ranges.
///
/// The ONE normalizer, and it exists for a reason the two clamps alone do not cover: `layout.toml`
/// is hand-editable and TOML accepts `nan`, which the config's lenient reader passes through as a
/// perfectly valid `f32`. Every `PartialEq` comparison against a stored NaN then reports a CHANGE,
/// so a settings signature or an idempotent setter holding a raw value would mark the chart dirty
/// on every single frame, forever. Call this wherever the value is STORED or COMPARED; the drawing
/// and hit-test paths still clamp their own inputs, which is idempotent and therefore free.
///
/// The trade-mark and bottom-volume fields that moved here from `ChartTheme` are covered too, and
/// they raise the stakes: four of them feed the `VolumeStyleGpu` the renderer diffs every frame to
/// decide whether to rebake its CACHED base texture. One NaN there does not merely mark the chart
/// dirty — it rebakes that texture forever, at frame rate.
///
/// Args:
///     cfg: Settings as they were read from the configuration.
///
/// Returns:
///     The same settings with every numeric field finite and in range.
pub fn normalize_chart_graphics(cfg: ChartGraphicsCfg) -> ChartGraphicsCfg {
    let def = ChartGraphicsCfg::default();
    ChartGraphicsCfg {
        trade_arrow_scale: clamp_arrow_scale(cfg.trade_arrow_scale),
        connector_thickness_px: clamp_connector_thickness(cfg.connector_thickness_px),
        marker_scale: clamp_marker_scale(cfg.marker_scale),
        trade_volume_alpha: clamp_volume_alpha(cfg.trade_volume_alpha, def.trade_volume_alpha),
        // The bottom band's clamps belong to `volume_bars`, which owns that band and its range
        // constants; this normalizer only gathers them. The band is ONE switch, and the two
        // stored fields are folded onto it here: any pair an older build wrote that drew volumes
        // — bars, hills without the split, the split alone, the retired "sides" id — reads as
        // hills with the split on, so nobody who had the band on loses it.
        candle_volume_style: crate::volume_bars::clamp_volume_style(
            cfg.candle_volume_style,
            cfg.candle_volume_sides,
        ),
        candle_volume_sides: crate::volume_bars::volume_band_on(
            cfg.candle_volume_style,
            cfg.candle_volume_sides,
        ),
        candle_volume_height: crate::volume_bars::clamp_band_fraction(cfg.candle_volume_height),
        candle_volume_alpha: clamp_volume_alpha(cfg.candle_volume_alpha, def.candle_volume_alpha),
        // The sides band's interval snaps onto its own list, in the module that owns the list.
        candle_volume_tf_s: crate::side_volume::snap_tf_s(cfg.candle_volume_tf_s),
        // The horizontal volumes' clamps and snap belong to `hvol`, which owns their ranges.
        hvol_tf_s: crate::hvol::snap_tf_s(cfg.hvol_tf_s),
        hvol_price_frame_pct: crate::hvol::clamp_price_frame_pct(cfg.hvol_price_frame_pct),
        hvol_width: crate::hvol::clamp_width(cfg.hvol_width),
        // The ladder's highlight snaps onto the list the popup offers, in the module that owns it.
        ladder_big_pct: crate::ladder::snap_big_pct(cfg.ladder_big_pct),
        // The bubbles' merge window and small threshold snap onto the lists the popup offers.
        trade_merge_ms: crate::clusters::snap_merge_ms(cfg.trade_merge_ms),
        trade_small_pct: crate::clusters::snap_small_pct(cfg.trade_small_pct),
        // The book width is bounded where the layout reads it, so the popup's field, the drawn
        // zone and the hit test all see the same clamp.
        book_width_px: moon_core::config::book_width::normalize(cfg.book_width_px),
        // A stacking order that names each crosshair figure exactly once.
        cursor_labels: cfg.cursor_labels.normalized(),

        ..cfg
    }
}

/// Clamp a configured connector thickness into the drawable range.
///
/// Args:
///     thickness: Configured thickness in logical px; a non-finite value means an unusable config.
///
/// Returns:
///     The thickness within `[CONNECTOR_THICKNESS_MIN, CONNECTOR_THICKNESS_MAX]`, or
///     [`CONNECTOR_THICKNESS`] when it is not finite.
pub fn clamp_connector_thickness(thickness: f32) -> f32 {
    if thickness.is_finite() {
        thickness.clamp(CONNECTOR_THICKNESS_MIN, CONNECTOR_THICKNESS_MAX)
    } else {
        CONNECTOR_THICKNESS
    }
}
/// Opacity of an arrow. The markers are the data.
pub const MARKER_ALPHA: f32 = 0.95;
/// Opacity of the connector. It is context rather than data, so it stays below [`MARKER_ALPHA`];
/// the two are declared together so the ratio is visible in one read. Raised twice from an initial
/// 0.45 after live review — the dashes broke up against the candles long before the arrows did,
/// because a dash spends half its length showing the background rather than its own colour.
pub const CONNECTOR_ALPHA: f32 = 0.85;

/// How much a hovered arrow grows, so the cursor gets visible confirmation of what it is reading.
///
/// Applied on top of [`cluster_growth`], never folded into the hit area — see [`hit_trade_marks`].
pub const TRADE_HOVER_SCALE: f32 = 1.2;

/// Extra logical px around an arrow that still count as a hit.
///
/// Larger than the news gem's slack because the arrow is the smaller glyph of the two: a 4.5 px
/// half-width is below what a hand holds steady on a moving chart.
const HIT_SLACK: f32 = 4.0;

/// Growth factor an arrow gets from the number of trades it aggregates.
///
/// Capped and logarithmic: a ten-trade cluster reads as clearly bigger, a thousand-trade one stops
/// at the same ceiling rather than swallowing the pane. A cluster of one is exactly `1.0`, which is
/// what lets the clustered and unclustered cases share one code path.
///
/// **This expression is duplicated in all three shader copies** (`ARROW_CLUSTER_GROW` /
/// `ARROW_CLUSTER_GROW_CAP` in `order_lines.hlsl`, `native_marker.wgsl` and `chart_native.metal`),
/// because nothing in the repository compiles a shader and no value can be passed to one except
/// through an instance field. This copy is what the HIT AREA is measured with, so a shader edited
/// without it makes the arrows a different size than the region that responds to them.
///
/// Args:
///     count: Number of trades the arrow stands for; zero and one both mean a single glyph.
///
/// Returns:
///     Multiplier for both arrow half-extents.
/// The largest [`cluster_growth`] can return: its log2 term stops at 3.
pub const GROWTH_CAP: f32 = 1.75;

pub fn cluster_growth(count: u32) -> f32 {
    1.0 + 0.25 * (count.max(1) as f32).log2().min(3.0)
}

/// One closed trade, projected into the terms this crate can reason about.
///
/// A UI-agnostic mirror of the report replica's record: this crate must not learn about `db`, and
/// the caller owns the filtering (by core, by coin) that decides which trades arrive here.
///
/// Note the field names are the replica's and are written from a LONG's point of view:
/// `buy_price`/`buy_ms` are the ENTRY and `sell_price`/`close_ms` the EXIT, whichever side the
/// trade took. For a short the entry is therefore a sell and the exit a buy — [`explode_actions`]
/// is the ONE place that reading is interpreted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TradeMark {
    /// Entry timestamp, absolute Unix milliseconds.
    pub buy_ms: i64,
    /// Exit timestamp, absolute Unix milliseconds.
    pub close_ms: i64,
    /// Entry price.
    pub buy_price: f64,
    /// Exit price.
    pub sell_price: f64,
    /// Traded quantity. Used as the clustering weight; a non-positive value is tolerated.
    pub qty: f64,
    /// Whether the trade was opened short.
    pub is_short: bool,
    /// Whether the entry end draws its arrow. `false` when something else already shows the
    /// entry — the terminal's "Moonbot lines" style draws an archived entry line in its place.
    pub show_entry: bool,
    /// Whether the exit end draws its arrow; same reason.
    pub show_exit: bool,
    /// Chronological exit observations in the shared arena.
    pub fills: FillSpan,
    /// The unobserved exit average lies outside the closing minute's price range.
    pub faded: bool,
}

impl TradeMark {
    /// Whether both ends draw, and therefore the connector between them.
    pub fn whole(&self) -> bool {
        self.show_entry && self.show_exit
    }

    /// Only split exits override the report point for arrows and connectors.
    fn partial_exits(self, fills: &[ExitFill]) -> &[ExitFill] {
        if self.fills.len < 2 {
            return &[];
        }
        let start = self.fills.start as usize;
        &fills[start..start + self.fills.len as usize]
    }
}

/// Pixel radius within which two actions of the SAME kind collapse into one cluster, in logical
/// px, applied on BOTH axes. An x-only threshold would merge an entry at 100 and one at 130 into a
/// single marker at 115, sitting on neither.
pub const CLUSTER_PX: f32 = 8.0;

/// Entries and unsplit exits have no fill index.
pub const NO_FILL: u32 = u32::MAX;

/// Stable identity across view-dependent regrouping. Fill indices are local to the mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HotAction {
    pub mark: usize,
    pub buy: bool,
    pub fill: u32,
}

/// One end of one trade: the atom clustering works on.
///
/// Trades are exploded into actions BEFORE clustering, so 40 scalps closing in one pixel column
/// collapse into a single down arrow while their entries stay a separate up-arrow cluster. Merging
/// whole trades instead would keep the picture just as dense at the ends, which is where the mess
/// actually is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TradeAction {
    pub t_ms: i64,
    pub price: f64,
    pub qty: f64,
    /// Whether this action BUYS. A long's entry and a short's exit both do.
    pub buy: bool,
    pub is_short: bool,
    /// Index into the `marks` slice this action came from.
    pub mark: usize,
    /// Zero-based index within the trade's exits, or [`NO_FILL`].
    pub fill: u32,
    pub faded: bool,
}

/// A group of actions drawn as one arrow.
///
/// A cluster of one is the degenerate case of the same type, which is what makes "zoom in until it
/// dissolves" free: nothing switches modes, the threshold simply stops matching.
#[derive(Clone, Debug, PartialEq)]
pub struct TradeCluster {
    /// Absolute milliseconds, volume-weighted across positive quantities or averaged otherwise.
    pub t_ms: f64,
    /// Price, volume-weighted across positive quantities or averaged otherwise.
    pub price: f64,
    pub buy: bool,
    pub is_short: bool,
    /// Indices into `marks`, in the order the members were swept (chronological).
    pub members: Vec<usize>,
    /// Fill indices parallel to `members`, including [`NO_FILL`] for unsplit actions.
    pub fills: Vec<u32>,
    /// A confirmed member keeps the aggregate visible at normal opacity.
    pub faded: bool,
}

/// Explode trades into their visible entries and exits.
///
/// A long enters by buying and exits by selling; a short does the opposite. The replica's field
/// names are written from a long's point of view, so this is the ONE place that reading is
/// interpreted — see [`TradeMark`].
///
/// Args:
///     marks: Closed trades to split into entry and exit actions.
///     fills: Shared arena addressed by the marks' spans.
///
/// Returns:
///     Actions in trade order, each entry before its exits.
pub fn explode_actions(marks: &[TradeMark], fills: &[ExitFill]) -> Vec<TradeAction> {
    let mut actions = Vec::with_capacity(marks.len().saturating_mul(2));
    for (idx, mark) in marks.iter().enumerate() {
        let entry = TradeAction {
            t_ms: mark.buy_ms,
            price: mark.buy_price,
            qty: mark.qty,
            buy: !mark.is_short,
            is_short: mark.is_short,
            mark: idx,
            fill: NO_FILL,
            faded: mark.faded,
        };
        if mark.show_entry {
            actions.push(entry);
        }
        if !mark.show_exit {
            continue;
        }
        let exit = TradeAction {
            t_ms: mark.close_ms,
            price: mark.sell_price,
            buy: mark.is_short,
            ..entry
        };
        let pieces = mark.partial_exits(fills);
        if pieces.is_empty() {
            actions.push(exit);
        } else {
            actions.extend(pieces.iter().enumerate().map(|(i, piece)| TradeAction {
                t_ms: piece.t_ms,
                price: piece.price,
                qty: piece.qty,
                fill: i as u32,
                ..exit
            }));
        }
    }
    actions
}

/// Collapse nearby actions and overlapping exits of the same trade into single markers.
///
/// Actions are PARTITIONED by `(buy, is_short)` before the sweep, never merely skipped during it: a
/// green up arrow and a red down arrow in the same pixel are opposite facts, and a single pass over
/// the mixed list would let one incompatible action in the middle split two neighbours that should
/// have merged.
///
/// Each cluster is anchored to its SEED rather than to its running mean, so its on-screen extent
/// stays bounded by twice the reach. A mean-chasing sweep would let a chain of near-neighbours
/// grow a cluster without limit, and the marker would end up far from most of its own members.
///
/// Args:
///     actions: Actions to group, in any order.
///     px_per_ms: Horizontal scale, physical px per millisecond, from the pane's own view.
///     px_per_price: Vertical scale, physical px per price unit, from the same view.
///     scale: Device pixel scale, applied to [`CLUSTER_PX`].
///     arrow_scale: Configured arrow multiplier for same-trade overlap.
///
/// Returns:
///     One cluster per drawn marker, ordered by kind and then chronologically.
pub fn cluster_actions(
    actions: &[TradeAction],
    px_per_ms: f32,
    px_per_price: f32,
    scale: f32,
    arrow_scale: f32,
) -> Vec<TradeCluster> {
    cluster_sorted(
        &sort_actions(actions),
        None,
        px_per_ms,
        px_per_price,
        scale,
        arrow_scale,
    )
}

/// The four `(buy, is_short)` partitions, in the order clusters are emitted.
const ACTION_KEYS: [(bool, bool); 4] = [(false, false), (true, false), (false, true), (true, true)];

/// Actions partitioned by `(buy, is_short)` and sorted within each partition, ready to sweep.
///
/// Built once per trade-set change and reused across pans: the sort is the expensive half of
/// clustering and it does not depend on the view.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SortedActions {
    keys: [Vec<TradeAction>; 4],
}

impl SortedActions {
    /// Keep selected ends while remapping mark indices in their original record order.
    /// Monotone indices retain the final tie-break of each sorted partition.
    pub fn remap(&self, mut mark: impl FnMut(TradeAction) -> Option<usize>) -> Self {
        Self {
            keys: self.keys.each_ref().map(|part| {
                part.iter()
                    .filter_map(|&action| {
                        Some(TradeAction {
                            mark: mark(action)?,
                            ..action
                        })
                    })
                    .collect()
            }),
        }
    }
}

/// Partition and sort actions the way the clustering sweep reads them.
///
/// Args:
///     actions: Actions to group, in any order.
///
/// Returns:
///     One ascending `(t_ms, price, mark, fill)` list per `(buy, is_short)` partition.
pub fn sort_actions(actions: &[TradeAction]) -> SortedActions {
    let mut sorted = SortedActions::default();
    for (part, key) in sorted.keys.iter_mut().zip(ACTION_KEYS) {
        part.extend(actions.iter().filter(|a| (a.buy, a.is_short) == key));
        // A TOTAL order: `t_ms` alone is not unique, and an unstable tie would vary which member
        // seeds a cluster and therefore where the marker lands.
        part.sort_by(|a, b| {
            a.t_ms
                .cmp(&b.t_ms)
                .then(a.price.total_cmp(&b.price))
                .then(a.mark.cmp(&b.mark))
                .then(a.fill.cmp(&b.fill))
        });
    }
    sorted
}

/// Sweep pre-sorted actions into clusters, optionally only around a time window.
///
/// With `window = None` this is [`cluster_actions`]. With `Some((lo, hi))` (absolute ms) every
/// cluster with a member in `[lo, hi]` comes out exactly as the full sweep builds it: the sweep
/// starts at a TIME GAP wider than the cluster reach, where the full sweep must start a new group
/// too (no member sits within reach of a seed across that gap), and stops one reach past `hi`,
/// beyond which no member can join a group seeded inside the window. Groups seeded in that
/// trailing reach may come out truncated; they lie outside the window.
///
/// Args:
///     sorted: Actions from [`sort_actions`].
///     window: Absolute-ms time window to cluster around, or `None` for everything.
///     px_per_ms: Horizontal scale, physical px per millisecond.
///     px_per_price: Vertical scale, physical px per price unit.
///     scale: Device pixel scale, applied to [`CLUSTER_PX`].
///     arrow_scale: Configured arrow multiplier for same-trade overlap.
///
/// Returns:
///     One cluster per drawn marker, ordered by kind and then chronologically.
pub fn cluster_sorted(
    sorted: &SortedActions,
    window: Option<(f64, f64)>,
    px_per_ms: f32,
    px_per_price: f32,
    scale: f32,
    arrow_scale: f32,
) -> Vec<TradeCluster> {
    let reach = (CLUSTER_PX * scale.max(0.1)) as f64;
    let arrow = clamp_arrow_scale(arrow_scale);
    let fill_x = (2.0 * ARROW_HALF_W * scale * arrow * GROWTH_CAP) as f64;
    let fill_y = (2.0 * ARROW_HALF_H * scale * arrow * GROWTH_CAP) as f64;
    let window_reach = reach.max(fill_x);
    // A degenerate view (a pane mid-layout, a collapsed price range) must not merge the whole
    // history into one marker: with no usable scale, nothing is close enough to anything.
    let (ppm, ppp) = (px_per_ms as f64, px_per_price as f64);
    let usable = ppm.is_finite() && ppp.is_finite() && ppm > 0.0 && ppp > 0.0;

    let mut out = Vec::new();
    for (part, key) in sorted.keys.iter().zip(ACTION_KEYS) {
        if part.is_empty() {
            continue;
        }
        let span = match window {
            None => 0..part.len(),
            Some((lo, hi)) => {
                let mut i0 = part.partition_point(|a| (a.t_ms as f64) < lo);
                // Back up to a gap the full sweep also cuts at; the same f64 expression as `dx`.
                if usable {
                    while i0 > 0
                        && i0 < part.len()
                        && (part[i0].t_ms - part[i0 - 1].t_ms) as f64 * ppm <= window_reach
                    {
                        i0 -= 1;
                    }
                }
                let hi = if usable {
                    hi + window_reach / ppm + 1.0
                } else {
                    hi
                };
                let i1 = part.partition_point(|a| (a.t_ms as f64) <= hi).max(i0);
                i0..i1
            }
        };

        // Groups are contiguous in the sorted partition, so the sweep needs no scratch vector.
        let actions = &part[span];
        let mut start = 0;
        for (i, action) in actions.iter().enumerate() {
            #[cfg(test)]
            CLUSTER_VISITED.with(|n| n.set(n.get() + 1));
            if i == start {
                continue;
            }
            let seed = &actions[start];
            let dx = (action.t_ms - seed.t_ms) as f64 * ppm;
            let dy = (action.price - seed.price).abs() * ppp;
            if usable
                && ((dx <= reach && dy <= reach)
                    || (action.mark == seed.mark && dx <= fill_x && dy <= fill_y))
            {
                continue;
            }
            out.push(fold_cluster(&actions[start..i], key));
            start = i;
        }
        if !actions.is_empty() {
            out.push(fold_cluster(&actions[start..], key));
        }
    }
    out
}

/// The weight one action carries in its cluster's aggregate position.
///
/// The ONE definition, used for both the numerators and the denominator. They were once written
/// separately — the denominator summing raw quantities while the numerators clamped them — and a
/// group holding both a positive and a negative quantity then divided one weight set by another,
/// which can place the marker outside the range of its own members. The replica preserves any
/// finite quantity, negative ones included, so that group is reachable.
///
/// Args:
///     qty: Quantity reported for one action.
///
/// Returns:
///     The positive finite quantity, or zero when it cannot safely weight the aggregate.
fn cluster_weight(qty: f64) -> f64 {
    if qty.is_finite() && qty > 0.0 {
        qty
    } else {
        0.0
    }
}

/// Fold one swept group into its aggregate marker.
///
/// The aggregate is VOLUME-WEIGHTED, so the marker sits where the money actually went. A total
/// weight of zero falls back to the plain mean: the replica maps an absent or malformed quantity
/// to zero, and a zero denominator would put the marker at a non-finite coordinate — which the GPU
/// draws as nothing at all, silently losing the trades.
///
/// Args:
///     group: Non-empty swept group to aggregate.
///     key: Shared `(buy, is_short)` identity of every action in the group.
///
/// Returns:
///     One cluster containing the group's aggregate position and source-mark indices.
fn fold_cluster(group: &[TradeAction], key: (bool, bool)) -> TradeCluster {
    // One pass, not three: the weight is the same value in all three sums, and computing it once
    // per action is also what keeps the numerators and the denominator provably in step — they
    // were once written as separate passes, and drifted (see [`cluster_weight`]).
    let mut total = 0.0_f64;
    let mut t_weighted = 0.0_f64;
    let mut price_weighted = 0.0_f64;
    for action in group {
        let weight = cluster_weight(action.qty);
        total += weight;
        t_weighted += action.t_ms as f64 * weight;
        price_weighted += action.price * weight;
    }
    let (t_ms, price) = if total > 0.0 {
        (t_weighted / total, price_weighted / total)
    } else {
        let n = group.len().max(1) as f64;
        (
            group.iter().map(|a| a.t_ms as f64).sum::<f64>() / n,
            group.iter().map(|a| a.price).sum::<f64>() / n,
        )
    };
    TradeCluster {
        t_ms,
        price,
        buy: key.0,
        is_short: key.1,
        members: group.iter().map(|a| a.mark).collect(),
        fills: group.iter().map(|a| a.fill).collect(),
        faded: group.iter().all(|a| a.faded),
    }
}

/// Quantize the view scale into the bucket the rebuild signature carries.
///
/// Clustering happens when the userdata layer is rebuilt, so a scale change MUST invalidate that
/// layer — and hashing the RAW scale would make every marker rebuild on every frame of a smooth
/// zoom. Eighth-octaves mean a cluster instead dissolves in discrete steps of roughly 9% zoom.
///
/// What this bucket does NOT buy, stated plainly so the next reader does not credit it with more:
/// the chart panel's render path calls `sync_orders_if_visible(.., force = true)` whenever the view
/// is dirty, and `force` short-circuits every per-surface signature before this one is compared, so
/// the WHEEL-ZOOM path rebuilds regardless — as it already did for orders, figures and news long
/// before trade history existed. This bucket governs the non-forced path, where it is what makes a
/// clustering-changing zoom rebuild AT ALL. Making the forced path selective would change shared
/// chart plumbing and belongs to its own task.
///
/// Args:
///     px_per_ms: Horizontal view scale in physical pixels per millisecond.
///     px_per_price: Vertical view scale in physical pixels per price unit.
///
/// Returns:
///     A stable signature component for the two quantized view scales.
pub fn scale_bucket(px_per_ms: f32, px_per_price: f32) -> u64 {
    let step = |v: f32| -> i64 {
        let v = v as f64;
        if !v.is_finite() || v <= 0.0 {
            i64::MIN
        } else {
            (v.log2() * 8.0).round() as i64
        }
    };
    (step(px_per_ms) as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(step(px_per_price) as u64)
}

/// Shortest on-screen connector worth drawing, in logical px.
///
/// Below this the entry and the exit are within a few pixels of each other, so the "line" is a
/// smudge under its own arrows and traces nothing the eye can follow — and those are exactly the
/// trades the clustering has already merged into one marker.
///
/// This replaced a cap on the trade COUNT. The count could not express the rule it was written
/// for: the loader keeps up to a thousand records regardless of the view, so a pane holding 401
/// historical trades lost every connector even when zoomed into two of them. Length is measured in
/// the view the user is actually looking at, so it thins exactly when the picture is dense and
/// restores every connector the moment they zoom in.
pub const CONNECTOR_MIN_PX: f32 = 6.0;

/// Everything the geometry needs from the pane besides the trades themselves.
///
/// Bundled rather than passed loose because the view scales, the device scale and the two side
/// colours all travel together to every call, and phase-by-phase this list only grows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TradeGeometryCtx {
    /// Absolute chart epoch subtracted from every timestamp.
    pub epoch_ms: f64,
    /// Colour of a long trade.
    pub long_rgb: [u8; 3],
    /// Colour of a short trade.
    pub short_rgb: [u8; 3],
    /// Device pixel scale; every logical constant is multiplied by it here and nowhere else.
    pub scale: f32,
    /// Horizontal view scale, physical px per millisecond.
    pub px_per_ms: f32,
    /// Vertical view scale, physical px per price unit.
    pub px_per_price: f32,
    /// User multiplier on the arrow half-extents, clamped by [`clamp_arrow_scale`] at use.
    ///
    /// The hit test takes the SAME number through the same clamp; see [`hit_trade_marks`].
    pub arrow_scale: f32,
    /// User connector thickness in logical px, clamped by [`clamp_connector_thickness`] at use.
    pub connector_thickness: f32,
    /// Mark, action direction and local fill under the cursor. Unlike cluster indices, this
    /// identity survives regrouping when the view changes between hit-testing and drawing.
    pub hovered: Option<HotAction>,
}

/// Append arrows and connectors for the visible trades, clustering dense ones.
///
/// Args:
///     marks: Trades to draw, already filtered to the pane's own core and coin.
///     fills: Shared chronological exit arena indexed by the marks.
///     ctx: The pane's epoch, colours and scales.
///     markers: Marker union to extend, shared with orders, figures, news and warnings.
///     segs: Segment union to extend, shared with order ladders and figures.
///
/// Returns:
///     The cluster snapshot the markers were built FROM, in the same order as the appended
///     markers. Hit-testing must read this rather than re-clustering from the live view: the
///     rebuild signature quantizes the scale (see [`scale_bucket`]), so a recomputation inside the
///     same bucket can split or merge a cluster the GPU is still displaying whole.
pub fn build_trade_geometry(
    marks: &[TradeMark],
    fills: &[ExitFill],
    ctx: &TradeGeometryCtx,
    markers: &mut Vec<MarkerInstance>,
    segs: &mut Vec<SegInstance>,
) -> Vec<TradeCluster> {
    let sorted = sort_actions(&explode_actions(marks, fills));
    build_trade_geometry_sorted(marks, fills, &sorted, None, ctx, markers, segs)
}

/// [`build_trade_geometry`] over actions sorted once by the caller, culled to a time window.
/// Connector buffers grow only for visible spans, so a narrow rebuild does not reserve all trades.
///
/// Args:
///     marks: Trades to draw, already filtered to the pane's own core and coin.
///     fills: Shared chronological exit arena indexed by the marks.
///     sorted: `sort_actions(&explode_actions(marks, fills))`, retained by the caller across pans.
///     window: Absolute-ms span the result must be exact over, already widened by
///         [`trade_glyph_margin_ms`]; `None` builds everything. Connectors wholly outside it are
///         left out; clusters are swept as [`cluster_sorted`] documents.
///     ctx: The pane's epoch, colours and scales.
///     markers: Marker union to extend.
///     segs: Segment union to extend.
///
/// Returns:
///     The cluster snapshot the markers were built from, as [`build_trade_geometry`] documents.
pub fn build_trade_geometry_sorted(
    marks: &[TradeMark],
    fills: &[ExitFill],
    sorted: &SortedActions,
    window: Option<(f64, f64)>,
    ctx: &TradeGeometryCtx,
    markers: &mut Vec<MarkerInstance>,
    segs: &mut Vec<SegInstance>,
) -> Vec<TradeCluster> {
    let TradeGeometryCtx {
        epoch_ms,
        long_rgb,
        short_rgb,
        scale,
        px_per_ms,
        px_per_price,
        connector_thickness,
        hovered,
        ..
    } = *ctx;
    let clusters = cluster_sorted(
        sorted,
        window,
        px_per_ms,
        px_per_price,
        scale,
        ctx.arrow_scale,
    );

    markers.reserve(clusters.len());
    for cluster in &clusters {
        markers.push(trade_marker(cluster, ctx, cluster_is_hot(cluster, hovered)));
    }

    // Connectors stay PER TRADE and are never clustered: a cluster's two ends belong to different
    // trades, so a line between aggregates would join a synthetic pair that never traded together.
    {
        let thickness = clamp_connector_thickness(connector_thickness) * scale;
        let min_px = (CONNECTOR_MIN_PX * scale.max(0.1)) as f64;
        for (index, mark) in marks.iter().enumerate() {
            if !mark.whole() {
                continue;
            }
            // Each segment has its own visibility and minimum-length cutoff.
            let mut connect = |time: i64, price: f64| {
                if let Some((lo, hi)) = window {
                    let (a, b) = (mark.buy_ms as f64, time as f64);
                    if (a < lo && b < lo) || (a > hi && b > hi) {
                        return;
                    }
                }
                let dx = (time - mark.buy_ms) as f64 * px_per_ms as f64;
                let dy = (price - mark.buy_price) * px_per_price as f64;
                let len_px = dx.hypot(dy);
                if len_px.is_finite() && len_px < min_px {
                    return;
                }
                let rgb = if mark.is_short { short_rgb } else { long_rgb };
                let alpha = if mark.faded && hovered.is_none_or(|hot| hot.mark != index) {
                    CONNECTOR_ALPHA * FADED_ALPHA
                } else {
                    CONNECTOR_ALPHA
                };
                // Extending to the edge would flatten a sloped segment.
                segs.push(SegInstance {
                    t0_rel: (mark.buy_ms as f64 - epoch_ms) as f32,
                    p0: mark.buy_price as f32,
                    t1_rel: (time as f64 - epoch_ms) as f32,
                    p1: price as f32,
                    thickness,
                    pattern: SEG_PATTERN_DASH,
                    extend: SEG_EXTEND_NONE,
                    clamp: SEG_CLAMP_NONE,
                    color: rgba(rgb, alpha),
                });
            };
            match mark.partial_exits(fills) {
                [first, .., last] => {
                    connect(first.t_ms, first.price);
                    connect(last.t_ms, last.price);
                }
                _ => connect(mark.close_ms, mark.sell_price),
            }
        }
    }

    clusters
}

/// Whether `hovered` names an action of this cluster: the one rule for which arrow is hot.
///
/// Args:
///     cluster: A built cluster.
///     hovered: Pane-local action identity from `TradeGeometryCtx::hovered`.
///
/// Returns:
///     Whether the cluster draws hot.
pub fn cluster_is_hot(cluster: &TradeCluster, hovered: Option<HotAction>) -> bool {
    hovered.is_some_and(|hot| {
        cluster.buy == hot.buy
            && cluster
                .members
                .iter()
                .zip(&cluster.fills)
                .any(|(&mark, &fill)| mark == hot.mark && fill == hot.fill)
    })
}

/// The arrow instance one cluster draws as.
///
/// The ONE place an arrow instance is made, so a hover that rewrites a single instance in place
/// produces exactly what a full rebuild would.
///
/// Args:
///     cluster: The cluster to draw.
///     ctx: The build's context; only its epoch, colours, scale and arrow multiplier are read.
///     hot: Whether the cluster is the hovered one.
///
/// Returns:
///     The marker instance.
pub fn trade_marker(cluster: &TradeCluster, ctx: &TradeGeometryCtx, hot: bool) -> MarkerInstance {
    let arrow_scale = clamp_arrow_scale(ctx.arrow_scale);
    let half_h = ARROW_HALF_H * ctx.scale * arrow_scale;
    let half_w = ARROW_HALF_W * ctx.scale * arrow_scale;
    let rgb = if cluster.is_short {
        ctx.short_rgb
    } else {
        ctx.long_rgb
    };
    // The hovered arrow grows and goes fully opaque. The growth is applied HERE and not through
    // the cluster count, so it stays out of `cluster_growth` and therefore out of the hit area.
    let grow = if hot { TRADE_HOVER_SCALE } else { 1.0 };
    let alpha = if hot {
        1.0
    } else if cluster.faded {
        MARKER_ALPHA * FADED_ALPHA
    } else {
        MARKER_ALPHA
    };
    // The arrow points the way the ACTION went: an up arrow is a buy whichever side opened it.
    let shape = if cluster.buy {
        MARKER_SHAPE_ARROW_UP
    } else {
        MARKER_SHAPE_ARROW_DOWN
    };
    MarkerInstance::arrow(
        (cluster.t_ms - ctx.epoch_ms) as f32,
        cluster.price as f32,
        half_h * grow,
        half_w * grow,
        shape,
        cluster.members.len() as u32,
        rgba(rgb, alpha),
    )
}

/// One arrow as the hit test sees it: where it is drawn and how big it was drawn.
///
/// Deliberately NOT the cluster itself. The cluster carries time and price; turning those into
/// pixels needs the pane's mapping, which lives in the UI crate — so the caller does that
/// conversion and this crate stays free of any view type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TradeMarkAt {
    /// Arrow centre on the x axis, in the panel's device pixels.
    pub x: f32,
    /// The arrow's APEX on the y axis, in device pixels — the point sitting on the trade's price.
    /// The body hangs away from it, downward for a buy and upward for a sell.
    pub apex_y: f32,
    /// Whether this arrow points up, i.e. whether the action was a buy.
    pub buy: bool,
    /// How many trades the arrow stands for, which is what decides how big it was drawn.
    pub count: u32,
}

/// The clusters the cursor is over: the nearest one plus every other one it touches.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TradeHit {
    /// Index of the cluster nearest the cursor — the one that grows.
    pub nearest: usize,
    /// Every touched cluster, in the order the marks came in. A buy cluster and a sell cluster can
    /// overlap at the same spot, and hiding one of them would silently drop trades from the card.
    pub stack: Vec<usize>,
}

/// Hit-test the drawn arrows against a cursor position, all in device pixels.
///
/// The reach is measured against the arrow's RESTING size — its base size times [`cluster_growth`],
/// but never times [`TRADE_HOVER_SCALE`]. Both halves of that matter and for opposite reasons: the
/// cluster growth is a property of the data and is already on screen, so leaving it out would make
/// the biggest arrows the hardest to hit; the hover growth is a property of BEING hovered, so
/// folding it in would let a mark grow itself under a cursor that had only just reached its edge,
/// then shrink back out from under it — a marker flickering on its own growth.
///
/// Args:
///     marks: Drawn arrows, in cluster order; the returned indices point back into this sequence.
///     cursor: Cursor position in the same device pixels.
///     scale: Device pixel scale, applied to the logical size constants.
///     arrow_scale: The SAME user multiplier the arrows were drawn with; it goes through
///         [`clamp_arrow_scale`] here exactly as it did in [`build_trade_geometry`]. `HIT_SLACK`
///         is deliberately left out of it — the slack is how steadily a hand holds a cursor, not
///         a property of the glyph, so it must not shrink with a smaller arrow.
///
/// Returns:
///     The touched clusters, or `None` when the cursor is over none of them.
pub fn hit_trade_marks(
    marks: impl IntoIterator<Item = TradeMarkAt>,
    cursor: (f32, f32),
    scale: f32,
    arrow_scale: f32,
) -> Option<TradeHit> {
    hit_indexed(marks.into_iter().enumerate(), cursor, scale, arrow_scale)
}

/// Farthest on x an arrow at the [`GROWTH_CAP`] can reach, times `hover`, plus the hit slack and
/// a pixel, in device px.
fn glyph_reach_px(scale: f32, arrow_scale: f32, hover: f32) -> f32 {
    let scale = scale.max(0.1);
    ARROW_HALF_W * scale * clamp_arrow_scale(arrow_scale) * GROWTH_CAP * hover
        + HIT_SLACK * scale
        + 1.0
}

/// How far, in ms, a trade glyph can reach past its time: the arrow at its largest (cluster cap
/// times hover growth) plus the hit slack. A cull window is widened by this on both sides.
///
/// Args:
///     scale: Device pixel scale.
///     arrow_scale: The user arrow multiplier, clamped as the geometry clamps it.
///     px_per_ms: Horizontal view scale, physical px per millisecond.
///
/// Returns:
///     The margin in milliseconds, infinite when the scale is unusable.
pub fn trade_glyph_margin_ms(scale: f32, arrow_scale: f32, px_per_ms: f32) -> f64 {
    let px = glyph_reach_px(scale, arrow_scale, TRADE_HOVER_SCALE);
    let ppm = px_per_ms as f64;
    if ppm.is_finite() && ppm > 0.0 {
        px as f64 / ppm
    } else {
        f64::INFINITY
    }
}

/// Cluster indices ordered by time, for [`hit_trade_marks_windowed`].
///
/// Args:
///     clusters: The retained cluster snapshot.
///
/// Returns:
///     Indices into `clusters`, ascending by `(t_ms, index)`.
pub fn order_by_time(clusters: &[TradeCluster]) -> Vec<u32> {
    let mut order = (0..clusters.len() as u32).collect::<Vec<_>>();
    order.sort_by(|&a, &b| {
        clusters[a as usize]
            .t_ms
            .total_cmp(&clusters[b as usize].t_ms)
            .then(a.cmp(&b))
    });
    order
}

/// [`hit_trade_marks`] over only the clusters near the cursor, with the same result.
///
/// One exception: a cluster whose x projects to NaN is never in the window, so it hits nothing,
/// where the unwindowed scan could still count it.
///
/// Args:
///     clusters: The retained cluster snapshot.
///     order_by_t: [`order_by_time`] of `clusters`.
///     x_of: Absolute ms to device px x; must be non-decreasing.
///     y_of: Price to device px y.
///     cursor: Cursor position in device px.
///     scale: Device pixel scale.
///     arrow_scale: The user arrow multiplier the arrows were drawn with.
///
/// Returns:
///     The touched clusters, indexed into `clusters`, or `None`.
pub fn hit_trade_marks_windowed(
    clusters: &[TradeCluster],
    order_by_t: &[u32],
    x_of: impl Fn(f64) -> f32,
    y_of: impl Fn(f64) -> f32,
    cursor: (f32, f32),
    scale: f32,
    arrow_scale: f32,
) -> Option<TradeHit> {
    let reach = glyph_reach_px(scale, arrow_scale, 1.0);
    let x_at = |i: &u32| x_of(clusters[*i as usize].t_ms);
    let start = order_by_t.partition_point(|i| x_at(i) < cursor.0 - reach);
    let end = order_by_t
        .partition_point(|i| x_at(i) <= cursor.0 + reach)
        .max(start);
    let near = order_by_t[start..end].iter().map(|&i| {
        let cluster = &clusters[i as usize];
        (
            i as usize,
            TradeMarkAt {
                x: x_of(cluster.t_ms),
                apex_y: y_of(cluster.price),
                buy: cluster.buy,
                count: cluster.members.len() as u32,
            },
        )
    });
    hit_indexed(near, cursor, scale, arrow_scale)
}

/// The body of both hit tests, over `(index, arrow)` pairs in any order.
///
/// `stack` comes out ascending and `nearest` is the smallest index among the equally nearest,
/// which is exactly what the forward scan of [`hit_trade_marks`] produces.
fn hit_indexed(
    marks: impl Iterator<Item = (usize, TradeMarkAt)>,
    cursor: (f32, f32),
    scale: f32,
    arrow_scale: f32,
) -> Option<TradeHit> {
    let scale = scale.max(0.1);
    let slack = HIT_SLACK * scale;
    // Hoisted: this loop runs on the POINTER PATH, once per mark on every mouse move that clears
    // the movement threshold, and only `grow` varies between iterations.
    let arrow_scale = clamp_arrow_scale(arrow_scale);
    let half_w = ARROW_HALF_W * scale * arrow_scale;
    let body_full = 2.0 * ARROW_HALF_H * scale * arrow_scale;
    let mut stack: Vec<usize> = Vec::new();
    let mut nearest = 0usize;
    let mut best = f32::INFINITY;
    for (index, mark) in marks {
        #[cfg(test)]
        HIT_VISITED.with(|n| n.set(n.get() + 1));
        let grow = cluster_growth(mark.count);
        let reach_x = half_w * grow + slack;
        let dx = cursor.0 - mark.x;
        if dx.abs() > reach_x {
            continue;
        }
        // The body runs from the apex AWAY from the price: down for an up arrow, up for a down one.
        let body = body_full * grow;
        let (top, bottom) = if mark.buy {
            (mark.apex_y - slack, mark.apex_y + body + slack)
        } else {
            (mark.apex_y - body - slack, mark.apex_y + slack)
        };
        if cursor.1 < top || cursor.1 > bottom {
            continue;
        }
        // Rank by distance to the glyph's CENTRE rather than to its apex, so two arrows the cursor
        // sits between resolve to the one it is actually inside more of.
        let center_y = (top + bottom) * 0.5;
        let dy = cursor.1 - center_y;
        let dist = dx * dx + dy * dy;
        if dist < best || (dist == best && index < nearest) {
            best = dist;
            nearest = index;
        }
        stack.push(index);
    }
    stack.sort_unstable();
    (!stack.is_empty()).then_some(TradeHit { nearest, stack })
}

#[cfg(test)]
thread_local! {
    static CLUSTER_VISITED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static HIT_VISITED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Actions the clustering sweep inspected on this thread since the last call; resets the count.
#[cfg(test)]
pub(crate) fn take_cluster_visited() -> u64 {
    CLUSTER_VISITED.with(|n| n.replace(0))
}

/// Arrows the hit test inspected on this thread since the last call; resets the count.
#[cfg(test)]
pub(crate) fn take_hit_visited() -> u64 {
    HIT_VISITED.with(|n| n.replace(0))
}

#[cfg(test)]
mod tests;
