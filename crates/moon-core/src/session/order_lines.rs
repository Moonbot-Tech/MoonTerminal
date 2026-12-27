//! Per-core retained store of chart order lines. moonproto keeps terminal orders only until
//! deferred cleanup, so we retain cancelled and filled orders ourselves for the session, up to
//! a per-market keep with a per-core backstop, and render them semi-transparently.
//!
//! Each line is a staircase of `(t_ms, price)` steps: from `t_ms`, the price remains at `price`
//! until the next step. Repricing appends a step (knot). The line begins at order creation and
//! ends when the order closes, or at the live right edge — except the ENTRY line, which ends at
//! the fill once the wire dates one (`RetainedOrder::entry_fill_ms`), because the entry leg stops
//! existing there while the order itself lives on. The chart uses this as the canonical source of
//! starts, knots, and ends for markers and segments.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::automation::order_trace::OrderFinal;
use crate::feed::{OrderRow, OrderTarget, OrderTrace};
use crate::util::now_unix_ms;

/// Number of traced line kinds, each with its own start, knots, and end.
///
/// Liquidation is stored separately as `RetainedOrder::liq`, a continuous line without markers.
pub const TRACED_KINDS: usize = 7;

/// Line-kind indices in `RetainedOrder::lines`, matching the style order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LineKind {
    Buy = 0,
    Sell = 1,
    Stop = 2,
    Trailing = 3,
    TakeProfit = 4,
    VStop = 5,
    PendingCond = 6,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderCloseReason {
    Cancel,
    Filled,
    BackstopMissing,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrderLineState {
    pub uid: u64,
    pub closed_reason: Option<OrderCloseReason>,
    pub closed_store_ms: Option<f64>,
    pub closed_rev: Option<u64>,
    pub active: bool,
    pub fill_pct: f32,
}

/// Per-core capacity of the closed-order ring, equal to the `max_closed_orders` slider maximum.
///
/// New entries are pushed to the back and the oldest fall from the front. This is the backstop
/// across every market. Each market also keeps at most [`closed_keep_for`] closed orders, so one
/// market cannot spend the whole ring and hide another market's newest lines. Open orders are not
/// capped and remain while active.
const CLOSED_RING_CAP: usize = 5000;

/// Process-wide per-market closed-order keep. Stores copy it at construction and again on the
/// next close, so a saved-config change reaches cores that already exist.
static CLOSED_KEEP_PER_MARKET: AtomicUsize = AtomicUsize::new(CLOSED_RING_CAP);

/// Publish the per-market closed-order keep.
///
/// `n` is clamped to `1..=CLOSED_RING_CAP`. Existing stores adopt the value on their next
/// `OrderLineStore::remember_closed`; nothing is pruned at the call itself, so a settings draft
/// that never reaches a successful save must not call this.
///
/// Args:
///     n: Requested keep. Values outside `1..=CLOSED_RING_CAP` are clamped.
pub fn set_closed_keep_per_market(n: usize) {
    CLOSED_KEEP_PER_MARKET.store(n.clamp(1, CLOSED_RING_CAP), Ordering::Relaxed);
}

/// Per-market retain count for a chart's `max_closed_orders` setting.
///
/// Drawing already caps each market, so retention is twice that cap: the lines the chart can
/// show stay in the store, with headroom for a close that arrives before the next draw. The
/// result is clamped to `1000..=CLOSED_RING_CAP`.
///
/// Args:
///     max_closed_orders: Newest closed orders the chart draws for one market.
///
/// Returns:
///     How many closed orders that market may retain.
pub fn closed_keep_for(max_closed_orders: u32) -> usize {
    (max_closed_orders as usize)
        .saturating_mul(2)
        .clamp(1000, CLOSED_RING_CAP)
}

/// Applies saved theme limits together so switching themes never drops drawable history.
pub fn apply_orders_config(orders: &crate::config::orders::OrdersStyleSet) {
    set_closed_keep_per_market(closed_keep_for(
        orders
            .light
            .max_closed_orders
            .max(orders.dark.max_closed_orders),
    ));
}

/// Grace period in milliseconds before an order missing from a snapshot is marked closed.
///
/// An order snapshot can briefly be empty or partial during reconnects or subscription churn.
/// Without this grace period, lines would flicker between active and closed states. An order is
/// closed only after it has remained unseen for longer than this interval.
const CLOSE_GRACE_MS: f64 = 2500.0;

/// Relative price-change threshold that prevents float jitter from creating false knots.
fn price_eps(p: f32) -> f32 {
    p.abs() * 1e-5
}

fn size_eps(size: f32) -> f32 {
    size.abs() * 1e-5 + 1e-9
}

/// Constrains a wire-supplied line start to the order's own lifetime, or reports it as absent.
///
/// A line cannot begin before the order that owns it, nor past the HORIZON the caller passes as
/// `now_ms`. For a live row that is the local wall clock: the core clock may lead the local one,
/// and a start past the live right edge degenerates a segment that runs on to that edge. For a
/// terminal (`job_is_done`) row the caller passes an unbounded horizon (`f64::INFINITY`), because
/// such a row's lines end on the wire close and the row may leave the snapshot before the local
/// clock catches up. Its starts are therefore the raw wire times and, while a leading core clock
/// is not yet reached, may sit right of the live edge — exactly where its entry fill mark sits.
/// `0.0` means the wire
/// carries no usable time, which [`LineTrace::update`] turns back into "start here and now" — the
/// behaviour every line had before these times were read.
///
/// The two bounds can invert only if the local clock steps BACK behind the order's own creation,
/// and the lower one wins there: a line drawn before the order it belongs to would be a plain lie,
/// while one drawn past a rewound right edge is a cosmetic artifact of the clock jump.
///
/// This fold is now the RESIDUAL guard behind `CoreClockSkew`: that estimator corrects a core's
/// wire times before they ever reach here, so this only still fires for a sub-threshold or
/// implausible skew, the pre-estimate window before two samples have agreed, or a core whose clock
/// never settles into an adoptable bucket.
///
/// Args:
///     wire_ms: Leg time from the core in Unix milliseconds; zero, negative, NaN, or infinite
///         means absent.
///     create_ms: Order creation, already clamped, as the earliest admissible start.
///     now_ms: The horizon, the latest admissible start: the local wall clock for a live row,
///         `f64::INFINITY` for a terminal row.
///
/// Returns:
///     The clamped start, or `0.0` when `wire_ms` carries nothing usable.
fn wire_line_start(wire_ms: f64, create_ms: f64, now_ms: f64) -> f64 {
    let Some(wire_ms) = wire_timestamp(wire_ms) else {
        return 0.0;
    };
    // Written as max-then-min rather than `clamp`, which panics when the local clock steps back
    // far enough to put `now_ms` before `create_ms`.
    let start = wire_ms.max(create_ms);
    if start > now_ms {
        now_ms.max(create_ms)
    } else {
        start
    }
}

/// Whether [`wire_line_start`] hands back a stand-in for this wire time rather than the time itself.
///
/// That is the case while the wire time — or the floor under it — still reads AHEAD of the local
/// clock: the start is then folded to `now_ms`, a moment the core never named. A real core leads
/// the local clock by some amount every time (a few hundred milliseconds measured on a live
/// Binance core, 2026-12-11; minutes on a core whose clock was never synchronized), so every live
/// fill passes through this fold first. A line whose first step was written from such a stand-in
/// must move onto the wire time once the local clock reaches it — the entry fill mark does, and a
/// line that stays behind no longer starts where the mark sits (#1661).
///
/// Args:
///     wire_ms: Leg time from the core in Unix milliseconds, as handed to [`wire_line_start`].
///     floor_ms: The floor handed to [`wire_line_start`] beside it.
///     floor_folded: Whether the floor itself is a fold. Every start bounded below by a folded floor
///         is at or after `now_ms`, so it is a stand-in too.
///     now_ms: The horizon handed to [`wire_line_start`] beside it: the local wall clock for a
///         live row, `f64::INFINITY` (nothing ever folds) for a terminal row.
///
/// Returns:
///     `true` when the start [`wire_line_start`] derives is a stand-in; `false` when it is the wire's
///     own time or the wire carries no time at all.
fn wire_start_folded(wire_ms: f64, floor_ms: f64, floor_folded: bool, now_ms: f64) -> bool {
    wire_timestamp(wire_ms).is_some_and(|wire| floor_folded || wire.max(floor_ms) > now_ms)
}

/// Logs one move of a line's first step outside a skew correction, to the `channels.orders`
/// diagnostic.
///
/// The move this was written for is a folded start settling onto its wire time: then `to - from`
/// is how far the core's clock led the local one when the line was first drawn, which is how a
/// reporter's lead gets measured instead of guessed (#1661). Every other move of a wire start lands
/// here too — the exit leg's creation replacing the order's own as the Sell line's start, a wire
/// time the core restamps by a few milliseconds, the bound by the second step — so `moved_ms` is
/// the lead only on a line whose `from` sits at the moment the order was first seen. Gated on the
/// order's own market with an empty core, for the reason `CoreClockSkew::diag_adoption` gives: the
/// store does not know which core it belongs to, so only a `CORE/MARKET` selector misses it.
///
/// Args:
///     market: The order's market.
///     uid: The order.
///     kind: The line, as a `LineKind` index.
///     from: The first step's time before this batch, in Unix milliseconds.
///     to: The first step's time after it.
fn diag_line_start_settled(market: &str, uid: u64, kind: usize, from: f64, to: f64) {
    if !crate::order_diag::enabled() || !crate::order_diag::follows("", market) {
        return;
    }
    /// Names of the `LineKind` indices, in their order.
    const KINDS: [&str; TRACED_KINDS] = [
        "buy",
        "sell",
        "stop",
        "trailing",
        "take_profit",
        "vstop",
        "pending_cond",
    ];
    let kind = KINDS.get(kind).copied().unwrap_or("?");
    crate::order_diag::line(&format!(
        "line_start market={market} uid={uid} kind={kind} from={from} to={to} moved_ms={}",
        to - from
    ));
}

/// Interprets an absent or invalid leg timestamp as missing.
fn wire_timestamp(wire_ms: f64) -> Option<f64> {
    (wire_ms.is_finite() && wire_ms > 1.0).then_some(wire_ms)
}

/// The wire-dated moment a terminal order ended, or `None` when the wire dates it nowhere.
///
/// A leg the core never placed still travels with times. A new worker initialises both legs with
/// a placeholder one day before it started (`TOrder.Init` sets `Now-1`), and since that date lies
/// after 1970 the core sends it as a real time rather than as zero. The core publishes an order
/// only once its entry leg carries a real creation time, so a placeholder predates that creation,
/// which is what tells it apart: no leg time below `floor_ms` is taken.
///
/// The exit leg's close ends the order once that leg existed. An order whose exit leg was never
/// placed — an entry cancelled with no fill — ends where its ENTRY leg closed, the way the core's
/// own chart ends each leg on that leg's own close. Reading the exit leg for it drew the line from
/// its creation back to the placeholder: a stick exactly one day long.
///
/// Args:
///     r: The terminal row.
///     floor_ms: The order's wire creation as [`wire_line_start`] derives it; `0.0` when the wire
///         gives none, which accepts any dated leg.
///
/// Returns:
///     The close in Unix milliseconds, or `None` to fall back to receipt time.
fn wire_order_close(r: &OrderRow, floor_ms: f64) -> Option<f64> {
    let dated = |ms: f64| wire_timestamp(ms).filter(|ms| *ms >= floor_ms);
    if dated(r.sell_create_time_ms).is_some() {
        dated(r.exit_close_time_ms)
    } else {
        dated(r.entry_fill_time_ms)
    }
}

/// One order line represented as a staircase of price steps.
#[derive(Clone, Default)]
pub struct LineTrace {
    /// Steps `(t_ms, price)`, where `price` applies from `t_ms` until the next step.
    pub steps: Vec<(f64, f32)>,
    /// Exact server trace for a buy or sell line.
    ///
    /// This is a separate history of line movement; the primary working order line is still drawn
    /// straight at its current price. `steps` remains the fallback for old or incomplete snapshots.
    pub server_points: Vec<(f64, f32)>,
    /// Live temporary server-trace point, drawn dotted from the last point.
    pub tmp_point: Option<(f64, f32)>,
    /// Stop line delivered with the server trace, as in Moonbot `SetStopPrice`.
    pub server_stop_price: Option<f32>,
    pub server_stop_time_ms: Option<f64>,
    /// Time when the line was disabled because its price became unavailable while the order lived.
    pub off_ms: Option<f64>,
}

impl LineTrace {
    /// Updates the staircase with a new price.
    ///
    /// `start_ms` is the first step time: order creation for the entry line and fill time for stop
    /// lines. `rebase` moves an existing first step onto `start_ms`; the store asks for it whenever
    /// `start_ms` is a real wire time or the skew correction changed. Returns `true` when a step is
    /// added, the first step moves, the line is disabled, or a disabled line is re-enabled,
    /// including at the same price, so the store can bump its revision.
    fn update(&mut self, price: Option<f32>, start_ms: f64, now_ms: f64, rebase: bool) -> bool {
        // The first step is where the line's start lives, and it is REWRITTEN from the freshly
        // derived `start_ms` rather than shifted by a delta: the value sitting there may be a
        // `wire_line_start` fold — a stand-in for a time the core had not credibly supplied — and
        // moving a stand-in by any delta lands it somewhere meaningless. Two events ask for it: a
        // skew correction that lands after the line was first drawn, and a folded start that the
        // local clock has since caught up with (#1661).
        //
        // Never past the second step: a reprice recorded while the start was still folded sits at
        // a local time the settled wire start may exceed, and a first step after the second would
        // turn the staircase inside out.
        let mut rebased = false;
        if rebase && start_ms > 1.0 {
            let start_ms = self
                .steps
                .get(1)
                .map_or(start_ms, |next| start_ms.min(next.0));
            if let Some(first) = self.steps.first_mut() {
                if first.0 != start_ms {
                    first.0 = start_ms;
                    rebased = true;
                }
            }
        }
        let changed = match price {
            Some(p) if p.is_finite() && p > 0.0 => {
                let was_off = self.off_ms.take().is_some();
                match self.steps.last().copied() {
                    None => {
                        let t0 = if start_ms > 1.0 { start_ms } else { now_ms };
                        self.steps.push((t0, p));
                        true
                    }
                    Some((_, last_p)) => {
                        if (last_p - p).abs() > price_eps(p) {
                            self.steps.push((now_ms, p));
                            true
                        } else {
                            was_off
                        }
                    }
                }
            }
            _ => {
                if !self.steps.is_empty() && self.off_ms.is_none() {
                    self.off_ms = Some(now_ms);
                    true
                } else {
                    false
                }
            }
        };
        changed || rebased
    }

    /// Synchronizes arbitrary server edits while reusing the unchanged prefix and allocation.
    /// No append-only protocol assumption is made: corrections and truncations replace the tail.
    fn update_server(&mut self, trace: Option<&OrderTrace>) -> bool {
        let Some(trace) = trace else {
            let changed = !self.server_points.is_empty()
                || self.tmp_point.is_some()
                || self.server_stop_price.is_some()
                || self.server_stop_time_ms.is_some();
            if changed {
                self.server_points.clear();
                self.tmp_point = None;
                self.server_stop_price = None;
                self.server_stop_time_ms = None;
            }
            return changed;
        };
        let tmp = trace.tmp_point.map(|p| (p.time_ms, p.price));
        let stop_price = trace.stop_price;
        let stop_time = trace.stop_time_ms;
        // Rows contain complete traces without a trusted prefix revision. Inspect the prefix
        // even on append, so an earlier correction can never be mistaken for an unchanged tail.
        let prefix = self
            .server_points
            .iter()
            .zip(&trace.points)
            .position(|(held, p)| *held != (p.time_ms, p.price))
            .unwrap_or(self.server_points.len().min(trace.points.len()));
        let same_points = prefix == self.server_points.len() && prefix == trace.points.len();
        let changed = !same_points
            || self.tmp_point != tmp
            || self.server_stop_price != stop_price
            || self.server_stop_time_ms != stop_time;
        if changed {
            if !same_points {
                self.server_points.truncate(prefix);
                self.server_points
                    .extend(trace.points[prefix..].iter().map(|p| (p.time_ms, p.price)));
            }
            self.tmp_point = tmp;
            self.server_stop_price = stop_price;
            self.server_stop_time_ms = stop_time;
        }
        changed
    }

    /// Returns the current line price, or `None` when the line is disabled via `off_ms`.
    ///
    /// A disabled stop must not receive a label or hit testing; otherwise its `-X% [N]` label
    /// remains as an artifact beside the order book until the order closes. Step history remains in
    /// `steps`, and the chart renders it for completed buy and sell lines.
    pub fn current_price(&self) -> Option<f32> {
        if self.off_ms.is_some() {
            return None;
        }
        self.steps.last().map(|(_, p)| *p)
    }
}

/// One retained order with its line traces.
pub struct RetainedOrder {
    /// Order UID used as the store key and for line hit testing and dragging.
    #[allow(dead_code)]
    pub uid: u64,
    /// The leg these lines show, mirrored from [`OrderRow::target`]: what a click or a drag on them
    /// acts on. The table's rows are published up to 250 ms behind the lines, so a drag that took
    /// its leg from there could hold the entry under a take already on screen.
    pub target: OrderTarget,
    pub market: String,
    /// Core-local strategy identity retained after the live order disappears.
    pub strat_id: u64,
    /// Strategy name for legacy rows without a numeric identity.
    pub strat_name: String,
    pub is_short: bool,
    /// Whether the order is EMULATED rather than live, mirrored from the wire row.
    ///
    /// Nothing on the chart reads it any more: the real/emulator setting used to hide order LINES and
    /// now selects closed TRADES instead, where the flag is a predicate on the report replica rather
    /// than a field on an order. Kept because it mirrors the wire faithfully, like `is_short` and
    /// `pending` beside it, and a consumer asking "was this order emulated" has nowhere else to ask.
    pub emulator: bool,
    /// First live entry price, before a reprice, fill or chart rounding can erase the limit.
    pub first_entry_price: f64,
    /// Entry-leg size in base currency, used by the buy-line size label.
    pub size: f32,
    /// Remaining exit-leg size in base currency, used by the sell-line label.
    pub remaining_size: f32,
    /// Entry-leg fill percentage in `0..=100`, used for the bought-quantity label.
    pub fill_pct: f32,
    /// Smallest available positive per-market chart slot, assigned when the order first appears.
    ///
    /// Assignment precedes the closure pass, so a fresh terminal row can reserve a slot for its
    /// first batch. The slot becomes reusable by later assignments after the order closes. Sell and
    /// stop lines share the entry line's slot because they belong to the same order. Zero means
    /// unassigned; labels use `[N]` to associate that order's lines.
    pub chart_num: u32,
    pub pending: bool,
    pub panic_sell: bool,
    /// Click immunity, mirrored from the wire row for [`Self::chart_tag`].
    pub immune_for_clicks: bool,
    pub is_moon_shot: bool,
    pub corridor_price_down: f32,
    pub corridor_price_up: f32,
    /// Creation time and line start in Unix milliseconds.
    pub create_ms: f64,
    /// Wire-dated moment a filled entry leg closed, in Unix milliseconds. `None` when the entry
    /// did not fill or the wire gives no usable date; the chart then draws the line as before.
    pub entry_fill_ms: Option<f64>,
    /// Wire close of the leg that ended the order — the exit leg once it was placed, otherwise the
    /// entry leg (see `wire_order_close`). Explicit closures without a stamp use receipt time, and
    /// backstop closures use last-seen time.
    /// `None` means the order is active.
    pub closed_ms: Option<f64>,
    pub closed_reason: Option<OrderCloseReason>,
    /// Local time when the store recorded the closure, including after the backstop grace period.
    pub closed_store_ms: Option<f64>,
    pub closed_rev: Option<u64>,
    /// What the core's final state said of the entry's fill and of how the order ended. The row
    /// this order is built from carries neither. `None` while the order lives, and when it went
    /// without a final state.
    pub final_state: Option<OrderFinal>,
    /// Last time the order appeared in a snapshot, used by the closure grace period.
    last_seen_ms: f64,
    /// Update generation in which this order last appeared.
    ///
    /// Comparing this marker while iterating `OrderLineStore::open_uids` replaces a per-update
    /// `HashSet` lookup for every retained closed order.
    seen_generation: u64,
    /// `CoreClockSkew::generation` this order's `create_ms` / `entry_fill_ms` were last derived
    /// under. When a fresh batch's generation does not match, `OrderLineStore::update` RE-DERIVES
    /// both from the current (already corrected) row through `wire_line_start`, exactly as `new`
    /// would — rather than delta-shifting a value that may have been a folded stand-in rather than
    /// a real wire time. Without a generation change the same re-derivation still runs for any
    /// start that is no longer a fold (#1661); this marker only forces it for a folded one too.
    /// Unrelated to `seen_generation` above, which tracks snapshot presence.
    correction_gen: u64,
    /// Order appearance sequence.
    pub seq: u64,
    /// Traces by line kind, indexed by `LineKind as usize`.
    pub lines: [LineTrace; TRACED_KINDS],
    /// Current liquidation price, rendered as a continuous line without markers.
    pub liq: Option<f32>,
    /// Whether this order is the SUBJECT of a frozen viewer — the very trade a trade window was
    /// opened for — as opposed to context around it.
    ///
    /// Only [`OrderLineStore::archived`] ever sets it. A closed order is drawn at `closed_alpha`
    /// because on a live chart it is a leftover; in a trade window the closed order is the whole
    /// point, so the subject's lines keep the active opacity while the inherited lines beside
    /// them stay pale, which is how the eye tells the two apart.
    pub subject: bool,
}

impl RetainedOrder {
    /// Whether this order became a TRADE: its entry filled, at least in part, so the report holds
    /// a row for it. A closed order that never filled is a cancelled leftover, not a trade.
    ///
    /// Reads the close verdict first — `Filled` also covers a listing-sell with no buy leg, where
    /// `fill_pct` stays zero — then the entry fill percentage for an order that vanished without a
    /// terminal status (`BackstopMissing`), whose verdict says nothing about its fill. The exit
    /// line's own steps settle the one case both miss, a listing-sell closed by the backstop: the
    /// Sell line only ever gets a step while the order holds a position with a priced exit.
    pub fn traded(&self) -> bool {
        self.closed_reason == Some(OrderCloseReason::Filled)
            || self.fill_pct > 0.0
            || !self.lines[LineKind::Sell as usize].steps.is_empty()
    }

    /// The number every line label of this order carries: `[12]`, or `[X12]` while the order is
    /// immune to clicks, as MoonBot prints it. Empty for an order without a slot.
    pub fn chart_tag(&self) -> String {
        match (self.chart_num, self.immune_for_clicks) {
            (0, _) => String::new(),
            (num, true) => format!("[X{num}]"),
            (num, false) => format!("[{num}]"),
        }
    }

    /// Earliest time anything belonging to this order is drawn at.
    ///
    /// Usually the creation, but a line may legitimately begin before it: an order the core dates
    /// not at all falls back to the local clock for `create_ms`, while its exit still carries a
    /// real wire time from before that. Time-window culling has to consult this, or such an order
    /// disappears from the very window its line occupies. Kept off the per-frame path — the
    /// renderer only reaches for it when `create_ms` alone would cull the order away.
    pub fn earliest_ms(&self) -> f64 {
        self.lines
            .iter()
            .flat_map(|line| [line.steps.first(), line.server_points.first()])
            .flatten()
            .map(|(t, _)| *t)
            .filter(|t| *t > 1.0)
            .fold(self.create_ms, f64::min)
    }

    /// Size the EXIT leg still stands for, in base currency.
    ///
    /// The exit shrinks as it fills, so what is left to sell is the honest figure; a leg reporting
    /// nothing left falls back to the entry size rather than reading as a position of zero, which is
    /// what a sale from an already-held asset looks like on the wire. Non-positive or non-finite
    /// input yields zero, so a comparator reading this cannot be handed a NaN.
    ///
    /// Lives here rather than beside either of its two readers — the sell-line caption in the label
    /// column and the tie-break that decides which pinned exit a drag grabs — because they are in
    /// different crates and were, between them, the third copy of this rule.
    pub fn exit_size(&self) -> f32 {
        if self.remaining_size > 0.0 {
            self.remaining_size
        } else {
            self.size.max(0.0)
        }
    }

    /// Retains wire identity and line state for live and closed chart orders.
    fn new(r: &OrderRow, now_ms: f64, seq: u64, correction_gen: u64) -> Self {
        // The start cannot be in the future because the core clock may lead the local clock;
        // otherwise the line segment degenerates or moves beyond the right edge. An order the core
        // dates not at all — a sale from an already-held asset, which has no buy leg — begins here
        // and now, and `update` knows not to treat that fallback as a floor for the other lines.
        let wire_create_ms = wire_line_start(r.create_time_ms, 0.0, now_ms);
        let create_ms = if wire_create_ms > 1.0 {
            wire_create_ms
        } else {
            now_ms
        };
        Self {
            uid: r.uid,
            target: r.target,
            market: r.market.clone(),
            strat_id: r.strat_id,
            strat_name: r.strat_name.clone(),
            is_short: r.is_short,
            emulator: r.emulator,
            first_entry_price: r.buy_price,
            size: r.size as f32,
            remaining_size: r.remaining_size as f32,
            fill_pct: r.fill_pct,
            chart_num: 0,
            pending: r.pending,
            panic_sell: r.panic_sell,
            immune_for_clicks: r.immune_for_clicks,
            is_moon_shot: r.is_moon_shot,
            corridor_price_down: r.corridor_price_down,
            corridor_price_up: r.corridor_price_up,
            create_ms,
            entry_fill_ms: None,
            closed_ms: None,
            closed_reason: None,
            closed_store_ms: None,
            closed_rev: None,
            final_state: None,
            last_seen_ms: now_ms,
            seen_generation: 0,
            correction_gen,
            seq,
            lines: Default::default(),
            liq: None,
            subject: false,
        }
    }
}

/// Per-core order-line store covering all markets.
pub struct OrderLineStore {
    orders: HashMap<u64, RetainedOrder>,
    /// Closed-order UIDs in closure order. The global backstop is [`CLOSED_RING_CAP`].
    ///
    /// A newly closed UID enters at the back and overflow leaves from the front. Entries whose
    /// order is no longer closed are batch-pruned, with at most half a cap of dead slack.
    closed_ring: VecDeque<u64>,
    /// Closed UIDs per market, oldest at the front.
    ///
    /// `market_draw_orders` caps each market, so the retain cap does too. An empty queue is
    /// removed. A uid that closes again is dropped from this queue first, so it occupies one slot.
    closed_per_market: HashMap<String, VecDeque<u64>>,
    /// Draw-order index for both live-retained and archived lines. Archived lines intentionally
    /// bypass live retention caps, so their draw membership is separate from the eviction queues.
    closed_draw_per_market: HashMap<String, VecDeque<u64>>,
    /// Membership of the market queues, allowing first closes to skip queue and ring scans.
    closed_queued: HashSet<u64>,
    /// Evicted UIDs still in the ring; detects UID reuse before a later batch compacts them.
    closed_dead: HashSet<u64>,
    /// How many closed orders one market may retain.
    ///
    /// Initialised from [`CLOSED_KEEP_PER_MARKET`]. `remember_closed` copies that static in only
    /// when it differs from `closed_keep_loaded`, which is what lets a test assign this field
    /// directly without the next close restoring the process-wide value.
    closed_keep: usize,
    /// Last keep read from [`CLOSED_KEEP_PER_MARKET`].
    closed_keep_loaded: usize,
    /// UIDs of currently open orders only.
    ///
    /// Closure removes an entry and revival adds it back, so update-time backstop and auto-fit work
    /// scales with live orders instead of the retained closed-history cap.
    open_uids: Vec<u64>,
    /// Groups orders with no close time by market. Consumers sort the open prefix by arrival
    /// before painting; insertion, closure and revival maintain membership without a history scan.
    open_by_market: HashMap<String, Vec<u64>>,
    /// Markets with at least one open order whose panic-sell flag is armed.
    open_panic_markets: HashSet<String>,
    /// Cached per-market price range for auto-Y over open-order buy/sell lines and active protective
    /// stops of filled orders. Stop, trailing, and VStop prices exist only after fill. The cache is
    /// rebuilt only when membership or a contributing current price changes, rather than on every
    /// trace or label edit. Its
    /// ordered map supports borrowed market lookup without SipHash and clones a key once per market.
    auto_fit_ranges: BTreeMap<String, (f32, f32)>,
    /// Increments on any render-affecting change, including geometry, label inputs, and zones.
    pub rev: u64,
    seq_counter: u64,
    /// Monotonic snapshot generation used by `RetainedOrder::seen_generation`.
    update_generation: u64,
}

impl Default for OrderLineStore {
    /// Empty store whose per-market keep is the process-wide value.
    ///
    /// Returns:
    ///     A store with no orders and `closed_keep` loaded from [`CLOSED_KEEP_PER_MARKET`].
    fn default() -> Self {
        let keep = CLOSED_KEEP_PER_MARKET.load(Ordering::Relaxed);
        Self {
            orders: HashMap::new(),
            closed_ring: VecDeque::new(),
            closed_per_market: HashMap::new(),
            closed_draw_per_market: HashMap::new(),
            closed_queued: HashSet::new(),
            closed_dead: HashSet::new(),
            closed_keep: keep,
            closed_keep_loaded: keep,
            open_uids: Vec::new(),
            open_by_market: HashMap::new(),
            open_panic_markets: HashSet::new(),
            auto_fit_ranges: BTreeMap::new(),
            rev: 0,
            seq_counter: 0,
            update_generation: 0,
        }
    }
}

impl OrderLineStore {
    /// Applies a fresh order-row batch and returns whether retained render state changed.
    ///
    /// Active orders are updated, repricings record knots, explicit terminal rows close immediately,
    /// and missing orders close after the grace period. The final row for each UID determines its
    /// open-index membership and closure revision. Each fresh UID reserves one chart number per
    /// batch, shared by all its rows. Geometry, label, and zone changes increment `rev`.
    ///
    /// Args:
    ///     rows: Combined order-row batch, already skew-corrected by the caller.
    ///     skew_generation: `CoreClockSkew::generation` this batch was corrected under. A retained
    ///         order whose own `correction_gen` lags this value has its `create_ms` and
    ///         `entry_fill_ms` RE-DERIVED from its row in this batch, if it has one — see
    ///         `RetainedOrder::correction_gen`.
    pub fn update(&mut self, rows: &[OrderRow], skew_generation: u64) -> bool {
        self.update_rows(rows, skew_generation, true)
    }

    /// Applies corrected rows, checking absent UIDs only for a complete snapshot. Updates draw
    /// membership only for the UIDs whose final open state changes.
    /// Auto-fit ranges refresh when open membership or a contributing line changes; panic-market
    /// membership refreshes when open membership or a panic flag changes.
    fn update_rows(&mut self, rows: &[OrderRow], skew_generation: u64, complete: bool) -> bool {
        let now_ms = now_unix_ms();
        self.update_generation = self.update_generation.wrapping_add(1);
        let generation = self.update_generation;
        let mut changed = false;
        let mut range_changed = false;
        let mut draw_membership_changed = false;
        let mut panic_membership_changed = false;
        // UIDs closed by an explicit `job_is_done` flag in this update are remembered after the
        // loop because the loop holds a mutable borrow of `self.orders` through its entry.
        // Revived UIDs leave the closed queues in that same gap: the queue update needs
        // `&mut self`, which this loop does not have.
        let mut close_now: Vec<u64> = Vec::new();
        let mut reopened: Vec<u64> = Vec::new();
        let mut closed_this_update: Vec<u64> = Vec::new();

        // Assign fresh UIDs in order. Each receives the smallest number not held by a currently
        // open retained order or an earlier fresh UID in this batch. A fresh terminal row can reserve
        // a slot here because closure is processed later; after it closes, a later batch can reuse
        // the slot. An empty market therefore starts naturally at 1.
        let mut new_nums: HashMap<u64, u32> = HashMap::new();
        let mut fresh: Vec<&OrderRow> = rows
            .iter()
            .filter(|r| !self.orders.contains_key(&r.uid))
            .collect();
        if !fresh.is_empty() {
            let mut used: HashMap<&str, HashSet<u32>> = HashMap::new();
            let mut next: HashMap<&str, u32> = HashMap::new();
            for uid in &self.open_uids {
                if let Some(order) = self.orders.get(uid) {
                    if order.chart_num > 0 {
                        used.entry(order.market.as_str())
                            .or_default()
                            .insert(order.chart_num);
                    }
                }
            }
            fresh.sort_by_key(|r| r.uid);
            // Deduplicate only allocation; later rows still update the order's final state below.
            fresh.dedup_by_key(|r| r.uid);
            for r in fresh {
                let set = used.entry(r.market.as_str()).or_default();
                // A market's used slots only grow within this batch, so earlier candidates stay used.
                let mut n = next.get(r.market.as_str()).copied().unwrap_or(1);
                while set.contains(&n) {
                    n += 1;
                }
                set.insert(n);
                next.insert(r.market.as_str(), n + 1);
                new_nums.insert(r.uid, n);
            }
        }

        for r in rows {
            let mut became_open = false;
            let (order, was_open) = match self.orders.entry(r.uid) {
                Entry::Occupied(entry) => {
                    let was_open = entry.get().closed_ms.is_none();
                    (entry.into_mut(), was_open)
                }
                Entry::Vacant(entry) => {
                    range_changed = true;
                    draw_membership_changed = true;
                    let seq = self.seq_counter;
                    self.seq_counter = self.seq_counter.wrapping_add(1);
                    changed = true;
                    let mut ro = RetainedOrder::new(r, now_ms, seq, skew_generation);
                    ro.chart_num = new_nums.get(&r.uid).copied().unwrap_or(0);
                    became_open = true;
                    (entry.insert(ro), false)
                }
            };
            order.target = r.target;
            order.last_seen_ms = now_ms;
            order.seen_generation = generation;
            // Correction-generation catch-up: this order's `create_ms` may have been derived under
            // an OLDER (or no) skew estimate — either because the estimate just changed this batch,
            // or because this order was absent from the feed across an earlier change. RE-DERIVE it
            // from the current (already corrected) row rather than trusting a delta-shift, which
            // cannot tell a real wire time from a folded stand-in (`wire_line_start`'s own guard
            // against a leading core clock). `entry_fill_ms`'s recompute below joins this same
            // catch-up, and so does each line's FIRST STEP, rebased from its freshly derived start
            // by the `rebase` flag handed to `LineTrace::update` (`stale_correction`, or a start
            // that is not a fold — see below). `server_points` need no
            // catch-up at all: `update_server` synchronizes every corrected point from the row.
            //
            // An order absent from this batch keeps its old start until it appears again — a
            // closed line therefore stays where the previous estimate put it, which is the honest
            // outcome for a line the core no longer reports.
            //
            // The same re-derivation runs, without any generation change, once a FOLDED creation
            // stops being one: the core clock led the local one when the order first arrived, and
            // the local clock has now reached the wire time. The stand-in is replaced by the wire's
            // own creation, exactly as the entry fill below replaces its own (#1661). A creation
            // that is still folded keeps the first stand-in rather than following `now_ms` on every
            // batch, which would rebuild the market's geometry for as long as the lead lasts.
            //
            // A TERMINAL row folds nothing: its lines end on the wire close rather than at the
            // live edge, the entry fill mark already takes its raw wire fill below, and the row
            // may leave the snapshot before the local clock reaches a time the core stamped ahead
            // of it — a stand-in written now would then stay beside the mark for good. So the
            // latest admissible start of a terminal row is unbounded.
            let horizon_ms = if r.job_is_done { f64::INFINITY } else { now_ms };
            let stale_correction = order.correction_gen != skew_generation;
            let create_folded = wire_start_folded(r.create_time_ms, 0.0, false, horizon_ms);
            if stale_correction {
                order.correction_gen = skew_generation;
                changed = true;
            }
            if stale_correction || !create_folded {
                let wire_create_ms = wire_line_start(r.create_time_ms, 0.0, horizon_ms);
                if wire_create_ms > 1.0 && order.create_ms != wire_create_ms {
                    order.create_ms = wire_create_ms;
                    changed = true;
                }
            }
            // Revive a previously closed UID only when it is active again, without `job_is_done`.
            // A terminal order may remain in snapshots throughout the core's deferred-removal
            // window; reviving it would make the line flicker from closed to open on every update.
            if order.closed_ms.is_some() && !r.job_is_done {
                range_changed = true;
                draw_membership_changed = true;
                order.closed_ms = None;
                order.closed_reason = None;
                order.closed_store_ms = None;
                order.closed_rev = None;
                order.final_state = None;
                // Closure cleanup is deferred, so a UID revived within this batch may still be
                // indexed. Keep that reservation instead of appending a duplicate open UID.
                became_open = !self.open_uids.contains(&r.uid);
                reopened.push(r.uid);
                changed = true;
            }
            if order.strat_id != r.strat_id || order.strat_name != r.strat_name {
                order.strat_id = r.strat_id;
                order.strat_name.clone_from(&r.strat_name);
                changed = true;
            }
            order.is_short = r.is_short;
            order.pending = r.pending;
            // Stored like the two scalars above and, like them, NOT render-affecting. It used to be:
            // the flag decided whether the order was drawn at all, so a flip had to force a rebuild.
            // That filter is gone — the setting selects closed trades now — and nothing on the chart
            // reads this field, so bumping the revision here would rebuild every zone, line, segment
            // and marker of the market to change nothing visible.
            order.emulator = r.emulator;
            // Size and fill drive line labels. Bump the revision on a meaningful change so the
            // bought-quantity label follows progressive fills, using a threshold against float
            // jitter.
            if !(order.first_entry_price > 0.0) {
                order.first_entry_price = r.buy_price;
            }
            let new_size = r.size as f32;
            let new_remaining_size = r.remaining_size as f32;
            if (order.size - new_size).abs() > size_eps(new_size)
                || (order.remaining_size - new_remaining_size).abs() > size_eps(new_remaining_size)
                // Even the smallest first fill makes the entry ineligible for a drag.
                || (order.fill_pct <= 0.0) != (r.fill_pct <= 0.0)
                || (order.fill_pct - r.fill_pct).abs() > 0.01
            {
                order.size = new_size;
                order.remaining_size = new_remaining_size;
                order.fill_pct = r.fill_pct;
                changed = true;
            }
            panic_membership_changed |= order.panic_sell != r.panic_sell;
            if order.panic_sell != r.panic_sell
                || order.immune_for_clicks != r.immune_for_clicks
                || order.is_moon_shot != r.is_moon_shot
                || order.corridor_price_down != r.corridor_price_down
                || order.corridor_price_up != r.corridor_price_up
            {
                order.panic_sell = r.panic_sell;
                order.immune_for_clicks = r.immune_for_clicks;
                order.is_moon_shot = r.is_moon_shot;
                order.corridor_price_down = r.corridor_price_down;
                order.corridor_price_up = r.corridor_price_up;
                changed = true;
            }
            let f = r.filled;
            // The entry for both long and short orders is represented by the Buy line, visible from
            // order creation. The opposite-side Sell exit appears only after the entry fills and
            // starts when the exit leg was created. Stops, take profit, VStop, and liquidation also
            // appear only after fill and start at the fill itself.
            //
            // Both starts come from the WIRE, not from the local clock: a position older than this
            // process would otherwise date its exit and its stops to the terminal's launch. When
            // the wire carries neither — an exit leg the core never placed, a position inherited
            // without a buy leg — they fall back to "now", where these lines began before.
            //
            // The floor is the order's own creation, but only as far as the wire gave one:
            // `create_ms` itself falls back to the local clock, and that fallback must not pull a
            // genuinely older exit time forward to the launch.
            //
            // Each start also carries whether it is a FOLD (`wire_start_folded`): a stand-in for a
            // wire time still ahead of the local clock. A line's first step follows its start on
            // every batch in which the start is NOT a fold, the rule the entry fill mark below
            // follows too — so the take, the stop and the exit line cannot stay pinned at the
            // moment they were first drawn while the mark moves on to the wire fill (#1661).
            let floor_ms = wire_line_start(r.create_time_ms, 0.0, horizon_ms);
            let sell_start_ms = wire_line_start(r.sell_create_time_ms, floor_ms, horizon_ms);
            let sell_folded =
                wire_start_folded(r.sell_create_time_ms, floor_ms, create_folded, horizon_ms);
            let (fill_start_ms, fill_folded) = {
                // The fill is when a protective line came into existence, so it wins whenever the
                // core supplies it. Taking the EARLIER of fill and exit-leg creation was rejected:
                // it would cover one rare case (an entry filled in part whose remainder is
                // cancelled later dates the leg's close to the cancellation) at the price of a
                // common one — were the exit leg ever materialized at placement instead of at the
                // fill, every stop would be drawn back across the pre-fill window, claiming a stop
                // existed where none did. A late start says less than it could; an early one lies.
                let fill = wire_line_start(r.entry_fill_time_ms, floor_ms, horizon_ms);
                if fill > 1.0 {
                    (
                        fill,
                        wire_start_folded(
                            r.entry_fill_time_ms,
                            floor_ms,
                            create_folded,
                            horizon_ms,
                        ),
                    )
                } else {
                    (sell_start_ms, sell_folded)
                }
            };
            // The same wire fill, kept as the ENTRY line's own END so the chart can stop that line
            // where the leg ceased instead of running it on to the pane edge. Gated on `f`:
            // `entry_fill_time_ms` is the buy leg's CLOSE, which a CANCELLED entry carries too, and
            // a fill mark on an order that never filled would be a lie. The `sell_start_ms`
            // fallback above is deliberately NOT inherited — the exit leg's creation is not a fill.
            let entry_fill_ms = if !f {
                None
            } else if r.job_is_done {
                // No live endpoint to protect once the trade is closed.
                wire_timestamp(r.entry_fill_time_ms)
            } else {
                wire_timestamp(wire_line_start(r.entry_fill_time_ms, floor_ms, now_ms))
            };
            // While the core clock LEADS the local one, `wire_line_start` folds the fill back to
            // `now_ms` — a value that advances on every update. Adopting that on a plain equality
            // test would rebuild and re-upload all order geometry every frame for as long as the
            // skew lasts; refusing every later date instead would freeze that stand-in as the
            // permanent fill moment even after the skew resolves. So a FOLDED date is taken only
            // as the first one and never re-adopted, while the settled wire date that eventually
            // replaces it is adopted once — after which it is stable and this test stops firing.
            // Every line's FIRST step follows the same rule below, through each start's own
            // `*_folded` flag, so the lines meet this mark once it settles (#1661).
            let folded = !r.job_is_done && r.entry_fill_time_ms > now_ms;
            let adopt = stale_correction
                || match (order.entry_fill_ms, entry_fill_ms) {
                    (stored, fresh) if stored.is_some() != fresh.is_some() => true,
                    (Some(stored), Some(fresh)) => !folded && stored != fresh,
                    _ => false,
                };
            if adopt {
                order.entry_fill_ms = entry_fill_ms;
                changed = true;
            }
            let new_liq = if f { r.liq.map(|v| v as f32) } else { None };
            if order.liq != new_liq {
                order.liq = new_liq;
                changed = true;
            }
            let g = |show: bool, v: f64| (show && v.is_finite() && v > 0.0).then_some(v as f32);
            let go = |show: bool, v: Option<f64>| if show { v.map(|x| x as f32) } else { None };
            // Value, first-step time and whether that time is a fold, by line kind.
            changed |= order.lines[LineKind::Buy as usize].update_server(r.buy_trace.as_ref());
            changed |= order.lines[LineKind::Sell as usize].update_server(r.sell_trace.as_ref());
            let vals: [(Option<f32>, f64, bool, usize); TRACED_KINDS] = [
                (
                    g(true, r.buy_price),
                    order.create_ms,
                    create_folded,
                    LineKind::Buy as usize,
                ),
                (
                    g(f, r.sell_price),
                    sell_start_ms,
                    sell_folded,
                    LineKind::Sell as usize,
                ),
                (
                    go(f, r.stop_loss),
                    fill_start_ms,
                    fill_folded,
                    LineKind::Stop as usize,
                ),
                (
                    go(f, r.trailing),
                    fill_start_ms,
                    fill_folded,
                    LineKind::Trailing as usize,
                ),
                // The take-profit price is what trailing waits for, and nothing else reads it: it
                // places no order and does not follow the price. With the order's trailing off it
                // points at a price nothing uses — a hand trade's strategy writes the percent even
                // then, and turning trailing off later does not clear it — so the line exists only
                // while the order's OWN trailing flag is on (#1409). `ts_on` is that flag, the one
                // «Stops» edits on an open order; after the fill it is no longer inherited from the
                // strategy. Off disables the line, which drops it from the chart whole; on again
                // re-enables it at the same price. The row's `take_profit` itself is untouched.
                (
                    go(f && r.ts_on, r.take_profit),
                    fill_start_ms,
                    fill_folded,
                    LineKind::TakeProfit as usize,
                ),
                (
                    go(f, r.vstop),
                    fill_start_ms,
                    fill_folded,
                    LineKind::VStop as usize,
                ),
                // The pending condition applies only before fill and starts at order creation.
                (
                    go(!f, r.pending_cond),
                    order.create_ms,
                    create_folded,
                    LineKind::PendingCond as usize,
                ),
            ];
            for (v, start_ms, folded, i) in vals {
                let line = &mut order.lines[i];
                let first_before = line.steps.first().map(|step| step.0);
                let line_changed = line.update(v, start_ms, now_ms, stale_correction || !folded);
                if !stale_correction && line_changed {
                    if let (Some(from), Some(&(to, _))) = (first_before, line.steps.first()) {
                        if from != to {
                            diag_line_start_settled(&order.market, r.uid, i, from, to);
                        }
                    }
                }
                changed |= line_changed;
                range_changed |= line_changed
                    && i != LineKind::TakeProfit as usize
                    && i != LineKind::PendingCond as usize;
            }
            // The explicit core flag `job_is_done` means the order is terminal, either filled or
            // cancelled, and awaits deferred removal. Mark it closed immediately while it remains
            // in the snapshot instead of waiting for disappearance plus the grace period.
            if r.job_is_done {
                let wire_close = wire_order_close(r, floor_ms);
                if order.closed_ms.is_none() {
                    range_changed = true;
                    draw_membership_changed = true;
                    // A close the wire does not date falls back to receipt, which a creation the
                    // core stamped ahead of the local clock can still be after; the order must not
                    // end before it began.
                    order.closed_ms = Some(wire_close.unwrap_or(now_ms.max(order.create_ms)));
                    order.closed_reason = Some(explicit_close_reason(r));
                    order.closed_store_ms = Some(now_ms);
                    close_now.push(r.uid);
                    closed_this_update.push(r.uid);
                    changed = true;
                } else {
                    // A terminal row supersedes an inferred close while preserving the original
                    // observation revision and ring position.
                    let inferred = order.closed_reason == Some(OrderCloseReason::BackstopMissing);
                    if inferred {
                        order.closed_reason = Some(explicit_close_reason(r));
                        changed = true;
                    }
                    let new_close =
                        wire_close.or_else(|| inferred.then_some(now_ms.max(order.create_ms)));
                    if new_close.is_some() && order.closed_ms != new_close {
                        order.closed_ms = new_close;
                        changed = true;
                    }
                }
            }
            let index_open = became_open && order.closed_ms.is_none();
            if index_open {
                self.open_uids.push(r.uid);
            }
            let is_open = order.closed_ms.is_none();
            if is_open != was_open {
                if is_open {
                    self.open_by_market
                        .entry(order.market.clone())
                        .or_default()
                        .push(r.uid);
                } else {
                    Self::remove_open_uid(&mut self.open_by_market, &order.market, r.uid);
                }
            }
        }

        // Untrack before recording closes. A uid that revives and closes again in this
        // batch is in both lists; dropping it first is what lets the new close count once
        // instead of being removed by a later untrack.
        for uid in reopened {
            self.untrack_draw_closed(uid);
            self.untrack_closed_uid(uid);
        }

        for uid in close_now {
            self.remember_closed(uid);
        }

        // Backstop: close an order after it remains absent from snapshots beyond the grace period.
        // The primary `job_is_done` path above closes while an order is still present. This path is
        // only for orders removed by the core before we observe that flag, such as after a missed
        // frame or gap; the grace period suppresses false closures on brief empty or partial
        // snapshots during reconnects or subscription churn.
        let mut newly_closed = Vec::new();
        for uid in self.open_uids.iter().copied() {
            let Some(ord) = self.orders.get_mut(&uid) else {
                continue;
            };
            if complete
                && ord.seen_generation != generation
                && now_ms - ord.last_seen_ms > CLOSE_GRACE_MS
            {
                range_changed = true;
                draw_membership_changed = true;
                ord.closed_ms = Some(ord.last_seen_ms);
                ord.closed_reason = Some(OrderCloseReason::BackstopMissing);
                ord.closed_store_ms = Some(now_ms);
                Self::remove_open_uid(&mut self.open_by_market, &ord.market, uid);
                newly_closed.push(uid);
                closed_this_update.push(uid);
                changed = true;
            }
        }

        for uid in newly_closed {
            self.remember_closed(uid);
            changed = true;
        }
        if !closed_this_update.is_empty() {
            closed_this_update.sort_unstable();
            closed_this_update.dedup();
            // A later row can revive a UID closed earlier in this batch. Only final closures
            // release chart slots, leave auto-fit, and receive a closure revision.
            closed_this_update.retain(|uid| {
                self.orders
                    .get(uid)
                    .is_none_or(|order| order.closed_ms.is_some())
            });
            self.open_uids
                .retain(|uid| closed_this_update.binary_search(uid).is_err());
        }
        if changed {
            self.rev = self.rev.wrapping_add(1);
            for uid in closed_this_update {
                if let Some(order) = self.orders.get_mut(&uid) {
                    order.closed_rev = Some(self.rev);
                }
            }
            if range_changed {
                self.rebuild_auto_fit_ranges();
            }
            if draw_membership_changed || panic_membership_changed {
                self.open_panic_markets = self
                    .open_uids
                    .iter()
                    .filter_map(|uid| self.orders.get(uid))
                    .filter(|order| order.panic_sell)
                    .map(|order| order.market.clone())
                    .collect();
            }
        }
        changed
    }

    /// Removes one open UID and its empty market bucket without scanning retained history.
    fn remove_open_uid(index: &mut HashMap<String, Vec<u64>>, market: &str, uid: u64) {
        if let Some(uids) = index.get_mut(market) {
            uids.retain(|held| *held != uid);
            if uids.is_empty() {
                index.remove(market);
            }
        }
    }

    /// Unlinks a closed draw entry before revival, reclosure, or eviction. FIFO eviction normally
    /// pops the market's front; a revival can remove an arbitrary entry from that market only.
    fn untrack_draw_closed(&mut self, uid: u64) {
        let Some(order) = self.orders.get(&uid) else {
            return;
        };
        let market = &order.market;
        if let Some(queue) = self.closed_draw_per_market.get_mut(market) {
            if queue.front() == Some(&uid) {
                queue.pop_front();
            } else {
                queue.retain(|held| *held != uid);
            }
            if queue.is_empty() {
                self.closed_draw_per_market.remove(market);
            }
        }
    }

    /// Rebuilds per-market auto-fit ranges from the compact open-order index.
    ///
    /// This runs only after a real change because line prices mutate only in `update`. The cache
    /// therefore stays current without scanning all orders during every render preparation.
    fn rebuild_auto_fit_ranges(&mut self) {
        self.auto_fit_ranges.clear();
        for uid in &self.open_uids {
            let Some(order) = self.orders.get(uid) else {
                continue;
            };
            // Include Buy/Sell plus active protective stops. Stop, Trailing, and VStop have a
            // current price only after fill because synchronization gates their values on `filled`,
            // so only actual protective stops of filled orders enter the range. Unfilled orders
            // still contribute their Buy line, but no protective stop lines.
            let mut range: Option<(f32, f32)> = None;
            for idx in [
                LineKind::Buy as usize,
                LineKind::Sell as usize,
                LineKind::Stop as usize,
                LineKind::Trailing as usize,
                LineKind::VStop as usize,
            ] {
                if let Some(p) = order.lines[idx].current_price() {
                    if p.is_finite() && p > 0.0 {
                        let entry = range.get_or_insert((p, p));
                        entry.0 = entry.0.min(p);
                        entry.1 = entry.1.max(p);
                    }
                }
            }
            if let Some((min, max)) = range {
                if let Some(entry) = self.auto_fit_ranges.get_mut(order.market.as_str()) {
                    entry.0 = entry.0.min(min);
                    entry.1 = entry.1.max(max);
                } else {
                    self.auto_fit_ranges
                        .insert(order.market.clone(), (min, max));
                }
            }
        }
    }

    /// Records a UID's closure and enforces the per-market keep and the core backstop.
    ///
    /// `update` removes all closed UIDs from the open index in one batch so a snapshot that closes
    /// many orders does not repeatedly scan the live-order vector. A uid that is no longer closed
    /// (it reopened later in the same batch) is not queued. A previous queue entry for this uid is
    /// removed first, so a reopen followed by another close occupies one slot. Ordinary first
    /// closes take amortized constant time; dead ring entries are compacted in batches.
    ///
    /// Args:
    ///     uid: Order that `update` marked closed, or that a later row in the batch revived.
    fn remember_closed(&mut self, uid: u64) {
        self.adopt_closed_keep();
        // Drop the previous close before pushing. Otherwise a re-close counts twice and the
        // market queue evicts a line the chart still has room to draw.
        if self.closed_queued.contains(&uid) {
            self.untrack_draw_closed(uid);
        }
        self.untrack_closed_uid(uid);
        if let Some(market) = self
            .orders
            .get(&uid)
            .filter(|order| order.closed_ms.is_some())
            .map(|order| order.market.clone())
        {
            self.closed_draw_per_market
                .entry(market.clone())
                .or_default()
                .push_back(uid);
            self.closed_per_market
                .entry(market.clone())
                .or_default()
                .push_back(uid);
            self.closed_ring.push_back(uid);
            self.closed_queued.insert(uid);
            if self.evict_market_overflow(&market) {
                // Keep at most half a ring of dead slack, amortizing full-ring compaction.
                let dead = self.closed_ring.len() - self.closed_queued.len();
                if dead > self.closed_ring.len() / 2 || dead > CLOSED_RING_CAP / 2 {
                    self.prune_dead_ring();
                }
            }
        }
        self.enforce_global_ring();
    }

    /// Copy [`CLOSED_KEEP_PER_MARKET`] into this store when the static has changed.
    ///
    /// A test that assigns `closed_keep` and leaves `closed_keep_loaded` equal to the static
    /// keeps that assignment. The saved-config setter changes the static, and the next close
    /// picks the new keep up.
    fn adopt_closed_keep(&mut self) {
        let live = CLOSED_KEEP_PER_MARKET.load(Ordering::Relaxed);
        if live != self.closed_keep_loaded {
            self.closed_keep = live;
            self.closed_keep_loaded = live;
        }
    }

    /// Whether `uid` is retained and currently closed.
    ///
    /// Args:
    ///     uid: Order id.
    ///
    /// Returns:
    ///     `true` when the order is in the store and has a close time.
    fn is_closed(&self, uid: u64) -> bool {
        self.orders
            .get(&uid)
            .is_some_and(|order| order.closed_ms.is_some())
    }

    /// Remove `uid` from its market queue and from the global ring.
    ///
    /// The order itself stays. Used when an order reopens, and before a re-close is pushed,
    /// so the uid is not counted twice. An empty market queue is removed. A first close has no
    /// queue membership and does not scan either index.
    ///
    /// Args:
    ///     uid: Order id to drop from the closed indexes.
    fn untrack_closed_uid(&mut self, uid: u64) {
        let dead = self.closed_dead.remove(&uid);
        if self.closed_queued.contains(&uid) || dead {
            self.unlink_from_market_queue(uid);
            self.closed_ring.retain(|queued| *queued != uid);
        }
    }

    /// Remove `uid` from the market queue of the order that still holds it.
    ///
    /// Args:
    ///     uid: Order id. No-op when the order is already gone, because its market is then unknown.
    fn unlink_from_market_queue(&mut self, uid: u64) {
        if !self.closed_queued.remove(&uid) {
            return;
        }
        let Some(market) = self.orders.get(&uid).map(|order| order.market.clone()) else {
            return;
        };
        let empty = self
            .closed_per_market
            .get_mut(&market)
            .is_some_and(|queue| {
                queue.retain(|queued| *queued != uid);
                queue.is_empty()
            });
        if empty {
            self.closed_per_market.remove(&market);
        }
    }

    /// Drop the oldest closed orders of `market` until its queue is within `closed_keep`.
    ///
    /// A queued uid that is no longer closed is popped and left in `orders` (it is open, or
    /// already gone). An empty queue is removed.
    ///
    /// Args:
    ///     market: Market whose queue just grew.
    ///
    /// Returns:
    ///     Whether a queue entry was removed, leaving dead ring slack.
    fn evict_market_overflow(&mut self, market: &str) -> bool {
        let keep = self.closed_keep;
        let mut removed = false;
        loop {
            let over = self
                .closed_per_market
                .get(market)
                .is_some_and(|queue| queue.len() > keep);
            if !over {
                break;
            }
            let Some(old) = self
                .closed_per_market
                .get_mut(market)
                .and_then(|queue| queue.pop_front())
            else {
                break;
            };
            removed = true;
            self.closed_queued.remove(&old);
            self.closed_dead.insert(old);
            if self.is_closed(old) {
                self.untrack_draw_closed(old);
                self.orders.remove(&old);
            }
        }
        if self
            .closed_per_market
            .get(market)
            .is_some_and(|queue| queue.is_empty())
        {
            self.closed_per_market.remove(market);
        }
        removed
    }

    /// Removes dead ring entries by queue membership, including UIDs reused later in this batch.
    fn prune_dead_ring(&mut self) {
        let removed: Vec<_> = self
            .closed_ring
            .iter()
            .filter(|uid| !self.closed_queued.contains(uid))
            .copied()
            .collect();
        for uid in removed {
            self.untrack_draw_closed(uid);
        }
        let queued = &self.closed_queued;
        self.closed_ring.retain(|uid| queued.contains(uid));
        self.closed_dead.clear();
    }

    /// Evict the oldest closed orders until live membership is within [`CLOSED_RING_CAP`].
    ///
    /// A front entry that is not closed is popped and skipped, matching the per-market rule:
    /// the ring must not keep a dead uid, and popping one must not delete a live order. A
    /// live eviction is also removed from its market queue. Dead slack is excluded from the
    /// capacity and batch-compacted above; total ring length is at most the cap plus half a cap.
    fn enforce_global_ring(&mut self) {
        while self.closed_queued.len() > CLOSED_RING_CAP {
            let Some(old) = self.closed_ring.pop_front() else {
                break;
            };
            self.closed_dead.remove(&old);
            if !self.closed_queued.contains(&old) {
                self.untrack_draw_closed(old);
                continue;
            }
            self.unlink_from_market_queue(old);
            self.untrack_draw_closed(old);
            self.orders.remove(&old);
        }
    }

    /// Iterates orders for one market, as used to render a specific chart panel's lines.
    pub fn iter_market<'a>(
        &'a self,
        market: &'a str,
    ) -> impl Iterator<Item = &'a RetainedOrder> + 'a {
        self.orders.values().filter(move |o| o.market == market)
    }

    /// An order-independent signature of which orders this store holds on one market.
    ///
    /// What a store built from the core's chart-line snapshot leaves out depends on exactly this
    /// set (`core_snapshot`), so a chart rebuilds that store when the signature moves rather than
    /// on every order message, which also moves the store's revision for a price change.
    ///
    /// Args:
    ///     market: The market whose orders are signed.
    ///
    /// Returns:
    ///     The same value for the same set of uids, whatever their order.
    pub fn market_uid_signature(&self, market: &str) -> u64 {
        self.iter_market(market).fold(0u64, |sig, order| {
            // A multiplicative mix per uid, summed: order-independent, and two sets that differ by
            // one uid differ in the sum.
            sig.wrapping_add(
                order
                    .uid
                    .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                    .rotate_left(29),
            )
        })
    }

    /// Iterates only active orders on a market, using the incrementally maintained open index.
    pub fn iter_open_market<'a>(
        &'a self,
        market: &str,
    ) -> impl Iterator<Item = &'a RetainedOrder> + 'a {
        self.open_by_market
            .get(market)
            .into_iter()
            .flatten()
            .filter_map(|uid| self.orders.get(uid))
    }

    /// Returns orders to draw for a market: every open order, followed by at most `max_closed`
    /// newest closed orders, in reverse ring order.
    ///
    /// The result is not sorted. Retained closed history is capped per market, and the ring
    /// caps the core across markets.
    ///
    /// This once took a caller-supplied `keep` visibility predicate, applied before the cap so a
    /// hidden order could not push a visible one off the chart. The chart's only order-visibility
    /// filter was real-vs-emulator, and that setting now selects TRADES rather than order lines, so
    /// nothing filters here any more and the parameter went with it.
    ///
    /// Args:
    ///     market: Market whose orders are drawn.
    ///     max_closed: Cap on the returned closed orders.
    pub fn market_draw_orders(&self, market: &str, max_closed: usize) -> Vec<&RetainedOrder> {
        let mut out: Vec<&RetainedOrder> = self
            .open_by_market
            .get(market)
            .into_iter()
            .flatten()
            .filter_map(|uid| self.orders.get(uid))
            .filter(|o| o.closed_ms.is_none())
            .collect();
        out.extend(
            self.closed_draw_per_market
                .get(market)
                .into_iter()
                .flatten()
                .rev()
                .take(max_closed)
                .filter_map(|uid| self.orders.get(uid)),
        );
        out
    }

    /// Returns the cached auto-Y price range for a market's open-order lines.
    ///
    /// The range includes Buy/Sell and active Stop/Trailing/VStop lines, with protective stops
    /// available only for filled orders. Pending conditions, take-profit lines, and liquidation are
    /// excluded. `rebuild_auto_fit_ranges` refreshes the cache when orders change, avoiding a scan
    /// during every prepare pass.
    pub fn auto_fit_range(&self, market: &str) -> Option<(f32, f32)> {
        self.auto_fit_ranges.get(market).copied()
    }

    /// Returns whether an open order has panic sell enabled, for disabling it before a Sell drag.
    pub fn order_panic_sell(&self, uid: u64) -> bool {
        self.orders
            .get(&uid)
            .is_some_and(|o| o.closed_ms.is_none() && o.panic_sell)
    }

    /// Returns whether any open retained order on this market has panic sell armed.
    pub fn market_panic_sell(&self, market: &str) -> bool {
        self.open_panic_markets.contains(market)
    }

    pub fn order_state(&self, uid: u64) -> Option<OrderLineState> {
        let order = self.orders.get(&uid)?;
        Some(OrderLineState {
            uid,
            closed_reason: order.closed_reason,
            closed_store_ms: order.closed_store_ms,
            closed_rev: order.closed_rev,
            active: order.closed_ms.is_none(),
            fill_pct: order.fill_pct,
        })
    }

    /// Keep final states with the closed orders they belong to. Runs after the batch's rows, which
    /// put every ended order into the store; one listed again by them has not ended.
    pub fn note_finals(&mut self, finals: &[OrderFinal]) {
        for last in finals {
            if let Some(order) = self.orders.get_mut(&last.uid) {
                if order.closed_ms.is_some() {
                    order.final_state = Some(*last);
                }
            }
        }
    }

    /// The final state the core sent for this order.
    pub fn final_state(&self, uid: u64) -> Option<&OrderFinal> {
        self.orders.get(&uid)?.final_state.as_ref()
    }

    /// The market's retained orders the core sent a final state for. Reads only that market's
    /// closed queue, which its keep bounds.
    pub fn market_finals<'a>(
        &'a self,
        market: &str,
    ) -> impl Iterator<Item = (&'a RetainedOrder, &'a OrderFinal)> + use<'a> {
        self.closed_per_market
            .get(market)
            .into_iter()
            .flatten()
            .filter_map(|uid| {
                let order = self.orders.get(uid)?;
                Some((order, order.final_state.as_ref()?))
            })
    }

    /// Returns the current price of one order line for UI optimistic-preview reconciliation.
    ///
    /// After a drag, the UI keeps the new price visible until the core echoes the same price.
    pub fn current_line_price(&self, uid: u64, kind: LineKind) -> Option<f32> {
        let order = self.orders.get(&uid)?;
        order
            .lines
            .get(kind as usize)
            .and_then(LineTrace::current_price)
    }

    /// Whether this uid has already been retained from an earlier batch.
    ///
    /// The clock-skew estimator gates its TIGHT sample class on this: a uid retained for the first
    /// time is either a genuinely new order or, on the very first post-connect batch, merely new to
    /// this process — the estimator tells those apart itself via its own warmup, so this only needs
    /// to answer "have we ever seen it before", not "is it new".
    pub fn knows(&self, uid: u64) -> bool {
        self.orders.contains_key(&uid)
    }

    /// Applies a captured turn without treating absent UIDs as missing from a snapshot.
    pub fn update_partial(&mut self, rows: &[OrderRow], skew_generation: u64) -> bool {
        self.update_rows(rows, skew_generation, false)
    }
}

fn explicit_close_reason(row: &OrderRow) -> OrderCloseReason {
    if row.filled || row.fill_pct >= 99.95 {
        OrderCloseReason::Filled
    } else if row.job_is_done {
        OrderCloseReason::Cancel
    } else {
        OrderCloseReason::Unknown
    }
}

mod archived;
mod core_snapshot;
pub use archived::{ArchivedOrdersInput, ReportEntry, ReportExit};

#[cfg(test)]
mod tests;
