//! Bounded trade-page walks and interrupted coverage.

use super::gate::Priority;
use super::venue_caps::TradeRoute;
use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::Tick;
use moon_tape_model::window::{MINUTE_MS, MODEL_PAD_MS, ReplayWindow};

/// Bound each tick tile so completed groups can be shown during a long position's replay.
const TICK_SLICE_MS: i64 = 10 * MINUTE_MS;

/// Bounds the COMPOSED series and the outcome ring for one tick series — never the in-flight
/// fetch, which is bounded instead by [`TRADE_PAGE_BUDGET`] times a route's own page size. A
/// budget crossed while paginating STOPS the walk and serves what is already held rather than
/// discarding it (see the module header's degrade ladder), so this constant ceilings what gets
/// drawn and remembered, not what a stage may fetch before giving up.
///
/// An emergency bound, not a working one: the largest trade ring moonproto gives the live
/// chart (`futures_trades_capacity`, capped at 98 000), so a replay never draws more points than
/// the main chart already does. It was 40 000, justified by a live-chart limit that had already
/// been removed, and on a pump it thinned prints the terminal had fetched and stored whole (#938).
/// Crossing it now thins the margins first (the host tick fitting step).
pub const TICK_BUDGET: usize = 98_000;

/// Hard page allowance for trade-only tiles; context never receives this extension.
pub const TRADE_PAGE_BUDGET: usize = 240;

/// Who is asking for the prints, which decides three things the requester cannot express in
/// the window alone: which margin the walk spends its page budget on first, whether a short
/// answer waits for the core's archive, and whether the remembered-answer ring is consulted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReplayIntent {
    /// A live trade window. The exit's trail is walked before the entry's lead — the part of the
    /// picture the eye lands on. With no REST trade route, a daily archive can fill uncovered
    /// focus days. A short answer keeps polling the core's archive for a while, since a
    /// just-opened window asked for it and it may still arrive.
    Chart,
    /// A model replaying the trade off the tiles (the tuner's Entry/Exit axis). The lead before
    /// the entry is walked before the trail: the run-up is what the entry model reads, and on a
    /// pumped coin the trail alone exhausts a venue's page budget. No archive follow-up: the
    /// requester reads the tiles itself once the stage has run, and thirty seconds per row of a
    /// batch would be paid for an archive the close-time capture already filed. What it does
    /// wait for, before filing the ring, is the core's FIRST archive answer per market and
    /// client — a few seconds once, bounded by `market::source::archive::ARCHIVE_WAIT`, and only
    /// for a focus the tiles do not already hold.
    Model,
}

impl ReplayIntent {
    /// Whether the plan walks the entry's lead before the exit's trail on a forward route.
    pub fn lead_first(self) -> bool {
        matches!(self, Self::Model)
    }

    /// How far outside the position the trade tiles reach — see [`MODEL_PAD_MS`]. A chart's
    /// trade tiles are the position alone.
    pub fn trade_pad_ms(self) -> i64 {
        match self {
            Self::Chart => 0,
            Self::Model => MODEL_PAD_MS,
        }
    }

    /// What its requests to the venue are to the host's gate: a window the user opened is waited for,
    /// a model's batch runs on its own.
    pub fn priority(self) -> Priority {
        match self {
            Self::Chart => Priority::Now,
            Self::Model => Priority::Background,
        }
    }

    /// Whether an answer short of the focus arms the bounded core-archive follow-up.
    pub fn awaits_core(self) -> bool {
        matches!(self, Self::Chart)
    }

    /// Whether what the core's ring holds of the window is FILED into the tiles rather than
    /// answered from. A model's requester reads the tiles, not the answer: an answer straight
    /// from the ring — the candle stage's core-first, the tick stage's own read, the mid-walk
    /// upgrade — reached nobody, since none of them files a tile and the close-time capture that
    /// would have filed it never ran for a trade that closed while the terminal was down (the
    /// autoload's rows). Filed, the ring's stretch is what the walk no longer asks the venue
    /// for, and the held query finds it. A chart keeps the ring as an answer: its window shows
    /// the series it is sent.
    pub fn files_core(self) -> bool {
        matches!(self, Self::Model)
    }

    /// Whether the remembered-answer ring is read and written for this request. A model's
    /// request does neither: the ring is keyed by the window alone, so a chart's answer that
    /// stopped on the page budget before its lead would be served to the model with no run-up,
    /// and the model's own lead-first answer, stopped before its trail, would be served to the
    /// next chart with no trail. The tiles already keep either stage from paying twice for what
    /// the other did bring back.
    pub fn reuses_answers(self) -> bool {
        matches!(self, Self::Chart)
    }
}

