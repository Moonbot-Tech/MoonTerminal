//! Candle serving, rate limits and native fallback.

use super::*;

/// What one candle job resolves to: the outcome to send, and whether it earned a tick upgrade.
pub(super) struct Served {
    pub(super) outcome: TradeReplayOutcome,
    /// `Some` when the CANDLE outcome above was `Ready` and the window was not cancelled, so
    /// `run` may queue it onto the BACK of the deque; see [`tick_stage_for`]. Also `Some` behind
    /// a bar-less answer, to serve its tape independently; see [`held_tape_stage`].
    pub(super) tick_stage: Option<TickStage>,
}

/// A candle job the gate will not send, carrying the wait [`ReplayGate::refused_for`] names.
///
/// Args:
///     gate: The process-wide replay gate.
///     host: Stable host key, from the route.
///
/// Returns:
///     A failed candle outcome with no tick stage.
pub(super) fn rate_limited(gate: &ReplayGate, host: &'static str) -> Served {
    Served {
        outcome: TradeReplayOutcome::Failed(TradeReplayFailure::RateLimited {
            retry_in_s: gate.refused_for(host, Instant::now()).unwrap_or(1),
        }),
        tick_stage: None,
    }
}

/// The status an abandoned walk with nothing to serve is answered with: the gate's own refusal
/// carries how long the host stays refused, read off the gate without taking a permit; every
/// other reason is a plain failure a reopen retries.
pub(super) fn abandon_status(
    gate: &ReplayGate,
    route: TradeRoute,
    abandoned: Option<TickAbandon>,
) -> TickStatus {
    match abandoned {
        Some(TickAbandon::RateLimited) => TickStatus::RateLimited {
            // `None` only when the wait ran out between the refusal and this read: one second
            // is then the honest number, not a claim the walk never made.
            retry_in_s: gate.refused_for(route.host(), Instant::now()).unwrap_or(1),
        },
        Some(TickAbandon::OutOfRetention) => TickStatus::OutOfRetention {
            retention_ms: route.retention_ms().unwrap_or(0),
        },
        _ => TickStatus::Failed,
    }
}

/// The native follow-up for one request, or none when its intent does not wait for the core:
/// a model's request is then answered with the stage's own terminal status, untouched, and the
/// sender drops with it.
pub(super) fn arm_native_wait(
    request: &TradeReplayRequest,
    served: &mut Served,
    now: Instant,
) -> Option<NativeWait> {
    if !request.intent.awaits_core() {
        return None;
    }
    prepare_native_wait(served, now)
}

/// Arm native observation for incomplete answers while keeping a deferred venue day visible.
pub(super) fn prepare_native_wait(served: &mut Served, now: Instant) -> Option<NativeWait> {
    if served.tick_stage.is_some()
        || matches!(&served.outcome, TradeReplayOutcome::Ready(series)
            if series.source == TradeReplaySource::CoreTicks || (series.source.is_ticks()
                && preserves_coverage(&series.covered, &series.window.focus_spans())))
    {
        return None;
    }
    let wait = NativeWait::new(served.outcome.clone(), now);
    if let TradeReplayOutcome::Ready(series) = &mut served.outcome {
        series.tick_status = match series.tick_status {
            pending @ TickStatus::ArchivePending { .. } => pending,
            _ if series.source.is_ticks() => TickStatus::Streaming,
            _ => TickStatus::AwaitingCore,
        };
    }
    Some(wait)
}

/// Preserve native ticks even when candle context fails, and carry an honest caption state.
pub(super) fn attach_context(
    mut native: TradeReplaySeries,
    context: &TradeReplayOutcome,
) -> TradeReplaySeries {
    match context {
        TradeReplayOutcome::Ready(series) if !series.candles.is_empty() => {
            native.candles = series.candles.clone();
        }
        _ => native.tick_status = TickStatus::ContextUnavailable,
    }
    native
}

/// Prefer the core archive before paying for public history, rechecking after candles arrive.
pub(super) fn serve_with_core(
    agent: &ureq::Agent,
    gate: &ReplayGate,
    cache: &Mutex<VecDeque<(OutcomeKey, Remembered)>>,
    request: &TradeReplayRequest,
) -> Served {
    if !request.ticks {
        return bars_only(serve(agent, gate, cache, request));
    }
    if request.intent.files_core() {
        // The requester reads the tiles: the ring is filed into them by the tick stage
        // (`file_core_into_tiles`), never handed back in place of it.
        return serve(agent, gate, cache, request);
    }
    core_first(|| read_core(request), || serve(agent, gate, cache, request))
}

