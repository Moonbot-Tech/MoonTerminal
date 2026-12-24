//! Fetch bounded catch-up jobs and group daily archives; the recorder alone files the results.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::{CatchupJob, Source, tail_only};
use crate::fetch::paging::{
    ReplayIntent, TICK_BUDGET, TickAbandon, TickLimit, TickObserver, TickPlan, TickVerdict,
    paginate_ticks_with_limit, tick_plan,
};
use crate::fetch::venue_caps::{ArchiveRoute, RETENTION_SAFETY_MS, TradeRoute};
use crate::fetch::{archive, gate, rest};
use crate::ids::{ArchiveKey, CORE_ARCHIVE_RETENTION_MS};
use crate::wire::CatchupFailReason;
use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::Tick;
use moon_tape_model::window::ReplayWindow;

/// Forty core asks at the five-second archive deadline bound a pass's core wait to 200 seconds.
pub const CORE_ASKS_PER_PASS: usize = 40;
const DAY_MS: i64 = 86_400_000;

/// A retained core query, with both bounds inclusive.
pub struct ArchiveSpan {
    pub market: String,
    pub from_ms: i64,
    pub to_ms: i64,
}

/// A core's archive reader operates on a stable value key and returns owned tape.
pub type ArchiveReader = std::sync::Arc<
    dyn Fn(&ArchiveKey, &ArchiveSpan) -> (Option<CoreReplayTicks>, bool) + Send + Sync,
>;

/// A stable address captured with its reader when the host listed the trade.
#[derive(Clone)]
pub struct CoreArchive {
    pub key: ArchiveKey,
    pub read: ArchiveReader,
}

/// One inclusive stretch and its captured core archive.
pub struct CoreSpanAsk {
    pub archive: CoreArchive,
    pub span: ArchiveSpan,
}

/// Optional transport override for synthetic passes.
pub type CoreSpanFetch =
    std::sync::Arc<dyn Fn(&CoreSpanAsk) -> (Option<CoreReplayTicks>, bool) + Send + Sync>;

/// One contiguous retained span from a single core; never assembled across unrelated donors.
pub struct CoreReplayTicks {
    /// Owned points, independent of future ring eviction or reconnects.
    pub ticks: Vec<Tick>,
    /// Observed retained bounds clipped to the requested window.
    pub covered: (i64, i64),
    /// True only when this donor's archive wait completed with an answer on the copied epoch.
    pub archive_answered: bool,
}

/// Page transport seam, identical to the public REST fetcher's route and slice contract.
pub type FetchRest = fn(
    TradeRoute,
    &str,
    i64,
    i64,
    Option<rest::TradeCursor>,
) -> Result<rest::TradePage, rest::FetchError>;
/// Archive transport seam returns only coverage actually completed by published days.
pub type FetchArchive = fn(
    ArchiveRoute,
    &str,
    &Coverage,
    u64,
) -> (Result<archive::ArchiveFill, archive::ArchiveError>, u64);

/// Refusal classification, independent of the recorder's wall-clock retry deadline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Retry,
    Permanent,
    Throttled,
}

/// Why a job failed: the reason the station counts, and the error's own text for its log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    pub reason: CatchupFailReason,
    pub detail: String,
}

impl Fault {
    fn new(reason: CatchupFailReason, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
        }
    }
}

/// Name a REST refusal from its error and the HTTP status its response published (0 when the
/// call never got a response, so a transport failure reads as the network's).
pub fn rest_fault(error: &rest::FetchError, status: u16) -> Fault {
    match error {
        rest::FetchError::UnknownSymbol => Fault::new(
            CatchupFailReason::Http,
            format!("unknown symbol, HTTP {status}"),
        ),
        rest::FetchError::OutOfRetention => {
            Fault::new(CatchupFailReason::Other, "range out of retention")
        }
        rest::FetchError::Throttled { diagnostic, .. } => {
            Fault::new(CatchupFailReason::Throttled, diagnostic.clone())
        }
        rest::FetchError::Transient(text) => {
            let reason = match status {
                0 => CatchupFailReason::Network,
                200..=299 => CatchupFailReason::Corrupt,
                _ => CatchupFailReason::Http,
            };
            Fault::new(reason, text.clone())
        }
        rest::FetchError::RequestFault(text) => Fault::new(
            CatchupFailReason::RequestFault,
            format!("request fault: {text}"),
        ),
    }
}

