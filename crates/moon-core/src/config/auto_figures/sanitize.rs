//! The repair every read runs, and the ranges it repairs into.
//!
//! IDEMPOTENT by construction, and that is load-bearing: the configuration is compared to decide
//! whether a chart's settings changed, so a repair that still has work to do on its own output — a
//! NaN above all, which is not equal to itself — would report a change on every notification.
//! Each rule below therefore lands on a value the same rule leaves alone.
//!
//! What is NOT repaired here: a `Fixed` timeframe finer than the chart's own. The chart's
//! timeframe is a property of the tab, not of this configuration, so the check belongs to the
//! terminal, which knows both.

use super::{
    AutoFigureRow, AutoFiguresCfg, BrokenPolicy, DetectorParams, EventMarks, FormationParams,
    LineCaption, LineStyle, RoundLevelsParams, RowDetector, SqueezeParams, SwingParams, Take,
    TfSource, TrendParams, VolumeProfileParams,
};

/// Most rows one configuration keeps. Every visible row is a detector run, so an unbounded list —
/// only reachable by hand-editing — is a per-candle cost nobody chose.
///
/// The seven over 64 are room for the Levels tab's rows (`presets::level_rows`): a list saved when
/// 64 was the most is joined by all of them. An older build, whose room was three, cuts such a list
/// to 67 rows when it opens it — the Levels tab's last four, which are appended last.
pub const AF_ROWS_MAX: usize = 64 + 7;
/// Longest row name kept, in characters; the same ceiling as a caption row's name.
pub const AF_ROW_NAME_MAX: usize = crate::config::chart_labels::LABEL_ROW_NAME_MAX;
/// Most lines a row keeps (per side when the side is `Both`). Past this a chart is a grid.
pub const AF_TAKE_MAX: u8 = 10;
/// Stroke width bounds, logical pixels.
pub const AF_THICKNESS_MIN: f32 = 0.5;
pub const AF_THICKNESS_MAX: f32 = 8.0;
/// Weakest zone opacity kept; a fainter band is invisible and is dropped to "no zone".
pub const AF_ZONE_ALPHA_MIN: f32 = 0.02;
/// Bars searched. Below the minimum no pivot can be confirmed. The maximum is a COST bound, not a
/// data one: every detector pass scales with the bars and the pivots they hold, and 5 000 bars
/// already reach past the local 5-minute cache's whole retention (15 days, 4 320 bars) and cover
/// ~3.5 days of 1-minute bars, 7 months of 1-hour ones. The line search is capped separately, by
/// pivots rather than bars (`moon_chart::auto_figures::trend::MAX_LINE_PIVOTS`).
pub const AF_LOOKBACK_MIN: u32 = 10;
pub const AF_LOOKBACK_MAX: u32 = 5_000;
/// Pivot width, bars per side. Zero makes every bar a pivot.
pub const AF_PIVOT_MIN: u8 = 1;
pub const AF_PIVOT_MAX: u8 = 20;
/// Most touches a row may demand; more than this is never met inside the lookback.
pub const AF_TOUCHES_MAX: u8 = 20;
/// Any percentage-of-price tolerance (touch, press, approach), upper bound.
pub const AF_PCT_MAX: f32 = 10.0;
/// Smallest touch tolerance: a zero band only ever matches the very same price.
pub const AF_TOLERANCE_MIN: f32 = 0.01;
/// Largest slope a trend may be asked to allow, % of price per bar.
pub const AF_SLOPE_MAX: f32 = 100.0;
/// Longest a broken level may be kept, in bars.
pub const AF_BROKEN_KEEP_MAX: u16 = 1_000;
/// A touch tolerance in ATR, bounds. Under a twentieth of an ATR a band is narrower than the
/// noise of one bar; past five ATRs it swallows a week of swings into one level.
pub const AF_TOLERANCE_ATR_MIN: f32 = 0.05;
pub const AF_TOLERANCE_ATR_MAX: f32 = 5.0;
/// A volume profile's value area, % of the period's volume. Below a tenth it is the POC alone; at
/// 100 it is the whole range.
pub const AF_VALUE_AREA_MIN: f32 = 10.0;
pub const AF_VALUE_AREA_MAX: f32 = 100.0;
/// Most past days a row looks for naked POCs on. The days come from the local 5-minute cache,
/// which keeps 15 days; ten leaves room for the profiled day and a cache a few days short.
pub const AF_NAKED_POC_DAYS_MAX: u8 = 10;
/// A volume profile's bin count, bounds: under 20 the POC is a fifth of the range wide; past 500 a
/// day of five-minute bars leaves most bins empty and the POC lands on noise.
pub const AF_PROFILE_BINS_MIN: u16 = 20;
pub const AF_PROFILE_BINS_MAX: u16 = 500;
/// How far from the last close round prices are looked for, % of price. Under half a percent a
/// `Major` grid can hold none; past 50 % the "nearby" round numbers are another market.
pub const AF_ROUND_RANGE_MIN: f32 = 0.5;
pub const AF_ROUND_RANGE_MAX: f32 = 50.0;
/// Shortest formation span and shortest flag cap, in bars: three bars cannot hold two pivots of a
/// side and one of the other.
pub const AF_FORMATION_BARS_MIN: u32 = 3;
/// A channel's width-change bound, % of the starting width. Under one percent no real pair of
/// lines is parallel; at 90 a pair whose width falls to a tenth still counts as a channel.
pub const AF_PARALLEL_WIDTH_MIN: f32 = 1.0;
pub const AF_PARALLEL_WIDTH_MAX: f32 = 90.0;
/// A price move — a flag's pole, a double's trough — upper bound, % of price. Wider than
/// [`AF_PCT_MAX`], a bound for touch-like bands: a pole of 20 % is an ordinary day for an altcoin.
pub const AF_MOVE_PCT_MAX: f32 = 50.0;
/// Longest a flag's pole may be looked for, in bars.
pub const AF_IMPULSE_BARS_MAX: u32 = 100;
/// The block's opacity ([`AutoFiguresCfg::opacity`]) a configuration that never stated one takes:
/// the auto lines are a backdrop to price and to the reader's own figures, not a layer over them
/// (LinKvo, 19.11.2026), and 60 % still read as a layer on a live chart — 40 % (LinKvo, 20.11.2026).
pub const AF_OPACITY_DEFAULT: f32 = 0.4;
/// The block's opacity, bounds. Under a tenth the lines are gone while the feature still runs;
/// one is the colours exactly as the rows state them.
pub const AF_OPACITY_MIN: f32 = 0.1;
pub const AF_OPACITY_MAX: f32 = 1.0;

