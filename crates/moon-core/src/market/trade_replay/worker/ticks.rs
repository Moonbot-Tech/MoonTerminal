//! Tick serving and progressive replay upgrades.

use super::super::archive::{self, ArchiveError};
use super::*;
use crate::station_api::TapeWant;

/// File one inclusive, raw station stretch with its original quantity source.
pub type StationPiece<'a> = dyn FnMut(i64, i64, Vec<Tick>, Option<TileSource>) + 'a;

/// The desktop supplies station transport. The replay lane owns coverage and storage.
type ChartStation = fn(TapeWant, &AtomicBool, &mut StationPiece<'_>) -> bool;

/// One queued request, dropped on backoff to release its exchange waiter.
type StationPull = Box<dyn FnOnce(ChartStation) -> bool + Send>;

/// One desktop transport. Queued pulls can outlive a window's exchange wait.
pub(super) struct Station {
    pub(super) enabled: fn() -> bool,
    queue: Sender<StationPull>,
}

impl Station {
    /// Share a single SSH reader and outage timer across all windows.
    pub(super) fn new(enabled: fn() -> bool, read: ChartStation) -> Self {
        let (queue, pulls) = mpsc::channel::<StationPull>();
        let start = std::thread::Builder::new()
            .name("trade-station".into())
            .spawn(move || {
                let mut next = Instant::now();
                for pull in pulls {
                    if Instant::now() < next {
                        continue;
                    }
                    let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pull(read)))
                        .unwrap_or(false);
                    if !ok {
                        next = Instant::now() + Duration::from_secs(600);
                    }
                }
            });
        if let Err(error) = start {
            log::warn!("[x] chart station reader unavailable: {error}");
        }
        Self { enabled, queue }
    }
}

/// Only the desktop installs the transport. Headless charts keep their original archive policy.
pub(super) static CHART_STATION: OnceLock<Arc<Station>> = OnceLock::new();

/// Install the desktop's blocking station reader before the first chart request.
pub fn set_chart_station(enabled: fn() -> bool, read: ChartStation) {
    let _ = CHART_STATION.set(Arc::new(Station::new(enabled, read)));
}

/// Ask for all missing stretches, including the position when the terminal was offline.
/// Each wait starts at enqueue time. Completion, backoff and panic all drop the signal.
pub(super) fn station_prefill(
    station: &Arc<Station>,
    job: TickJob,
    resume: &Sender<TickJob>,
    tiles: Arc<Mutex<TickTileStore>>,
    cache: Option<trade_cache::TradeCache>,
    budget: Duration,
) -> Option<TickJob> {
    let request = &job.0;
    let key = (request.address.exchange_key.clone(), request.market.clone());
    let focus = request.window.focus_spans();
    hydrate(&tiles, cache.as_ref(), &key, &focus);
    let spans = station_gaps(&tiles, &key, &focus);
    if spans.is_empty() || request.cancel.load(Ordering::Relaxed) {
        return Some(job);
    }
    let missing_lead = spans.iter().any(|&(from, _)| from < request.window.open_ms);
    let cancel = request.cancel.clone();
    let (done, finished) = mpsc::channel::<()>();
    let pull = move |read: ChartStation| {
        let _done = done;
        if cancel.load(Ordering::Relaxed) {
            return true;
        }
        // A previous pull or a REST page can have filled a queued request's gaps.
        let spans = station_gaps(&tiles, &key, &Coverage::from_spans(spans));
        spans.is_empty() || station_tape(&tiles, cache.as_ref(), &key, spans, &cancel, read)
    };
    if station.queue.send(Box::new(pull)).is_err() || !missing_lead {
        return Some(job);
    }
    // Send ownership only after thread creation succeeds. Neither thread owns the venue lane.
    let resume = resume.clone();
    let (send, receive) = mpsc::channel();
    if std::thread::Builder::new()
        .name("trade-station-wait".into())
        .spawn(move || {
            if let Ok(job) = receive.recv() {
                let _ = finished.recv_timeout(budget);
                ingress::queue_ticks(&resume, job);
            }
        })
        .is_err()
    {
        return Some(job);
    }
    send.send(job).err().map(|error| error.0)
}