/// Name a paginator stop; a page error caught on the way explains a transient or unknown stop.
fn stop_fault(stop: Option<TickAbandon>, last: Option<Fault>) -> Fault {
    let other = |detail: &str| Fault::new(CatchupFailReason::Other, detail);
    match stop {
        Some(TickAbandon::Transient) => {
            last.unwrap_or_else(|| Fault::new(CatchupFailReason::Network, "transient failure"))
        }
        Some(TickAbandon::UnknownSymbol) => {
            last.unwrap_or_else(|| Fault::new(CatchupFailReason::Http, "unknown symbol"))
        }
        Some(TickAbandon::RequestFault) => {
            last.unwrap_or_else(|| Fault::new(CatchupFailReason::RequestFault, "request fault"))
        }
        Some(TickAbandon::RateLimited) => Fault::new(
            CatchupFailReason::Throttled,
            "host gate closed before the request",
        ),
        Some(TickAbandon::Deadline) => other("walk deadline passed"),
        Some(TickAbandon::OverPageBudget) => other("page budget spent"),
        Some(TickAbandon::OverTickBudget) => other("tick budget spent"),
        Some(TickAbandon::OutOfRetention) => other("range out of retention"),
        Some(TickAbandon::Cancelled) => other("walk cancelled"),
        Some(TickAbandon::Empty) | None => other("empty slice at the retention edge unconfirmed"),
    }
}

/// Name an archive refusal; a day missing past its publish delay is what `UnknownSymbol` means.
pub fn archive_fault(error: &archive::ArchiveError) -> Fault {
    use archive::ArchiveError as E;
    match error {
        E::NotPublished => Fault::new(CatchupFailReason::Other, "archive day not published yet"),
        E::UnknownSymbol => Fault::new(
            CatchupFailReason::ArchiveMissing,
            "archive day missing past its publish delay",
        ),
        E::Throttled { .. } => Fault::new(CatchupFailReason::Throttled, "archive host throttled"),
        E::NoRoom => Fault::new(
            CatchupFailReason::NoRoom,
            "disk reserve refused the archive",
        ),
        E::BudgetDeferred => {
            Fault::new(CatchupFailReason::Other, "archive response budget deferred")
        }
        E::Http(status) => Fault::new(CatchupFailReason::Http, format!("archive HTTP {status}")),
        E::Transient(text) => Fault::new(CatchupFailReason::Network, text.clone()),
        E::Corrupt(text) => Fault::new(CatchupFailReason::Corrupt, text.clone()),
    }
}

/// Paid-for coverage and ticks survive a partial walk or an archive refusal.
#[derive(Clone, Debug, Default)]
pub struct JobOutcome {
    pub file: Coverage,
    /// The part of `file` a core answered. Its prints count coins where the exchange's own route
    /// counts contracts, so the two are never filed under one source.
    pub core: Coverage,
    pub ticks: Vec<Tick>,
    pub failure: Option<Failure>,
    /// Why `failure` happened; set whenever it is.
    pub fault: Option<Fault>,
    /// Bytes returned by this archive fetch, including failed or partially completed bodies.
    pub archive_bytes: u64,
    /// Keep the pager's verdict for archive fallback and typed headless poll errors.
    pub(crate) rest_stop: Option<TickAbandon>,
    /// A per-day unknown result becomes permanent only after every requested day agrees.
    archive_unknown: bool,
    /// Unpublished days and budget admission waits are not failed download attempts.
    waiting: bool,
}

/// Pace and stop catch-up pages against the same process-wide host budgets as terminal replay.
struct CatchupObserver<'a> {
    gate: &'a gate::ReplayGate,
    route: TradeRoute,
}
impl TickObserver for CatchupObserver<'_> {
    /// Claim the route's stable host key before the first page.
    fn claim(&mut self, _: &str) -> Result<(), u32> {
        self.gate.claim(self.route.host(), Instant::now())
    }
    /// Spend the same request weight and minimum interval as the worker.
    fn pace(&mut self, _: &str) {
        self.gate.pace_weighted(
            self.route.host(),
            self.route.page_interval(),
            self.route.request_weight(),
        );
    }
    /// A response refusal stops further pages before their request is sent.
    fn host_closed(&mut self, _: &str) -> bool {
        self.gate.claim(self.route.host(), Instant::now()).is_err()
    }
}