/// What a request with the tick stage switched off is answered with: what `serve` has, and no
/// stage.
///
/// The cache inside `serve` has already remembered the answer as NOT settled when a stage would
/// have run, so a later request with the stage on re-decides it rather than inheriting this one.
/// A remembered tick series is served as it is — see `TradeReplayRequest::ticks` — but with the
/// stage that would have continued it gone, its status can no longer say `Streaming`: nothing
/// will finish it, so it is what it is, served and possibly partial. The bars alone say the stage
/// is off.
pub(super) fn bars_only(mut served: Served) -> Served {
    let had_stage = served.tick_stage.take().is_some();
    if had_stage {
        if let TradeReplayOutcome::Ready(series) = &mut served.outcome {
            series.tick_status = match series.source.is_ticks() {
                true => TickStatus::Served,
                false => TickStatus::Disabled,
            };
        }
    }
    served
}

/// Keep wide candle context and replace only the narrow tick stage with core data.
///
/// The callback seam verifies request avoidance without making a live exchange request. A
/// second read observes an archive that completed while the candle fallback was running.
pub(super) fn core_first(
    mut read_core: impl FnMut() -> Option<TradeReplaySeries>,
    fetch_candles: impl FnOnce() -> Served,
) -> Served {
    let initial = read_core();
    let mut served = fetch_candles();
    // A previously cached exchange tick answer already avoids a tick request and may cover
    // more context than the core. Never replace it with a narrower local answer.
    if matches!(&served.outcome, TradeReplayOutcome::Ready(series) if series.source.is_ticks()) {
        return served;
    }
    let Some(series) = initial.or_else(&mut read_core) else {
        return served;
    };
    let series = attach_context(series, &served.outcome);
    served.outcome = TradeReplayOutcome::Ready(series);
    served.tick_stage = None;
    served
}

/// Freeze core-owned points into the same bounded representation the REST tick stage produces.
pub(super) fn read_core(request: &TradeReplayRequest) -> Option<TradeReplaySeries> {
    if request.cancel.load(Ordering::Relaxed) {
        return None;
    }
    let native = request.address.history.replay_core_ticks(
        &request.address,
        &request.market,
        request.window.tick_window(),
    )?;
    // The core's prints are valued through the SAME terms as the venue's route: the ring's
    // quantity is the wire quantity — contracts on a contract market, exactly what the route
    // reports — so one window reads the same whichever source answered it. (The live chart's
    // own band values `price × qty` unconverted; that is its inconsistency to keep, not this
    // window's.)
    let side_slots = crate::market::source::side_slots_of_ticks(&native.ticks, request.tick_value);
    let (ticks, thinning) =
        fit_ticks_around(native.ticks, TICK_BUDGET, &request.window.raw_spans());
    if ticks.is_empty() {
        return None;
    }
    let mut series = compose_ticks(
        request,
        request.address.venue,
        ticks,
        thinning,
        side_slots,
        native.covered != (request.window.from_ms, request.window.to_ms),
        Coverage::one(native.covered),
        Vec::new(),
    );
    series.source = TradeReplaySource::CoreTicks;
    Some(series)
}

/// Cooperatively replace a REST walk when a requested core archive arrives between pages.
pub(super) struct CoreUpgradeProbe {
    pub(super) next: Cell<Instant>,
    pub(super) ready: RefCell<Option<TradeReplaySeries>>,
}

impl CoreUpgradeProbe {
    /// Space expensive retained-ring scans while an exchange page is in flight.
    pub(super) fn new(now: Instant) -> Self {
        Self {
            next: Cell::new(now + Duration::from_millis(500)),
            ready: RefCell::new(None),
        }
    }

    /// Stop the walk on cancellation or replacement; never sleep or delay a network page.
    pub(super) fn stop(
        &self,
        cancelled: bool,
        now: Instant,
        published: &Coverage,
        read: impl FnOnce() -> Option<TradeReplaySeries>,
    ) -> bool {
        if cancelled || self.ready.borrow().is_some() {
            return true;
        }
        if now < self.next.get() {
            return false;
        }
        self.next.set(now + Duration::from_millis(500));
        *self.ready.borrow_mut() =
            read().filter(|series| preserves_coverage(&series.covered, published));
        self.ready.borrow().is_some()
    }
}

