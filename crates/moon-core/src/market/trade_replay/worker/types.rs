//! Replay request types, budgets, queues and tick observation.

use super::*;

pub(crate) use moon_market_record::fetch::paging::{
    TICK_BUDGET, TickAbandon, TickHarvest, TickObserver, TickVerdict,
};

/// Milliseconds per one-minute bar.
pub(super) const BAR_MS: i64 = 60_000;

/// Widest gap in cached bars still counted as coverage rather than a hole.
///
/// A quiet market legitimately has minutes with no trade at all, so demanding a bar per minute
/// would send every window to the network forever. Three bars is wide enough for a thin market and
/// narrow enough that a genuinely interrupted fetch is still recognised as incomplete.
pub(super) const MAX_GAP_BARS: i64 = 3;

/// Normal stage deadline; trade-only tick tiles use [`TRADE_DEADLINE`] instead.
///
/// The HTTP client bounds each REQUEST at fifteen seconds, which says nothing about a paginated
/// job: a wide window can be many requests, and without this a single slow venue would hold the
/// one worker — and therefore every later window — for minutes. On expiry the caller is told the
/// fetch is transient, which is true and retryable.
pub(super) const JOB_DEADLINE: Duration = Duration::from_secs(45);

/// Hard deadline for the position itself, so dense trades get priority without blocking forever.
pub(super) const TRADE_DEADLINE: Duration = Duration::from_secs(180);

/// How many answered windows the in-memory outcome cache remembers.
///
/// Small on purpose: this exists so a reopen costs nothing, not to be a history store. Each entry
/// holds one bounded window's rows.
pub(super) const OUTCOME_CACHE_LEN: usize = 8;

/// Ceiling on the total number of ticks AND per-second volume slots held across every remembered
/// entry.
///
/// A single entry can carry up to [`TICK_BUDGET`] ticks plus its `side_slots` — one per second the
/// run traded, unbounded by the tick budget since they are summed before thinning — and
/// [`OUTCOME_CACHE_LEN`] entries of that size would let the ring's own memory dwarf the point ring
/// it feeds. This bounds the ring independently of its entry count: eviction runs oldest-first,
/// exactly as the entry-count eviction does, and never touches the entry that was just inserted,
/// so one huge series is held rather than immediately discarded and re-fetched. Sized for the two
/// trade windows that can be open at once to both stay remembered, slots included — about 9 MB
/// at 24 bytes a tick when both are pumps at the full budget, and far less on an ordinary trade.
pub(super) const OUTCOME_CACHE_MAX_TICKS: usize = 4 * TICK_BUDGET;

/// Bounds WALL TIME on the single worker thread for one tick stage.
///
/// 60 pages at [`super::gate::ReplayGate::pace`]'s 100 ms floor plus a ~250 ms round trip is an
/// ORDER-OF-MAGNITUDE bound of a few tens of seconds, inside [`JOB_DEADLINE`] with room for a slow
/// venue. Not a precise figure: [`tick_plan`] now tiles the window into many small slices rather
/// than the one-or-two wide ones this constant was first sized against, and a quiet-market tile
/// still costs one round trip apiece, so the true page count for a given window depends on how
/// many tiles it takes as much as on how much data each holds.
/// Protected trade tiles use [`TRADE_PAGE_BUDGET`](moon_market_record::fetch::paging::TRADE_PAGE_BUDGET).
pub(super) const TICK_PAGE_BUDGET: usize = 60;

/// What one answered question is remembered as.
///
/// An authoritative EMPTY is an answer too, and a valuable one: a delisted or halted market
/// answers empty every time, so refetching it on each reopen spends the host's budget to learn
/// something already known.
// `Ready` owns the series a reopen draws. Boxing it allocates on every remembered answer.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub(super) enum Remembered {
    /// Rows to draw.
    Ready(TradeReplaySeries),
    /// The venue answered and its answer held nothing in this window.
    Empty,
}

