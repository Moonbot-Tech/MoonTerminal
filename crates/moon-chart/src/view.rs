//! Chart view state — a port of the Moonbot/WebGame interactions:
//!   X (time): an unmodified wheel on a live chart changes only the scale and leaves the
//!             right edge at now. Ctrl+wheel, Ctrl+Shift+wheel, the super-zoom hotkeys, and
//!             any chart already in history zoom around the cursor. Live/latest for those
//!             gestures, and for a pan, is spatial: bringing the right edge within the
//!             rejoin radius of now ([`ChartView::live_rejoin_px`]) re-anchors to now on
//!             that very step. Panning into HISTORY leaves the chart where the user put it
//!             until they drag back into that radius, press Live, or sit idle for
//!             [`AUTO_RESUME_LIVE_MS`]; the toolbar's Pause is the same permanence, plus it
//!             refuses both the pull-back and that idle return.
//!             A pan never walks past the live edge into the future; only a framed interval
//!             can sit ahead of now, and `clamp_future_anchor` keeps its live edge on screen.
//!             WHICH drag may leave live at all is the input layer's call (a fast flick).
//!   Y (price): auto/fixed-percent scaling and manual Y-pan/RMB-zoom are independent
//!              of X-follow, so browsing history horizontally does not freeze the
//!              price scale. What the auto-fit is given to cover is decided OUTSIDE this
//!              type, by `fit_band` — the view fits what it is handed and does not know
//!              where the window is pointing.

/// What the price auto-fit should cover, from what the window actually CONTAINS and what merely has
/// to stay on screen.
///
/// The two are different things and the fit cannot tell them apart once they are unioned. Trades,
/// candles and order lines are IN the window; the last price and the order-book band are folded in
/// so that a market which has not traded yet still has something to show. Off the live edge — parked
/// in empty future, or in a gap of history — the window contains none of the first kind, and the
/// second kind is not on screen either: fitting to it snapped a settled 2.4% window to 1.2% against
/// the book band, and to 0.06% against the bare last price, in a single frame, because the manual-X
/// branch of [`ChartView::update_y`] applies its result with neither lerp nor hysteresis.
///
/// So the rule is: with data in the window, fit everything; with none of it, fall back to the
/// references only when the view has no scale worth keeping, and otherwise nothing at all — `None`
/// tells the view to hold the scale the user is reading rather than invent one.
///
/// `use_reference` is that "no scale worth keeping" test, and it is two things, not one: a view that
/// FOLLOWS the live edge is about the live price by definition, and a pane that has never had window
/// data at all has nothing to hold — a chart opened while the toolbar's Live is off, or a market
/// with an order book and no trades, would otherwise sit forever on the constructor's zero centre.
/// The second half must be a fact about the DATA and not about the view's current scale: the first
/// fit gives the view a scale, so testing the scale would switch the fallback off after one frame
/// and latch the pane onto whatever that first frame produced.
///
/// The caller fits only visible ticks and intersecting candles; history prefetch does not
/// contribute off-screen extrema to this range.
///
/// This lives here, beside the fit it feeds, so it can be tested: its caller is in a binary crate.
///
/// Args:
///     window_data: Price span of what is actually drawn inside the window, if anything.
///     reference: Price span that must remain visible regardless (last price, order-book band).
///     use_reference: Whether the reference may stand in for missing window data.
///
/// Returns:
///     The span to fit, or `None` to leave the price scale untouched.
pub fn fit_band(
    window_data: Option<(f32, f32)>,
    reference: Option<(f32, f32)>,
    use_reference: bool,
) -> Option<(f32, f32)> {
    match (window_data, reference, use_reference) {
        (Some((dlo, dhi)), Some((rlo, rhi)), _) => Some((dlo.min(rlo), dhi.max(rhi))),
        (Some(data), None, _) => Some(data),
        (None, reference, true) => reference,
        (None, _, false) => None,
    }
}

/// How far past the candle span an order price may drag the fit, as a fraction of that span.
///
/// At `0.5` the pane can reach at most twice the candle height, so the candles are guaranteed at
/// least half of it whatever an order asks for. A fraction of the CANDLE span rather than an
/// absolute percentage of price, because the candle span is the thing the user is actually looking
/// at and it already tracks both the market's volatility and the current zoom: the same rule holds
/// on a 0.3% range and on a 40% one without a second constant.
pub const ORDER_FIT_SLACK: f32 = 0.5;

/// Floor on that allowance, as a fraction of the price itself.
///
/// Exists so a candle span of zero cannot collapse the allowance to nothing: a single flat candle is
/// ordinary on an illiquid market, and without this every order line would be clipped there.
///
/// Its value coincides with the order-book focus band's half-fraction, and that is a COINCIDENCE, not
/// a coupling — both answer "how wide is a hairline band around a price" and independently landed on
/// half a percent. Retuning either one must not drag the other, so they stay separate constants.
pub const ORDER_FIT_MIN_FRAC: f32 = 0.005;

/// Unions the candle span with an order-line span, but only as far as [`ORDER_FIT_SLACK`] allows.
///
/// The auto-fit used to union the two outright, and one order carrying a distant target was enough
/// to destroy the chart: measured on a live pane, a `+27%` sell with a `-4.5%` stop stretched the
/// range to roughly fifteen times the candle span, squeezing every candle into a corner — and the
/// translucent panic-sell zone that spans entry-to-sell then covered the whole pane, which reads as
/// "something painted the chart red" rather than as a scale problem. The zone was never wrong; the
/// FIT was.
///
/// So the candles are fitted FIRST and the order span is admitted only inside a bounded expansion of
/// them. An order line beyond that bound is not dropped from the chart — it keeps its own price and
/// is simply drawn off the visible band, which is the cheap and honest outcome: a target 27% away is
/// not information the user can read off a price axis anyway, while a usable candle scale is.
///
/// The ordinary case is deliberately UNCHANGED. A stop or sell within ±50% of the visible candle
/// span still pulls the range to itself exactly as before, so the everyday "keep my stop on screen"
/// behaviour survives and only the pathological case is bounded.
///
/// KNOWN CONSEQUENCE, and it is not confined to the pathological case: on a zoomed-in low timeframe
/// the visible candle span can be a fraction of a percent, so a routine stop a couple of percent away
/// is many candle spans out and is clipped off screen where it used to be visible. That is what
/// "must not squash the candles" costs — a distant line and a large candle scale cannot both be had —
/// and the clipped line is still readable from its price label and the Orders table. Raising the
/// slack does not rescue that case either, it only hides less of the problem, so the bound stays
/// where the candles are guaranteed half the pane.
///
/// The allowance has a FLOOR of [`ORDER_FIT_MIN_FRAC`] of the price, and that floor is the whole
/// handling of the degenerate input: one flat candle (`height == 0`) is routine on an illiquid market
/// and is exactly when an unbounded union hands the pane to a distant order, so falling back to a
/// plain union there would have left the bug reachable through its own escape hatch.
///
/// This lives here beside [`fit_band`], and for the same reason: its caller is in a binary crate and
/// could not otherwise be tested.
///
/// Args:
///     candles: Price span of the candles actually drawn in the window, if any.
///     orders: Price span of the open orders' lines for this market, if any.
///
/// Returns:
///     The span to hand the fit, bounded so the candles keep a usable scale.
pub fn admit_order_band(
    candles: Option<(f32, f32)>,
    orders: Option<(f32, f32)>,
) -> Option<(f32, f32)> {
    let (Some((clo, chi)), Some((olo, ohi))) = (candles, orders) else {
        return candles.or(orders);
    };
    let height = chi - clo;
    let mid = (clo + chi) * 0.5;
    if !height.is_finite() || !mid.is_finite() {
        // Nothing to bound against; the old behaviour is the honest fallback.
        return Some((clo.min(olo), chi.max(ohi)));
    }
    let slack = (height.max(0.0) * ORDER_FIT_SLACK).max(mid.abs() * ORDER_FIT_MIN_FRAC);
    // `max`/`min` against the candle edge, not a bare clamp: an order price INSIDE the candle span
    // must leave the span alone rather than pull an edge inward.
    Some((clo.min(olo.max(clo - slack)), chi.max(ohi.min(chi + slack))))
}

/// Whether Live should come back given the last chart interaction, the current flag, and how many
/// live charts are open.
///
/// Already-live state stays live. An empty population restores Live so a later chart does not
/// inherit a stale Pause — including a deliberate one. A toolbar/hotkey Pause (`manual_persistent`)
/// is never revived while any chart remains. A pan/zoom leave returns after [`AUTO_RESUME_LIVE_MS`]
/// with no further interaction. A missing interaction stamp never timer-resumes: that is the
/// conservative reading when the leave cannot be proven to be a gesture.
///
/// Args:
///     last_interaction_ms: Newest pan/zoom/Y-drag stamp across open live charts, Unix ms.
///     now_ms: Current Unix time in milliseconds.
///     follow: Whether Live is on.
///     manual_persistent: Whether Live was turned off by the toolbar or `ToggleLive`.
///     charts_open: Count of live (non-historical) charts, including detached windows.
///
/// Returns:
///     `true` when the application-wide Live flag should be raised.
pub fn should_return_to_live(
    last_interaction_ms: Option<f64>,
    now_ms: f64,
    follow: bool,
    manual_persistent: bool,
    charts_open: usize,
) -> bool {
    if follow {
        return false;
    }
    if charts_open == 0 {
        return true;
    }
    if manual_persistent {
        return false;
    }
    match last_interaction_ms {
        Some(t) if now_ms.is_finite() && t.is_finite() => (now_ms - t) >= AUTO_RESUME_LIVE_MS,
        _ => false,
    }
}