/// Replacement may improve resolution/source but cannot remove any published tick interval.
///
/// A candidate with no coverage at all never preserves anything, not even nothing: it walked no
/// ticks and cannot stand in for a series that did.
pub(super) fn preserves_coverage(candidate: &Coverage, published: &Coverage) -> bool {
    !candidate.is_empty() && candidate.covers(published)
}

/// A retry can update the cache only if it retains all previously available tick coverage.
pub(super) fn retain_baseline(
    candidate: TradeReplaySeries,
    baseline: Option<&TradeReplaySeries>,
) -> TradeReplaySeries {
    match baseline {
        Some(previous) if !preserves_coverage(&candidate.covered, &previous.covered) => {
            previous.clone()
        }
        _ => candidate,
    }
}

/// The key one replay question is remembered under.
///
/// Args:
///     request: The request being served.
///     venue: Directory venue the rows are fetched for, `None` for an unlisted exchange.
///     host: Host of the venue's candle route, `""` for an unlisted exchange.
///
/// Returns:
///     The request's outcome key.
fn outcome_key(
    request: &TradeReplayRequest,
    venue: Option<crate::venue::Venue>,
    host: &'static str,
) -> OutcomeKey {
    OutcomeKey {
        venue,
        exchange: request.address.exchange_key.clone(),
        host,
        market: request.market.clone(),
        from_ms: request.window.from_ms,
        to_ms: request.window.to_ms,
        margin_ms: request.window.margin_ms,
        long_position_ms: request.window.long_position_ms,
    }
}

/// Reuse settled answers unchanged and queue unfinished ticks for either venue path.
///
/// A model's request takes no remembered answer, the authoritative empty included: one candle
/// page per row on a delisted market is the price of never inheriting a chart's budget-stopped
/// walk — see `ReplayIntent::reuses_answers`.
///
/// Args:
///     cache: The remembered outcomes.
///     request: The request being served.
///     venue: Directory venue of the request, `None` for an unlisted exchange.
///     key: The request's outcome key.
///
/// Returns:
///     The remembered answer to serve, or `None` to answer the request afresh.
fn remembered_answer(
    cache: &Mutex<VecDeque<(OutcomeKey, Remembered)>>,
    request: &TradeReplayRequest,
    venue: Option<crate::venue::Venue>,
    key: &OutcomeKey,
) -> Option<Served> {
    let remembered = match request.intent.reuses_answers() {
        true => remember_lookup(cache, key, request.identity),
        false => None,
    };
    Some(match remembered? {
        Remembered::Ready {
            mut series,
            ticks_settled,
        } => {
            let tick_stage = (!ticks_settled).then(|| stage_and_stamp(venue, key, &mut series));
            Served {
                outcome: TradeReplayOutcome::Ready(series),
                tick_stage,
            }
        }
        Remembered::Empty => held_tape_stage(
            request.intent,
            key,
            TradeReplayOutcome::Empty(TradeReplayEmpty::NoDataInWindow),
        ),
    })
}

/// A bar-less candle answer — the venue answered the window empty or refused it as out of its
/// retention — with a tick stage that serves the tape the terminal holds for
/// the focus (tiles, the persisted trade cache, the core's ring). A venue offering its
/// tape exclusively as a daily archive can still supply prints independently of its bars.
///
/// The bars of an old window can be gone from the venue (Hyperliquid serves only its last
/// 5 000 one-minute bars) while its prints are still on disk: the close-time capture keeps them
/// with no age limit because for a venue with no trade route they are the only copy. With
/// nothing held the stage sends `outcome` again ([`TickStage::fallback`]).
///
/// A chart's request only ([`ReplayIntent::awaits_core`]): a model's requester reads the tiles
/// itself after the walk, and a bar-less row stays its final word, as before.
///
/// Args:
///     intent: Who asked; only a chart's request gets the stage.
///     key: The ring key of the window.
///     outcome: The candle answer to send now, and again when nothing is held.
///
/// Returns:
///     The answer, with its held-tape stage for a chart's request.
pub(super) fn held_tape_stage(
    intent: ReplayIntent,
    key: &OutcomeKey,
    outcome: TradeReplayOutcome,
) -> Served {
    if !intent.awaits_core() {
        return Served {
            outcome,
            tick_stage: None,
        };
    }
    Served {
        outcome: outcome.clone(),
        tick_stage: Some(TickStage {
            baseline: None,
            route: None,
            archive: key
                .venue
                .filter(|&venue| trade_route(venue).is_none())
                .and_then(|venue| venue_caps::archive_route(venue, &key.market)),
            key: key.clone(),
            candles: Vec::new(),
            fallback: Some(outcome),
        }),
    }
}