/// Build an exact missing-only REST plan, preserving the paginator's slice priority and direction.
fn rest_plan(missing: &Coverage, route: TradeRoute, now_ms: i64) -> TickPlan {
    let Some((from, to)) = missing.hull() else {
        return TickPlan {
            slices: Vec::new(),
            trade_len: 0,
            focus_len: 0,
        };
    };
    // The planner already shaped the focus. This window admits every missing span before the
    // intersection below removes held islands, without re-reading mutable recording settings.
    let window = ReplayWindow {
        from_ms: from,
        to_ms: to,
        open_ms: from,
        close_ms: to,
        margin_ms: 0,
        long_position_ms: i64::MAX,
        over_budget: false,
    };
    let earliest = route.retention_ms().map(|retention| {
        now_ms
            .saturating_sub(retention)
            .saturating_add(RETENTION_SAFETY_MS)
    });
    let planned = tick_plan(window, route, earliest, ReplayIntent::Model);
    let backward = matches!(
        route,
        TradeRoute::OkxHistoryTrades | TradeRoute::BitgetSpotFills | TradeRoute::BitgetMixFills
    );
    let mut result = TickPlan {
        slices: Vec::new(),
        trade_len: 0,
        focus_len: 0,
    };
    for (index, &span) in planned.slices.iter().enumerate() {
        let clipped = Coverage::one(span).clip(missing);
        let mut slices = clipped.spans().to_vec();
        if backward {
            slices.reverse();
        }
        if index < planned.trade_len {
            result.trade_len += slices.len();
        }
        if index < planned.focus_len {
            result.focus_len += slices.len();
        }
        result.slices.extend(slices);
    }
    result
}

/// Run the real paginator through an offline page seam and settle its shared-gate verdict.
fn run_rest(
    job: &CatchupJob,
    route: TradeRoute,
    now_ms: i64,
    gate: &gate::ReplayGate,
    fetch: FetchRest,
) -> JobOutcome {
    poll_rest(
        RestPoll {
            market: &job.trade.market,
            missing: &job.missing,
            route,
            now_ms,
            max_ticks: None,
        },
        gate,
        fetch,
    )
}

/// Inputs shared by headless trade polls and the host's missing-span jobs.
pub(crate) struct RestPoll<'a> {
    pub market: &'a str,
    pub missing: &'a Coverage,
    pub route: TradeRoute,
    pub now_ms: i64,
    pub max_ticks: Option<usize>,
}

/// Fetch an exact set of missing stretches with the catch-up pager's shared admission and limits.
pub(crate) fn poll_rest(
    RestPoll {
        market,
        missing,
        route,
        now_ms,
        max_ticks,
    }: RestPoll<'_>,
    gate: &gate::ReplayGate,
    mut fetch: impl FnMut(
        TradeRoute,
        &str,
        i64,
        i64,
        Option<rest::TradeCursor>,
    ) -> Result<rest::TradePage, rest::FetchError>,
) -> JobOutcome {
    let plan = rest_plan(missing, route, now_ms);
    let mut observer = CatchupObserver { gate, route };
    let asked_at = Instant::now();
    let mut last = None;
    let limit = max_ticks.map_or(TickLimit::FocusExempt(TICK_BUDGET), TickLimit::Hard);
    let verdict = paginate_ticks_with_limit(
        route,
        &plan,
        (limit, 60),
        || false,
        |trade| asked_at.elapsed() >= Duration::from_secs(if trade { 180 } else { 45 }),
        &mut observer,
        |from, to, cursor| {
            let page =
                gate::absorb_page(gate, route.host(), fetch(route, market, from, to, cursor));
            if let Err(error) = &page {
                last = Some(rest_fault(error, rest::exchange_notice().status));
            }
            page
        },
    );
    let throttled = gate::settle_verdict(gate, route.host(), &verdict, asked_at);
    let stop = match &verdict {
        TickVerdict::Ready(harvest) => harvest.stop,
        TickVerdict::Abandoned(reason) => Some(*reason),
    };
    let mut outcome = match verdict {
        TickVerdict::Ready(harvest) => {
            let uncertain = edge_empty_slices(route, now_ms, &plan.slices, &harvest.ticks);
            JobOutcome {
                file: harvest.covered.minus(&uncertain),
                ticks: harvest.ticks,
                failure: harvest
                    .stop
                    .and_then(failure_from_stop)
                    .or_else(|| (!uncertain.is_empty()).then_some(Failure::Retry)),
                ..JobOutcome::default()
            }
        }
        TickVerdict::Abandoned(TickAbandon::Empty) => {
            let uncertain = edge_empty_slices(route, now_ms, &plan.slices, &[]);
            JobOutcome {
                file: Coverage::from_spans(plan.slices).minus(&uncertain),
                failure: (!uncertain.is_empty()).then_some(Failure::Retry),
                ..JobOutcome::default()
            }
        }
        TickVerdict::Abandoned(reason) => JobOutcome {
            failure: failure_from_stop(reason),
            ..JobOutcome::default()
        },
    };
    outcome.rest_stop = stop;
    if throttled {
        outcome.failure = Some(Failure::Throttled);
        outcome.fault = Some(
            last.filter(|fault| fault.reason == CatchupFailReason::Throttled)
                .unwrap_or_else(|| {
                    Fault::new(CatchupFailReason::Throttled, "host refused further pages")
                }),
        );
    } else if outcome.failure.is_some() {
        outcome.fault = Some(stop_fault(stop, last));
    }
    clip(&mut outcome, missing);
    outcome
}