impl AutoFiguresCfg {
    /// Repair whatever a hand-edited or older file can state. Idempotent.
    pub fn sanitize(&mut self) {
        // NaN to the default, the rest into the bounds: both land on values this rule keeps.
        self.opacity = if self.opacity.is_finite() {
            self.opacity.clamp(AF_OPACITY_MIN, AF_OPACITY_MAX)
        } else {
            AF_OPACITY_DEFAULT
        };
        self.rows.truncate(AF_ROWS_MAX);
        for row in &mut self.rows {
            row.sanitize();
        }
    }
}

impl AutoFigureRow {
    /// Repair one row. Idempotent.
    pub fn sanitize(&mut self) {
        // Trim, cut, trim again: a cut can land on a space, and a repair that leaves work for its
        // own next run never equals itself.
        let repaired = {
            let cut: String = self.name.trim().chars().take(AF_ROW_NAME_MAX).collect();
            cut.trim_end().to_string()
        };
        if self.name != repaired {
            self.name = repaired;
        }
        // An unknown detector is written back exactly as read: repairing what this build cannot
        // interpret would corrupt it for the build that can.
        if let RowDetector::Known(params) = &mut self.detector {
            sanitize_detector(params);
            // A fixed timeframe the detector cannot answer on draws nothing for ever; bring it to
            // the nearest one that works. `TfId` orders smallest first.
            if let TfSource::Fixed(tf) = &mut self.tf {
                *tf = params.tf_for(*tf);
            }
        }
        sanitize_take(&mut self.take);
        self.style.sanitize();
        self.caption.sanitize();
        sanitize_events(&mut self.events);
    }
}

impl LineStyle {
    /// Repair the stroke. Idempotent.
    pub fn sanitize(&mut self) {
        self.thickness = finite_or(self.thickness, LineStyle::default().thickness)
            .clamp(AF_THICKNESS_MIN, AF_THICKNESS_MAX);
        // Too faint, negative or NaN: no band at all, which is what such a value draws anyway.
        self.zone = self
            .zone
            .filter(|a| a.is_finite() && *a >= AF_ZONE_ALPHA_MIN)
            .map(|a| a.min(1.0));
    }
}

impl LineCaption {
    /// Drop repeated parts, keeping the first of each. Idempotent.
    pub fn sanitize(&mut self) {
        let mut seen = Vec::with_capacity(self.parts.len());
        self.parts.retain(|part| {
            let first = !seen.contains(part);
            seen.push(*part);
            first
        });
    }
}

/// Repair one detector's parameters into their documented ranges.
fn sanitize_detector(params: &mut DetectorParams) {
    match params {
        DetectorParams::Swing(p) => sanitize_swing(p),
        // A calendar period and a side: every combination is meaningful.
        DetectorParams::PeriodExtreme(_) => {}
        DetectorParams::Trend(p) => sanitize_trend(p),
        DetectorParams::Squeeze(p) => sanitize_squeeze(p),
        DetectorParams::VolumeProfile(p) => sanitize_profile(p),
        // Four switches: every combination is meaningful, all off included (the row draws nothing,
        // like a hidden one).
        DetectorParams::PeriodLevel(_) => {}
        DetectorParams::RoundLevels(p) => sanitize_round(p),
        DetectorParams::Formation(p) => sanitize_formation(p),
    }
}