/// Rectangle in pixels (top-left origin).
#[derive(Clone, Copy)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    /// Include both edges. A shared boundary belongs to the first pane tested.
    pub fn contains(self, (x, y): (f32, f32)) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
}

// --- Behavior constants ---
/// Auto-scale convergence rate toward the visible range (fraction per 60 Hz reference frame).
const AUTO_LERP: f32 = 0.15;
/// Centering dead zone: do not move while the price is within ±BUFFER*range of the center
/// (otherwise it would jitter every frame). The buffer is a fraction of the current scale.
const CENTER_BUFFER: f32 = 0.10;
/// Rate at which the center follows the price after it leaves the buffer (per 60 Hz reference frame).
const TICK_LERP: f32 = 0.10;
/// Pixels of vertical RMB drag needed to double or halve the Y range.
const YSCALE_PX_PER_2X: f32 = 150.0;
/// Y-range hysteresis: keep render_range until the smooth target moves beyond ±15%, then
/// snap to the target. Between snaps, the Y scale stays constant so cached base rendering
/// remains valid across frames.
const RANGE_HYST: f32 = 1.15;
/// Y-center movement threshold in pixels: the center remains fixed until the price moves farther.
const CENTER_SNAP_PX: f32 = 8.0;
/// Treat the view as live again when the right live anchor is this close to now, as a fraction
/// of the plot width.
const LIVE_REJOIN_FRAC: f32 = 0.05;
/// Pixel floor under [`LIVE_REJOIN_FRAC`], so a narrow pane still has a pull-back worth feeling:
/// 5% of a 300 px stack pane is 15 px, which a drag crosses without noticing it.
const LIVE_REJOIN_MIN_PX: f32 = 40.0;
/// How long a pan/zoom-parked chart may sit with no view-changing gesture before Live returns.
///
/// Three minutes, fixed. A setting here would hand the idle policy back to the user. Ticks,
/// repaints and price motion do not count; only pan, zoom and Y-drag stamp the clock.
pub const AUTO_RESUME_LIVE_MS: f64 = 180_000.0;
/// Maximum visible time window in ms. It used to be 6 hours (Delphi MaxTimeRange=360 min)
/// for a tick chart; candles (deep history from the core, with timeframes up to one day) need
/// a MUCH larger window: 365 days (about 365 daily candles). Trades do not become more
/// expensive because only the latest K candles are read, and candles are capped by layer capacity.
const MAX_WINDOW_MS: f32 = 31_536_000_000.0;
/// Lower px_per_ms guard for division (ONLY against zero/garbage). Shared by every geometry
/// path (view, own-pass camera, and time axis): historical `.max(1e-6)` safeguards were ABOVE
/// the actual minimum zoom (area/MAX_WINDOW ≈ 4e-8 for a 365-day window) and triggered
/// differently in different places, causing the camera, data, and labels to diverge and the
/// chart to drift left of the order book at deep zoom-out. The guard must be below the minimum ppm.
pub const MIN_PX_PER_MS: f32 = 1e-9;
/// Smallest visible price window, as a fraction of the price itself.
///
/// RELATIVE on purpose. An absolute floor is a floor for one order of magnitude only: `1e-6` is a
/// rounding error on a $60k coin and eighty times the whole price of one trading at 1.2e-8, where
/// it pinned the window open and made every scale read thousands of percent. Same lesson the order
/// book's span guard learned.
const MIN_RANGE_FRAC: f32 = 1e-6;

/// Live history visible left of the current timestamp in the built-in chart default.
const DEFAULT_HISTORY_MS: f32 = 6.0 * 60.0 * 60.0 * 1000.0;
/// Fraction of the default viewport reserved to the right of the current timestamp.
const DEFAULT_RIGHT_MARGIN_FRAC: f32 = 0.10;
/// Full default viewport required to retain the history after reserving the future margin.
const DEFAULT_WINDOW_MS: f32 = DEFAULT_HISTORY_MS / (1.0 - DEFAULT_RIGHT_MARGIN_FRAC);
/// Plain wheel zoom stops at a 30-second plot window.
const MIN_WINDOW_MS: f32 = 30_000.0;
/// Ctrl+Shift+wheel and super-zoom hotkeys allow a 0.6-second plot window.
///
/// MoonBot's own super-zoom floor (#1345). Three seconds held the time axis on half-second marks;
/// at 0.6 s the millisecond steps of `axes::time_step` reach 50 ms on an ordinary plot.
const SUPER_MIN_WINDOW_MS: f32 = 600.0;

thread_local! {
    /// Last time-window width a zoom gesture settled on in this process, in milliseconds.
    ///
    /// Thread-local so unit tests cannot race each other, and because chart input and prepare
    /// share the UI thread. Restarting the terminal drops it; nothing writes it to `cfg/`.
    static LAST_ZOOM_WINDOW_MS: std::cell::Cell<Option<f32>> = const { std::cell::Cell::new(None) };
}

/// Reject non-finite or non-positive widths and clamp to the zoom floors.
///
/// Args:
///     window_ms: Candidate visible time-window width in milliseconds.
///
/// Returns:
///     The clamped width, or `None` when the candidate cannot be a plot window.
fn sanitize_window_ms(window_ms: f32) -> Option<f32> {
    if window_ms.is_finite() && window_ms > 0.0 {
        Some(window_ms.clamp(SUPER_MIN_WINDOW_MS, MAX_WINDOW_MS))
    } else {
        None
    }
}

/// Choose the time-window width a newly opened chart should start with.
///
/// Args:
///     remembered: Width the user last reached by a time-zoom gesture, if any.
///
/// Returns:
///     `remembered` clamped to the plain 30-second floor and the maximum window, or the
///     built-in default when the value is missing or unusable. A super-zoom width below 30s
///     opens at 30s: a new chart is not a super-zoom gesture, and a later plain wheel must
///     still be able to use the 30-second floor. [`ChartView::zoom_x_at`] keeps its own
///     two-tier floor for gestures on the open chart.
pub fn initial_window_ms(remembered: Option<f32>) -> f32 {
    remembered
        .and_then(sanitize_window_ms)
        .map(|w| w.max(MIN_WINDOW_MS))
        .unwrap_or(DEFAULT_WINDOW_MS)
}

/// Remember the time-window width a zoom gesture just settled on, for this process only.
///
/// Args:
///     window_ms: Visible window in milliseconds after the gesture. Invalid values are ignored
///         so a garbage scale cannot poison every subsequently opened chart.
///
/// Returns:
///     Nothing; the value is stored in memory and is never persisted.
pub fn record_zoom_window(window_ms: f32) {
    let Some(window_ms) = sanitize_window_ms(window_ms) else {
        return;
    };
    LAST_ZOOM_WINDOW_MS.set(Some(window_ms));
}

/// Return the last zoomed time-window width in this process, if any.
///
/// Returns:
///     The remembered width in milliseconds, or `None` before the first zoom of the run.
pub fn remembered_zoom_window() -> Option<f32> {
    LAST_ZOOM_WINDOW_MS.get()
}

/// Narrowest plot a framing request will accept as REAL, in pixels.
///
/// Not a cosmetic threshold: the caller's width comes from a layout whose own chart-width
/// computation ends in `.max(1.0)`, so a slot that has never been presented reports ONE PIXEL
/// rather than zero. The range-fitting method's `area_w <= 0.0` guard is therefore unreachable
/// from the application, and a request honoured at that width derives its
/// pixels-per-millisecond for a one-pixel plot and then disables the default-window refit. The
/// visible span at a real width is then wider than asked for by the ratio of the two, which
/// draws correct axes over an empty plot. Anything below this stays PENDING instead.
const MIN_FRAME_AREA_W: f32 = 32.0;

/// A framing request that outlives the frame it was made on.
///
/// The width a request needs is known only inside a prepared frame, while the request itself is
/// made from application code that may run before the first present. Keeping the interval lets
/// the view apply it at the first real width, and RETAINING it afterwards is what re-frames the
/// same interval across a resize - which a plain one-shot call cannot do, because it clears the
/// default-scale flags that would otherwise trigger the refit.
#[derive(Clone, Copy)]
struct FrameRequest {
    start_ms: f64,
    end_ms: f64,
    padding: f32,
    /// Width the request was last honoured at, or NaN while it is still pending. Compared rather
    /// than flagged so a resize re-applies and an identical width does not.
    applied_area_w: f32,
}