/// the host window pager over an inclusive `[from_ms, to_ms]` span rather than a trade window, for a caller
/// with no trade (the chart's history top-up, the kline fill worker).
pub fn page_spans(from_ms: i64, to_ms: i64, bar_ms: i64, max_rows: usize) -> Vec<(i64, i64)> {
    if bar_ms <= 0 || max_rows == 0 {
        return Vec::new();
    }
    let step = bar_ms.saturating_mul(max_rows as i64);
    let mut out = Vec::new();
    let mut cursor = from_ms;
    while cursor <= to_ms {
        let end = cursor.saturating_add(step - 1).min(to_ms);
        out.push((cursor, end));
        if end == to_ms {
            break;
        }
        cursor = end + 1;
    }
    out
}

/// Split a replay window into requests no larger than a route's documented query span.
///
/// The frozen shape [`TradeRoute`] and every `<venue>::fetch_trades` build against:
/// `None` answers one slice covering the whole window; `Some(span)` tiles the window into
/// requests of at most `span` ms with no gap and no overlap, the same tiling discipline the host window pager
/// uses for the kline pager, just keyed on a request's time SPAN rather than its row count —
/// several trade routes ([`TradeRoute`]) cap a request's window
/// rather than its row count.
///
/// A non-positive span returns no slices: unlike the host window pager, which derives its step from a
/// `bar_ms * max_rows` product that route constants keep positive, a caller here supplies the
/// span directly. [`TradeRoute`] represents an unbounded route
/// as `None`, so every `Some` value remains a finite vendor-imposed request window.
///
/// Args:
///     window: The window to cover.
///     max_span_ms: Widest span one request may cover, or `None` when the route documents no
///         cap.
///
/// Returns:
///     Inclusive `(from_ms, to_ms)` pairs in ascending order; empty when `max_span_ms` is
///     `Some(n)` with `n <= 0`, which no route reports.
pub fn time_slices(window: ReplayWindow, max_span_ms: Option<i64>) -> Vec<(i64, i64)> {
    let Some(span) = max_span_ms else {
        return vec![(window.from_ms, window.to_ms)];
    };
    if span <= 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut cursor = window.from_ms;
    while cursor <= window.to_ms {
        let end = cursor.saturating_add(span - 1).min(window.to_ms);
        out.push((cursor, end));
        if end == window.to_ms {
            break;
        }
        cursor = end + 1;
    }
    out
}

/// Tick-fetch tiles in fetch order. Every completed prefix of one focus span is contiguous, so
/// its coverage is one stretch; a long position's plan holds two such groups (see
/// [`ReplayWindow::focus_spans`]), and the walk's coverage is then two stretches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TickPlan {
    /// Trade tiles first, then adjoining margins; distant candle context is excluded.
    pub slices: Vec<(i64, i64)>,
    /// Leading tiles containing only the retained entry..exit interval, given extended budgets.
    pub trade_len: usize,
    /// How many leading entries of [`Self::slices`] cover [`ReplayWindow::focus_spans`].
    pub focus_len: usize,
}