/// Answer a window the venue gave no bars for — an empty reply, or a range past its kline
/// retention — with the bars the kline cache still holds short of the window.
///
/// Those bars are the only ones left: Hyperliquid serves only its last 5 000 one-minute bars
/// (about three and a half days) while the kline cache keeps one-minute bars for 30 days, so a
/// window the live recorder saw only in part has its part on disk and nowhere else. Dropped, the
/// window drew the held tape alone, or "no data" with none.
///
/// Args:
///     request: The request being served.
///     venue: Venue the bars were asked of.
///     key: The ring key of this window.
///     cached: The bars the kline cache held short of the window.
///     outcome: The venue's own bar-less answer.
///
/// Returns:
///     The cached bars with the window's usual tick stage when there are any; otherwise
///     `outcome` with the held-tape stage ([`held_tape_stage`]).
pub(super) fn answer_without_bars(
    request: &TradeReplayRequest,
    venue: Option<crate::venue::Venue>,
    key: &OutcomeKey,
    cached: Vec<ChartCandle>,
    outcome: TradeReplayOutcome,
) -> Served {
    if cached.is_empty() {
        return held_tape_stage(request.intent, key, outcome);
    }
    let mut series = compose(request, venue, cached);
    let tick_stage = stage_and_stamp(venue, key, &mut series);
    Served {
        outcome: TradeReplayOutcome::Ready(series),
        tick_stage: Some(tick_stage),
    }
}