/// What identifies one replay question, so an identical one is recognised on reopen.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct OutcomeKey {
    /// Directory venue the rows were fetched for, absent for an unlisted exchange.
    ///
    /// The host ALONE will not do, and the reason is not hypothetical. One host commonly answers
    /// both of a brand's markets — `api.bybit.com`, `api.gateio.ws` and `api.bitget.com` each do —
    /// while the exchange-native market name is frequently IDENTICAL across them: Bybit spot and
    /// Bybit linear are both `BTCUSDT`, and so are BitGet's two. Keyed on the host alone, a spot
    /// replay and a futures replay of the same pair over the same window are one entry, and
    /// whichever ran first serves the other its candles — or its authoritative `Empty`. The venue
    /// is what actually separates them, so it is what the key carries.
    pub(super) venue: Option<crate::venue::Venue>,
    /// Stable exchange identity also separates exchanges absent from the directory.
    pub(super) exchange: String,
    /// Host the rows came from, which is the rate-limit budget they were fetched under.
    pub(super) host: &'static str,
    /// Exchange-native market name.
    pub(super) market: String,
    /// Window the rows cover.
    pub(super) from_ms: i64,
    pub(super) to_ms: i64,
    /// Prints asked for around the position ([`ReplayWindow::margin_ms`]): the bar window above
    /// does not depend on it, so without this a settled answer fetched under one margin would be
    /// served unchanged after the Storage tab moved it.
    pub(super) margin_ms: i64,
    /// The long-position threshold ([`ReplayWindow::long_position_ms`]), for the same reason: it
    /// decides whether the prints were walked whole or as two ends.
    pub(super) long_position_ms: i64,
}

/// Which route, cache key and bar layer a queued tick stage answers.
///
/// Carried on [`TickJob`] alongside the original [`TradeReplayRequest`] rather than re-derived
/// when the stage finally runs, so a stage queued behind a long line of candle jobs answers the
/// same question `serve` decided it should — never a re-lookup that could disagree. `candles` is
/// the exchange klines `serve` already composed for this window: carrying them here removes the
/// dependence on the outcome ring not having evicted this key's entry between the two jobs, and is
/// what lets a tick outcome keep the bar layer whole even where its own points, per
/// [`TradeReplaySeries::partial`], cover only part of the window.
#[derive(Clone, Debug)]
pub(crate) struct TickStage {
    /// Only desktop charts may extend REST retention or request bulk files.
    pub(super) desktop: bool,
    /// Previously published cache answer; every retry must retain at least this tick span.
    pub(super) baseline: Option<TradeReplaySeries>,
    /// Only the latest chart frame survives a panic. The window rejects candles alone
    /// after streaming starts, and the walk has not filed its prints yet.
    pub(super) progress: RefCell<Option<Box<TradeReplaySeries>>>,
    /// Public REST trade endpoint. When absent or past retention, the stage serves held tape
    /// and can fill missing coverage through an eligible daily archive.
    pub(super) route: Option<TradeRoute>,
    /// Daily public archive for focus portions beyond the REST route's reach.
    pub(super) archive: Option<super::venue_caps::ArchiveRoute>,
    /// The ring key this stage's answer replaces on success.
    pub(super) key: OutcomeKey,
    /// The exchange klines to carry forward as the bar layer of the eventual tick series.
    pub(super) candles: Vec<ChartCandle>,
    /// The bar-less candle answer this stage was queued behind ([`held_tape_stage`]), sent
    /// again when the tiles hold nothing for the focus, so the requester keeps that answer
    /// rather than an empty chart. `None` on every stage queued behind bars.
    pub(super) fallback: Option<TradeReplayOutcome>,
}

/// One unit of the coordinator's priority queue: native probes and captures.
/// Venue calls ([`TickJob`]) and held reads use independent lanes and readers.
pub(crate) enum Job {
    /// Boxed: a request with its wait is several times the size of the other units.
    Native(Box<(TradeReplayRequest, NativeWait)>),
    /// Copy the stretches of a just-closed trade out of the core's retained archive into the
    /// tile store and its disk — see [`CaptureRequest`] and [`capture_spans`]. The flag names
    /// the settle pass, the one that runs after the trail has printed and schedules nothing.
    Capture(CaptureRequest, Coverage, bool),
}