/// Tile only the focus spans, leaving wider context as candles.
///
/// Retention clips this narrow range before paging. Within each focus span the trade's own part
/// comes first and its margins after, so a backward route starts at the exit and a forward route
/// at the entry, spending nothing on optional margins until the trade is complete. On a long
/// position the two spans' trade parts both precede any margin: the exit's first on a backward
/// route, the entry's first on a forward one. Completed prefixes of one span remain contiguous,
/// including long trades spanning several tiles and the later switch to the opposite margin.
///
/// Args:
///     window: The trade and its candle context.
///     route: Determines the query cap and paging direction.
///     earliest_ms: Optional retention boundary, applied before splitting the trade and margins.
///     intent: Which margin goes first on a forward route — see [`ReplayIntent`].
///
/// Returns:
///     Non-overlapping tiles in fetch order, with the protected trade prefix counted separately.
pub fn tick_plan(
    window: ReplayWindow,
    route: TradeRoute,
    earliest_ms: Option<i64>,
    intent: ReplayIntent,
) -> TickPlan {
    let span = match route.max_query_ms() {
        Some(cap) if cap > 0 => TICK_SLICE_MS.min(cap),
        _ => TICK_SLICE_MS,
    };
    let (_, focus_to) = window.focus();

    // The trade itself is the one thing worth fetching; a route whose retention does not even
    // reach the trade has nothing this plan can usefully prioritise.
    if let Some(earliest) = earliest_ms {
        if focus_to < earliest {
            return TickPlan {
                slices: Vec::new(),
                trade_len: 0,
                focus_len: 0,
            };
        }
    }
    let clip_from = |from: i64| match earliest_ms {
        Some(earliest) => from.max(earliest),
        None => from,
    };

    let backward = route.walks_backward();
    let tiles = |from_ms, to_ms, reverse| {
        let mut slices = time_slices(
            ReplayWindow {
                from_ms: clip_from(from_ms),
                to_ms,
                ..window
            },
            Some(span),
        );
        if reverse {
            slices.reverse();
        }
        slices
    };
    // Each focus span splits into its trade part and the margins outside the position; a span
    // that holds only one end of a long position simply has an empty margin on the other side.
    // The trade part reaches `pad` outside the position — nothing for a chart, the model's
    // run-up and tail for a model ([`ReplayIntent::trade_pad_ms`]).
    let mut focus: Vec<(i64, i64)> = window.focus_spans().spans().to_vec();
    if backward {
        focus.reverse();
    }
    let pad = intent.trade_pad_ms();
    let trade_from = window.open_ms.saturating_sub(pad);
    let trade_to = window.close_ms.saturating_add(pad);
    let mut slices = Vec::new();
    for &(focus_from, focus_to) in &focus {
        slices.extend(tiles(
            trade_from.max(focus_from),
            trade_to.min(focus_to),
            backward,
        ));
    }
    let trade_len = slices.len();
    // The margins keep the single-focus order — a backward route walks the lead before the
    // trail, a forward one the trail before the lead — across both spans of a long position. A
    // model's request walks the lead first on either: the lead tiles are reversed, so the
    // coverage still grows away from the trade in one stretch.
    let mut lead = Vec::new();
    let mut trail = Vec::new();
    for &(focus_from, focus_to) in &focus {
        lead.extend(tiles(
            focus_from,
            trade_from.saturating_sub(1).min(focus_to),
            true,
        ));
        trail.extend(tiles(
            trade_to.saturating_add(1).max(focus_from),
            focus_to,
            false,
        ));
    }
    if backward || intent.lead_first() {
        slices.extend(lead);
        slices.extend(trail);
    } else {
        slices.extend(trail);
        slices.extend(lead);
    }
    let focus_len = slices.len();
    TickPlan {
        slices,
        trade_len,
        focus_len,
    }
}

/// Why one request did not produce rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchError {
    /// The venue does not know this symbol. Permanent for this market; retrying cannot help.
    UnknownSymbol,
    /// The requested time range has expired; this does not refuse the host gate.
    OutOfRetention,
    /// Transport, service, or malformed-response failure that may recover.
    Transient(String),
    /// Invalid request parameters or range; retrying this job cannot repair the request.
    RequestFault(String),
    /// HTTP 429 or 418. The wait is the venue's `Retry-After` when `retry_after_s` is `Some`,
    /// and the gate's backoff curve otherwise. Recorded on the gate by the worker, not here.
    Throttled {
        /// Parsed `Retry-After` seconds, or `None` when the header was missing or not an integer.
        retry_after_s: Option<u32>,
        /// Short ASCII diagnostic, including the status.
        diagnostic: String,
    },
}

impl std::fmt::Display for FetchError {
    /// Keep venue diagnostics readable when a poll propagates the typed error.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownSymbol => f.write_str("unknown symbol"),
            Self::OutOfRetention => f.write_str("range out of retention"),
            Self::Transient(text) | Self::RequestFault(text) => f.write_str(text),
            Self::Throttled { diagnostic, .. } => f.write_str(diagnostic),
        }
    }
}

impl std::error::Error for FetchError {}