/// The whole interval on the plot when `start_ms..end_ms` is framed with `padding` of its width
/// left on each side, within the narrowest and the widest window a view takes.
fn framed(start_ms: f64, end_ms: f64, padding: f32) -> (f64, f64) {
    let padding = f64::from(padding.clamp(0.0, 0.45));
    let span = (end_ms - start_ms).max(MIN_WINDOW_MS as f64 * 0.1);
    let window_ms =
        (span / (1.0 - 2.0 * padding)).clamp(MIN_WINDOW_MS as f64, MAX_WINDOW_MS as f64);
    let left_ms = start_ms - window_ms * padding;
    (left_ms, left_ms + window_ms)
}

/// Largest step of the relative time, in pixels, that still draws an even chart.
const MAX_EPOCH_STEP_PX: f64 = 0.5;

/// Which time-zoom gesture is changing the X scale.
///
/// The floor and the live-edge rule travel together. A caller cannot ask for the
/// super-zoom floor and the unmodified-wheel pin at the same time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XZoom {
    /// Unmodified wheel. Thirty-second floor. A chart that is already live changes
    /// scale only; the right edge stays at `now`.
    Plain,
    /// Ctrl+wheel. Thirty-second floor. The time under the cursor stays put, and a
    /// live chart lets go unless that shift still lands inside the rejoin radius.
    Ctrl,
    /// Ctrl+Shift+wheel and the super-zoom hotkeys. 0.6-second floor.
    /// Cursor-anchored, with the same live-edge rule as [`XZoom::Ctrl`].
    Super,
}

#[derive(Clone)]
pub struct ChartView {
    /// Fixed time origin (unix ms), set at startup.
    pub epoch_ms: f64,
    /// X zoom: pixels per millisecond.
    pub px_per_ms: f32,
    /// Time (unix ms) at the area's right "now" anchor.
    pub right_time_ms: f64,
    /// Automatic following of the right time edge (live).
    pub follow: bool,
    /// Offset of the chart source's trade clock from the local clock (see `crate::live_clock`):
    /// the live edge is `now + live_offset_ms`, and every live anchor below is placed there.
    live_offset_ms: f64,
    /// Fraction of the window width reserved on the right as "future" (like xRange*0.9).
    pub right_margin_frac: f32,

    /// Price at the center of the area.
    pub center_price: f32,
    /// Visible price range (price units from top to bottom of the area).
    pub price_range: f32,
    /// Automatic fitting of the price range (the "Auto" button).
    pub auto_price: bool,
    /// Manual Y view after vertical drag/RMB zoom. Reset by scale buttons but not by the Live
    /// button: Live controls only X/latest.
    pub manual_price: bool,
    /// Last fixed percentage (range = price*percent), used for drift mode.
    pub scale_percent: f32,
    /// Right-button price zoom: a multiplier on whatever window the picked scale (Auto or a
    /// percent) fits, Moonbot's `yZoom`. Kept by Center chart, which resets only the vertical
    /// offset; dropped back to 1 by any scale pick. No total bound: only one gesture is limited,
    /// see [`Self::rmb_zoom`].
    price_zoom: f32,
    /// The price a scale percentage is measured against: the rendered centre, FROZEN while the user
    /// holds a manual Y view.
    ///
    /// Not the live centre, because a vertical drag moves that without changing any zoom, and the
    /// same window would then restate itself — a 1% chart dragged far enough would report 2%. Not
    /// the last trade either: panned into history, the window belongs to the prices on screen, and
    /// dividing it by today's price would call a 12% window "0.12%". Taken from `render_center`
    /// rather than `center_price` so it inherits the same snapping: an unsnapped divisor would make
    /// the reported figure flicker between two integers on ordinary ticks.
    scale_anchor: f32,
    /// Derived pixels per price unit (cached for panning/hit testing).
    pub px_per_price: f32,

    /// Snapped (piecewise-constant) Y parameters used for ACTUAL rendering.
    /// The live smooth target is center_price/price_range; rendering uses
    /// render_center/render_range and keeps them stable between infrequent jumps,
    /// so the Y mapping remains unchanged on most frames for effective caching.
    pub render_center: f32,
    pub render_range: f32,

    /// Marker half-size in pixels.
    pub marker_half_px: f32,

    /// Whether the time scale is in default phase mode and may be recalculated on
    /// resize/present-rate changes. The first manual zoom leaves this mode.
    x_default_scale: bool,
    /// Whether zoom has not yet been fitted to the default window (done once using the
    /// actual chart-area width on the first frame).
    x_init_pending: bool,
    /// Opening time-window width in milliseconds. Built-in default until a remembered zoom
    /// width is applied; frozen after the first prepared frame so a later zoom elsewhere
    /// cannot jump a chart already on screen.
    seed_window_ms: f32,
    last_phase_area_w: f32,
    last_phase_present_hz: f32,
    phase_default_px_per_ms: f32,
    /// Time of the previous `update_y` (unix ms), used to normalize Y smoothing by real dt
    /// rather than per frame (otherwise auto-Y speed would depend on preparation frequency).
    last_update_ms: f64,
    /// Whether following was turned off EXPLICITLY — [`Self::set_manual_persistent`], which is what
    /// the toolbar's Live button reaches — so that a later pan may not rejoin via the pull-back
    /// that a plain drag still uses. The idle auto-return also refuses this mark.
    manual_persistent: bool,
    /// Last pan, zoom or Y-drag on this view, Unix milliseconds. [`should_return_to_live`] reads
    /// the newest stamp across open charts; a tick or a repaint never writes it.
    last_interaction_ms: Option<f64>,
    /// Whether the clock that walks a live anchor to `now` is stopped for this view (#688).
    ///
    /// The per-chart Live scope's toolbar Pause: `follow` is left as it was, so a chart that was
    /// at the live edge is still "at the edge, clock stopped" rather than parked by hand, and the
    /// toolbar Live re-anchors it by [`Self::set_clock_frozen`]. The application-wide scope never
    /// sets it; its Pause is [`Self::set_manual_persistent`].
    clock_frozen: bool,
    /// Interval this view has been asked to frame, retained until a user gesture overrides it.
    frame_request: Option<FrameRequest>,
    /// Put the NEXT known price at the centre outright instead of easing toward it.
    ///
    /// Set by [`Self::center_on_price`] and consumed by the first `update_y` that has a price: the
    /// live centre otherwise chases its target with `TICK_LERP`, which after a long vertical drag
    /// is a visible slide back rather than the jump Moonbot's Ctrl+Right makes.
    center_snap_pending: bool,
}

impl ChartView {
    /// Construct a live chart view whose X scale is fitted on its first prepared frame.
    ///
    /// Args:
    ///     epoch_ms: Fixed Unix-millisecond time origin for chart geometry.
    ///
    /// Returns:
    ///     A view with built-in scale defaults and live following enabled.
    pub fn new(epoch_ms: f64) -> Self {
        Self {
            epoch_ms,
            px_per_ms: 0.05, // Approximately 20 seconds visible across 1000 px.
            right_time_ms: epoch_ms,
            follow: true,
            live_offset_ms: 0.0,
            // "Future" area on the right, as in moonweb (xRange*0.9).
            right_margin_frac: DEFAULT_RIGHT_MARGIN_FRAC,
            center_price: 0.0,
            price_range: 1.0,
            auto_price: true,
            manual_price: false,
            scale_percent: 0.10,
            price_zoom: 1.0,
            scale_anchor: 0.0,
            px_per_price: 0.5,
            render_center: 0.0,
            render_range: 1.0,
            marker_half_px: 3.5, // 7 px cross (Moonbot NormalX).
            x_default_scale: true,
            x_init_pending: true,
            seed_window_ms: DEFAULT_WINDOW_MS,
            last_phase_area_w: f32::NAN,
            last_phase_present_hz: f32::NAN,
            phase_default_px_per_ms: 0.0,
            last_update_ms: 0.0,
            manual_persistent: false,
            last_interaction_ms: None,
            clock_frozen: false,
            frame_request: None,
            center_snap_pending: false,
        }
    }

    /// Return a phase-clean default X scale whose visible window is never shorter than the target.
    ///
    /// Args:
    ///     area_w: Plot width in logical pixels.
    ///     present_hz: Current display refresh estimate.
    ///     window_ms: Target visible time-window width in milliseconds.
    ///
    /// Returns:
    ///     Pixels per millisecond, rounded outward to whole pixels per frame or frames per pixel.
    fn phase_clean_default_px_per_ms(area_w: f32, present_hz: f32, window_ms: f32) -> f32 {
        let area_w = area_w.max(1.0);
        let window_ms = window_ms.max(SUPER_MIN_WINDOW_MS);
        let dt_ms = 1000.0 / present_hz.max(1.0);
        let s0 = area_w * dt_ms / window_ms;
        let shift_px = if s0 >= 1.0 {
            s0.floor().max(1.0)
        } else {
            let n = (1.0 / s0.max(1e-9)).ceil().max(1.0);
            1.0 / n
        };
        let target_scale = area_w / window_ms;
        let mut scale = (shift_px / dt_ms).max(1e-9).min(target_scale);
        // Division can round the reconstructed f32 window a few milliseconds below the target.
        // Move one positive finite scale ULP outward when that happens.
        if area_w / scale < window_ms {
            scale = f32::from_bits(scale.to_bits().saturating_sub(1));
        }
        scale
    }

