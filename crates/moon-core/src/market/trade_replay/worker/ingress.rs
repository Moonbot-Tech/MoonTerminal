//! Coordinator ingress and per-host replay lanes.

use super::*;

/// Queue one replay request, starting the worker if this is the first.
///
/// Returns immediately. The answer arrives on the request's own reply channel, or never, if the
/// requester dropped its receiver first — which is exactly what a closed window looks like.
///
/// Args:
///     request: The window to fetch and where to answer.
pub fn request(request: TradeReplayRequest) {
    send(Inbound::Replay(request));
}

/// Queue one capture of a just-closed trade's prints from its core's archive.
///
/// Returns immediately; nothing answers. The capture is silent when the core holds nothing for
/// the market, and logs one line when it filed something.
///
/// Args:
///     request: The trade and where its core is.
pub fn capture(request: CaptureRequest) {
    capture_with(request, send);
}

/// Submit an already resolved close without requiring directory membership or catalog access.
pub(super) fn capture_with(request: CaptureRequest, submit: impl FnOnce(Inbound)) {
    submit(Inbound::Capture(request));
}

/// File a core's saved trade chart prints into the tile store and `trades.sqlite`, as
/// [`TileSource::Core`] tape over exactly `covered`, and drop the remembered answers of the market
/// so the next request reads them through the ordinary tick stage.
///
/// Runs on the calling thread, like [`forget_tiles`]: the tiles hold the prints when this returns,
/// so a request queued after it finds them; the disk write is queued behind the cache's own
/// worker. Both stores file only what they do not already hold.
///
/// Args:
///     address: The trade's exchange addressing.
///     market: Exchange-native market name.
///     ticks: The saved prints, ascending, all inside `covered`.
///     covered: The first and the last print's time, inclusive, true-UTC milliseconds.
///
/// Returns:
///     The stretch filed, or `None` when `covered` is inverted.
pub fn file_saved_prints(
    address: &ReplayAddress,
    market: &str,
    ticks: Vec<Tick>,
    covered: (i64, i64),
) -> Option<(i64, i64)> {
    let shared = &worker().shared;
    let filed = file_core_span(
        "report-chart",
        address,
        market,
        covered,
        &shared.tiles,
        |_| {
            Some(CoreReplayTicks {
                ticks: ticks.clone(),
                covered,
                archive_answered: true,
            })
        },
    );
    forget_market(&shared.cache, &address.exchange_key, market);
    filed
}

/// Queue one read of the held prints for some stretches of a market — see [`TickQuery`].
///
/// Returns immediately. The answer arrives on the query's own reply channel, or never, if the
/// asker dropped its receiver first.
///
/// Args:
///     query: The stretches and where to answer.
pub fn query_held(query: TickQuery) {
    if worker().held.send(query).is_err() {
        log::warn!("[x] trade-replay held query dropped: readers are not running");
    }
}

/// What the terminal holds of some stretches of a market, read on the caller's own thread.
///
/// Waits for the file behind whatever it is busy with, so [`TickAnswer::settled`] is false only
/// where the file cannot be read. Blocks: for a background caller that cannot do without the
/// answer; a window asks by [`query_held`].
///
/// Args:
///     exchange_key: The exchange as the tape store spells it.
///     market: Exchange-native market name.
///     spans: The stretches asked for.
///     value: What a contract of the market's public route is worth.
pub fn held_waiting(
    exchange_key: &str,
    market: &str,
    spans: &Coverage,
    value: venue_caps::TickValue,
) -> TickAnswer {
    let key: TileKey = (exchange_key.to_string(), market.to_string());
    held_answer_waiting(&worker().shared.tiles, &key, spans, value)
}

/// Drop every tile the worker holds in memory, and every remembered answer with them.
///
/// For the Storage tab, after it cut `trades.sqlite` down: the disk is the tile store's memory
/// and the two must not disagree about what is held — a held-data query reads the tiles first,
/// and would go on answering "held" for prints the file no longer has until the process
/// restarted. Emptied, the tiles fill again from the trimmed disk on the next ask. Done on the
/// calling thread, not through the coordinator's queue: held readers no longer wait behind it,
/// so a query sent after this returns must already find the store empty. A lane mid-walk files
/// what it fetched into the emptied store as it always did.
pub fn forget_tiles() {
    let shared = &worker().shared;
    forget_stores(&shared.tiles, &shared.cache);
}