/// Empty slices near a rolling retention edge cannot prove quiet tape even when another slice
/// returned prints; exclude each uncertain slice independently.
fn edge_empty_slices(
    route: TradeRoute,
    now_ms: i64,
    slices: &[(i64, i64)],
    ticks: &[Tick],
) -> Coverage {
    let Some(retention) = route.retention_ms() else {
        return Coverage::none();
    };
    let edge_day = now_ms.saturating_sub(retention).saturating_add(DAY_MS);
    Coverage::from_spans(slices.iter().copied().filter(|&(from, to)| {
        from < edge_day
            && !ticks.iter().any(|tick| {
                tick.time_ms.is_finite() && tick.time_ms >= from as f64 && tick.time_ms <= to as f64
            })
    }))
}

/// Convert paginator stops into permanent market refusals, hourly retries or pass stops.
fn failure_from_stop(reason: TickAbandon) -> Option<Failure> {
    match reason {
        TickAbandon::UnknownSymbol | TickAbandon::RequestFault => Some(Failure::Permanent),
        TickAbandon::RateLimited => Some(Failure::Throttled),
        TickAbandon::Empty => None,
        TickAbandon::Cancelled
        | TickAbandon::OutOfRetention
        | TickAbandon::Deadline
        | TickAbandon::Transient
        | TickAbandon::OverPageBudget
        | TickAbandon::OverTickBudget => Some(Failure::Retry),
    }
}

/// Keep only exhaustive missing stretches and their finite prints, never the whole returned hull.
fn clip(outcome: &mut JobOutcome, missing: &Coverage) {
    outcome.file = outcome.file.clip(missing);
    outcome.core = outcome.core.clip(missing);
    outcome
        .ticks
        .retain(|tick| tick.time_ms.is_finite() && outcome.file.contains_ms(tick.time_ms as i64));
    outcome
        .ticks
        .sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
}

/// Fetch one archive portion and classify content refusals separately from recoverable outages.
fn run_archive(
    job: &CatchupJob,
    route: ArchiveRoute,
    fetch: FetchArchive,
    budget: u64,
) -> JobOutcome {
    let (result, bytes) = fetch(route, &job.trade.market, &job.missing, budget);
    let mut outcome = match result {
        Ok(fill) => JobOutcome {
            waiting: (fill.covered.is_empty()
                && fill.deferred.is_none()
                && !tail_only(&job.missing, job.tail_start_ms))
                || matches!(
                    fill.deferred,
                    Some(
                        archive::ArchiveError::BudgetDeferred | archive::ArchiveError::NotPublished
                    )
                ),
            file: fill.covered,
            ticks: fill.ticks,
            fault: fill.deferred.as_ref().map(archive_fault),
            failure: fill.deferred.map(archive_failure),
            archive_bytes: bytes,
            ..JobOutcome::default()
        },
        Err(error) => JobOutcome {
            waiting: matches!(
                error,
                archive::ArchiveError::BudgetDeferred | archive::ArchiveError::NotPublished
            ),
            archive_unknown: error == archive::ArchiveError::UnknownSymbol,
            fault: Some(archive_fault(&error)),
            failure: Some(archive_failure(error)),
            archive_bytes: bytes,
            ..JobOutcome::default()
        },
    };
    clip(&mut outcome, &job.missing);
    outcome
}