/// Pivot widths, the lookback they need, tolerance, touches and the broken-level policy.
fn sanitize_swing(p: &mut SwingParams) {
    let d = SwingParams::default();
    p.pivot_left = p.pivot_left.clamp(AF_PIVOT_MIN, AF_PIVOT_MAX);
    p.pivot_right = p.pivot_right.clamp(AF_PIVOT_MIN, AF_PIVOT_MAX);
    p.lookback_bars = lookback(p.lookback_bars, p.pivot_left, p.pivot_right);
    p.tolerance_pct = pct(p.tolerance_pct, d.tolerance_pct, AF_TOLERANCE_MIN);
    p.tolerance_atr = atr_share(p.tolerance_atr, d.tolerance_atr);
    p.min_touches = p.min_touches.clamp(1, AF_TOUCHES_MAX);
    sanitize_broken(&mut p.broken);
}

/// A `Keep` policy holds a broken line at most [`AF_BROKEN_KEEP_MAX`] bars.
fn sanitize_broken(policy: &mut BrokenPolicy) {
    if let BrokenPolicy::Keep { bars } = policy {
        *bars = (*bars).min(AF_BROKEN_KEEP_MAX);
    }
}

/// As [`sanitize_swing`] (the broken-line policy included), plus the slope window: both bounds
/// non-negative and in order.
fn sanitize_trend(p: &mut TrendParams) {
    let d = TrendParams::default();
    p.pivot_left = p.pivot_left.clamp(AF_PIVOT_MIN, AF_PIVOT_MAX);
    p.pivot_right = p.pivot_right.clamp(AF_PIVOT_MIN, AF_PIVOT_MAX);
    p.lookback_bars = lookback(p.lookback_bars, p.pivot_left, p.pivot_right);
    p.tolerance_pct = pct(p.tolerance_pct, d.tolerance_pct, AF_TOLERANCE_MIN);
    p.tolerance_atr = atr_share(p.tolerance_atr, d.tolerance_atr);
    // Two pivots define a line; a "trend" through one is any line at all.
    p.min_touches = p.min_touches.clamp(2, AF_TOUCHES_MAX);
    // The bounds are by absolute value, so a negative one is read as its magnitude.
    let lo = finite_or(p.min_slope_pct_per_bar, d.min_slope_pct_per_bar)
        .abs()
        .min(AF_SLOPE_MAX);
    let hi = finite_or(p.max_slope_pct_per_bar, d.max_slope_pct_per_bar)
        .abs()
        .min(AF_SLOPE_MAX);
    (p.min_slope_pct_per_bar, p.max_slope_pct_per_bar) = if lo <= hi { (lo, hi) } else { (hi, lo) };
    sanitize_broken(&mut p.broken);
}

/// The level half as a swing, plus the sloped half's touches and both distances. The rule of a level
/// and the timeframe's own tolerance are a level row's options: the squeeze editor offers neither, so
/// a hand-edited one is put back.
fn sanitize_squeeze(p: &mut SqueezeParams) {
    let d = SqueezeParams::default();
    sanitize_swing(&mut p.level);
    p.level.rule = d.level.rule;
    p.level.tolerance_by_tf = d.level.tolerance_by_tf;
    p.min_trend_touches = p.min_trend_touches.clamp(2, AF_TOUCHES_MAX);
    p.trend_tolerance_pct = pct(
        p.trend_tolerance_pct,
        d.trend_tolerance_pct,
        AF_TOLERANCE_MIN,
    );
    p.trend_tolerance_atr = atr_share(p.trend_tolerance_atr, d.trend_tolerance_atr);
    p.pressed_pct = pct(p.pressed_pct, d.pressed_pct, AF_TOLERANCE_MIN);
}

/// The value area, the naked-POC days and the bin count into their ranges.
fn sanitize_profile(p: &mut VolumeProfileParams) {
    let d = VolumeProfileParams::default();
    p.value_area_pct =
        finite_or(p.value_area_pct, d.value_area_pct).clamp(AF_VALUE_AREA_MIN, AF_VALUE_AREA_MAX);
    p.naked_poc_days = p.naked_poc_days.min(AF_NAKED_POC_DAYS_MAX);
    p.bins = p.bins.clamp(AF_PROFILE_BINS_MIN, AF_PROFILE_BINS_MAX);
}