/// Continuation token for one public-trade page.
///
/// SIX variants, because the venues genuinely paginate five ways and abusing one venue's
/// semantics for another silently truncates a window: Binance walks forward by aggregate-trade
/// id; OKX and Bitget walk BACKWARD by trade id; Gate spot walks by 1-based `page`; Gate
/// futures walks BACKWARD by time, its `to` moved onto the oldest row seen and the rows already
/// taken told apart by trade id — and drains by `offset` the one second a time cursor cannot
/// enter, a second holding more prints than a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TradeCursor {
    /// Binance: next aggregate-trade id to ask for, walking forward.
    FromId(u64),
    /// Timestamp-bound `after` cursor. No current trade route emits it; OKX switches to
    /// [`Self::LessThanId`] after its initial timestamp-bound request.
    AfterMs(i64),
    /// Bitget: next `idLessThan` bound, walking backward.
    LessThanId(u64),
    /// Gate spot: next 1-based page number.
    Page(u32),
    /// Gate futures: the next page is asked up to the second of `boundary_ms` (the oldest
    /// print of the page before), and every row whose id is at or above `below_id` — the
    /// oldest id that page took — is one it already holds. The endpoint's own `offset` is NOT
    /// a cursor: under back-to-back requests it answered the same page for two offsets and
    /// skipped one for the next (measured 2026-09-21 on GSTOCKBSC_USDT, five requests 100
    /// rows apart came back as rows 0, 100, 100, 300, 300, then 500), and `last_id` is ignored
    /// with `from`/`to` and empty without them.
    Before { boundary_ms: i64, below_id: u64 },
    /// Gate futures, inside ONE second that holds more prints than a page: `from`/`to` pinned
    /// to that second and `offset` moved by the venue's row count — the one place `offset` is
    /// used, because within a single second's rows it answered the same contiguous ids on
    /// every probe, newest first (2026-09-21, AKE_USDT second 1789811988 with 1 451 prints:
    /// offsets 0 and 1000 answered ids 28266599..28265600 and 28265599..28265149), where
    /// across a window it did not. `below_id` is the boundary the drain began at and does not
    /// move: rows at or above it are held from before, and a filter that followed the pages
    /// down would drop the drain's own rows if the venue ever answered them oldest first.
    /// `low_id` is the lowest id the drain took, for the boundary the walk resumes by time
    /// from. A short page ends the drain and the walk goes back to time, up to that second's
    /// own start.
    Within {
        second_s: i64,
        offset: u32,
        below_id: u64,
        low_id: u64,
    },
}

/// One fetched page of public trades.
#[derive(Clone, Debug)]
pub struct TradePage {
    /// Rows in the vendor's OWN order — never sorted here. The global ascending sort and window
    /// clip belong to the host tick stage, after every page of a stage is in.
    pub ticks: Vec<Tick>,
    /// Continuation, Some ONLY when this page was FULL and the window is not yet covered.
    ///
    /// A full Gate futures page is NEVER accepted as complete: that endpoint truncates silently
    /// at `limit` with no error, so a full page means "ask again", never "that was all" — and
    /// a full page that cannot be asked again (every row already taken) is a refusal, not a
    /// `None` here.
    pub next: Option<TradeCursor>,
}

/// Why a tick stage stopped, logged for partial harvests as well as empty abandonments.
///
/// `Cancelled` throws away whatever was collected because the window itself closed. Every other
/// stop serves a non-empty harvest instead of abandoning it; see [`paginate_ticks`]. Budget
/// and deadline stops with paid-for rows log their reason and covered span once before returning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickAbandon {
    Cancelled,
    Deadline,
    Transient,
    Empty,
    UnknownSymbol,
    /// A deterministic request rejection settles this job without refusing the host.
    RequestFault,
    /// The venue rejected the requested time range without refusing its host.
    OutOfRetention,
    OverPageBudget,
    /// A non-focus tile would exceed the retained tick allowance.
    OverTickBudget,
    /// The stage's own [`TickObserver::claim`] was refused: an active refusal is already
    /// recorded for this host by some other request, and the tick stage must respect it rather
    /// than send anyway on the strength of a candle stage's claim that already cleared.
    RateLimited,
}

/// What one tick stage's walk produced when it did produce something.
#[derive(Debug)]
pub struct TickHarvest {
    /// Ticks collected, in the vendor's own per-page order within each slice — the global sort
    /// and the clip to [`Self::covered`] both happen in `serve_ticks` after this returns, so a
    /// test can hand in DESCENDING pages and observe that the SORT, not the pagination, is what
    /// fixes them.
    pub ticks: Vec<Tick>,
    /// The stretches [`Self::ticks`] is guaranteed exhaustive over — `serve_ticks` clips to
    /// these rather than to the request window, since a walk cut short still holds a complete
    /// answer for the slices it actually finished. One stretch per contiguous group of completed
    /// tiles: a long position's plan walks the entry's and the exit's neighbourhoods, and a
    /// residual plan's completed tiles may be separated by stretches the store already held —
    /// those are bridged by `serve_ticks` over the store, never here.
    pub covered: Coverage,
    /// Whether every slice of the plan was walked to completion.
    pub complete: bool,
    /// Whether the walk stopped because the venue itself refused (`Transient`/`UnknownSymbol`),
    /// as opposed to our own budget or the caller cancelling — see `serve_ticks`'s gate-clear.
    pub venue_refused: bool,
    /// Why the walk stopped short, when it did; `None` for a walk that finished its plan. The
    /// gate reads it: only a `Transient` stop is a refusal to back off from.
    pub stop: Option<TickAbandon>,
}

/// What one tick stage's walk produced.
///
/// `Ready` carries the harvest exactly as walked; `Abandoned` carries the reason nothing usable
/// resulted. See [`TickHarvest`] and [`TickAbandon`].
#[derive(Debug)]
pub enum TickVerdict {
    Ready(TickHarvest),
    Abandoned(TickAbandon),
}