/// Classify a deferred archive refusal after retaining all earlier completed days.
fn archive_failure(error: archive::ArchiveError) -> Failure {
    match error {
        archive::ArchiveError::UnknownSymbol => Failure::Permanent,
        archive::ArchiveError::Throttled { .. } => Failure::Throttled,
        archive::ArchiveError::NotPublished
        | archive::ArchiveError::Corrupt(_)
        | archive::ArchiveError::BudgetDeferred
        | archive::ArchiveError::NoRoom
        | archive::ArchiveError::Http(_)
        | archive::ArchiveError::Transient(_) => Failure::Retry,
    }
}

/// Partition missing tape at the REST boundary; archives receive only the older portion.
fn portions(
    job: &CatchupJob,
    now_ms: i64,
) -> (Option<TradeRoute>, Coverage, Option<ArchiveRoute>, Coverage) {
    match job.source {
        Source::Core => (None, Coverage::none(), None, Coverage::none()),
        Source::Rest(route) => (Some(route), job.missing.clone(), None, Coverage::none()),
        Source::Archive(route) => (None, Coverage::none(), Some(route), job.missing.clone()),
        Source::Both(rest, archive) => {
            let recent = rest.retention_ms().map_or_else(
                || job.missing.clone(),
                |retention| {
                    job.missing.clip(&Coverage::one((
                        now_ms
                            .saturating_sub(retention)
                            .saturating_add(RETENTION_SAFETY_MS),
                        i64::MAX,
                    )))
                },
            );
            let old = job.missing.minus(&recent);
            (Some(rest), recent, Some(archive), old)
        }
    }
}

/// Execute one job at an injected clock and gate, preserving paid-for REST tape on archive errors.
pub fn run_job_at(
    job: &CatchupJob,
    now_ms: i64,
    gate: &gate::ReplayGate,
    fetch_rest: FetchRest,
    fetch_archive: FetchArchive,
    core_fetch: Option<CoreSpanFetch>,
) -> JobOutcome {
    match job.source {
        Source::Core => JobOutcome::default(),
        Source::Rest(route) => run_rest(job, route, now_ms, gate, fetch_rest),
        Source::Archive(route) => run_archive(job, route, fetch_archive, u64::MAX),
        Source::Both(_, _) => {
            let mut outcome = JobOutcome::default();
            run_pass_with_core(
                vec![job.clone()],
                || now_ms,
                gate,
                (fetch_rest, fetch_archive, core_fetch),
                0,
                |job, now, gate, rest, archive| run_job_at(job, now, gate, rest, archive, None),
                |_, result| outcome = result.clone(),
            );
            outcome
        }
    }
}

/// Lightweight settlement metadata sent after all backfilled commands on the same queue.
pub struct FinishedJob {
    pub job: CatchupJob,
    pub failure: Option<Failure>,
    /// Why `failure` happened, for the pass summary and its log.
    pub fault: Option<Fault>,
    /// Incomplete work may count as failed unless only a host or budget deferred it.
    pub attempted: bool,
    /// Answered coverage must actually be held before an incomplete pass can finalise a tail.
    pub filed: Coverage,
}

/// Pass accounting includes deferred jobs so they remain pending until the next hourly retry.
pub struct PassResult {
    pub finished: Vec<FinishedJob>,
    pub archive_bytes: u64,
}

/// A route and native symbol identify the same public file across all account exchange keys.
type DayKey = (ArchiveRoute, String, i64);