/// A trade that just closed on a connected core, whose prints the core's own retained archive
/// still holds — the moment they are cheapest to keep.
///
/// The archive is a bounded ring per market: a busy market keeps minutes, a quiet one hours.
/// Opened later, the same trade would find the ring already moved on and page the venue. So the
/// close itself is the trigger: what the trade's own window would ask for as ticks
/// ([`ReplayWindow::focus_spans`] — the position with its margins, or on a long position only
/// the two ends) is copied up to the exit at once, and the margin after the exit
/// ([`Self::margin_ms`], the focus's trail, which has not happened yet at close time) is copied
/// once it has, by a timed second pass. A terminal closed between the two loses only the trail,
/// which the next window fetches from the venue as a residual.
///
/// Filed with [`TileSource::Core`], which also says the quantities are coins.
pub struct CaptureRequest {
    /// Exchange addressing of the core that closed the trade.
    pub address: ReplayAddress,
    /// Exchange-native market name.
    pub market: String,
    /// The trade's entry, true-UTC milliseconds.
    pub open_ms: i64,
    /// The trade's exit, true-UTC milliseconds.
    pub close_ms: i64,
    /// Prints to copy around the trade, per end — [`super::margin_ms`] at close time, whose
    /// floor is the tuner's run-up and tail; see [`ReplayWindow::margin_ms`].
    pub margin_ms: i64,
    /// The long-position threshold at close time ([`super::long_position_ms`]): carried so the
    /// capture's first pass and its settle pass file the same shape whatever the Storage tab
    /// did between them; see [`ReplayWindow::long_position_ms`].
    pub long_position_ms: i64,
}

/// How long after the exit the settle pass waits past the margin: a few seconds for the core's
/// own feed to catch up to wall time.
pub(super) const CAPTURE_SETTLE_SLACK: Duration = Duration::from_secs(5);

/// A read of what the terminal ALREADY holds for a market over some stretches — the tiles in
/// memory and the disk behind them — with no venue and no core asked.
///
/// The Entry/Exit tuner's question: is this trade's window covered, and if so, hand me the
/// prints. Asked once per report row of a table, so it must cost a lock and a disk read, never
/// a page. It goes to an independent bounded reader pool, so captures and native waits cannot
/// hold up a table of rows while venue walks run on their lanes.
pub struct TickQuery {
    /// The exchange half of the tile key — [`ReplayAddress::exchange_key`].
    pub exchange_key: String,
    /// Exchange-native market name.
    pub market: String,
    /// The stretches asked for, ascending and disjoint.
    pub spans: Coverage,
    /// What a contract of the market's public route is worth, for prints held in contracts.
    pub tick_value: super::venue_caps::TickValue,
    /// Where the answer goes. A dead receiver is normal and is not an error.
    pub reply: Sender<TickAnswer>,
}

/// What the terminal holds for a [`TickQuery`].
#[derive(Clone, Debug, Default)]
pub struct TickAnswer {
    /// Every held print inside the covered stretches, ascending by time, sized in coins.
    pub ticks: Vec<Tick>,
    /// The parts of the asked stretches the held prints are exhaustive over. `contains` on it
    /// answers whether a window is covered; a hole inside a span means a fetch would be needed.
    pub covered: Coverage,
    /// Whether every disk read behind the answer succeeded. A read that failed or timed out
    /// leaves its stretch out of `covered` without proving it empty, so a caller that keeps a
    /// miss across reloads keeps only a settled one and asks again for the rest.
    pub settled: bool,
    /// Whether every quantity is in coins. `false`: some stretch was held in contracts, or in an
    /// unnamed unit, whose worth is not known, so no turnover may be summed from the prints.
    pub sized: bool,
}