/// Answer one request: memory cache, then SQLite cache, then the network.
///
/// The order is fixed and each step earns its place. The memory cache answers a reopen with no
/// work at all. The SQLite cache answers without a request, which matters most precisely when the
/// gate is refusing — a user in backoff still sees the real chart rather than a countdown. Only
/// then is a permit taken.
///
/// Each of the three points that produces a fresh candle answer (a non-settled ring hit, a
/// SQLite hit, a completed network fetch) also decides the tick stage for it and stamps the
/// outgoing series' [`TradeReplaySeries::tick_status`] to match, via [`stage_and_stamp`].
///
/// Args:
///     agent: Shared HTTP client.
///     gate: Per-host pacing and backoff.
///     cache: In-memory outcome ring.
///     request: The request being served.
///
/// Returns:
///     The outcome to send back, and the tick stage to queue behind it, if any.
pub(super) fn serve(
    agent: &ureq::Agent,
    gate: &ReplayGate,
    cache: &Mutex<VecDeque<(OutcomeKey, Remembered)>>,
    request: &TradeReplayRequest,
) -> Served {
    // Unlisted exchanges still read captured tiles and the core without a public route.
    let Some(venue) = request.address.venue else {
        let key = outcome_key(request, None, "");
        if let Some(served) = remembered_answer(cache, request, None, &key) {
            return served;
        }
        // No venue to ask, so whatever the cache holds is the answer, covering the window or not.
        let mut series = compose(
            request,
            None,
            read_cached_rows(request.address.cache.as_ref(), request).unwrap_or_default(),
        );
        let stage = stage_and_stamp(None, &key, &mut series);
        return Served {
            outcome: TradeReplayOutcome::Ready(series),
            tick_stage: Some(stage),
        };
    };
    let Some(route) = kline_route(venue) else {
        return Served {
            outcome: TradeReplayOutcome::Empty(TradeReplayEmpty::NoEndpoint { brand: venue.brand }),
            tick_stage: None,
        };
    };
    let key = outcome_key(request, Some(venue), route.host());
    if let Some(served) = remembered_answer(cache, request, Some(venue), &key) {
        return served;
    }

    // The SQLite cache is read first and unconditionally: it costs no request and is not gated.
    // What it holds short of the window is kept for a venue that no longer serves the window.
    let cached = read_cached_rows(request.address.cache.as_ref(), request).unwrap_or_default();
    if cached_rows_cover(&cached, request) {
        let mut series = compose(request, Some(venue), cached);
        let tick_stage = stage_and_stamp(Some(venue), &key, &mut series);
        // Never settled here: a stage is always queued (`tick_stage_for`), its `Pending` must be
        // re-decided — or answered — on the next open, and the stage's own answer is what is
        // remembered settled or not.
        remember_store(
            cache,
            request.intent,
            key.clone(),
            Remembered::Ready {
                series: series.clone(),
                ticks_settled: false,
            },
        );
        return Served {
            outcome: TradeReplayOutcome::Ready(series),
            tick_stage: Some(tick_stage),
        };
    }

    let asked_at = Instant::now();
    if let Err(retry_in_s) = gate.claim(route.host(), asked_at) {
        return Served {
            outcome: TradeReplayOutcome::Failed(TradeReplayFailure::RateLimited { retry_in_s }),
            tick_stage: None,
        };
    }
    let category = bybit_category(venue, &request.market);
    let deadline = asked_at + JOB_DEADLINE;
    let page_spans = pages(request.window, BAR_MS, route.max_rows());
    // `complete`: whether every page of the window was actually fetched. Two independent things
    // can make this false, and only `cancelled` may still be true when this is — see the
    // tick-stage decision after the forming-bar drop for why the two must not be read as one
    // fact. A cancelled run keeps its rows — they were paid for — but must NOT be remembered as
    // this window's answer. `cancelled`: whether the WINDOW ITSELF closed mid-fetch, as opposed
    // to `complete` going false for the forming-bar drop below: only this one discards the tick
    // upgrade outright.
    let walk = walk_klines(
        agent,
        gate,
        request.intent.priority(),
        route,
        1,
        &request.market,
        category,
        &page_spans,
        asked_at,
        deadline,
        &request.cancel,
    );
    // Only a finished or cancelled walk's rows are served; every other ending answers as a
    // failure and the trade window discards what it fetched, as it always has — save a range past
    // the venue's retention, answered from what the terminal holds (`answer_without_bars`).
    let (mut rows, mut complete, cancelled) = match walk.end {
        WalkEnd::Done => (walk.rows, true, false),
        WalkEnd::Cancelled => (walk.rows, false, true),
        WalkEnd::Overdue => {
            return Served {
                outcome: TradeReplayOutcome::Failed(TradeReplayFailure::Transient {
                    diagnostic: format!("trade replay exceeded {}s", JOB_DEADLINE.as_secs()),
                }),
                tick_stage: None,
            };
        }
        WalkEnd::RateLimited => return rate_limited(gate, route.host()),
        WalkEnd::OutOfRetention => {
            let outcome = TradeReplayOutcome::Failed(TradeReplayFailure::Transient {
                diagnostic: "candle range out of retention".into(),
            });
            return answer_without_bars(request, Some(venue), &key, cached, outcome);
        }
        WalkEnd::UnknownSymbol => {
            let outcome = TradeReplayOutcome::Failed(TradeReplayFailure::UnknownSymbol);
            // A delisted market: the cache's bars, kept for the trades on it, are all there is.
            // With none the answer stays the venue's, with no held-tape stage, as before.
            if cached.is_empty() {
                return Served {
                    outcome,
                    tick_stage: None,
                };
            }
            return answer_without_bars(request, Some(venue), &key, cached, outcome);
        }
        WalkEnd::Failed(diagnostic) => {
            return Served {
                outcome: TradeReplayOutcome::Failed(TradeReplayFailure::Transient { diagnostic }),
                tick_stage: None,
            };
        }
    };
    // A window's right edge is routinely in the FUTURE: `replay_window_ms` pads the trade's close by
    // at least `TRAIL_FLOOR_MS`, and nothing clamps that to now. So replaying a trade that closed
    // minutes ago asks every venue for the minute currently forming, and most of them send it.
    // That bar is still changing, and the rows below are merged into the kline cache the LIVE
    // recorder shares, so keeping one files a half-built minute as settled history.
    //
    // Dropped HERE rather than in the parsers, for three reasons. Two venues send no closed-flag
    // at all, so no per-venue filter could cover them. A parser is pure by design, and reading a
    // clock inside one is what would stop the recorded fixtures from being a complete test of it.
    // And the bar's own open time answers the question for every venue at once.
    //
    // The vendor flags the parsers DO read stay: a vendor is authoritative about its own bar in a
    // way a clock comparison is not, and the two disagree only where the vendor is right.
    //
    // `now_unix_ms_i64` answers 0 when the clock precedes the epoch. Zero is not a plausible now,
    // and taking it as one would put every real bar in the future and drop the lot, so a clock
    // that cannot be read leaves the rows exactly as they arrive — today's behaviour.
    let now_ms = crate::util::time::now_unix_ms_i64();
    let before_drop = rows.len();
    if now_ms > 0 {
        let closed_before_ms = (now_ms - BAR_MS) as f64;
        rows.retain(|candle| candle.t_open_ms <= closed_before_ms);
    }
    // A dropped bar makes this run INCOMPLETE, which is exactly what that flag already means: the
    // window has not been fully answered yet. Without this, a window whose only bar is the forming
    // one empties out and is remembered as an authoritative "this market did not trade".
    complete = complete && rows.len() == before_drop;
    write_cached_bars(
        request.address.cache.as_ref(),
        request,
        rows_for_cache(TradeReplaySource::Klines1m, &rows),
    );
    if rows.is_empty() {
        // Only a COMPLETE run may be remembered, empty or not: a cancelled one proves nothing
        // about the window it never finished reading. Nor one the cache answers in part: the
        // remembered empty would hide those bars on every reopen.
        if complete && cached.is_empty() {
            remember_store(cache, request.intent, key.clone(), Remembered::Empty);
        }
        let outcome = TradeReplayOutcome::Empty(TradeReplayEmpty::NoDataInWindow);
        // A cancelled window has no one left to serve the held tape to.
        return match cancelled {
            true => Served {
                outcome,
                tick_stage: None,
            },
            false => answer_without_bars(request, Some(venue), &key, cached, outcome),
        };
    }
    // A window straddling the venue's retention gets only its newer part from the venue; the
    // cache may hold the older part, and nothing else will.
    let mut series = compose(request, Some(venue), fill_from_cache(rows, cached));
    // Only a COMPLETE run may be remembered. Pages are issued left to right, so a cancelled run
    // holds the window's left-hand prefix — typically missing exactly the bars around the exit —
    // and the in-memory ring, unlike the SQLite path, has no coverage re-check to catch that on
    // read. Storing it would serve a silently truncated chart as `Ready` for the life of the
    // entry. The SQLite merge above is unaffected: `cache_covers` re-checks it on every read.
    //
    // The tick stage is gated on `cancelled` alone, NOT on `complete`: a forming-bar drop leaves
    // `complete` false too, but the window is fine and its ticks are fetched independently of the
    // bar layer — queuing the stage is the whole point of this feature, and skipping it here is
    // exactly what used to leave a freshly closed trade stuck on "tics ещё грузятся" forever.
    // CANCELLED is the one reason to skip it outright: the window itself is gone.
    let tick_stage = if cancelled {
        // No stage is queued, so the status must be TERMINAL: `Pending` (compose()'s default)
        // asserts a stage is in flight, and none is. `Failed` reads honestly — whatever a retry
        // would have answered, it never ran.
        series.tick_status = TickStatus::Failed;
        None
    } else {
        Some(stage_and_stamp(Some(venue), &key, &mut series))
    };
    if complete {
        // Settled exactly when no stage was queued — a cancelled window, whose `Failed` is
        // final; a queued stage's `Pending` must be re-decided, see the SQLite-hit branch above.
        remember_store(
            cache,
            request.intent,
            key,
            Remembered::Ready {
                series: series.clone(),
                ticks_settled: tick_stage.is_none(),
            },
        );
    }
    Served {
        outcome: TradeReplayOutcome::Ready(series),
        tick_stage,
    }
}