/// Compute the holes separately at the two ends of long positions.
pub(super) fn station_gaps(
    tiles: &Mutex<TickTileStore>,
    key: &TileKey,
    focus: &Coverage,
) -> Vec<(i64, i64)> {
    let store = lock_tiles(tiles);
    focus
        .spans()
        .iter()
        .flat_map(|&(from, to)| store.gaps(key, from, to))
        .collect()
}

/// Accept only complete pieces inside the gaps requested from the station.
pub(super) fn station_tape(
    tiles: &Mutex<TickTileStore>,
    persisted: Option<&trade_cache::TradeCache>,
    key: &TileKey,
    spans: Vec<(i64, i64)>,
    cancel: &AtomicBool,
    read: ChartStation,
) -> bool {
    let allowed = Coverage::from_spans(spans.iter().copied());
    let want = TapeWant {
        exchange: key.0.clone(),
        market: key.1.clone(),
        spans,
    };
    read(want, cancel, &mut |start, end, ticks, source| {
        if start > end || !allowed.contains((start, end)) {
            return;
        }
        if let Some(cache) = persisted {
            cache.insert_from_station(&key.0, &key.1, start, end, ticks.clone(), source);
        }
        lock_tiles(tiles).insert(
            key.clone(),
            start,
            end,
            ticks,
            source.unwrap_or(TileSource::Station),
        );
    })
}

/// Clip only the fetch window. An exhaustive empty page blocks later captures over
/// the same span, so the unset tail must stay outside both the plan and the tiles.
pub fn settled_window(mut window: ReplayWindow, now_ms: i64) -> Option<ReplayWindow> {
    // The trade itself is already known. Give only its continuation time to settle.
    let mut through = now_ms.saturating_sub(CAPTURE_SETTLE_SLACK.as_millis() as i64);
    if window.close_ms <= now_ms {
        through = through.max(window.close_ms);
    }
    window.to_ms = window.to_ms.min(through);
    // Clock skew can leave us with pre-entry context alone.
    (window.to_ms >= window.open_ms).then_some(window)
}

/// A daily transport consumes the same gate and the chart deadline signal.
type DailyReader = fn(
    venue_caps::ArchiveRoute,
    &str,
    &Coverage,
    &ReplayGate,
    &AtomicBool,
) -> Result<archive::ArchiveFill, ArchiveError>;

/// Storage and daily archive dependencies shared by the candle and tick lanes.
pub(super) struct ReplayIo {
    pub(super) cache: fn() -> Option<trade_cache::TradeCache>,
    pub(super) budget: Duration,
    pub(super) daily: DailyReader,
}

impl Default for ReplayIo {
    /// Use the same interactive allowance for daily archives and other public files.
    fn default() -> Self {
        Self {
            cache: trade_cache::handle,
            budget: JOB_DEADLINE,
            daily: |route, market, spans, gate, stop| {
                archive::fill_cancellable(route, market, spans, gate, stop)
            },
        }
    }
}

/// Run one queued tick stage to completion.
///
/// The tile store answers first: the stage's plan is reduced to what no earlier window already
/// fetched ([`residual_plan`]), and only that remainder is walked — a window whose focus the
/// store holds whole sends nothing, claims no permit and paces nothing. Each frame combines
/// a snapshot of held rows with disjoint fresh prints before filing can evict an older tile.
/// Chart stages may also fill a lead beyond the REST route's retention from daily archives.
/// Trade-only tiles use a bounded extended allowance before optional focus margins are fetched.
///
/// Args:
///     agent: Shared HTTP client.
///     gate: Per-host pacing.
///     request: The original request this stage upgrades.
///     stage: Which route, cache key and bar layer this stage answers.
///     tiles: The worker's tile store.
///     io: Storage and bounded daily archive transport.
///
/// Returns:
///     `Ok(series)` carries the tick answer, including any partial coverage.
///     `Err(Some(status))` when the stage ended for a reason the window must print instead — the
///     caller composes that second outcome from [`TickStage::candles`] carrying `status`.
///     `Err(None)` only for a cancelled window, where the requester is already gone and nothing
///     more is sent.
pub(super) fn serve_ticks(
    agent: &ureq::Agent,
    gate: &ReplayGate,
    request: &TradeReplayRequest,
    stage: &TickStage,
    tiles: &Mutex<TickTileStore>,
    io: &ReplayIo,
) -> Result<TradeReplaySeries, Option<TickStatus>> {
    let persisted = (io.cache)();
    serve_ticks_with(
        |route, from, to, cursor| {
            rest::fetch_trades(agent, route, &request.market, from, to, cursor)
        },
        gate,
        request,
        stage,
        tiles,
        persisted.as_ref(),
        |route, market, spans, gate| match request.intent {
            ReplayIntent::Chart => archive::bounded_read(&request.cancel, io.budget, |stop| {
                (io.daily)(route, market, spans, gate, stop)
            }),
            ReplayIntent::Model => archive::fill(route, market, spans, gate),
        },
    )
}