    /// Seed this view's opening time window from the last zoomed width, if any.
    ///
    /// Args:
    ///     remembered: Width in milliseconds from [`remembered_zoom_window`], or `None` to keep
    ///         the built-in six-hour-history default.
    ///
    /// Returns:
    ///     Nothing. After the first prepared frame the seed is frozen so a later zoom on another
    ///     chart cannot jump a chart the user is already looking at.
    pub fn apply_opening_window(&mut self, remembered: Option<f32>) {
        if self.x_init_pending {
            self.seed_window_ms = initial_window_ms(remembered);
        }
    }

    /// Fits the opening time window to a phase-clean point: an integer number of px/frame or
    /// 1 px every N frames. Recalculated only while the scale remains default/reset-to-live, on
    /// the first frame, resize, or present change. The target width is the built-in six-hour
    /// history default until [`Self::apply_opening_window`] replaces it.
    /// `default_ppm` is the saved user X scale ([Shift+MMB] sync): a new chart starts
    /// with it instead of either time-window default.
    ///
    /// Args:
    ///     area_w: Plot width in logical pixels.
    ///     present_hz: Current display refresh estimate.
    ///     default_ppm: Optional saved X scale that overrides the built-in default on initialization.
    ///
    /// Returns:
    ///     Nothing; the view is updated only while its default initialization is pending.
    pub fn ensure_default_window(
        &mut self,
        area_w: f32,
        present_hz: f32,
        default_ppm: Option<f32>,
    ) {
        if area_w < 1.0 {
            return;
        }
        let present_hz = present_hz.max(1.0);
        let default_px_per_ms =
            Self::phase_clean_default_px_per_ms(area_w, present_hz, self.seed_window_ms);
        let area_delta = area_w - self.last_phase_area_w;
        // Every shrink matters for the six-hour lower bound; sub-pixel growth can safely retain
        // the previous scale because it only increases the visible history.
        let area_changed = !(0.0..0.5).contains(&area_delta);
        let present_changed = (present_hz - self.last_phase_present_hz).abs() >= 0.5;
        let phase_changed = area_changed || present_changed;
        if phase_changed || self.x_init_pending {
            self.phase_default_px_per_ms = default_px_per_ms;
            self.last_phase_area_w = area_w;
            self.last_phase_present_hz = present_hz;
        }
        // Apply the saved user scale ONLY during initialization. It then behaves as a manual
        // scale and is not recalculated on resize.
        if self.x_init_pending {
            if let Some(ppm) = default_ppm.filter(|p| p.is_finite() && *p > 0.0) {
                self.px_per_ms = ppm.clamp(area_w / MAX_WINDOW_MS, 100.0);
                self.x_default_scale = false;
                self.x_init_pending = false;
                return;
            }
        }
        // Recalculate the visible scale only during initialization or when WIDTH changes
        // (resize), NOT when present_hz alone changes. At startup, the detected rate converges
        // from 60 to the actual value (120 Hz on ProMotion); recalculating px_per_ms at every
        // convergence step made the time axis (crosses/lines) jitter because the own-pass camera
        // (advance_camera) and sync used different scales on transitional frames. The jitter
        // disappeared after the first zoom (x_default_scale=false). Integer camera rounding keeps
        // the phase clean at 120 Hz, so the "60 Hz default" scale is visually acceptable.
        if !self.x_init_pending && !(self.x_default_scale && area_changed) {
            return;
        }
        self.px_per_ms = default_px_per_ms;
        self.x_default_scale = true;
        self.x_init_pending = false;
    }

    /// Applies an external X scale (px/ms) for [Shift+MMB] synchronization across charts.
    /// Returns `true` on an actual change. The scale then behaves as manual (see zoom_x_at),
    /// while the live anchor is preserved.
    pub fn set_px_per_ms_sync(&mut self, ppm: f32, now_ms: f64) -> bool {
        if !(ppm.is_finite() && ppm > 0.0) {
            return false;
        }
        self.note_interaction(now_ms);
        let ppm = ppm.clamp(MIN_PX_PER_MS, 100.0);
        if (self.px_per_ms - ppm).abs() <= self.px_per_ms * 1e-6 {
            return false;
        }
        // An external scale sync is a user zoom made on another chart; it owns the X axis from
        // here, so a retained frame must not re-impose itself on the next resize.
        self.clear_frame_request();
        self.px_per_ms = ppm;
        self.x_default_scale = false;
        self.x_init_pending = false;
        // A frozen clock keeps its paused anchor (#688): the sync is a zoom, not a resume.
        if self.follow && !self.clock_frozen {
            self.right_time_ms = self.live_edge_ms(now_ms);
        }
        true
    }

    /// Sets the source clock offset the live edge is placed by; see [`crate::live_clock`].
    pub fn set_live_offset_ms(&mut self, offset_ms: f64) {
        if offset_ms.is_finite() {
            self.live_offset_ms = offset_ms;
        }
    }

    /// Local time `now_ms` on the source's trade clock: where the live edge belongs.
    pub fn live_edge_ms(&self, now_ms: f64) -> f64 {
        now_ms + self.live_offset_ms
    }

    /// Whether the view's anchor is walking with `now`: following, and its clock not frozen.
    pub fn is_live(&self, now_ms: f64) -> bool {
        let _ = now_ms;
        self.follow && !self.clock_frozen
    }

    /// Whether the per-chart scope's toolbar Pause has stopped this view's clock.
    pub fn clock_frozen(&self) -> bool {
        self.clock_frozen
    }

    /// Whether following was turned off explicitly (toolbar Pause or a framed interval), which
    /// refuses both the pull-back rejoin and the idle auto-return.
    pub fn manual_persistent(&self) -> bool {
        self.manual_persistent
    }

    /// Stops or restarts the clock this view's live anchor advances by — the per-chart scope's
    /// toolbar Pause and Live (#688).
    ///
    /// Freezing pins a following view at `now` and leaves `follow` alone: no manual mark is
    /// stamped, so the chart is still "at the edge" with the clock stopped. A view that was never
    /// anchored (a chart opened while paused, still at the process epoch) is pinned at `now` too
    /// rather than at the launch timestamp. Restarting re-anchors the view to `now` whatever it
    /// was showing, including history the user had panned into — MoonBot's button.
    ///
    /// Args:
    ///     frozen: Whether the clock should be stopped.
    ///     now_ms: Current Unix time in milliseconds.
    ///
    /// Returns:
    ///     Whether anything changed.
    pub fn set_clock_frozen(&mut self, frozen: bool, now_ms: f64) -> bool {
        if self.clock_frozen == frozen {
            return false;
        }
        if frozen {
            if self.follow {
                self.right_time_ms = self.quantize_edge_ms(self.live_edge_ms(now_ms));
            }
            self.clock_frozen = true;
        } else {
            self.clock_frozen = false;
            self.resume_live(now_ms);
        }
        true
    }

    /// The application-wide scope's toolbar Pause: park the view persistently, and pin a view
    /// that was following at `now` first.
    ///
    /// The pin is what keeps a chart opened while the toolbar shows Pause off the process-launch
    /// timestamp (#688): its view is constructed following with the anchor at the epoch, and
    /// only a frame that follows ever moved it, so parking it as-is froze it hours in the past.
    /// For a view already at the live edge the pin moves the anchor by less than one frame.
    ///
    /// Args:
    ///     now_ms: Current Unix time in milliseconds.
    pub fn park_at_live_edge(&mut self, now_ms: f64) {
        if self.follow {
            self.right_time_ms = self.quantize_edge_ms(self.live_edge_ms(now_ms));
        }
        self.set_manual_persistent();
    }

    /// Whether a pan/zoom leave on this view has sat idle long enough for the per-chart scope's
    /// own auto-return to Live; see [`should_return_to_live`] for the rule.
    ///
    /// Args:
    ///     now_ms: Current Unix time in milliseconds.
    pub fn idle_return_due(&self, now_ms: f64) -> bool {
        should_return_to_live(
            self.last_interaction_ms,
            now_ms,
            self.follow,
            self.manual_persistent,
            1,
        )
    }

    /// Stamp a view-changing gesture. Ticks, repaints and price motion never call this.
    fn note_interaction(&mut self, now_ms: f64) {
        if now_ms.is_finite() {
            self.last_interaction_ms = Some(now_ms);
        }
    }