/// The tick stage for a just-built candle series ([`tick_stage_for`]), with the series stamped
/// to match: a tick series already in hand becomes the stage's baseline and reads `Streaming`;
/// a candle series starts `Pending` again so a reopened view can accept the new stage's result.
///
/// One helper for every site in [`serve`] that produces a fresh candle answer: the
/// ring-hit-but-not-settled branch, the unlisted-venue branch, the SQLite-cache-hit branch, the
/// cached bars short of a window the venue gave none for ([`answer_without_bars`]), and the
/// completed-network-fetch branch — the last of these calls it only on its NON-CANCELLED path;
/// the cancelled sub-branch skips it entirely and stamps [`TickStatus::Failed`] directly, since a
/// window that is already gone has no stage to queue.
///
/// Args:
///     venue: Venue the candles came from.
///     key: The ring key this stage would replace on success.
///     series: The outgoing series, stamped `Streaming` when it already carries ticks and
///         `Pending` when it only carries candles.
///
/// Returns:
///     The stage to queue.
pub(super) fn stage_and_stamp(
    venue: Option<crate::venue::Venue>,
    key: &OutcomeKey,
    series: &mut TradeReplaySeries,
) -> TickStage {
    let mut stage = tick_stage_for(venue, key, &series.candles);
    if series.source.is_ticks() {
        stage.baseline = Some(series.clone());
        series.tick_status = TickStatus::Streaming;
    } else {
        series.tick_status = TickStatus::Pending;
    }
    stage
}