/// Run the tick pipeline with injected page and archive transports behind the shared gate.
pub(super) fn serve_ticks_with(
    mut fetch_page: impl FnMut(
        TradeRoute,
        i64,
        i64,
        Option<rest::TradeCursor>,
    ) -> Result<rest::TradePage, rest::FetchError>,
    gate: &ReplayGate,
    request: &TradeReplayRequest,
    stage: &TickStage,
    tiles: &Mutex<TickTileStore>,
    persisted: Option<&super::trade_cache::TradeCache>,
    fetch_archive: impl FnOnce(
        venue_caps::ArchiveRoute,
        &str,
        &Coverage,
        &ReplayGate,
    ) -> Result<archive::ArchiveFill, ArchiveError>,
) -> Result<TradeReplaySeries, Option<TickStatus>> {
    // The archive may have arrived while other candle jobs had priority in the worker queue.
    // A native answer that still lacks the lead must not cancel the residual walk.
    let baseline_coverage = stage
        .baseline
        .as_ref()
        .map(|series| series.covered.clone())
        .unwrap_or_default();
    if !request.intent.files_core() {
        if let Some(mut series) = read_core(request, None).filter(|series| {
            covers_lead(series) && preserves_coverage(&series.covered, &baseline_coverage)
        }) {
            series.candles = stage.candles.clone();
            return Ok(series);
        }
    }
    let now_ms = crate::util::time::now_unix_ms_i64();
    let window = settled_window(request.window, now_ms).ok_or(Some(TickStatus::Failed))?;
    let key: TileKey = (request.address.exchange_key.clone(), request.market.clone());
    // Mini App charts on the station retain the original archive-only route.
    let daily = stage.archive.filter(|_| {
        request.intent == ReplayIntent::Model || stage.desktop || stage.route.is_none()
    });
    let files = request.address.venue.filter(|&venue| {
        stage.desktop
            && request.intent == ReplayIntent::Chart
            && venue_caps::archive_route(venue, &request.market).is_none()
            && venue_caps::bulk_route(venue, &request.market).is_some()
    });
    let chart_archive =
        request.intent == ReplayIntent::Chart && (daily.is_some() || files.is_some());
    let mut focus = if chart_archive && stage.route.is_none() {
        archive_chart_focus(window)
    } else {
        window.focus_spans()
    };
    // A native ring can bridge a long position's two ends. Keep the published middle in
    // the composition or the coverage guard would reject the newly recovered lead.
    for &span in baseline_coverage.spans() {
        focus.add(span);
    }
    // Compose what the tiles hold inside the focus, including prints just filed by the archive
    // step. With no usable tape, report the reason supplied by the stage.
    let serve_held = |none: TickStatus| {
        let (covered, runs, core_only) = {
            let store = lock_tiles(tiles);
            let covered = held_coverage(&store, &key, &focus, Coverage::none());
            if covered.is_empty() {
                return Err(Some(none));
            }
            let runs = read_coverage(&store, &key, &covered, request.tick_value);
            let core_only = store.only_core_prints(&key, &covered);
            (covered, runs, core_only)
        };
        let (ticks, side_slots) = flatten_runs(runs);
        if ticks.is_empty() {
            let status = if chart_archive && none == TickStatus::Failed && covered.covers(&focus) {
                TickStatus::NoTrades
            } else {
                none
            };
            return Err(Some(status));
        }
        let partial = !covered.contains((request.window.from_ms, request.window.to_ms));
        let (ticks, thinning) = fit_ticks_around(ticks, TICK_BUDGET, &request.window.raw_spans());
        let mut series = compose_ticks(
            request,
            request.address.venue,
            ticks,
            thinning,
            side_slots,
            partial,
            covered,
            stage.candles.clone(),
        );
        if core_only && request.intent == ReplayIntent::Chart {
            series.source = TradeReplaySource::CoreTicks;
        }
        // A later capture may widen what the tiles hold. Recheck on reopen.
        Ok(series)
    };
    // Re-derived rather than trusted from `tick_stage_for`'s own permissive pass: that check ran
    // BEFORE this stage was even queued, and a clock that could not be read then still cannot
    // prove the window is too old now, so the same `now_ms > 0` guard applies here.
    let earliest_ms = match now_ms > 0 {
        true => stage
            .route
            .and_then(|route| route.retention_ms())
            .map(|r| now_ms - r + venue_caps::RETENTION_SAFETY_MS),
        false => None,
    };
    // Persisted tape and the core ring precede the archive residual on both route paths.
    hydrate(tiles, persisted, &key, &focus);
    let held = held_coverage(&lock_tiles(tiles), &key, &focus, Coverage::none());
    if !held.covers(&focus) {
        // Only a model waits here. A chart observes late answers between pages and after
        // the walk, so a slow archive cannot delay its public request.
        let deadline = request
            .intent
            .files_core()
            .then(|| Instant::now() + crate::market::source::ARCHIVE_WAIT);
        file_core_into_tiles(&request.address, &request.market, &focus, tiles, |span| {
            request.address.history.capture_core_span(
                &request.address,
                &request.market,
                span.0,
                span.1,
                deadline,
            )
        });
        if request.intent == ReplayIntent::Chart && request.cancel.load(Ordering::Relaxed) {
            return Err(None);
        }
    }
    let old = match stage.route {
        None => focus.clone(),
        Some(_) => earliest_ms
            .map(|earliest| focus.minus(&Coverage::one((earliest, i64::MAX))))
            .unwrap_or_default(),
    };
    let mut archive_limited = None;
    let mut archive_pending = None;
    let mut archive_retry = false;
    let mut too_large = false;
    if daily.is_some() || files.is_some() {
        let held = held_coverage(&lock_tiles(tiles), &key, &focus, Coverage::none());
        let uncovered = if chart_archive {
            // A downloaded day also answers the position. Never throw that part away.
            old.minus(&held).clip(&archive_chart_focus(window))
        } else {
            old.minus(&held)
        };
        let missing = match daily {
            Some(route) => {
                archive_pending = archive::publication_pending(route, &uncovered, now_ms);
                archive_request(route, &uncovered, request.intent)
            }
            None => uncovered,
        };
        if !missing.is_empty() {
            if chart_archive && request.cancel.load(Ordering::Relaxed) {
                return Err(None);
            }
            let result = match (daily, files) {
                (Some(archive), _) => fetch_archive(archive, &request.market, &missing, gate),
                (_, Some(venue)) => archive::bounded_read(&request.cancel, JOB_DEADLINE, |stop| {
                    archive::chart_files(
                        venue,
                        &request.market,
                        &archive_chart_focus(window),
                        &missing,
                        now_ms,
                        stop,
                        Instant::now() + JOB_DEADLINE,
                    )
                }),
                _ => unreachable!("archive source checked above"),
            };
            let deferred = match result {
                Ok(fill) => {
                    let covered = fill.covered.clip(&missing);
                    let ticks = fill.ticks;
                    for &(from_ms, to_ms) in covered.spans() {
                        let inside: Vec<_> = ticks
                            .iter()
                            .copied()
                            .filter(|tick| {
                                tick.time_ms.is_finite()
                                    && tick.time_ms >= from_ms as f64
                                    && tick.time_ms <= to_ms as f64
                            })
                            .collect();
                        file_venue_ticks(tiles, persisted, &key, from_ms, to_ms, inside);
                    }
                    fill.deferred
                }
                Err(error) => Some(error),
            };
            if chart_archive && request.cancel.load(Ordering::Relaxed) {
                return Err(None);
            }
            match deferred {
                Some(ArchiveError::Throttled { retry_after_s }) => {
                    archive_limited = Some(TickStatus::RateLimited {
                        retry_in_s: retry_after_s
                            .or_else(|| {
                                daily.and_then(|route| {
                                    gate.refused_for(route.host(), Instant::now())
                                })
                            })
                            .unwrap_or(1),
                    });
                }
                Some(ArchiveError::BudgetDeferred) if chart_archive => too_large = true,
                Some(ArchiveError::NotPublished) => {
                    archive_pending.get_or_insert_with(|| archive::next_retry_at(now_ms));
                }
                Some(ArchiveError::Transient(_) | ArchiveError::Http(_)) if chart_archive => {
                    archive_retry = true;
                }
                _ => {}
            }
        }
    }
    let archive_status = archive_limited
        .or_else(|| {
            archive_pending
                .filter(|_| chart_archive || stage.route.is_none())
                .map(|retry_at_ms| TickStatus::ArchivePending { retry_at_ms })
        })
        .or_else(|| too_large.then_some(TickStatus::NoRoute))
        .or_else(|| archive_retry.then_some(TickStatus::Failed));
    if let Some(status) = archive_limited.filter(|_| !chart_archive || stage.route.is_none()) {
        return match serve_held(status) {
            Ok(mut series) => {
                series.tick_status = status;
                Ok(series)
            }
            Err(_) => Err(Some(status)),
        };
    }
    let Some(route) = stage.route else {
        let empty_status = archive_status.unwrap_or(if chart_archive {
            TickStatus::Failed
        } else {
            TickStatus::NoRoute
        });
        let held = serve_held(empty_status);
        if archive_retry && held.is_err() {
            let mut series = compose(request, request.address.venue, stage.candles.clone());
            series.tick_status = empty_status;
            return Ok(series);
        }
        return held.map(|mut series| {
            if let Some(status) = archive_status {
                series.tick_status = status;
            }
            series
        });
    };
    let deadline = Instant::now() + JOB_DEADLINE;
    let trade_deadline = deadline + (TRADE_DEADLINE - JOB_DEADLINE);
    let mut plan = tick_plan(window, route, earliest_ms, request.intent);
    let unfinished = request.intent == ReplayIntent::Chart
        && protect_chart_lead(&mut plan, request.window, now_ms);
    if plan.slices.is_empty() {
        // The FOCUS itself — the trade, not its optional context — lies entirely before
        // `earliest_ms`: nothing is left for the venue, and the tiles answer alone. With nothing
        // held either, this is reported as retention rather than as an empty venue answer.
        let deferred = archive_status.or_else(|| unfinished.then_some(TickStatus::Failed));
        let status = deferred.unwrap_or(TickStatus::OutOfRetention {
            retention_ms: route.retention_ms().unwrap_or(0),
        });
        return serve_held(status).map(|mut series| {
            if deferred.is_some() {
                series.tick_status = status;
            }
            series
        });
    }
    let residual = residual_plan(&plan, &lock_tiles(tiles), &key);
    // The one line that tells a neighbouring window apart from a reopen: the focus is the
    // window's own, the spans are what the store made of it. In milliseconds, not slices — a
    // held tile in the middle of a slice splits it into two residual spans, so a slice count
    // would read as "nothing held" exactly when something was.
    let span_ms = |slices: &[(i64, i64)]| -> i64 {
        slices
            .iter()
            .map(|(from_ms, to_ms)| to_ms - from_ms + 1)
            .sum()
    };
    let plan_ms = span_ms(&plan.slices);
    let residual_ms = span_ms(&residual.slices);
    log::info!(
        "[x] trade-replay tick stage {} focus={focus}: {} of {} ms held, {} ms in {} spans to fetch",
        request.market,
        plan_ms - residual_ms,
        plan_ms,
        residual_ms,
        residual.slices.len()
    );
    // A weight stop or a 429 cut the walk. A non-empty harvest is still served — the prints
    // were paid for — but it is not a settled tape: the tuner defers on RateLimited.
    let mut host_limited = false;
    // The reason the walk stopped without a harvest, when it did — what to print if the store
    // cannot stand in for it either.
    let mut abandoned: Option<TickAbandon> = None;
    let mut complete = true;
    // What this walk brought back, kept OUT of the store until the answer is composed: the
    // stretches it is exhaustive over — the seeds the served coverage grows from — and its
    // prints, clipped to them. An empty walk over a completed residual has stretches and no
    // prints.
    let mut harvest_coverage: Option<Coverage> = None;
    let mut harvest_ticks: Vec<Tick> = Vec::new();
    let mut display_only = false;
    if !residual.slices.is_empty() {
        let mut last_progress = None;
        let published_coverage = RefCell::new(baseline_coverage);
        let progress_key = key.clone();
        let mut publish_progress = |ticks: &[Tick], covered: &Coverage| {
            let now = Instant::now();
            if request.cancel.load(Ordering::Relaxed)
                || last_progress
                    .is_some_and(|last| now.duration_since(last) < Duration::from_millis(500))
            {
                return;
            }
            // The walk's own stretches, widened over the tiles that abut them: the second
            // window's stream shows what the first already fetched from the first snapshot on,
            // not only the remainder this walk is filling in.
            let (run, mut runs, fresh) = {
                let store = lock_tiles(tiles);
                let run = held_coverage(&store, &progress_key, &focus, covered.clone());
                let held = read_coverage(&store, &progress_key, &run, request.tick_value);
                let fresh = covered.minus(&held_coverage(
                    &store,
                    &progress_key,
                    &focus,
                    Coverage::none(),
                ));
                (run, held, fresh)
            };
            if !preserves_coverage(&run, &published_coverage.borrow()) {
                return;
            }
            runs.push(fetched_run(
                ticks
                    .iter()
                    .copied()
                    .filter(|tick| {
                        let time_ms = tick.time_ms as i64;
                        fresh.contains_ms(time_ms) && run.contains_ms(time_ms)
                    })
                    .collect(),
                request.tick_value,
            ));
            let (points, side_slots) = flatten_runs(runs);
            if points.is_empty() {
                return;
            }
            let (points, thinning) =
                fit_ticks_around(points, TICK_BUDGET, &request.window.raw_spans());
            let mut series = compose_ticks(
                request,
                request.address.venue,
                points,
                thinning,
                side_slots,
                true,
                run.clone(),
                Vec::new(),
            );
            series.tick_status = TickStatus::Streaming;
            // The stage already owns the candle layer needed on failure.
            let frame = (request.intent == ReplayIntent::Chart).then(|| Box::new(series.clone()));
            series.candles = stage.candles.clone();
            if request
                .reply
                .send(TradeReplayOutcome::Ready(series))
                .is_ok()
            {
                last_progress = Some(now);
                *stage.progress.borrow_mut() = frame;
                *published_coverage.borrow_mut() = run;
            }
        };
        let mut observer = GateObserver {
            tail: (request.intent == ReplayIntent::Chart
                && residual
                    .slices
                    .iter()
                    .any(|&(from, _)| from > request.window.close_ms))
            .then_some((request.window.open_ms, trade_deadline - JOB_DEADLINE)),
            gate,
            priority: request.intent.priority(),
            host: route.host(),
            page_interval: route.page_interval(),
            page_weight: route.request_weight(),
            progress: &mut publish_progress,
        };
        let upgrade = CoreUpgradeProbe::new(Instant::now());
        // When the walk's first page goes out: the instant a clear on its answer is judged
        // against — a refusal recorded after it is not this walk's to lift.
        let asked_at = Instant::now();
        let verdict = paginate_ticks(
            route,
            &residual,
            TICK_BUDGET,
            TICK_PAGE_BUDGET,
            || {
                upgrade.stop(
                    request.cancel.load(Ordering::Relaxed),
                    Instant::now(),
                    &published_coverage.borrow(),
                    // A tiles reader never takes the ring in place of the walk: what the ring
                    // holds was filed before the walk, and an archive landing mid-walk is the
                    // next request's to file — replacing the walk would throw its pages away
                    // and file nothing.
                    || match request.intent.files_core() {
                        true => None,
                        false => read_core(request, None),
                    },
                )
            },
            |trade| Instant::now() >= if trade { trade_deadline } else { deadline },
            &mut observer,
            |from_ms, to_ms, cursor| {
                gate::absorb_page(
                    gate,
                    route.host(),
                    fetch_page(route, from_ms, to_ms, cursor),
                )
            },
        );
        if let Some(mut series) = upgrade.ready.into_inner() {
            // The paginator stopped on our replacement, not a host refusal: our own stop, which
            // says nothing about the venue and touches the gate no more than a cancel does.
            if request.cancel.load(Ordering::Relaxed) {
                return Err(None);
            }
            series.candles = stage.candles.clone();
            return Ok(series);
        }
        host_limited = gate::settle_verdict(gate, route.host(), &verdict, asked_at);
        match verdict {
            TickVerdict::Ready(harvest) => {
                let TickHarvest {
                    mut ticks,
                    covered,
                    complete: walked_whole,
                    stop,
                    ..
                } = harvest;
                // Gate spot page numbers do not prove an interval. Keep these
                // slice-clipped prints on screen, but never file an unproven stretch.
                display_only = request.intent == ReplayIntent::Chart
                    && route == TradeRoute::GateSpotTrades
                    && !walked_whole;
                if display_only {
                    abandoned = stop;
                } else {
                    ticks
                        .retain(|t| t.time_ms.is_finite() && covered.contains_ms(t.time_ms as i64));
                }
                harvest_coverage = Some(covered);
                harvest_ticks = ticks;
                complete = walked_whole;
            }
            TickVerdict::Abandoned(reason) => {
                log::info!(
                    "[x] trade-replay tick stage abandoned on {}: {reason:?}",
                    route.host()
                );
                match reason {
                    TickAbandon::Cancelled => return Err(None),
                    // `Empty` is reached only when EVERY slice of the residual was walked to
                    // completion and none held a print: an authoritative answer for each of
                    // them, filed below as empty tiles so a later window inherits it instead
                    // of asking the venue again. The residual's own slices, coalesced where
                    // they abut — never a hull over them: a long position's two neighbourhoods
                    // have unwalked hours between them, and a stretch the store already held
                    // between two residual slices is bridged over the store below.
                    TickAbandon::Empty => {
                        harvest_coverage =
                            Some(Coverage::from_spans(residual.slices.iter().copied()));
                    }
                    _ => {
                        abandoned = Some(reason);
                        complete = false;
                    }
                }
            }
        }
    }
    // Composed from what THIS round holds — the store's tiles plus this walk's own harvest —
    // and composed BEFORE the harvest is filed: filing evicts, and an eviction, whichever key it
    // lands on, must never reach into the answer being composed. The coverage is the walk's own
    // stretches grown over the tiles abutting them, plus every run the store holds inside the
    // focus, and all of it clipped to the focus, so a neighbouring window's wider harvest never
    // widens this window's points beyond what its own plan asked.
    let (covered, mut runs, core_only, held) = {
        let store = lock_tiles(tiles);
        let covered = held_coverage(
            &store,
            &key,
            &focus,
            harvest_coverage.clone().unwrap_or_default(),
        );
        if covered.is_empty() && (!display_only || harvest_ticks.is_empty()) {
            // Nothing held around the trade and nothing fetched: only an abandoned walk gets
            // here, and its reason is what the window prints.
            return Err(Some(abandon_status(gate, route, abandoned)));
        }
        let runs = read_coverage(&store, &key, &covered, request.tick_value);
        let core_only = harvest_ticks.is_empty() && store.only_core_prints(&key, &covered);
        let held = held_coverage(&store, &key, &focus, Coverage::none());
        (covered, runs, core_only, held)
    };
    // A station reply can land during pagination. Keep the tile and its volume once.
    runs.push(fetched_run(
        harvest_ticks
            .iter()
            .copied()
            .filter(|tick| {
                let time = tick.time_ms as i64;
                !held.contains_ms(time)
                    && (covered.contains_ms(time) || (display_only && focus.contains_ms(time)))
            })
            .collect(),
        request.tick_value,
    ));
    let (ticks, side_slots) = flatten_runs(runs);
    if let Some(harvest) = harvest_coverage {
        // One insert per stretch, each with its own prints: the disk files only the parts it
        // does not hold, by the same gap rule as the memory, so a print never lands twice — and
        // the unwalked ground between two stretches is filed by neither.
        for &(from_ms, to_ms) in harvest.spans() {
            let inside: Vec<Tick> = harvest_ticks
                .iter()
                .copied()
                .filter(|tick| {
                    let time_ms = tick.time_ms as i64;
                    time_ms >= from_ms && time_ms <= to_ms
                })
                .collect();
            file_venue_ticks(tiles, persisted, &key, from_ms, to_ms, inside);
        }
    }
    if ticks.is_empty() {
        if let Some(status) = archive_status.filter(|_| chart_archive) {
            return Err(Some(status));
        }
        // The covered run holds no print. With a walk abandoned this round that is not an
        // answer — the store's part is empty and the venue's part never arrived, so a retry is
        // honest. Otherwise it is authoritative: every stretch of the run was asked and answered
        // empty, and no retry can change it.
        return Err(Some(match abandoned {
            Some(_) => abandon_status(gate, route, abandoned),
            None if unfinished => TickStatus::Failed,
            None => TickStatus::NoTrades,
        }));
    }
    // `partial` must reflect what `covered` actually spans, not merely whether the walk finished.
    // `tick_plan`'s own `earliest_ms` clip can make the PLAN narrower than `request.window` before
    // the walk even starts, so a retention-clipped plan that completes still leaves the served
    // ticks short of the requested window on one or both edges.
    let partial = !complete || !covered.contains((request.window.from_ms, request.window.to_ms));
    let (ticks, thinning) = fit_ticks_around(ticks, TICK_BUDGET, &request.window.raw_spans());
    let mut series = compose_ticks(
        request,
        request.address.venue,
        ticks,
        thinning,
        side_slots,
        partial,
        covered,
        stage.candles.clone(),
    );
    if core_only
        && stage
            .baseline
            .as_ref()
            .is_some_and(|s| s.source == TradeReplaySource::CoreTicks)
    {
        series.source = TradeReplaySource::CoreTicks;
    }
    if let Some(status) = archive_status.filter(|_| chart_archive && !series.covered.covers(&old)) {
        series.tick_status = status;
    }
    if display_only && abandoned.is_some() && series.tick_status == TickStatus::Served {
        series.tick_status = abandon_status(gate, route, abandoned);
    }
    if host_limited && series.tick_status == TickStatus::Served {
        series.tick_status = TickStatus::RateLimited {
            retry_in_s: gate.refused_for(route.host(), Instant::now()).unwrap_or(1),
        };
    }
    Ok(series)
}