    /// Latest time the right anchor may hold. A pan never goes past `now`, so this bounds only a view
    /// that something else put ahead of the live edge — a framed interval that ends near now.
    ///
    /// The limit is not a new number: it is the point at which `now` reaches the LEFT edge of the
    /// plot. [`Self::visible_x`] places the left edge at `right + window*margin - window`, so
    /// anchoring at `now + window*(1-margin)` puts the live edge exactly at x=0 and every visible
    /// pixel in the future. Panning further would take the price off screen entirely with nothing
    /// left to navigate by.
    ///
    /// The window comes from [`Self::visible_x`] itself, so the invariant is exact rather than
    /// nearly, and is capped at [`MAX_WINDOW_MS`]: the ppm guard below it is only a division floor,
    /// and [`Self::set_px_per_ms_sync`] accepts any scale down to that floor, so a scale synced from
    /// a much narrower pane would otherwise put the ceiling decades ahead.
    fn max_right_time_ms(&self, now_ms: f64, area_w: f32) -> f64 {
        let window_ms = self.visible_x(area_w).1.min(MAX_WINDOW_MS) as f64;
        self.live_edge_ms(now_ms) + window_ms * (1.0 - self.right_margin_frac as f64)
    }

    /// Re-applies the future ceiling to the current scale and plot width, returning whether the
    /// anchor moved. The single owner of that invariant: every other site delegates here.
    ///
    /// The ceiling relates three things that move independently — the anchor, the zoom and the
    /// width — so enforcing it only where the user pans leaves the other two able to break it.
    /// Measured: a pane parked at the ceiling and then narrowed from 1000 to 500 px put the live
    /// edge 450 px LEFT of the plot, and a Shift+MMB scale sync put it 13 500 px off, each leaving a
    /// wholly empty chart with no data to navigate back by. Prepare calls this every frame, so the
    /// invariant survives whichever of the three moved.
    pub fn clamp_future_anchor(&mut self, now_ms: f64, area_w: f32) -> bool {
        // The ceiling is never earlier than `now`, so anything at or behind the live edge is already
        // inside it — the common manual case (browsing history) leaves without dividing anything.
        //
        // A pane with no width to speak of is left ALONE rather than clamped to `now`: its window is
        // zero, so the ceiling would be `now` and the clamp would silently delete a pan the user
        // made at full size. That is not hypothetical — prepare passes `chart_w = 1.0` in
        // order-book-only mode, and a pane mid-layout can be narrower still.
        if self.follow || self.right_time_ms <= self.live_edge_ms(now_ms) || area_w < 1.0 {
            return false;
        }
        let ceiling = self.max_right_time_ms(now_ms, area_w);
        if self.right_time_ms <= ceiling {
            return false;
        }
        self.right_time_ms = ceiling;
        true
    }

    /// Anchors the right edge to `edge_ms` while live, quantized to whole-pixel time steps.
    pub fn follow_edge(&mut self, edge_ms: f64, now_ms: f64) {
        if self.is_live(now_ms) {
            self.right_time_ms = self.quantize_edge_ms(edge_ms);
        }
    }

    /// Snaps the right edge to a WHOLE pixel (like Moonbot `NowPhase`): only an integer
    /// number of pixels changes between frames, so thin elements (trade crosses, order lines,
    /// last/mark) do not jitter at subpixel positions. Counterintuitively, discrete movement
    /// looks smooth in crisp 2D (at 60+ Hz, a 1 px step is imperceptible). The own-pass callback
    /// uses the SAME formula when moving the camera on every present (see chartdx).
    pub fn quantize_edge_ms(&self, edge_ms: f64) -> f64 {
        let ppm = self.px_per_ms.max(MIN_PX_PER_MS) as f64;
        let rel = edge_ms - self.epoch_ms;
        (rel * ppm).round() / ppm + self.epoch_ms
    }

    /// Immediately returns to live (the Live button), anchored to now.
    pub fn resume_live(&mut self, now_ms: f64) {
        // The Live button is the one authority that outranks a frame outright: it asks for the
        // live edge, which is the opposite of a closed interval.
        self.clear_frame_request();
        self.follow = true;
        self.right_time_ms = self.live_edge_ms(now_ms);
        self.manual_persistent = false;
    }

    /// Explicitly and persistently disables live from the toolbar, with no automatic return.
    pub fn set_manual_persistent(&mut self) {
        self.follow = false;
        self.manual_persistent = true;
    }

    pub fn reset_default_window_on_next_prepare(&mut self) {
        self.x_default_scale = true;
        self.x_init_pending = true;
    }

    /// Distance from the live edge, in pixels, inside which a pan or zoom re-anchors to live: a
    /// fraction of the plot width with a floor of [`LIVE_REJOIN_MIN_PX`].
    ///
    /// Public because the input layer has to carry a drag clear of it before letting go of live, or
    /// the pull-back would catch the chart again on the next pixel.
    pub fn live_rejoin_px(area_w: f32) -> f32 {
        (area_w.max(1.0) * LIVE_REJOIN_FRAC).max(LIVE_REJOIN_MIN_PX)
    }

    pub fn snap_to_live_if_near(&mut self, now_ms: f64, area_w: f32) -> bool {
        if self.follow || self.manual_persistent {
            return false;
        }
        let tolerance_ms =
            Self::live_rejoin_px(area_w) as f64 / self.px_per_ms.max(MIN_PX_PER_MS) as f64;
        // ABSOLUTE distance, because a framed interval can put the anchor on either side of `now`. A
        // signed comparison reads every future anchor as "near", so a zoom on a view framed one
        // whole window ahead would snap it back to live.
        if (self.live_edge_ms(now_ms) - self.right_time_ms).abs() <= tolerance_ms {
            self.resume_live(now_ms);
            true
        } else {
            false
        }
    }

    /// Visible X window: (time at the left edge, window width in ms).
    /// Single source of X geometry for uniforms and visible-tick culling.
    pub fn visible_x(&self, area_w: f32) -> (f32, f32) {
        let window_ms = area_w / self.px_per_ms.max(MIN_PX_PER_MS);
        let right_rel =
            (self.right_time_ms - self.epoch_ms) as f32 + window_ms * self.right_margin_frac;
        (right_rel - window_ms, window_ms)
    }

    /// The absolute interval on the plot: what is drawn, or what a framing request that has not met
    /// a real width yet is going to show.
    ///
    /// Args:
    ///     area_w: Plot width in pixels, as last laid out.
    ///
    /// Returns:
    ///     Its two ends, Unix milliseconds; `None` before there is a plot to speak of.
    pub fn shown_range(&self, area_w: f32) -> Option<(f64, f64)> {
        let pending = (self.frame_request).filter(|request| request.applied_area_w != area_w);
        if let Some(request) = pending {
            return Some(framed(request.start_ms, request.end_ms, request.padding));
        }
        if !area_w.is_finite() || area_w < MIN_FRAME_AREA_W {
            return None;
        }
        let window_ms = f64::from(area_w) / f64::from(self.px_per_ms.max(MIN_PX_PER_MS));
        let right_ms = self.right_time_ms + window_ms * f64::from(self.right_margin_frac);
        Some((right_ms - window_ms, right_ms))
    }

    /// Whether the plot is so far from the epoch, for the scale it is at, that times relative to
    /// it no longer tell neighbouring pixels apart.
    ///
    /// Geometry is `f32` milliseconds from the epoch, whose step doubles with the distance: a month
    /// away it is a quarter of a second, many pixels of a chart that shows one minute.
    ///
    /// Args:
    ///     area_w: Plot width in pixels.
    pub fn epoch_too_far(&self, area_w: f32) -> bool {
        let Some((from_ms, to_ms)) = self.shown_range(area_w) else {
            return false;
        };
        let far = (from_ms - self.epoch_ms)
            .abs()
            .max((to_ms - self.epoch_ms).abs());
        let step_ms = far * f64::from(f32::EPSILON);
        let pixel_ms = (to_ms - from_ms) / f64::from(area_w.max(1.0));
        step_ms > pixel_ms * MAX_EPOCH_STEP_PX
    }

    /// Fit an absolute time interval into a persistent manual X window with symmetric padding.
    ///
    /// Args:
    ///     start_ms: Inclusive absolute Unix-millisecond interval start.
    ///     end_ms: Inclusive absolute Unix-millisecond interval end.
    ///     area_w: Current chart plot width in pixels.
    ///     padding_fraction: Fraction reserved on each side, clamped below one half.
    ///
    /// Returns:
    ///     `true` when the interval and geometry were valid and the view changed.
    pub fn show_time_range(
        &mut self,
        start_ms: f64,
        end_ms: f64,
        area_w: f32,
        padding_fraction: f32,
    ) -> bool {
        if !start_ms.is_finite()
            || !end_ms.is_finite()
            || end_ms < start_ms
            || !area_w.is_finite()
            || area_w <= 0.0
        {
            return false;
        }
        let (left_ms, right_ms) = framed(start_ms, end_ms, padding_fraction);
        let window_ms = right_ms - left_ms;
        let ppm = (area_w as f64 / window_ms) as f32;
        let right_time_ms = left_ms + window_ms * (1.0 - self.right_margin_frac as f64);
        let changed = self.follow
            || (self.px_per_ms - ppm).abs() > f32::EPSILON
            || (self.right_time_ms - right_time_ms).abs() > 0.5;
        self.px_per_ms = ppm.max(MIN_PX_PER_MS);
        self.right_time_ms = right_time_ms;
        self.x_default_scale = false;
        self.x_init_pending = false;
        self.set_manual_persistent();
        changed
    }