/// The tick upgrade a just-built CANDLE series earns — always one: nothing here refuses it.
///
/// The "already settled" short-circuit this used to take as a parameter no longer lives here: it
/// is checked once, in [`serve`]'s ring-hit branch, before this is ever called — a settled entry
/// is sent exactly as stored, with no stage queued and nothing here re-decided.
///
/// Neither a venue with no public route nor a window older than the route's retention is a
/// refusal: the stage is what reads the tile store and its disk — what an earlier window, the
/// tuner's fetch or the close-time capture filed. It can also fill uncovered focus days from
/// an archive. With neither usable tape nor a venue route it prints `NoRoute` or
/// `OutOfRetention` ([`serve_ticks`]).
/// The retention refusal used to be decided here, before the stage was queued, and every trade
/// older than it (48 h on Binance futures) showed candles alone however much of its tape the
/// terminal held (2026-09-23).
///
/// Args:
///     venue: Venue the candles came from.
///     key: The ring key this stage would replace on success.
///     candles: The exchange klines just composed, carried forward as the eventual tick series'
///         bar layer — see [`TickStage::candles`].
///
/// Returns:
///     The stage to queue.
pub(super) fn tick_stage_for(
    venue: Option<crate::venue::Venue>,
    key: &OutcomeKey,
    candles: &[ChartCandle],
) -> TickStage {
    TickStage {
        baseline: None,
        route: venue.and_then(trade_route),
        archive: venue.and_then(|venue| venue_caps::archive_route(venue, &key.market)),
        key: key.clone(),
        candles: candles.to_vec(),
        fallback: None,
    }
}

/// Whether a window is within a trade route's own documented retention.
///
/// Judges the FOCUS's own right edge — the trade's EXIT ([`ReplayWindow::focus`]) — never the
/// window's padded `from_ms` (D2-3), and never the focus's left edge either: the lead context is
/// optional padding, but the trade itself is not, and [`tick_plan`]'s own retention clip already
/// asks only that the exit be inside retention, clipping everything older. Judging the entry
/// instead was a STRICTLY STRONGER check, and made `tick_plan`'s whole retention-clipping
/// recovery path unreachable for exactly the windows it was written to rescue: a Binance futures
/// trade held ~10 h and closed 40 h ago (retention 48 h) was refused outright although its
/// exit's ticks were comfortably inside retention.
///
/// Free. Not a gate of the tick stage — a window past the retention is still served from the
/// tiles ([`tick_stage_for`]) — but of the tuner's fetch: its startup autoload asks it before
/// queueing a row at all, and its load before calling a row it holds no tape for fetchable, so a
/// row the venue would refuse anyway pays no candle page ahead of the refusal.
///
/// Args:
///     route: The trade route in question.
///     window: The window to check.
///     now_ms: Current Unix time in milliseconds.
///
/// Returns:
///     `true` when the route documents no retention limit, or when the focus's own right edge
///     falls inside the documented limit minus the retention safety margin.
pub fn inside_retention(route: TradeRoute, window: ReplayWindow, now_ms: i64) -> bool {
    route
        .retention_ms()
        .is_none_or(|r| window.focus().1 >= now_ms - r + venue_caps::RETENTION_SAFETY_MS)
}