/// Split exact missing stretches at UTC midnight, preserving holes within each day.
fn day_parts(route: ArchiveRoute, market: &str, spans: &Coverage) -> Vec<(DayKey, Coverage)> {
    let mut parts = std::collections::BTreeMap::<i64, Coverage>::new();
    for &(from, to) in spans.spans() {
        let mut day = from.div_euclid(DAY_MS).saturating_mul(DAY_MS);
        while day <= to {
            let end = day.saturating_add(DAY_MS - 1);
            parts
                .entry(day)
                .or_default()
                .add((from.max(day), to.min(end)));
            let next = day.saturating_add(DAY_MS);
            if next <= day {
                break;
            }
            day = next;
        }
    }
    parts
        .into_iter()
        .map(|(day, spans)| ((route, market.to_owned(), day), spans))
        .collect()
}

/// Execute venue sources first, then offer only still-missing retained tails to the core.
pub fn run_pass_with_core(
    jobs: Vec<CatchupJob>,
    now: impl Fn() -> i64,
    gate: &gate::ReplayGate,
    transports: (FetchRest, FetchArchive, Option<CoreSpanFetch>),
    already_downloaded: u64,
    run: impl Fn(&CatchupJob, i64, &gate::ReplayGate, FetchRest, FetchArchive) -> JobOutcome,
    mut file: impl FnMut(&CatchupJob, &JobOutcome),
) -> PassResult {
    let (fetch_rest, fetch_archive, core_fetch) = transports;
    let mut downloaded = already_downloaded;
    let mut groups = HashMap::<DayKey, (Coverage, usize)>::new();
    let mut fetched = HashMap::<DayKey, (JobOutcome, bool)>::new();
    let mut stopped_hosts = HashSet::new();
    let mut stopped_cores = HashSet::new();
    let mut core_asks = 0;
    let mut finished = Vec::new();
    let mut prepared = Vec::new();
    for job in jobs {
        let now_ms = now();
        let (rest, recent, archive, mut old) = portions(&job, now_ms);
        let mut outcome = JobOutcome::default();
        let mut attempted = false;
        let mut deferred = false;
        let mut failed_fetch = false;
        if let Some(route) = rest.filter(|_| !recent.is_empty()) {
            let part = CatchupJob {
                missing: recent.clone(),
                source: Source::Rest(route),
                ..job.clone()
            };
            if stopped_hosts.contains(route.host()) {
                outcome.failure = Some(Failure::Retry);
                outcome.fault = Some(Fault::new(
                    CatchupFailReason::Throttled,
                    "host stopped earlier this pass",
                ));
                deferred = true;
            } else {
                let answer = run(&part, now_ms, gate, fetch_rest, fetch_archive);
                attempted = true;
                failed_fetch |= answer.failure.is_some();
                if answer.failure == Some(Failure::Throttled) {
                    stopped_hosts.insert(route.host());
                }
                if answer.rest_stop == Some(TickAbandon::OutOfRetention) && archive.is_some() {
                    for &span in recent.minus(&answer.file).spans() {
                        old.add(span);
                    }
                }
                merge(&mut outcome, answer);
            }
        }
        if let Some(route) = archive.filter(|_| outcome.failure != Some(Failure::Permanent)) {
            for (key, spans) in day_parts(route, &job.trade.market, &old) {
                for &span in spans.spans() {
                    let group = groups.entry(key.clone()).or_default();
                    group.0.add(span);
                    group.1 = prepared.len();
                }
            }
        }
        // File paid-for REST tape immediately so an archive wait cannot delay its preservation.
        if !outcome.file.is_empty() {
            file(&job, &outcome);
        }
        prepared.push((
            job,
            archive,
            old,
            outcome,
            attempted,
            deferred,
            failed_fetch,
        ));
    }
    for (
        consumer,
        (job, archive, old, mut outcome, mut attempted, mut deferred, mut failed_fetch),
    ) in prepared.into_iter().enumerate()
    {
        let mut all_unknown = !old.is_empty();
        if !matches!(outcome.failure, Some(Failure::Permanent)) {
            if let Some(route) = archive {
                for (key, spans) in day_parts(route, &job.trade.market, &old) {
                    if !fetched.contains_key(&key) {
                        let skipped = stopped_hosts.contains(route.host());
                        let answer = if skipped {
                            JobOutcome {
                                failure: Some(Failure::Retry),
                                fault: Some(Fault::new(
                                    CatchupFailReason::Throttled,
                                    "archive host stopped earlier this pass",
                                )),
                                ..JobOutcome::default()
                            }
                        } else {
                            let group = CatchupJob {
                                missing: groups[&key].0.clone(),
                                source: Source::Archive(route),
                                ..job.clone()
                            };
                            let answer = run_archive(&group, route, fetch_archive, u64::MAX);
                            attempted |= !answer.waiting;
                            downloaded = downloaded.saturating_add(answer.archive_bytes);
                            if answer.failure == Some(Failure::Throttled) {
                                stopped_hosts.insert(route.host());
                            }
                            answer
                        };
                        fetched.insert(key.clone(), (answer, skipped));
                    }
                    let (mut answer, skipped) = if groups[&key].1 == consumer {
                        fetched.remove(&key).expect("last archive consumer")
                    } else {
                        let (answer, skipped) = &fetched[&key];
                        (clipped_answer(answer, &spans), *skipped)
                    };
                    // Grouped days may serve both ordinary gaps and tail-only jobs.
                    if !skipped && answer.failure.is_none() && answer.file.is_empty() {
                        answer.waiting = !tail_only(&job.missing, job.tail_start_ms);
                    }
                    attempted |= !skipped && !answer.waiting;
                    all_unknown &= answer.archive_unknown && !skipped;
                    // One missing daily file does not refuse the trade's other requested days.
                    if answer.archive_unknown {
                        answer.failure = Some(Failure::Retry);
                    }
                    deferred |= skipped || answer.waiting;
                    failed_fetch |= !skipped && !answer.waiting && answer.failure.is_some();
                    clip(&mut answer, &spans);
                    merge(&mut outcome, answer);
                    if stopped_hosts.contains(route.host()) {
                        break;
                    }
                }
                if all_unknown && outcome.file.is_empty() {
                    outcome.failure = Some(Failure::Permanent);
                    outcome.fault = Some(archive_fault(&archive::ArchiveError::UnknownSymbol));
                }
            }
        }
        let mut core_missing = job.missing.minus(&outcome.file);
        if job.trade.venue.is_some() {
            core_missing = core_missing.clip(&Coverage::one((
                job.tail_start_ms.saturating_add(1),
                i64::MAX,
            )));
        }
        let mut core_filed = false;
        let mut core_unclean = false;
        if let Some(archive) = &job.trade.core {
            for &(from_ms, to_ms) in core_missing.spans() {
                let from_ms = from_ms.max(now().saturating_sub(CORE_ARCHIVE_RETENTION_MS));
                if from_ms > to_ms {
                    continue;
                }
                let skipped = if core_asks >= CORE_ASKS_PER_PASS {
                    Some("core asks budget spent this pass")
                } else if stopped_cores.contains(&job.trade.id.core) {
                    Some("core stopped earlier this pass")
                } else {
                    None
                };
                if let Some(detail) = skipped {
                    deferred = true;
                    merge(
                        &mut outcome,
                        JobOutcome {
                            failure: Some(Failure::Retry),
                            fault: Some(Fault::new(CatchupFailReason::Other, detail)),
                            ..JobOutcome::default()
                        },
                    );
                    continue;
                }
                attempted = true;
                let ask = CoreSpanAsk {
                    archive: archive.clone(),
                    span: ArchiveSpan {
                        market: job.trade.market.clone(),
                        from_ms,
                        to_ms,
                    },
                };
                core_asks += 1;
                let (answer, answered_miss) = match &core_fetch {
                    Some(fetch) => fetch(&ask),
                    None => (ask.archive.read)(&ask.archive.key, &ask.span),
                };
                if let Some(answer) = answer {
                    if !answer.archive_answered {
                        core_unclean = true;
                        failed_fetch = true;
                        stopped_cores.insert(job.trade.id.core);
                    }
                    let mut part = JobOutcome {
                        file: Coverage::one(answer.covered),
                        core: Coverage::one(answer.covered),
                        ticks: answer.ticks,
                        failure: (!answer.archive_answered).then_some(Failure::Retry),
                        fault: (!answer.archive_answered).then(|| {
                            Fault::new(CatchupFailReason::Other, "core archive wait did not answer")
                        }),
                        ..JobOutcome::default()
                    };
                    clip(&mut part, &Coverage::one((from_ms, to_ms)));
                    core_filed |= !part.file.is_empty();
                    merge(&mut outcome, part);
                } else if !(job.trade.venue.is_none() && answered_miss) {
                    stopped_cores.insert(job.trade.id.core);
                    failed_fetch = true;
                    merge(
                        &mut outcome,
                        JobOutcome {
                            failure: Some(Failure::Retry),
                            fault: Some(Fault::new(
                                CatchupFailReason::Network,
                                "core archive span unavailable",
                            )),
                            ..JobOutcome::default()
                        },
                    );
                }
            }
        }
        // Exhaustive core coverage repairs a venue refusal for the same missing stretch.
        if core_filed && !core_unclean && job.missing.minus(&outcome.file).is_empty() {
            outcome.failure = None;
            outcome.fault = None;
        }
        if core_unclean {
            // A late archive can still repair a venue refusal; ring-only tape is not final.
            outcome.failure = Some(Failure::Retry);
            outcome.fault = Some(Fault::new(
                CatchupFailReason::Other,
                "core archive wait did not answer",
            ));
        }
        clip(&mut outcome, &job.missing);
        if core_filed || !old.is_empty() || outcome.file.is_empty() {
            file(&job, &outcome);
        }
        finished.push(FinishedJob {
            job,
            failure: outcome.failure,
            fault: outcome.fault,
            attempted: attempted && (!deferred || failed_fetch),
            filed: outcome.file,
        });
        // A permanent REST refusal or stopped host can skip this job's archive walk entirely.
        // It must still release decoded days whose final consumer has just passed.
        fetched.retain(|key, _| groups[key].1 > consumer);
    }
    PassResult {
        finished,
        archive_bytes: downloaded,
    }
}