/// Preserve empty coverage, but wake readers only after new prints are present in the tiles.
fn file_venue_ticks(
    tiles: &Mutex<TickTileStore>,
    persisted: Option<&super::trade_cache::TradeCache>,
    key: &TileKey,
    from_ms: i64,
    to_ms: i64,
    ticks: Vec<Tick>,
) {
    if let Some(cache) = persisted {
        cache.insert(
            &key.0,
            &key.1,
            from_ms,
            to_ms,
            ticks.clone(),
            TileSource::Venue,
        );
    }
    let gained = !ticks.is_empty();
    lock_tiles(tiles).insert(key.clone(), from_ms, to_ms, ticks, TileSource::Venue);
    if gained {
        super::super::trade_cache::note_filed(&key.0, &key.1);
    }
}

/// Protect both the run-up and the first tail tile. Leave the venue's still-changing
/// suffix to the settle capture or a reopen.
/// Returns whether a future tail needs a new check on reopen.
pub(super) fn protect_chart_lead(
    plan: &mut moon_market_record::fetch::paging::TickPlan,
    window: ReplayWindow,
    now_ms: i64,
) -> bool {
    let last = now_ms.saturating_sub(moon_market_record::fetch::bulk::SETTLE_MS);
    let unfinished = window.focus().1 > last;
    if unfinished {
        plan.slices.retain_mut(|(from, to)| {
            *to = (*to).min(last);
            *from <= *to
        });
        plan.focus_len = plan.slices.len();
    }
    plan.trade_len = plan
        .slices
        .iter()
        .position(|&(from, _)| from > window.close_ms)
        .map_or(plan.slices.len(), |first_tail| first_tail + 1);
    unfinished
}