/// Records the gate calls one tick stage makes, so a test can assert exactly one claim per stage
/// and exactly one pace per fetched page, without a network or a real gate.
///
/// `claim` is a REAL check of the host's refusal history rather than a trust in the candle
/// stage's: that stage ran before this one and may have been answered from a cache without
/// asking the gate at all, so a tick stage that skipped the check would send its bounded
/// requests blind to a refusal recorded for this host by any other request — the exact
/// escalation-to-ban path the shared replay gate exists to prevent.
pub trait TickObserver {
    fn claim(&mut self, host: &str) -> Result<(), u32>;
    fn pace(&mut self, host: &str);
    /// Whether a page that already came back closed this host for further sends.
    ///
    /// The opening [`Self::claim`] is the one check a stage owes before it sends anything.
    /// This one is the stop a response just installed — a used-weight header over 75%, or a
    /// 429 whose wait was recorded by the fetch — so the next page is not sent into it. A
    /// test double that never records such a stop leaves the default, which is open.
    ///
    /// Args:
    ///     host: The route's host, ignored by a double that has no gate.
    ///
    /// Returns:
    ///     `true` when another page must not be sent.
    fn host_closed(&mut self, _host: &str) -> bool {
        false
    }
    /// Publish the completed stretches so far without claiming unfetched time between tiles.
    fn progress(&mut self, _ticks: &[Tick], _covered: &Coverage) {}
}

/// Walk every tile of one tick stage's [`TickPlan`], paginating each with the venue's own cursor,
/// until the plan is exhausted or a stop condition is reached — and, unlike a candle job, a stop
/// never discards what was already collected except when the window itself closed.
///
/// `fetch` is the injected seam — no network, no clock, no gate inside this function, which is
/// what makes it testable with a fake fetcher and a fake [`TickObserver`].
///
/// The loop rule, in order of precedence (D2-2, replacing this function's earlier design in
/// full):
/// - [`cancelled`] stops EVERYTHING, always, and discards whatever was collected — the window is
///   gone and there is no one left to serve it to.
/// - The normal deadline and page budget cannot interrupt the leading trade-only tiles. These
///   use the bounded trade deadline and [`TRADE_PAGE_BUDGET`] allowance instead. After the trade
///   completes, normal limits apply immediately, before any optional margin is requested.
///   Hard stops retain the truthful partial harvest even if the entire trade could not fit.
/// - A venue's own answer — `Transient`/`UnknownSymbol` — also stops the walk rather than the
///   whole stage, and marks the harvest [`TickHarvest::venue_refused`], so `serve_ticks` knows
///   not to clear a refusal the venue just gave it.
/// - A deterministic `RequestFault` stops only this job and keeps any paid-for tape, without
///   setting `venue_refused` or changing the shared host's refusal history.
/// - The FOCUS tiles (the leading [`TickPlan::focus_len`] entries) are never truncated by the
///   tick budget: it is checked only around a NON-focus tile, before it starts and again once it
///   finishes, so a tile is walked whole or not at all — never cut mid-body.
/// - Every page is clipped to the SLICE it was fetched for before it is counted toward any budget
///   (D2-1): Binance's forward pager and OKX's backward one both routinely return a page that
///   overshoots its own slice edge, and [`Tick`] carries no exchange trade id, so an unclipped
///   overlap between two adjacent slices is undetectable once concatenated, not merely unnoticed.
///   The aggregate clip to [`TickHarvest::covered`] in `serve_ticks` is the OUTER bound and does
///   not replace this inner one.
/// - The verdict is one question: is the harvest empty? A non-empty one is always `Ready`,
///   whatever stopped the walk; only an empty one reaches [`TickVerdict::Abandoned`], carrying
///   whichever reason actually stopped it.
///
/// Args:
///     route: Which venue endpoint this stage answers.
///     plan: The window's own [`tick_plan`] output — tiles in fetch-priority order, with the
///         first [`TickPlan::focus_len`] of them being the trade's own focus.
///     tick_budget: Ceiling on the total ticks collected before a non-focus tile is skipped.
///     page_budget: Normal page ceiling; trade tiles get at least [`TRADE_PAGE_BUDGET`].
///     cancelled: Answers whether the requester's window has closed.
///     expired: Answers whether the deadline has passed; `true` selects the hard trade deadline.
///     observer: Records the `claim`/`pace` calls this stage makes.
///     fetch: Fetches one page for a given slice and cursor.
///
/// Returns:
///     The harvest, or the reason nothing was collected.
pub fn paginate_ticks<F, O>(
    route: TradeRoute,
    plan: &TickPlan,
    tick_budget: usize,
    page_budget: usize,
    cancelled: impl Fn() -> bool,
    expired: impl Fn(bool) -> bool,
    observer: &mut O,
    fetch: F,
) -> TickVerdict
where
    F: FnMut(i64, i64, Option<TradeCursor>) -> Result<TradePage, FetchError>,
    O: TickObserver,
{
    paginate_ticks_with_limit(
        route,
        plan,
        (TickLimit::FocusExempt(tick_budget), page_budget),
        cancelled,
        expired,
        observer,
        fetch,
    )
}