    /// Ask the view to frame an interval as soon as a real plot width is known.
    ///
    /// Use this outside a prepared frame instead of applying a range immediately. The caller
    /// there cannot know the plot width - the slot has not been presented yet, and the
    /// layout answers with one pixel rather than admitting it - so measuring at call time
    /// produces a scale for a plot that does not exist. Following is disabled IMMEDIATELY,
    /// before any width exists, so nothing re-anchors the view to the live edge in the frames
    /// between the request and the first present.
    ///
    /// Args:
    ///     start_ms: Inclusive absolute Unix-millisecond interval start.
    ///     end_ms: Inclusive absolute Unix-millisecond interval end.
    ///     padding_fraction: Fraction reserved on each side, clamped below one half.
    ///
    /// Returns:
    ///     `true` when the interval was valid and is now pending or applied.
    pub fn request_time_range(
        &mut self,
        start_ms: f64,
        end_ms: f64,
        padding_fraction: f32,
    ) -> bool {
        if !start_ms.is_finite() || !end_ms.is_finite() || end_ms < start_ms {
            return false;
        }
        self.frame_request = Some(FrameRequest {
            start_ms,
            end_ms,
            padding: padding_fraction,
            applied_area_w: f32::NAN,
        });
        self.set_manual_persistent();
        true
    }

    /// Apply a pending framing request, or re-apply a honoured one at a new width.
    ///
    /// Called once per prepared frame, where the width is finally real. Re-applying on a WIDTH
    /// CHANGE is the point: a framed view has left default-scale mode, so the ordinary
    /// [`Self::ensure_default_window`] refit no longer runs for it, and without this a resize
    /// would keep the pixels-per-millisecond and silently widen the visible span instead of
    /// redrawing the same interval.
    ///
    /// Args:
    ///     area_w: Current chart plot width in pixels.
    ///
    /// Returns:
    ///     `true` when the view changed and the frame needs redrawing.
    pub fn apply_frame_request(&mut self, area_w: f32) -> bool {
        let Some(request) = self.frame_request else {
            return false;
        };
        if !area_w.is_finite() || area_w < MIN_FRAME_AREA_W || area_w == request.applied_area_w {
            return false;
        }
        let changed =
            self.show_time_range(request.start_ms, request.end_ms, area_w, request.padding);
        // Recorded even when nothing moved, so an unchanged width stops re-entering this branch.
        if let Some(pending) = self.frame_request.as_mut() {
            pending.applied_area_w = area_w;
        }
        changed
    }

    /// Forget any framing request, because something with more authority moved the view.
    ///
    /// A user gesture always outranks a frame: re-applying the interval on the next resize after
    /// the user has panned away from it would drag them back to a picture they deliberately left.
    fn clear_frame_request(&mut self) {
        self.frame_request = None;
    }

    // ── Y scale (toolbar buttons) ─────────────────────────────────────────────

    /// The "Auto" button: dynamically fits the visible range.
    ///
    /// Like every scale pick it drops the right-button zoom, as Moonbot's scale buttons reset
    /// `yZoom` — even a click on the scale already chosen.
    pub fn set_auto(&mut self) {
        self.auto_price = true;
        self.manual_price = false;
        self.price_zoom = 1.0;
    }

    /// The right-button zoom multiplier currently applied on top of the picked scale.
    ///
    /// The input layer snapshots it on the button press, together with the window, so a drag can
    /// tell the picked scale's own window from the zoom already applied to it.
    pub fn price_zoom(&self) -> f32 {
        self.price_zoom
    }

    /// Moonbot's Ctrl+Right, "Center chart": leave the manual Y view, put the last price at the
    /// centre, and return to the live edge — including out of an explicit Pause.
    ///
    /// Neither scale is touched, and neither is the right-button zoom: Moonbot's handler resets
    /// only the vertical offset (`yOffset`) and keeps `yZoom` (#1071). Dropping `manual_price`
    /// lets the chosen Auto/percent (`auto_price`, `scale_percent`) fit again, multiplied by
    /// `price_zoom`; the X zoom is `resume_live`'s to keep. The centre itself is not written here —
    /// the view does not hold the last price; the next `update_y` does, and the pending snap makes
    /// it jump there rather than ease.
    ///
    /// Args:
    ///     now_ms: Current Unix time in milliseconds, the live anchor to return to.
    pub fn center_on_price(&mut self, now_ms: f64) {
        self.manual_price = false;
        self.center_snap_pending = true;
        self.resume_live(now_ms);
    }

    /// Current visible Y window `(center, range)` for comparison mode (anchor lock).
    pub fn y_window(&self) -> (f32, f32) {
        (self.render_center, self.render_range)
    }

    /// Applies a Y window for comparison mode: set center+range and freeze auto-fit (`manual_price`).
    /// Idempotent: returns `false` if the values already match, preventing a broadcast loop.
    ///
    /// The floor and the equality epsilon are RELATIVE to the window being applied. Absolute ones
    /// belonged to a single order of magnitude: on a 1.2e-8 instrument `1e-6` both widened the
    /// requested window by ~800× and made two genuinely different windows compare equal, so a
    /// micro-priced follower silently stopped tracking its anchor.
    ///
    /// The anchor lock also re-references the scale: the window handed over belongs to the ANCHOR,
    /// so the percentage must be read against the anchor's price, not against whatever this chart
    /// was showing before the lock.
    pub fn set_y_window(&mut self, center: f32, range: f32) -> bool {
        let range = range.max(Self::min_range(center));
        let eps = Self::min_range(center);
        let same = self.manual_price
            && (self.center_price - center).abs() < eps
            && (self.price_range - range).abs() < eps;
        if same {
            return false;
        }
        self.auto_price = false;
        self.manual_price = true;
        // The lock outranks a centre request the same way a gesture does: the anchor's window is
        // what this pane shows, and the anchor recentres for both of them. Left pending, the snap
        // would fire on the frame the lock is released, when nothing asked for a jump.
        self.center_snap_pending = false;
        self.center_price = center;
        self.price_range = range;
        self.render_center = center;
        self.render_range = range;
        if center.is_finite() && center > 0.0 {
            self.scale_anchor = center;
        }
        true
    }

    /// The price a scale percentage is measured against, or `None` while the view has no price at
    /// all (a chart opened before its first tick).
    ///
    /// [`Self::scale_anchor`] holds it: the rendered centre, frozen for as long as the user holds a
    /// manual Y view. `center_price` is the fallback for the frames before the first `update_y`.
    /// NO fallback to `price_range` — a range is not a price, and dividing the window by itself
    /// would report a confident "100%" for a chart that knows nothing.
    ///
    /// Accepts any positive finite price: instruments trade down to 1e-8, and a threshold that
    /// looks generous for a major coin silently blanks the badge for a micro-priced one.
    pub fn scale_ref_price(&self) -> Option<f32> {
        [self.scale_anchor, self.center_price]
            .into_iter()
            .find(|p| p.is_finite() && *p > 0.0)
    }

    /// The visible Y window as a percentage of [`Self::scale_ref_price`], or `None` when there is
    /// no price to measure against or the result is not a number a badge can show.
    ///
    /// This is what the on-chart scale badge reports, and the only place the figure is computed.
    pub fn visible_scale_percent(&self) -> Option<f32> {
        let reference = self.scale_ref_price()?;
        let pct = self.render_range / reference * 100.0;
        // Bounded on purpose: `as i32` saturates, so an absurd ratio would paint "2147483647%"
        // instead of admitting it has nothing sensible to say.
        (self.render_range > 0.0 && pct.is_finite() && pct < 100_000.0).then_some(pct)
    }

    /// The smallest window allowed for a chart priced at `price` — see [`MIN_RANGE_FRAC`].
    fn min_range(price: f32) -> f32 {
        (price.abs() * MIN_RANGE_FRAC).max(f32::MIN_POSITIVE)
    }

    /// Fixed percentage: visible range = price*percent (like the moonweb ZoomBar).
    ///
    /// A scale pick drops the right-button zoom, as [`Self::set_auto`] does.
    pub fn set_scale_percent(&mut self, percent: f32) {
        self.auto_price = false;
        self.manual_price = false;
        self.price_zoom = 1.0;
        self.scale_percent = percent;
        // Same reference the badge divides by, so the chosen step and the reported figure agree.
        let base = self.scale_ref_price().unwrap_or(self.price_range);
        self.price_range = (base * percent).max(Self::min_range(base));
        self.render_range = self.price_range;
        self.render_center = self.center_price;
    }

    // ── Mouse pan/zoom ───────────────────────────────────────────────────────────
    // An X pan detaches the view from live; the pull-back is checked on every step that moves toward
    // now. Whether a DRAG may start detaching at all is decided by the input layer.