/// What reaches the coordinator's one inbound channel.
pub(super) enum Inbound {
    Replay(TradeReplayRequest),
    Capture(CaptureRequest),
    /// A lane armed a native follow-up for a request it answered; the coordinator polls it.
    /// Boxed for the same reason as [`Job::Native`].
    NativeWait(Box<(TradeReplayRequest, NativeWait)>),
}

/// A candle answer's continuation, consumed off the candle lane.
pub(super) type TickJob = (TradeReplayRequest, TickStage);

/// The input of a host's candle lane.
pub(super) struct Lane {
    pub(super) tx: Sender<TradeReplayRequest>,
}

/// What a lane serves: one host's calls of one intent.
pub(super) type LaneKey = (&'static str, ReplayIntent);

/// The lane key of a request: the kline route's host — the budget every call of the request
/// is metered under (the trade route derives its host from the same table) — and the intent,
/// so a chart window and the tuner's batch on the same host walk side by side. A venue with no
/// route — or one the exchange directory does not know — answers without a call and shares one
/// idle lane per intent.
pub(super) fn lane_key(request: &TradeReplayRequest) -> LaneKey {
    (
        request
            .address
            .venue
            .and_then(kline_route)
            .map(|route| route.host())
            .unwrap_or(""),
        request.intent,
    )
}

/// One bounded native follow-up independent of public tick-route eligibility.
pub(crate) struct NativeWait {
    pub(super) fallback: TradeReplayOutcome,
    pub(super) next: Instant,
    pub(super) expires: Instant,
}

impl NativeWait {
    /// Keep the original terminal outcome so a timeout does not leave a loading caption behind.
    pub(super) fn new(fallback: TradeReplayOutcome, now: Instant) -> Self {
        Self {
            fallback,
            next: now + Duration::from_millis(500),
            expires: now + Duration::from_secs(30),
        }
    }

    /// Only a complete lead ends the wait early. At settlement or expiry keep any gain
    /// that leaves the already displayed tick intervals intact.
    pub(super) fn advance(
        &mut self,
        native: Option<TradeReplaySeries>,
        archives_settled: bool,
        now: Instant,
    ) -> Option<TradeReplayOutcome> {
        let required = match &self.fallback {
            TradeReplayOutcome::Ready(series) if series.source.is_ticks() => series.covered.clone(),
            _ => Coverage::none(),
        };
        let finished = archives_settled || now >= self.expires;
        if let Some(series) = native.filter(|series| {
            preserves_coverage(&series.covered, &required)
                && if finished {
                    series.covered != required
                } else {
                    covers_lead(series)
                }
        }) {
            let mut series = attach_context(series, &self.fallback);
            if let TradeReplayOutcome::Ready(previous) = &self.fallback {
                if !covers_lead(&series) && lead_status(previous.tick_status) {
                    series.tick_status = previous.tick_status;
                }
            }
            return Some(TradeReplayOutcome::Ready(series));
        }
        if finished {
            return Some(self.fallback.clone());
        }
        self.next = now + Duration::from_millis(500);
        None
    }
}

/// These venue outcomes explain a missing lead even when some prints are available.
pub(super) fn lead_status(status: TickStatus) -> bool {
    matches!(
        status,
        TickStatus::ArchivePending { .. }
            | TickStatus::RateLimited { .. }
            | TickStatus::Failed
            | TickStatus::NoRoute
    )
}

/// Pop every pending [`Job::Native`] before captures; oldest first within each kind.
///
/// Args:
///     queue: The coordinator's own pending-work deque.
///
/// Returns:
///     The next job to run, or `None` when the queue is empty.
pub(super) fn next_job(queue: &mut VecDeque<Job>) -> Option<Job> {
    if let Some(index) = queue.iter().position(|job| matches!(job, Job::Native(..))) {
        return queue.remove(index);
    }
    queue.pop_front()
}

/// Callback that publishes a tick snapshot to one replay window.
pub(super) type TickProgress<'a> = dyn FnMut(&[Tick], &Coverage) + 'a;

/// Bridges the pure [`TickObserver`] seam to the real [`ReplayGate`] for production use.
///
/// Holds its own `host` rather than trusting the one handed to each call: [`TickObserver`]'s
/// methods take `&str` so the pure seam stays free of a lifetime a test double has no reason to
/// carry, while [`ReplayGate::claim`] and [`ReplayGate::pace`] need the `'static` the route
/// itself already guarantees. Pinning it at construction resolves that without widening the
/// trait's parameter type.
pub(super) struct GateObserver<'a> {
    /// Entry and the time to leave the remaining hard allowance to the first tail.
    pub(super) tail: Option<(i64, Instant)>,
    pub(super) gate: &'a ReplayGate,
    /// Who asks: see [`ReplayIntent::priority`].
    pub(super) priority: gate::Priority,
    pub(super) host: &'static str,
    /// The route's own floor between pages — see `TradeRoute::page_interval`.
    pub(super) page_interval: Duration,
    /// Documented weight of one page, spent against the host's budget. Zero for a venue
    /// that is not on the Binance weight ledger.
    pub(super) page_weight: u32,
    pub(super) progress: &'a mut TickProgress<'a>,
}