/// Replay completes focus tiles, whereas a headless poll obeys a hard retained-print limit.
pub(crate) enum TickLimit {
    FocusExempt(usize),
    Hard(usize),
}

/// Run either budget policy through the same admission, paging and transport path.
pub(crate) fn paginate_ticks_with_limit(
    route: TradeRoute,
    plan: &TickPlan,
    (limit, page_budget): (TickLimit, usize),
    cancelled: impl Fn() -> bool,
    expired: impl Fn(bool) -> bool,
    observer: &mut impl TickObserver,
    mut fetch: impl FnMut(i64, i64, Option<TradeCursor>) -> Result<TradePage, FetchError>,
) -> TickVerdict {
    let (tick_budget, hard) = match limit {
        TickLimit::FocusExempt(budget) => (budget, false),
        TickLimit::Hard(budget) => (budget, true),
    };
    let host = route.host();
    if plan.slices.is_empty() {
        return TickVerdict::Abandoned(TickAbandon::Empty);
    }
    if observer.claim(host).is_err() {
        return TickVerdict::Abandoned(TickAbandon::RateLimited);
    }
    let mut ticks: Vec<Tick> = Vec::new();
    let mut pages_fetched = 0usize;
    // Completed tiles, coalesced where they abut: one stretch while the walk stays contiguous,
    // two once it crosses to a long position's other neighbourhood.
    let mut covered = Coverage::none();
    let mut complete = true;
    let mut venue_refused = false;
    let mut stop_reason: Option<TickAbandon> = None;
    // The tile still being walked when a `break 'walk` fired mid-body — its own bounds, where its
    // rows begin in `ticks`, and the cursor most recently used for it — so its paid-for rows can
    // extend `covered` afterward rather than being reclaimed by the clip in `serve_ticks` (F2).
    // `None` whenever every stop happened BETWEEN tiles (or the walk was cancelled outright, which
    // returns before this is ever read).
    let mut interrupted: Option<(i64, i64, usize, Option<TradeCursor>)> = None;

    'walk: for (index, &(slice_from, slice_to)) in plan.slices.iter().enumerate() {
        let is_focus = index < plan.focus_len;
        let is_trade = index < plan.trade_len;
        // The tick budget never truncates a focus slice — checked only around a NON-focus one, so
        // a slice is whole or absent rather than cut mid-body. See the after-check below for the
        // other half of this rule.
        if (hard || !is_focus) && ticks.len() >= tick_budget {
            complete = false;
            stop_reason = Some(TickAbandon::OverTickBudget);
            break;
        }
        let start_len = ticks.len();
        let mut cursor: Option<TradeCursor> = None;
        loop {
            if cancelled() {
                // The window is gone; nothing collected so far is worth keeping.
                return TickVerdict::Abandoned(TickAbandon::Cancelled);
            }
            if expired(is_trade) {
                complete = false;
                stop_reason = Some(TickAbandon::Deadline);
                interrupted = Some((slice_from, slice_to, start_len, cursor));
                break 'walk;
            }
            let page_limit = if is_trade {
                page_budget.max(TRADE_PAGE_BUDGET)
            } else {
                page_budget
            };
            if pages_fetched >= page_limit {
                complete = false;
                stop_reason = Some(TickAbandon::OverPageBudget);
                interrupted = Some((slice_from, slice_to, start_len, cursor));
                break 'walk;
            }
            // A page that already came back over the IP's weight share stopped the host.
            // The first page was claimed before the loop; every later one has to look again,
            // or the walk keeps sending into a minute the header just closed. And every page once
            // it had its turn: another lane may have closed the host meanwhile.
            let closed = (pages_fetched > 0 && observer.host_closed(host)) || {
                observer.pace(host);
                observer.host_closed(host)
            };
            if closed {
                complete = false;
                stop_reason = Some(TickAbandon::RateLimited);
                interrupted = Some((slice_from, slice_to, start_len, cursor));
                break 'walk;
            }
            let page = match fetch(slice_from, slice_to, cursor) {
                Ok(page) => page,
                Err(FetchError::OutOfRetention) => {
                    complete = false;
                    stop_reason = Some(TickAbandon::OutOfRetention);
                    interrupted = Some((slice_from, slice_to, start_len, cursor));
                    break 'walk;
                }
                Err(FetchError::UnknownSymbol) => {
                    complete = false;
                    venue_refused = true;
                    stop_reason = Some(TickAbandon::UnknownSymbol);
                    interrupted = Some((slice_from, slice_to, start_len, cursor));
                    break 'walk;
                }
                Err(FetchError::Throttled { diagnostic, .. }) => {
                    // The fetch already recorded Retry-After or the weight stop. This arm
                    // must not look like a curve refusal: serve_ticks would replace that wait.
                    log::warn!(
                        target: "moon_core::market::trade_replay::worker::paging", "[x] trade-replay tick page limited on {} {}..{}: {diagnostic}",
                        host,
                        slice_from,
                        slice_to
                    );
                    complete = false;
                    stop_reason = Some(TickAbandon::RateLimited);
                    interrupted = Some((slice_from, slice_to, start_len, cursor));
                    break 'walk;
                }
                Err(FetchError::Transient(diagnostic)) => {
                    // The one place the venue's own words survive: the verdict carries only
                    // the class, and the gate backs the host off on it — a walk refused for a
                    // reason nobody can read is a backoff nobody can question.
                    log::warn!(
                        target: "moon_core::market::trade_replay::worker::paging", "[x] trade-replay tick page refused on {} {}..{}: {diagnostic}",
                        host,
                        slice_from,
                        slice_to
                    );
                    complete = false;
                    venue_refused = true;
                    stop_reason = Some(TickAbandon::Transient);
                    interrupted = Some((slice_from, slice_to, start_len, cursor));
                    break 'walk;
                }
                Err(FetchError::RequestFault(diagnostic)) => {
                    log::warn!(
                        target: "moon_core::market::trade_replay::worker::paging", "[x] trade-replay invalid tick request on {} {}..{}: {diagnostic}",
                        host,
                        slice_from,
                        slice_to
                    );
                    complete = false;
                    stop_reason = Some(TickAbandon::RequestFault);
                    interrupted = Some((slice_from, slice_to, start_len, cursor));
                    break 'walk;
                }
            };
            pages_fetched += 1;
            let mut rows = page.ticks;
            // D2-1: clip THIS page to the slice it was fetched for, before extending or counting
            // toward the budget — see this function's own doc comment for the vendor evidence.
            rows.retain(|t| {
                t.time_ms.is_finite()
                    && (t.time_ms as i64) >= slice_from
                    && (t.time_ms as i64) <= slice_to
            });
            let remaining = tick_budget.saturating_sub(ticks.len());
            if hard && (rows.len() > remaining || rows.len() == remaining && page.next.is_some()) {
                if matches!(cursor, Some(TradeCursor::Within { .. })) {
                    // Offset pages can start at either end of the second.
                    interrupted = Some((slice_from, slice_to, start_len, cursor));
                } else if let Some(span) = limit_page(
                    route,
                    (slice_from, slice_to),
                    &mut rows,
                    remaining,
                    page.next.is_some(),
                ) {
                    ticks.retain(|tick| {
                        !(slice_from..=slice_to).contains(&(tick.time_ms as i64))
                            || (span.0..=span.1).contains(&(tick.time_ms as i64))
                    });
                    ticks.extend(rows);
                    covered.add(span);
                } else {
                    ticks.truncate(start_len);
                }
                complete = false;
                stop_reason = Some(TickAbandon::OverTickBudget);
                break 'walk;
            }
            ticks.extend(rows);
            // The focus can require many pages. Show its already-walked span before the tile
            // completes, but do not publish non-focus tiles that a budget may later discard.
            if is_focus && page.next.is_some() {
                if let Some(span) = walked_span(
                    &covered,
                    (slice_from, slice_to),
                    &ticks[start_len..],
                    page.next,
                ) {
                    let mut so_far = covered.clone();
                    so_far.add(span);
                    observer.progress(&ticks, &so_far);
                }
            }
            match page.next {
                Some(next_cursor) => cursor = Some(next_cursor),
                None => break,
            }
        }
        // The slice's own pagination completed. For a non-focus slice only, a tick budget crossed
        // during it removes the WHOLE slice rather than leaving it half-drawn.
        if !is_focus && ticks.len() > tick_budget {
            ticks.truncate(start_len);
            complete = false;
            stop_reason = Some(TickAbandon::OverTickBudget);
            break;
        }
        covered.add((slice_from, slice_to));
        observer.progress(&ticks, &covered);
    }

    if ticks.is_empty() && (!hard || covered.is_empty()) {
        return TickVerdict::Abandoned(stop_reason.unwrap_or(TickAbandon::Empty));
    }
    // Add the interrupted tile's own paid-for stretch — the part of it its pagination direction
    // proves walked, see `walked_span` — so those rows are served rather than reclaimed by the
    // clip in `serve_ticks`. It coalesces with the completed stretch it abuts, or stands alone.
    if let Some((slice_from, slice_to, start, cursor)) = interrupted {
        if let Some(span) = walked_span(&covered, (slice_from, slice_to), &ticks[start..], cursor) {
            covered.add(span);
        }
    }
    if let Some(
        reason
        @ (TickAbandon::Deadline | TickAbandon::OverPageBudget | TickAbandon::OverTickBudget),
    ) = stop_reason
    {
        log::info!(
            target: "moon_core::market::trade_replay::worker::paging", "[x] trade-replay tick stage partial on {}: {reason:?}, covered={covered} ms, pages={pages_fetched}",
            host
        );
    }
    TickVerdict::Ready(TickHarvest {
        ticks,
        covered,
        complete,
        venue_refused,
        stop: stop_reason,
    })
}