    /// Pans X by dx pixels (LMB drag/Shift-wheel).
    ///
    /// Panning LEFT stops at the live edge: the anchor never passes `now`, and a view that a framed
    /// interval already put ahead may come back but not go further. A step toward now that lands
    /// inside [`Self::live_rejoin_px`] re-anchors to live right there, so the pull-back is felt during
    /// the drag rather than after the button comes up. A step AWAY from now never rejoins — that is
    /// the hysteresis that lets a drag leave the radius it starts in.
    pub fn pan_x_px(&mut self, dx: f32, now_ms: f64, area_w: f32) {
        self.note_interaction(now_ms);
        self.clear_frame_request();
        let before = self.right_time_ms;
        let dt_ms = dx as f64 / self.px_per_ms.max(MIN_PX_PER_MS) as f64;
        self.right_time_ms = (before - dt_ms).min(before.max(self.live_edge_ms(now_ms)));
        self.follow = false;
        if dx < 0.0 {
            let _ = self.snap_to_live_if_near(now_ms, area_w);
        }
    }

    /// Pans Y by dy pixels (LMB drag).
    ///
    /// A user gesture outranks a pending centre request, as it outranks a frame request: a Center
    /// chart pressed mid-drag is overridden by the very next drag delta, and the snap must go with
    /// it rather than fire later on whatever next leaves the manual view.
    pub fn pan_y_px(&mut self, dy: f32, now_ms: f64) {
        self.note_interaction(now_ms);
        self.center_price += dy / self.px_per_price.max(1e-6);
        self.manual_price = true;
        self.center_snap_pending = false;
        self.render_center = self.center_price;
    }

    /// Zooms X.
    ///
    /// [`XZoom::Plain`] on a chart that is already live changes `px_per_ms` only and
    /// leaves the right edge at `now`. Every other gesture keeps the time under the
    /// cursor fixed, then re-decides follow spatially: zooming at the live edge stays
    /// live, zooming into history lets go, the same [`Self::snap_to_live_if_near`] rule
    /// a pan already uses. An explicit Pause is left alone because follow is already off
    /// and `manual_persistent` refuses the rejoin.
    ///
    /// Args:
    ///     factor: Multiplicative zoom step. Non-finite, zero, and negative values are ignored.
    ///     area_w: Plot width in logical pixels.
    ///     cursor_x: Cursor coordinate within the plot. Hotkeys pass the plot centre.
    ///     now_ms: Current Unix time in milliseconds.
    ///     zoom: Which gesture this step is. Selects the window floor and, for
    ///         [`XZoom::Plain`], the live-edge pin.
    ///
    /// Returns:
    ///     Nothing; the X scale and anchor are updated in place.
    pub fn zoom_x_at(&mut self, factor: f32, area_w: f32, cursor_x: f32, now_ms: f64, zoom: XZoom) {
        // A local invariant rather than a promise extracted from every caller: the clamp below
        // returns a NaN unchanged, `next` is computed from the RAW `px_per_ms` rather than the
        // floored `old_px`, and `x_default_scale`'s comparison never matches a NaN again — so one
        // bad factor pins this pane's scale to NaN for the rest of the session with no way back.
        // Zero and negative are refused on the same line: both invert or collapse the window.
        if !(factor.is_finite() && factor > 0.0) {
            return;
        }
        self.note_interaction(now_ms);
        self.clear_frame_request();
        let was_follow = self.follow;
        let right_before = self.right_time_ms;
        let old_px = self.px_per_ms.max(MIN_PX_PER_MS);
        let cursor_x = cursor_x.clamp(0.0, area_w.max(1.0));
        let (old_left, _) = self.visible_x(area_w);
        let cursor_time = self.epoch_ms + old_left as f64 + cursor_x as f64 / old_px as f64;
        let next = self.px_per_ms * factor;
        let lo = if area_w >= 1.0 {
            area_w / MAX_WINDOW_MS
        } else {
            0.0005
        };
        // Plain and Ctrl input may zoom out from super zoom, but must never widen on a zoom-in step.
        let floor = if zoom == XZoom::Super {
            SUPER_MIN_WINDOW_MS
        } else {
            MIN_WINDOW_MS
        };
        let current_window = area_w.max(1.0) / old_px;
        let effective_floor = floor.min(current_window).max(SUPER_MIN_WINDOW_MS);
        let hi = (area_w.max(1.0) / effective_floor).max(lo);
        self.px_per_ms = next.clamp(lo, hi);
        self.x_default_scale = (self.px_per_ms - self.phase_default_px_per_ms).abs() <= 1e-9;
        // Unmodified wheel while already live: scale only. #670 dropped this for every
        // zoom, so one plain notch at mid-plot left the chart paused. Ctrl, Ctrl+Shift,
        // the super-zoom hotkeys, and a chart already in history keep the cursor anchor.
        if was_follow && zoom == XZoom::Plain {
            // A frozen clock keeps the anchor where the Pause pinned it: the wheel scales only.
            if !self.clock_frozen {
                self.right_time_ms = self.live_edge_ms(now_ms);
            }
            self.follow = true;
            return;
        }
        // Drop follow so the spatial rejoin below can decide; an explicit Pause still refuses it.
        self.follow = false;
        let new_window = area_w / self.px_per_ms.max(MIN_PX_PER_MS);
        let left = cursor_time - self.epoch_ms - cursor_x as f64 / self.px_per_ms as f64;
        // Zoom's OWN rule: it must not SCROLL the chart. Anywhere left of the right margin the cursor
        // holds its time while the window grows around it, which walks the anchor forward — measured,
        // one 0.5x notch with the cursor at the left edge landed 0.42 windows into the future. So a
        // zoom may KEEP a framed view already ahead, and may never push one further ahead than it
        // already was — nor walk a view in history past the live edge.
        self.right_time_ms =
            (self.epoch_ms + left + new_window as f64 * (1.0 - self.right_margin_frac as f64))
                .min(right_before.max(self.live_edge_ms(now_ms)));
        // And the general rule on top: the ceiling shrinks with the window, so zooming IN can leave
        // an anchor that was legal at the old scale above it.
        self.clamp_future_anchor(now_ms, area_w);
        self.snap_to_live_if_near(now_ms, area_w);
    }

    /// Zooms Y by RMB drag from the press-time snapshot. Up=zoom out, down=zoom in.
    ///
    /// The gesture moves [`Self::price_zoom`], the multiplier on the picked scale; the window shown
    /// is the picked scale's own window times that multiplier. The own window is recovered from
    /// the snapshot (`start_range` was drawn at `start_zoom`), so a second drag continues from the
    /// first. One gesture changes the multiplier by at most 4x either way, the limit the drag has
    /// always had; there is deliberately no total bound, so drags keep compounding.
    ///
    /// Args:
    ///     start_center: Rendered centre at the press.
    ///     start_range: Rendered window at the press.
    ///     start_zoom: [`Self::price_zoom`] at the press.
    ///     cum_dy: Vertical travel since the press, in pixels.
    ///     now_ms: Current Unix time in milliseconds.
    pub fn rmb_zoom(
        &mut self,
        start_center: f32,
        start_range: f32,
        start_zoom: f32,
        cum_dy: f32,
        now_ms: f64,
    ) {
        self.note_interaction(now_ms);
        let factor = 2f32.powf(-cum_dy / YSCALE_PX_PER_2X);
        // A non-finite or non-positive snapshot cannot divide the window back out; treat the press
        // as unzoomed rather than poisoning the multiplier for the rest of the session.
        let start_zoom = if start_zoom.is_finite() && start_zoom > 0.0 {
            start_zoom
        } else {
            1.0
        };
        let r = (start_range * factor.clamp(0.25, 4.0)).max(Self::min_range(start_center));
        // The multiplier is read back from the window actually drawn, floor included: stored
        // apart from it, a zoom pushed past the floor would keep shrinking unseen, and Center chart
        // would then fit below the floor and fall back to an unrelated default window.
        let zoom = r / (start_range / start_zoom);
        if zoom.is_finite() && zoom > 0.0 {
            self.price_zoom = zoom;
        }
        self.center_price = start_center;
        self.price_range = r;
        self.manual_price = true;
        // Same rule as `pan_y_px`: the gesture cancels a pending centre request.
        self.center_snap_pending = false;
        self.render_center = self.center_price;
        self.render_range = self.price_range;
        let _ = now_ms;
    }

    // ── Per-frame price-scale update ──────────────────────────────────────────────

    /// Fits the price center/range. X-follow affects only target selection: live mode centers
    /// on the last price, while manual X centers on the visible range. Manual Y-pan/RMB-zoom
    /// (`manual_price`) freezes Y until a scale is selected or Center chart is pressed. A scale
    /// pick resets the RMB zoom (`price_zoom`); Center chart keeps it, so the fit resumes
    /// multiplied by it.
    /// Automatic history fits retain the rendered scale between hysteresis crossings, unless
    /// retaining it would clip a visible extreme.
    pub fn update_y(
        &mut self,
        now_ms: f64,
        area_h: f32,
        visible: Option<(f32, f32)>,
        last_price: Option<f32>,
    ) {
        let live = self.is_live(now_ms);
        let dt_ms = self.take_frame_dt_ms(now_ms);
        if !self.manual_price {
            self.ease_toward_fit(live, dt_ms, visible, last_price);
        }
        self.repair_degenerate_range();
        self.snap_rendered_window(live, area_h, visible);
        // Guarded by the same relative floor as the range itself: an absolute 1e-9 here would
        // misstate pixels-per-price by half on a window narrower than that, which is an ordinary
        // window for a micro-priced instrument.
        self.px_per_price =
            (area_h / self.render_range.max(Self::min_range(self.center_price))).max(1e-6);
        // Re-anchor the scale reference while the view follows the data — and NOT while the user
        // holds a manual Y view, which is what makes a vertical drag leave the reported scale
        // alone. Taken after the snap, so the reference is as piecewise-constant as the range it
        // divides and the figure cannot dither on ordinary ticks.
        if !self.manual_price && self.render_center.is_finite() && self.render_center > 0.0 {
            self.scale_anchor = self.render_center;
        }
    }