/// Use at most two UTC days per trade endpoint and keep any intervening gap as candles.
fn archive_chart_focus(window: ReplayWindow) -> Coverage {
    const DAY_MS: i64 = 86_400_000;
    let max_margin = i64::from(crate::config::storage::MAX_TRADE_MARGIN_S) * 1000;
    let margin = window.margin_ms.clamp(0, max_margin);
    let midnight = |ms: i64| ms.div_euclid(DAY_MS).saturating_mul(DAY_MS);
    let edge_days = Coverage::from_spans([window.open_ms, window.close_ms].map(|edge| {
        (
            midnight(edge.saturating_sub(margin)),
            midnight(edge.saturating_add(margin)).saturating_add(DAY_MS - 1),
        )
    }));
    window.focus_spans().clip(&edge_days)
}

/// Admit published focus days, keeping the model's three-day limit for batch work.
fn archive_request(
    archive: venue_caps::ArchiveRoute,
    missing: &Coverage,
    intent: ReplayIntent,
) -> Coverage {
    let mut days = archive::utc_days(archive, missing);
    if intent == ReplayIntent::Model {
        days.truncate(3);
    }
    let admitted = Coverage::from_spans(days.into_iter().map(|day| {
        let start = archive::utc_midnight_ms(day);
        (start, start + 86_400_000 - 1)
    }));
    missing.clip(&admitted)
}