/// Whether missing tape includes an archive portion at the fixture's clock.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn needs_archive(job: &CatchupJob, now_ms: i64) -> bool {
    let (_, _, archive, old) = portions(job, now_ms);
    archive.is_some() && !old.is_empty()
}

/// Merge disjoint source portions without widening coverage across unwalked ground.
fn merge(into: &mut JobOutcome, mut part: JobOutcome) {
    into.archive_bytes = into.archive_bytes.saturating_add(part.archive_bytes);
    for &span in part.file.spans() {
        into.file.add(span);
    }
    for &span in part.core.spans() {
        into.core.add(span);
    }
    if into.ticks.is_empty() {
        into.ticks = part.ticks;
    } else {
        into.ticks.append(&mut part.ticks);
    }
    // The reason follows the failure that wins below; the first one named keeps a tie.
    if part.fault.is_some() && (into.fault.is_none() || rank(part.failure) > rank(into.failure)) {
        into.fault = part.fault;
    }
    into.failure = match (into.failure, part.failure) {
        (Some(Failure::Throttled), _) | (_, Some(Failure::Throttled)) => Some(Failure::Throttled),
        (Some(Failure::Permanent), _) | (_, Some(Failure::Permanent)) => Some(Failure::Permanent),
        (Some(Failure::Retry), _) | (_, Some(Failure::Retry)) => Some(Failure::Retry),
        (None, None) => None,
    };
}

/// Copy only this consumer's prints while preserving a grouped day for later consumers.
fn clipped_answer(answer: &JobOutcome, spans: &Coverage) -> JobOutcome {
    let file = answer.file.clip(spans);
    let ticks = answer
        .ticks
        .iter()
        .filter(|tick| tick.time_ms.is_finite() && file.contains_ms(tick.time_ms as i64))
        .cloned()
        .collect();
    JobOutcome {
        file,
        core: answer.core.clip(spans),
        ticks,
        failure: answer.failure,
        fault: answer.fault.clone(),
        archive_bytes: answer.archive_bytes,
        rest_stop: answer.rest_stop,
        archive_unknown: answer.archive_unknown,
        waiting: answer.waiting,
    }
}

/// Precedence of a failure when two source portions disagree, matching [`merge`].
fn rank(failure: Option<Failure>) -> u8 {
    match failure {
        None => 0,
        Some(Failure::Retry) => 1,
        Some(Failure::Permanent) => 2,
        Some(Failure::Throttled) => 3,
    }
}