    /// Returns the real interval since the previous `update_y` and stamps `now_ms` as the new one.
    ///
    /// Smooth Y using REAL dt rather than per frame: prepare now ticks at a variable rate
    /// (the own-pass moves the camera on vblank, while data updates less often), so a constant
    /// per-frame fraction would produce different auto-zoom/centering speeds across machines.
    /// Convert per-frame coefficients to the actual interval: f = 1 - (1-base)^(dt/16.67ms).
    fn take_frame_dt_ms(&mut self, now_ms: f64) -> f64 {
        let dt_ms = if self.last_update_ms > 0.0 {
            (now_ms - self.last_update_ms).clamp(1.0, 250.0)
        } else {
            1000.0 / 60.0
        };
        self.last_update_ms = now_ms;
        dt_ms
    }

    /// Moves the eased center/range toward this frame's fit; skipped while Y is manual.
    ///
    /// The range is eased first, because the center's drift test divides by the updated range.
    fn ease_toward_fit(
        &mut self,
        live: bool,
        dt_ms: f64,
        visible: Option<(f32, f32)>,
        last_price: Option<f32>,
    ) {
        let frame_ref = 1000.0 / 60.0;
        let auto_lerp = (1.0 - (1.0 - AUTO_LERP as f64).powf(dt_ms / frame_ref)) as f32;
        let tick_lerp = (1.0 - (1.0 - TICK_LERP as f64).powf(dt_ms / frame_ref)) as f32;
        let visible_mid = visible.map(|(lo, hi)| (lo + hi) * 0.5);
        // No fallback to the last price while X is manual. `None` here means the window holds
        // nothing to fit ([`fit_band`] decides that), and the last price is then by definition
        // not in the window: centring on it would drag the Y view after a price the user cannot
        // see. Live is the opposite case — there the last price is what the window is about.
        let target_center = if live {
            last_price.or(visible_mid)
        } else {
            visible_mid
        };
        let target_range = self.fit_target_range(live, visible, target_center);
        if let Some(r) = target_range {
            self.ease_range(live, r, auto_lerp);
        }
        if let Some(c) = target_center {
            self.ease_center(live, c, tick_lerp);
        }
    }

    /// The price range this frame's scale mode fits around `target_center`, zoom included.
    ///
    /// `None` when there is nothing to fit, which leaves the current range alone.
    fn fit_target_range(
        &self,
        live: bool,
        visible: Option<(f32, f32)>,
        target_center: Option<f32>,
    ) -> Option<f32> {
        match (self.auto_price, visible, target_center) {
            (true, Some((lo, hi)), Some(c)) if live => {
                // In live mode, keep the last price centered and expand the range symmetrically
                // so neither tick tails nor order lines are clipped. ×1.20 leaves about 10%
                // padding at each edge, keeping lines away from the top and bottom.
                let half = (c - lo)
                    .max(hi - c)
                    .max(c.abs() * 0.0005 + Self::min_range(c));
                Some(half * 2.0 * 1.20)
            }
            (true, Some((lo, hi)), Some(c)) => {
                Some((hi - lo).abs().max(c.abs() * 0.0005 + Self::min_range(c)) * 1.20)
            }
            // Nothing to fit. Only a LIVE chart takes the seed range: it is a chart that has not
            // received data yet, and a thousandth of the price is a starting window. Off the live
            // edge the same seed is a collapse — the branch below assigns it with neither lerp
            // nor hysteresis — so the scale the user is reading is kept instead.
            (true, None, Some(c)) if live => Some((c.abs() * 0.001).max(Self::min_range(c))),
            // Fixed percent: sized off the SAME reference `set_scale_percent` and the badge
            // use, or the click's range would be overwritten on the very next frame by a
            // differently-based one.
            (false, _, Some(c)) => {
                let base = self.scale_ref_price().unwrap_or_else(|| c.abs());
                Some((base * self.scale_percent).max(Self::min_range(base)))
            }
            _ => None,
        }
        // The right-button zoom multiplies whatever the picked scale fits, Auto included —
        // Moonbot applies `yZoom` after every scale branch. The floor is applied again after
        // it, as each branch applies it to its own fit.
        .zip(target_center)
        .map(|(r, c)| (r * self.price_zoom).max(Self::min_range(c)))
    }

    /// Eases the price range toward the fitted range `r`.
    fn ease_range(&mut self, live: bool, r: f32, auto_lerp: f32) {
        if live && self.auto_price && self.center_price != 0.0 && self.price_range > 0.0 {
            // Asymmetry (Item 5): EXPAND the range immediately; otherwise visible ticks/order
            // lines are clipped for dozens of frames while the slow lerp catches up (symptom:
            // only the buy line and order book are visible, with ticks off-screen). SHRINK
            // smoothly to avoid jitter during brief price spikes.
            if r > self.price_range {
                self.price_range = r;
            } else {
                self.price_range += (r - self.price_range) * auto_lerp;
            }
        } else {
            self.price_range = r;
        }
    }

    /// Moves the price center toward the fitted center `c`, honouring a pending center snap.
    fn ease_center(&mut self, live: bool, c: f32, tick_lerp: f32) {
        // The snap is consumed only once a price exists to snap to: a pane still waiting for
        // its first tick keeps the request for the frame that can honour it.
        let snap = std::mem::take(&mut self.center_snap_pending);
        if self.center_price == 0.0 || !live || snap {
            self.center_price = c;
            if snap {
                // Bypass the whole-pixel centre hysteresis as well: a drag shorter than
                // `CENTER_SNAP_PX` would otherwise leave the rendered centre where it was.
                self.render_center = c;
            }
        } else if self.price_range > Self::min_range(self.center_price) {
            let drift = (c - self.center_price).abs() / self.price_range;
            if drift > CENTER_BUFFER {
                self.center_price += (c - self.center_price) * tick_lerp;
            }
        }
    }

    /// Replaces a range below the floor (or a NaN) with a default sized off the price.
    ///
    /// A degenerate range gets a default that is a FRACTION OF THE PRICE. The old `+ 1.0`
    /// was a whole price unit — on a 1.2e-8 instrument, eight orders of magnitude of chart —
    /// and it became reachable once the floors above stopped being absolute. A window exactly
    /// AT the floor is legitimate — a right-button zoom all the way in lands there — so only a
    /// window below it, or a NaN, counts as degenerate.
    fn repair_degenerate_range(&mut self) {
        if !(self.price_range >= Self::min_range(self.center_price)) {
            self.price_range = if self.center_price.abs() > 0.0 {
                self.center_price.abs() * 0.10
            } else {
                1.0
            };
        }
    }

    /// Copies the eased center/range into the rendered window, with hysteresis where it applies.
    ///
    /// Snap Y. Live and automatic history render_* are piecewise constant: keep the range
    /// until the target moves beyond RANGE_HYST, and keep the center until it moves by more than
    /// CENTER_SNAP_PX px. In manual mode, follow input exactly for responsive dragging;
    /// the render cache is rebuilt transiently during interaction.
    fn snap_rendered_window(&mut self, live: bool, area_h: f32, visible: Option<(f32, f32)>) {
        if !self.manual_price && (live || self.auto_price) {
            let target = self.price_range.max(Self::min_range(self.center_price));
            if !self.auto_price
                || !(self.render_range > Self::min_range(self.center_price))
                || target > self.render_range * RANGE_HYST
                || target < self.render_range / RANGE_HYST
            {
                self.render_range = target;
            }
            let ppp =
                (area_h / self.render_range.max(Self::min_range(self.center_price))).max(1e-6);
            if (self.center_price - self.render_center).abs() * ppp > CENTER_SNAP_PX {
                self.render_center = self.center_price;
            }
            if let Some((lo, hi)) = visible.filter(|_| !live) {
                // Range and centre hysteresis can together leave an edge outside the retained
                // band. Refit immediately with the existing padding; never delay data visibility.
                let half = self.render_range * 0.5;
                if lo < self.render_center - half || hi > self.render_center + half {
                    self.render_center = self.center_price;
                    self.render_range = target;
                }
            }
            if !live {
                // History has no eased target to carry between frames. Keep gesture origins on
                // the displayed window so entering manual Y cannot jump to an unrendered fit.
                self.center_price = self.render_center;
                self.price_range = self.render_range;
            }
        } else {
            self.render_range = self.price_range.max(Self::min_range(self.center_price));
            self.render_center = self.center_price;
        }
    }
}

#[cfg(test)]
mod tests;