/// The search range around the last close into its bounds.
fn sanitize_round(p: &mut RoundLevelsParams) {
    let d = RoundLevelsParams::default();
    p.range_pct = finite_or(p.range_pct, d.range_pct).clamp(AF_ROUND_RANGE_MIN, AF_ROUND_RANGE_MAX);
}

/// Pivot widths, lookback, both tolerances, the per-side touches, the span bounds and the flag and
/// double numbers into their ranges, and the broken-line policy.
///
/// Every kind switch off is left as it is: like a period-level row with every flag off, the row
/// draws nothing, which is what such a row asks for. `min_bars` and `flag_max_bars` are bounded by
/// the lookback (a formation longer than the bars searched is never found), which `lookback`
/// settles first — so a second run sees the same bound and changes nothing.
fn sanitize_formation(p: &mut FormationParams) {
    let d = FormationParams::default();
    p.pivot_left = p.pivot_left.clamp(AF_PIVOT_MIN, AF_PIVOT_MAX);
    p.pivot_right = p.pivot_right.clamp(AF_PIVOT_MIN, AF_PIVOT_MAX);
    p.lookback_bars = lookback(p.lookback_bars, p.pivot_left, p.pivot_right);
    p.tolerance_pct = pct(p.tolerance_pct, d.tolerance_pct, AF_TOLERANCE_MIN);
    p.tolerance_atr = atr_share(p.tolerance_atr, d.tolerance_atr);
    // Two pivots define a side; a side through one is any line at all.
    p.min_touches = p.min_touches.clamp(2, AF_TOUCHES_MAX);
    p.min_bars = p.min_bars.clamp(AF_FORMATION_BARS_MIN, p.lookback_bars);
    p.parallel_width_pct = finite_or(p.parallel_width_pct, d.parallel_width_pct)
        .clamp(AF_PARALLEL_WIDTH_MIN, AF_PARALLEL_WIDTH_MAX);
    p.impulse_pct =
        finite_or(p.impulse_pct, d.impulse_pct).clamp(AF_TOLERANCE_MIN, AF_MOVE_PCT_MAX);
    p.impulse_bars = p.impulse_bars.clamp(1, AF_IMPULSE_BARS_MAX);
    p.flag_max_bars = p
        .flag_max_bars
        .clamp(AF_FORMATION_BARS_MIN, p.lookback_bars);
    p.double_tolerance_pct = pct(
        p.double_tolerance_pct,
        d.double_tolerance_pct,
        AF_TOLERANCE_MIN,
    );
    p.double_tolerance_atr = atr_share(p.double_tolerance_atr, d.double_tolerance_atr);
    p.double_depth_pct =
        finite_or(p.double_depth_pct, d.double_depth_pct).clamp(AF_TOLERANCE_MIN, AF_MOVE_PCT_MAX);
    sanitize_broken(&mut p.broken);
}

/// At least one line: a row that keeps none is a hidden row, and the eye switch says that.
fn sanitize_take(take: &mut Take) {
    take.count = take.count.clamp(1, AF_TAKE_MAX);
}

/// The approach distance: zero is allowed (a mark only on an exact touch), negative is not. The
/// stop-hunt pierce and the confluence distance are touch-like bands: zero would make every wick
/// a hunt and only identical prices one place, so both keep the touch tolerance's floor.
fn sanitize_events(events: &mut EventMarks) {
    let d = EventMarks::default();
    events.approach_pct = pct(events.approach_pct, d.approach_pct, 0.0);
    events.stop_hunt_pct = pct(events.stop_hunt_pct, d.stop_hunt_pct, AF_TOLERANCE_MIN);
    events.confluence_pct = pct(events.confluence_pct, d.confluence_pct, AF_TOLERANCE_MIN);
}

/// A lookback long enough to confirm one pivot of the given widths, within the global bounds.
fn lookback(bars: u32, left: u8, right: u8) -> u32 {
    let need = u32::from(left) + u32::from(right) + 1;
    bars.clamp(AF_LOOKBACK_MIN.max(need), AF_LOOKBACK_MAX)
}

/// A percentage of price: a non-finite value takes `default`, the rest is clamped to
/// `min..=AF_PCT_MAX`.
fn pct(v: f32, default: f32, min: f32) -> f32 {
    finite_or(v, default).clamp(min, AF_PCT_MAX)
}

/// A share of the ATR: a non-finite value takes `default`, the rest is clamped to
/// `AF_TOLERANCE_ATR_MIN..=AF_TOLERANCE_ATR_MAX`.
fn atr_share(v: f32, default: f32) -> f32 {
    finite_or(v, default).clamp(AF_TOLERANCE_ATR_MIN, AF_TOLERANCE_ATR_MAX)
}

/// `v`, or `default` when `v` is NaN or infinite. `f32::clamp` passes NaN straight through, so
/// every clamp above is preceded by this.
fn finite_or(v: f32, default: f32) -> f32 {
    if v.is_finite() { v } else { default }
}