impl TickObserver for GateObserver<'_> {
    /// Save a normal walk's worth of pages and time for an unpaid exit-side slice.
    fn yield_lead(&self, to_ms: i64, pages: usize) -> Option<TickAbandon> {
        let (entry, until) = self.tail?;
        if to_ms >= entry {
            return None;
        }
        if pages
            >= moon_market_record::fetch::paging::TRADE_PAGE_BUDGET.saturating_sub(TICK_PAGE_BUDGET)
        {
            return Some(TickAbandon::OverPageBudget);
        }
        (Instant::now() >= until).then_some(TickAbandon::Deadline)
    }

    fn claim(&mut self, _host: &str) -> Result<(), u32> {
        self.gate.claim(self.host, Instant::now())
    }

    fn pace(&mut self, _host: &str) {
        self.gate.pace_as(
            self.priority,
            self.host,
            self.page_interval,
            self.page_weight,
        );
    }

    /// The real gate, read without counting as the stage's opening claim.
    fn host_closed(&mut self, _host: &str) -> bool {
        self.gate.claim(self.host, Instant::now()).is_err()
    }

    /// Forward progress to this request's own reply channel.
    fn progress(&mut self, ticks: &[Tick], covered: &Coverage) {
        (self.progress)(ticks, covered);
    }
}

/// One replay request.
pub struct TradeReplayRequest {
    /// Exchange addressing resolved from the live source before the request was queued.
    pub address: ReplayAddress,
    /// Exchange-native market name, as the core reports it.
    pub market: String,
    /// The window to cover.
    pub window: ReplayWindow,
    /// Stable discriminator for the series this produces, so two open windows never collide.
    pub identity: u64,
    /// What a contract of the market's public route is worth — see
    /// [`super::venue_caps::TickValue`]. Decided by the requester from the core's market terms;
    /// the worker only applies it.
    pub tick_value: super::venue_caps::TickValue,
    /// Whether the tick stage may run at all. `false` asks for the bars alone: no exchange
    /// trade pages and no core archive read — the reader's switch for a slow venue. A tick
    /// series a previous request already fetched and remembered is still served: it costs
    /// nothing, and the switch is about not paying, not about not seeing.
    pub ticks: bool,
    /// Who is asking: decides the protected padding, whether a short answer waits for
    /// the core's archive, and whether the remembered-answer ring is read or written — see
    /// [`ReplayIntent`].
    pub intent: ReplayIntent,
    /// Set by the requester when its window closes; checked between pages.
    pub cancel: Arc<AtomicBool>,
    /// Where the answer goes. A dead receiver is normal and is not an error.
    pub reply: Sender<TradeReplayOutcome>,
}