/// Empty the tile store and the remembered answers together.
pub(super) fn forget_stores(
    tiles: &Mutex<TickTileStore>,
    cache: &Mutex<VecDeque<(OutcomeKey, Remembered)>>,
) {
    lock_tiles(tiles).forget();
    cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
    log::info!("[x] trade-replay tiles and remembered answers dropped after a trim");
}

/// Lazily start the coordinator and independent held readers over the same tile store.
fn worker() -> &'static Worker {
    WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Inbound>();
        let shared = Arc::new(Shared {
            io: ReplayIo::default(),
            agent: rest::agent(),
            gate: gate::shared(),
            cache: Mutex::new(VecDeque::new()),
            tiles: Arc::default(),
            back: tx.clone(),
        });
        let readers = shared.clone();
        let held = held_pool(move |query| held_answer(&readers.tiles, query));
        let coordinator = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("trade-replay".into())
            .spawn(move || run(&rx, coordinator));
        if let Err(error) = &spawned {
            // Nothing to fall back to, and the caller's own timeout is what will surface it; say
            // so once rather than failing silently.
            log::warn!("[x] trade-replay worker did not start: {error}");
        }
        Worker { tx, held, shared }
    })
}

/// Send coordinator work; held queries use their own pool and never wait behind captures.
pub(super) fn send(inbound: Inbound) {
    // A send failure means the worker thread is gone, which only happens if it never started.
    if worker().tx.send(inbound).is_err() {
        log::warn!("[x] trade-replay request dropped: worker is not running");
    }
}

/// Four readers bound parallel held answers; the receiver lock is released before disk I/O.
fn held_pool(
    answer: impl Fn(&TickQuery) -> TickAnswer + Send + Sync + 'static,
) -> Sender<TickQuery> {
    let (tx, rx) = mpsc::channel::<TickQuery>();
    let rx = Arc::new(Mutex::new(rx));
    let answer = Arc::new(answer);
    for index in 0..4 {
        let rx = rx.clone();
        let answer = answer.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("trade-held:{index}"))
            .spawn(move || {
                loop {
                    let query = rx
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .recv();
                    let Ok(query) = query else { return };
                    let result = answer(&query);
                    let _ = query.reply.send(result);
                }
            });
        if let Err(error) = spawned {
            log::warn!("[x] trade-replay held reader did not start: {error}");
        }
    }
    tx
}

#[cfg(test)]
mod tests;

/// Where an inbound message lands: a replay request on its host's lane, a lane's native
/// follow-up among the coordinator's timed waits, everything else in the coordinator's queue.
pub(super) fn enqueue(
    queue: &mut VecDeque<Job>,
    native_waits: &mut Vec<(TradeReplayRequest, NativeWait)>,
    lanes: &mut HashMap<LaneKey, Lane>,
    shared: &Arc<Shared>,
    inbound: Inbound,
) {
    match inbound {
        Inbound::Replay(request) => {
            let key = lane_key(&request);
            if let std::collections::hash_map::Entry::Vacant(slot) = lanes.entry(key) {
                if let Some(lane) = spawn_lane(key, shared.clone()) {
                    slot.insert(lane);
                }
            }
            // No lane (its thread did not start, now or earlier — the next request tries
            // again), or a send to a lane that is gone: the requester's own timeout is what
            // surfaces it.
            let sent = lanes
                .get(&key)
                .is_some_and(|lane| lane.tx.send(request).is_ok());
            if !sent {
                log::warn!("[x] trade-replay request dropped: lane {key:?} is not running");
                lanes.remove(&key);
            }
        }
        Inbound::NativeWait(wait) => native_waits.push(*wait),
        Inbound::Capture(request) => {
            // Everything up to the exit has already printed; the trail is the settle pass's.
            let spans = capture_spans(&request, false);
            // One line per close announced, so a close announced twice is visible as two.
            log::info!(
                "[x] trade-replay capture queued {} open={} close={}",
                request.market,
                request.open_ms,
                request.close_ms
            );
            queue.push_back(Job::Capture(request, spans, false));
        }
    }
}