/// Keep only whole milliseconds on the proven side of the first omitted print.
fn limit_page(
    route: TradeRoute,
    (from, to): (i64, i64),
    rows: &mut Vec<Tick>,
    remaining: usize,
    more: bool,
) -> Option<(i64, i64)> {
    // A nonterminal Gate Spot page does not establish a chronological frontier.
    if route == TradeRoute::GateSpotTrades && more {
        return None;
    }
    let reverse = route.walks_backward();
    rows.sort_by(|a, b| {
        let order = a.time_ms.total_cmp(&b.time_ms);
        if reverse { order.reverse() } else { order }
    });
    let cut = rows.get(remaining).or_else(|| rows.last())?.time_ms as i64;
    let span = if reverse {
        (cut.checked_add(1)?, to)
    } else {
        (from, cut.checked_sub(1)?)
    };
    rows.retain(|tick| (span.0..=span.1).contains(&(tick.time_ms as i64)));
    (span.0 <= span.1).then_some(span)
}

/// The stretch of a partly walked tile its rows prove exhaustive, or `None` when nothing can be
/// said.
///
/// Within one slice a paginated run is contiguous, but its direction is per-venue: Binance's
/// `FromId` cursor walks FORWARD from the tile's own `slice_from`, so the rows so far are every
/// print from that edge to the last one seen. Bitget/OKX and Gate futures walk backward.
/// Gate futures can split a millisecond across pages and drain a dense second in either
/// order. Keep the unfinished millisecond or second open for the next walk.
/// Gate spot's `Page` cursor carries an UNDOCUMENTED order (`venue_caps.rs`), so its
/// rows prove nothing while a completed stretch exists to keep honest — and only when NO slice
/// completed at all does the observed extent of the rows stand in, which can only UNDER-state
/// true coverage, never claim more than was walked (D2-2). `AfterMs` is treated as undocumented:
/// no current route emits it, so there is no evidence for which edge it walks from.
///
/// Args:
///     covered: The stretches completed so far.
///     slice: The interrupted tile's own bounds.
///     rows: The rows fetched for it so far.
///     cursor: The cursor most recently used for it.
///
/// Returns:
///     The proven stretch, to be added to `covered` — it coalesces with the stretch it abuts
///     or stands alone, so no unwalked ground is ever claimed either way.
fn walked_span(
    covered: &Coverage,
    slice: (i64, i64),
    rows: &[Tick],
    cursor: Option<TradeCursor>,
) -> Option<(i64, i64)> {
    let first = rows.first()?;
    let suffix = |start: i64| (start <= slice.1).then_some((start.max(slice.0), slice.1));
    match cursor {
        Some(TradeCursor::Before { boundary_ms, .. }) => {
            return suffix(boundary_ms.checked_add(1)?);
        }
        Some(TradeCursor::Within { second_s, .. }) => return suffix((second_s + 1) * 1_000),
        _ => {}
    }
    let (lo, hi) = rows.iter().fold(
        (first.time_ms as i64, first.time_ms as i64),
        |(lo, hi), t| (lo.min(t.time_ms as i64), hi.max(t.time_ms as i64)),
    );
    match cursor {
        Some(TradeCursor::FromId(_)) => Some((slice.0, hi)),
        Some(TradeCursor::LessThanId(_)) => Some((lo, slice.1)),
        _ if covered.is_empty() => Some((lo, hi)),
        _ => None,
    }
}

/// Expose the interrupted-page coverage calculation to host regression tests.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn walked_part(
    covered: &Coverage,
    slice: (i64, i64),
    rows: &[Tick],
    cursor: Option<TradeCursor>,
) -> Option<(i64, i64)> {
    walked_span(covered, slice, rows, cursor)
}