/// Coordinator loop: an internal priority queue, forever.
///
/// Bounded native follow-ups and captures share this queue: native probes first,
/// then captures in arrival order ([`next_job`]); none of them calls a
/// venue, so none waits for a lane. A replay request is handed to its host's lane on arrival
/// ([`enqueue`]), and a lane hands back the native follow-up it arms. A capture is an in-process
/// copy out of a core's ring, milliseconds; the settle pass of each capture is timed
/// (`settle_waits`) and enters the queue when due. Idle waits end at the next native probe or
/// settle deadline; otherwise every already-queued message is drained non-blockingly first.
///
/// Args:
///     rx: Queue of pending requests.
///     shared: The stores shared with held readers and lanes, and the follow-up sender.
pub(super) fn run(rx: &Receiver<Inbound>, shared: Arc<Shared>) {
    let tiles = &shared.tiles;
    let mut lanes: HashMap<LaneKey, Lane> = HashMap::new();
    let mut queue: VecDeque<Job> = VecDeque::new();
    let mut native_waits: Vec<(TradeReplayRequest, NativeWait)> = Vec::new();
    // Settle passes of captures, each due once the focus's trail has printed.
    let mut settle_waits: Vec<(CaptureRequest, Coverage, Instant)> = Vec::new();
    loop {
        let now = Instant::now();
        let mut index = 0;
        while index < native_waits.len() {
            if native_waits[index].1.next <= now {
                let wait = native_waits.remove(index);
                queue.push_back(Job::Native(Box::new(wait)));
            } else {
                index += 1;
            }
        }
        let mut index = 0;
        while index < settle_waits.len() {
            if settle_waits[index].2 <= now {
                let (request, span, _) = settle_waits.remove(index);
                queue.push_back(Job::Capture(request, span, true));
            } else {
                index += 1;
            }
        }
        if queue.is_empty() {
            let next_due = native_waits
                .iter()
                .map(|(_, wait)| wait.next)
                .chain(settle_waits.iter().map(|(_, _, due)| *due))
                .min();
            let received = match next_due {
                Some(next) => rx.recv_timeout(next.saturating_duration_since(Instant::now())),
                None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            };
            match received {
                Ok(inbound) => enqueue(&mut queue, &mut native_waits, &mut lanes, &shared, inbound),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                // Every sender lives inside `WORKER` or a lane, and neither is ever dropped, so
                // this is unreachable in practice; exiting is the honest answer if it happens.
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
        while let Ok(inbound) = rx.try_recv() {
            enqueue(&mut queue, &mut native_waits, &mut lanes, &shared, inbound);
        }
        let Some(job) = next_job(&mut queue) else {
            continue;
        };
        match job {
            Job::Capture(request, spans, settle_pass) => {
                for &span in spans.spans() {
                    capture_from_core(&request, span, tiles);
                }
                // The settle pass is the last word and schedules nothing.
                if settle_pass {
                    continue;
                }
                if let Some((settle, due_ms)) = settle_plan(&request) {
                    // The trail has not printed yet: come back once it has, for the whole of
                    // what the window asks for rather than the trail alone — the gap rule files
                    // only what the first pass missed, so a feed that lagged behind the exit at
                    // close time (the archive not yet reaching it, and the first pass refused)
                    // is caught up here at no extra cost. Measured from the trail's own end, not
                    // from now — a capture queued late settles at once.
                    let now_ms = crate::util::time::now_unix_ms_i64();
                    let wait_ms = due_ms.saturating_sub(now_ms).max(0);
                    settle_waits.push((
                        request,
                        settle,
                        Instant::now() + Duration::from_millis(wait_ms as u64),
                    ));
                }
            }
            Job::Native(native) => {
                let (request, mut wait) = *native;
                if request.cancel.load(Ordering::Relaxed) {
                    continue;
                }
                let (series, settled) = probe_core(&request, None);
                let outcome = wait.advance(series, settled, Instant::now());
                if request.cancel.load(Ordering::Relaxed) {
                    continue;
                }
                match outcome {
                    Some(outcome) => {
                        let _ = request.reply.send(outcome);
                    }
                    None => native_waits.push((request, wait)),
                }
            }
        }
    }
}

/// Keep candle delivery independent of downloads, with both threads using the same gate.
pub(super) fn spawn_lane(key: LaneKey, shared: Arc<Shared>) -> Option<Lane> {
    let ticks = shared.clone();
    start_lanes(
        key,
        move |rx, tx| run_lane(rx, &shared, tx),
        move |rx| run_ticks(rx, &ticks),
    )
    .inspect_err(|error| log::warn!("[x] trade-replay lane {key:?} did not start: {error}"))
    .ok()
}

/// Start the consumer first. If the producer fails to start the channel closes immediately.
pub(super) fn start_lanes(
    key: LaneKey,
    candles: impl FnOnce(Receiver<TradeReplayRequest>, Sender<TickJob>) + Send + 'static,
    ticks: impl FnOnce(Receiver<TickJob>) + Send + 'static,
) -> std::io::Result<Lane> {
    let (tx, rx) = mpsc::channel();
    let (send, receive) = mpsc::channel();
    let name = format!("trade-replay:{}:{:?}", key.0, key.1);
    std::thread::Builder::new()
        .name(format!("{name}:ticks"))
        .spawn(move || ticks(receive))?;
    std::thread::Builder::new()
        .name(name)
        .spawn(move || candles(rx, send))?;
    Ok(Lane { tx })
}

/// Publish a first frame before the tick lane starts any public history request.
fn run_lane(rx: Receiver<TradeReplayRequest>, shared: &Shared, resume: Sender<TickJob>) {
    let Shared {
        io,
        agent,
        gate,
        cache,
        tiles,
        back,
    } = shared;
    for request in rx {
        // A window that closed while its request sat in the queue costs nothing at all:
        // this is the cheapest of the three cancellation guards and the only one that
        // prevents the work.
        if request.cancel.load(Ordering::Relaxed) {
            continue;
        }
        let mut served = serve_with_core(agent, gate, cache, tiles, &request);
        // No native wait either with the stage off: the wait is the core-archive half
        // of the same stage, and it would poll the archive for a window that asked for
        // the bars alone.
        let native_wait = match request.ticks {
            true => arm_native_wait(&request, &mut served, Instant::now()),
            false => None,
        };
        // The receiver is gone whenever the window closed mid-fetch. Normal, not an
        // error — and exactly the signal that a queued tick stage would now answer no
        // one, so it is never queued on a failed send.
        let sent = request.reply.send(served.outcome).is_ok();
        if sent {
            if let Some(mut stage) = served.tick_stage {
                let station = CHART_STATION
                    .get()
                    .filter(|_| request.intent == ReplayIntent::Chart);
                stage.desktop = station.is_some();
                let job = (request, stage);
                let ready = match station {
                    Some(station) if (station.enabled)() => station_prefill(
                        station,
                        job,
                        &resume,
                        tiles.clone(),
                        (io.cache)(),
                        Duration::from_secs(5),
                    ),
                    _ => Some(job),
                };
                if let Some(job) = ready {
                    queue_ticks(&resume, job);
                }
            } else if let Some(wait) = native_wait {
                let _ = back.send(Inbound::NativeWait(Box::new((request, wait))));
            }
        }
    }
}

/// Both the candle lane and the station waiter owe a final answer if the consumer is gone.
pub(super) fn queue_ticks(resume: &Sender<TickJob>, job: TickJob) {
    if let Err(error) = resume.send(job) {
        fail_ticks(error.0);
    }
}

/// End a failed job without starting another wait or losing the first frame.
pub(super) fn fail_ticks((request, stage): TickJob) {
    if request.cancel.load(Ordering::Relaxed) {
        return;
    }
    log::warn!("[x] trade-replay tick lane failed for {}", request.market);
    let mut series = match stage.progress.into_inner() {
        Some(mut frame) => {
            frame.candles = stage.candles;
            *frame
        }
        None => stage
            .baseline
            .unwrap_or_else(|| compose(&request, request.address.venue, stage.candles)),
    };
    series.tick_status = TickStatus::Failed;
    let outcome = if series.is_empty() {
        TradeReplayOutcome::Failed(TradeReplayFailure::Transient {
            diagnostic: "tick lane failed".into(),
        })
    } else {
        TradeReplayOutcome::Ready(series)
    };
    let _ = request.reply.send(outcome);
}

/// Isolate each window so a panic never strands the next job for this host.
fn run_ticks(rx: Receiver<TickJob>, shared: &Shared) {
    let Shared {
        io,
        agent,
        gate,
        cache,
        tiles,
        back,
    } = shared;
    let hand_back = |request: TradeReplayRequest, wait: NativeWait| {
        let _ = back.send(Inbound::NativeWait(Box::new((request, wait))));
    };
    for (request, stage) in rx {
        if request.cancel.load(Ordering::Relaxed) {
            continue;
        }

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            serve_ticks(agent, gate, &request, &stage, tiles, io)
        }));
        let Ok(result) = result else {
            fail_ticks((request, stage));
            continue;
        };
        match result {
            Ok(series) => {
                let mut series = retain_baseline(series, stage.baseline.as_ref());
                if stage.fallback.is_some()
                    && series.source.is_ticks()
                    && series.tick_status == TickStatus::Served
                {
                    series.tick_status = TickStatus::ContextUnavailable;
                }
                // Reuse answered stretches on reopen. A short lead always rechecks
                // the gaps, even if a clean page-budget stop settled the rest.
                // A held-tape stage leaves the remembered bar-less answer in place: a
                // reopen queues the same stage, which reuses the filed tape.
                if stage.fallback.is_none() {
                    remember_store(
                        cache,
                        request.intent,
                        stage.key,
                        Remembered::Ready(series.clone()),
                    );
                }
                // Normal, not an error, for the same reason as the candle send above.
                let outcome = if series.is_empty()
                    && (matches!(stage.fallback, Some(TradeReplayOutcome::Failed(_)))
                        || !matches!(series.tick_status, TickStatus::ArchivePending { .. }))
                {
                    stage.fallback.unwrap_or(TradeReplayOutcome::Ready(series))
                } else {
                    TradeReplayOutcome::Ready(series)
                };
                let mut served = Served {
                    outcome,
                    tick_stage: None,
                };
                let wait = arm_native_wait(&request, &mut served, Instant::now());
                if request.reply.send(served.outcome).is_ok() {
                    if let Some(wait) = wait {
                        hand_back(request, wait);
                    }
                }
            }
            // Nothing held behind a bar-less answer: send that answer again, so the
            // requester keeps it rather than an empty chart.
            Err(Some(status))
                if stage.fallback.is_some()
                    && stage.baseline.is_none()
                    && (matches!(stage.fallback, Some(TradeReplayOutcome::Failed(_)))
                        || !matches!(status, TickStatus::ArchivePending { .. })) =>
            {
                let mut served = Served {
                    outcome: stage.fallback.expect("checked by the guard"),
                    tick_stage: None,
                };
                let wait = arm_native_wait(&request, &mut served, Instant::now());
                if request.reply.send(served.outcome).is_ok() {
                    if let Some(wait) = wait {
                        hand_back(request, wait);
                    }
                }
            }
            Err(Some(status)) => {
                let mut series = stage
                    .baseline
                    .clone()
                    .unwrap_or_else(|| compose(&request, request.address.venue, stage.candles));
                series.tick_status = if series.source.is_ticks() && !lead_status(status) {
                    TickStatus::Served
                } else {
                    status
                };
                let mut served = Served {
                    outcome: TradeReplayOutcome::Ready(series),
                    tick_stage: None,
                };
                let wait = arm_native_wait(&request, &mut served, Instant::now());
                if request.reply.send(served.outcome).is_ok() {
                    if let Some(wait) = wait {
                        hand_back(request, wait);
                    }
                }
            }
            // The window closed; there is no one left to send a second outcome to.
            Err(None) => {}
        }
    }
}
