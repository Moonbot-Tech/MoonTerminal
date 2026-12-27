use super::*;

/// A quiet replay must retry spacing and local refusals, but never resend accepted demand.
#[test]
fn replay_demand_deadlines_survive_spacing_refusal_and_client_replacement() {
    let gate = ArchiveGate::default();
    let now = Instant::now();
    gate.state.lock().unwrap().last_send = Some(now);
    assert_eq!(
        gate.retry_at(1, "XALPHA", 1, now),
        Some(now + ARCHIVE_SEND_SPACING)
    );
    claim(&gate, 1, "XALPHA", refused(1, 1, now));
    let deadline = gate.retry_at(1, "XALPHA", 1, now).unwrap();
    assert_eq!(deadline, now + ARCHIVE_SEND_RETRY);
    assert_eq!(gate.retry_at(1, "XALPHA", 1, deadline), Some(deadline));
    claim(&gate, 1, "XALPHA", accepted(1));
    assert_eq!(gate.retry_at(1, "XALPHA", 1, deadline), None);
    claim(&gate, 1, "XALPHA", refused(1, ARCHIVE_MAX_REFUSALS, now));
    assert_eq!(gate.retry_at(1, "XALPHA", 1, deadline), None);
    assert_eq!(gate.retry_at(1, "XALPHA", 2, deadline), Some(deadline));
}

#[test]
fn replay_waits_for_all_current_archives_and_retryable_downloads() {
    let gate = ArchiveGate::default();
    let done = || [1, 2].into_iter().all(|id| gate.replay_settled(id, "A", 4));
    let answer = |id, server| {
        let mut request = ArchiveRequest::new(4, Outcome::Answered);
        request.server = server;
        claim(&gate, id, "A", request);
    };
    answer(1, Server::SwitchedOff);
    assert!(!done());
    claim(&gate, 2, "A", accepted(4));
    assert!(!done());
    for server in [
        Server::Unasked,
        Server::Sending { tries: 1 },
        Server::Accepted {
            ticket: 8,
            tries: 1,
            waited: true,
        },
        Server::Busy {
            tries: 1,
            at: Instant::now(),
        },
    ] {
        answer(2, server);
        assert!(!done());
    }
    answer(
        2,
        Server::Busy {
            tries: server::SERVER_BUSY_TRIES,
            at: Instant::now(),
        },
    );
    assert!(done());
    answer(2, Server::Answered);
    assert!(done());
    assert!(!gate.replay_settled(2, "A", 5));
}

fn accepted(epoch: u64) -> ArchiveRequest {
    ArchiveRequest::new(epoch, Outcome::Accepted)
}

fn refused(epoch: u64, count: u32, at: Instant) -> ArchiveRequest {
    ArchiveRequest::new(epoch, Outcome::Refused { count, at })
}

#[test]
fn an_accepted_request_is_never_repeated_for_the_same_client() {
    assert_eq!(
        decide(Some(&accepted(4)), 4, Instant::now()),
        Decision::SkipAccepted,
        "MoonProto retries an accepted request itself, forever; a second send would only add \
         another endless multi-megabyte transfer"
    );
}

#[test]
fn a_replaced_client_reopens_an_accepted_request() {
    assert_eq!(
        decide(Some(&accepted(4)), 5, Instant::now()),
        Decision::SendNewClient,
        "a reconnect installs a new client with empty retained rings, so the archive is gone and \
         must be asked for again"
    );
}

#[test]
fn a_first_request_is_always_allowed() {
    assert_eq!(decide(None, 1, Instant::now()), Decision::SendFirst);
}

#[test]
fn a_refusal_waits_out_its_window_then_may_retry() {
    let now = Instant::now();

    assert_eq!(
        decide(Some(&refused(1, 1, now)), 1, now),
        Decision::SkipRefusalWindow
    );
    assert_eq!(
        decide(Some(&refused(1, 1, now)), 1, now + ARCHIVE_SEND_RETRY),
        Decision::SendRetryRefusal
    );
}

#[test]
fn refusals_stop_at_the_cap_but_the_cap_dies_with_its_client() {
    let now = Instant::now();
    let later = now + ARCHIVE_SEND_RETRY;
    let capped = refused(1, ARCHIVE_MAX_REFUSALS, now);

    assert_eq!(
        decide(Some(&capped), 1, later),
        Decision::SkipRefusalCap,
        "a client whose runtime is gone refuses forever; the cap stops the ticking"
    );
    assert_eq!(
        decide(Some(&capped), 2, later),
        Decision::SendNewClient,
        "the cap must not outlive the client it was counted against"
    );
}

#[test]
fn spacing_holds_back_a_burst_but_not_the_first_send() {
    let now = Instant::now();

    assert!(spacing_allows(None, now));
    assert!(
        !spacing_allows(Some(now), now),
        "a restored layout opens every chart in one frame; their merges must not land together"
    );
    assert!(spacing_allows(Some(now), now + ARCHIVE_SEND_SPACING));
}

#[test]
fn forgetting_a_provider_leaves_its_neighbours_claimed() {
    let gate = ArchiveGate::default();
    {
        let mut state = gate.state.lock().unwrap();
        state
            .markets
            .entry(42)
            .or_default()
            .insert("BTCUSDT".to_string(), accepted(1));
        state
            .markets
            .entry(7)
            .or_default()
            .insert("ETHUSDT".to_string(), accepted(1));
    }

    gate.forget_provider(42);

    let state = gate.state.lock().unwrap();
    assert!(!state.markets.contains_key(&42));
    assert!(
        state.markets[&7].contains_key("ETHUSDT"),
        "a departed provider must not take another provider's claims with it"
    );
}

#[test]
fn an_answered_request_is_never_repeated_either() {
    let answered = ArchiveRequest::new(4, Outcome::Answered);
    assert_eq!(
        decide(Some(&answered), 4, Instant::now()),
        Decision::SkipAccepted
    );
    assert_eq!(
        decide(Some(&answered), 5, Instant::now()),
        Decision::SendNewClient,
        "an answer belongs to the client that received it"
    );
}

fn claim(gate: &ArchiveGate, provider: CoreId, market: &str, request: ArchiveRequest) {
    gate.state
        .lock()
        .unwrap()
        .markets
        .entry(provider)
        .or_default()
        .insert(market.to_string(), request);
}

#[test]
fn an_answer_moves_only_an_accepted_request() {
    let gate = ArchiveGate::default();
    claim(&gate, 1, "BTCUSDT", accepted(1));
    claim(&gate, 1, "ETHUSDT", refused(1, 1, Instant::now()));

    gate.answered(1, "BTCUSDT", 1, 0, &merged());
    gate.answered(1, "ETHUSDT", 1, 0, &merged());
    gate.answered(2, "BTCUSDT", 1, 0, &merged());

    let state = gate.state.lock().unwrap();
    assert_eq!(state.markets[&1]["BTCUSDT"].outcome, Outcome::Answered);
    assert!(
        matches!(
            state.markets[&1]["ETHUSDT"].outcome,
            Outcome::Refused { .. }
        ),
        "a refusal was never sent, so no answer can belong to it"
    );
    assert!(
        !state.markets.contains_key(&2),
        "an answer for a market this gate never asked records nothing"
    );
}

#[test]
fn a_waiting_reader_wakes_on_the_answer_not_at_the_deadline() {
    let gate = std::sync::Arc::new(ArchiveGate::default());
    claim(&gate, 1, "BTCUSDT", accepted(1));
    let answering = gate.clone();
    let answer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        answering.answered(1, "BTCUSDT", 1, 0, &merged());
    });

    let started = Instant::now();
    let waited = gate.wait_for_answer(
        1,
        "BTCUSDT",
        1,
        started + Duration::from_secs(10),
        || true,
        (|| {}, || {}),
    );
    answer.join().unwrap();

    assert_eq!(waited, ArchiveWait::Answered);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_market_answered_earlier_returns_without_waiting() {
    let gate = ArchiveGate::default();
    claim(
        &gate,
        1,
        "BTCUSDT",
        ArchiveRequest::new(1, Outcome::Answered),
    );
    let started = Instant::now();
    let waited = gate.wait_for_answer(
        1,
        "BTCUSDT",
        1,
        started + Duration::from_secs(10),
        || true,
        (|| {}, || {}),
    );
    assert_eq!(waited, ArchiveWait::Answered);
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn a_refused_send_and_a_silent_core_both_end_the_wait() {
    let gate = ArchiveGate::default();
    claim(&gate, 1, "ETHUSDT", refused(1, 1, Instant::now()));
    let now = Instant::now();
    assert_eq!(
        gate.wait_for_answer(
            1,
            "ETHUSDT",
            1,
            now + Duration::from_secs(10),
            || true,
            (|| {}, || {})
        ),
        ArchiveWait::Refused
    );

    claim(&gate, 1, "BTCUSDT", accepted(1));
    let started = Instant::now();
    assert_eq!(
        gate.wait_for_answer(
            1,
            "BTCUSDT",
            1,
            started + Duration::from_millis(50),
            || true,
            (|| {}, || {})
        ),
        ArchiveWait::TimedOut
    );
}

/// A core that never answers (older than Moonbot 7.73 N5) costs one wait per market and client,
/// not one per row: the next reader returns at once, and a late answer still settles it.
#[test]
fn a_wait_that_ran_out_is_not_sat_out_again() {
    let gate = ArchiveGate::default();
    claim(&gate, 1, "BTCUSDT", accepted(1));
    let first = Instant::now();
    assert_eq!(
        gate.wait_for_answer(
            1,
            "BTCUSDT",
            1,
            first + Duration::from_millis(50),
            || true,
            (|| {}, || {})
        ),
        ArchiveWait::TimedOut
    );

    let second = Instant::now();
    assert_eq!(
        gate.wait_for_answer(
            1,
            "BTCUSDT",
            1,
            second + Duration::from_secs(10),
            || true,
            (|| {}, || {})
        ),
        ArchiveWait::TimedOut
    );
    assert!(second.elapsed() < Duration::from_secs(1));

    gate.answered(1, "BTCUSDT", 1, 0, &merged());
    assert_eq!(
        gate.state.lock().unwrap().markets[&1]["BTCUSDT"].outcome,
        Outcome::Answered
    );
}

#[test]
fn an_unsent_request_is_retried_until_it_goes_out() {
    let gate = ArchiveGate::default();
    let mut sends = 0;
    let started = Instant::now();
    let waited = gate.wait_for_answer(
        1,
        "BTCUSDT",
        1,
        started + Duration::from_secs(10),
        || true,
        (
            || {
                sends += 1;
                // The third try gets past the spacing; the core has already answered by then.
                if sends == 3 {
                    claim(
                        &gate,
                        1,
                        "BTCUSDT",
                        ArchiveRequest::new(1, Outcome::Answered),
                    );
                }
            },
            || {},
        ),
    );
    assert_eq!(waited, ArchiveWait::Answered);
    assert_eq!(sends, 3);
}

#[test]
fn a_reconnect_releases_its_waiting_reader() {
    let gate = std::sync::Arc::new(ArchiveGate::default());
    claim(&gate, 1, "BTCUSDT", accepted(1));
    let current = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let replacing = current.clone();
    let reconnect = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        replacing.store(false, std::sync::atomic::Ordering::SeqCst);
    });

    let started = Instant::now();
    let waited = gate.wait_for_answer(
        1,
        "BTCUSDT",
        1,
        started + Duration::from_secs(10),
        || current.load(std::sync::atomic::Ordering::SeqCst),
        (|| {}, || {}),
    );
    reconnect.join().unwrap();

    assert_eq!(waited, ArchiveWait::Superseded);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "a replaced client answers nothing; its reader must not sit out the deadline"
    );
}

#[test]
fn an_answer_from_the_previous_connection_settles_nothing() {
    let gate = ArchiveGate::default();
    // The new connection (epoch 2) has already asked; the old one's answer is still in flight.
    claim(&gate, 1, "BTCUSDT", accepted(2));

    gate.answered(1, "BTCUSDT", 1, 0, &merged());
    assert_eq!(
        gate.state.lock().unwrap().markets[&1]["BTCUSDT"].outcome,
        Outcome::Accepted,
        "the new core has not answered; the old connection's merge is not in its rings"
    );

    gate.answered(1, "BTCUSDT", 2, 0, &merged());
    assert_eq!(
        gate.state.lock().unwrap().markets[&1]["BTCUSDT"].outcome,
        Outcome::Answered
    );
}

#[test]
fn a_stale_reader_never_sends_through_its_dead_client() {
    let gate = ArchiveGate::default();
    let mut sends = 0;
    let waited = gate.wait_for_answer(
        1,
        "BTCUSDT",
        1,
        Instant::now() + Duration::from_secs(10),
        || false,
        (|| sends += 1, || {}),
    );
    assert_eq!(waited, ArchiveWait::Superseded);
    assert_eq!(
        sends, 0,
        "a send through a replaced client would overwrite the new client's request"
    );
}

#[test]
fn forgetting_the_provider_releases_its_waiting_reader_without_a_resend() {
    let gate = std::sync::Arc::new(ArchiveGate::default());
    claim(&gate, 1, "BTCUSDT", accepted(1));
    let forgetting = gate.clone();
    let forget = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        forgetting.forget_provider(1);
    });

    let sends = std::sync::atomic::AtomicUsize::new(0);
    let started = Instant::now();
    let waited = gate.wait_for_answer(
        1,
        "BTCUSDT",
        1,
        started + Duration::from_secs(10),
        // A respawn forgets the provider before the old slot goes dark: the old client still
        // looks current here.
        || true,
        (
            || {
                sends.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            },
            || {},
        ),
    );
    forget.join().unwrap();

    assert_eq!(waited, ArchiveWait::Superseded);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(
        sends.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "a resend through the dying client would record a claim the new slot's first epoch          collides with, and the new client's request would never go out"
    );
    assert!(!gate.state.lock().unwrap().markets.contains_key(&1));
}

fn merged() -> ChartArchiveAnswer {
    ChartArchiveAnswer::Merged {
        trades: 100,
        range_ms: Some((1, 2)),
    }
}

fn refused_with(code: u16) -> ChartArchiveAnswer {
    ChartArchiveAnswer::Failed {
        error: format!("RequestServerChart failed with code {code}: refused"),
    }
}

/// The core archive answered and a ChartServer download is on its way under `ticket`.
fn downloading(epoch: u64, ticket: u64) -> ArchiveRequest {
    ArchiveRequest {
        server: Server::Accepted {
            ticket,
            tries: 1,
            waited: false,
        },
        ..ArchiveRequest::new(epoch, Outcome::Answered)
    }
}

fn server_of(gate: &ArchiveGate, provider: CoreId, market: &str) -> Server {
    gate.state.lock().unwrap().markets[&provider][market].server
}

/// The two answers of one market are told apart by ticket: the ChartServer one must not be taken
/// for the core's (which would leave the download "in flight" forever and hold every tape reader),
/// nor the core's for the ChartServer one.
#[test]
fn the_chart_server_answer_settles_only_the_chart_server_half() {
    let gate = ArchiveGate::default();
    claim(&gate, 1, "BTCUSDT", accepted(1));
    gate.answered(1, "BTCUSDT", 1, 5, &merged());
    assert_eq!(
        gate.state.lock().unwrap().markets[&1]["BTCUSDT"].outcome,
        Outcome::Answered
    );
    assert_eq!(server_of(&gate, 1, "BTCUSDT"), Server::Unasked);

    claim(&gate, 1, "BTCUSDT", downloading(1, 9));
    gate.answered(1, "BTCUSDT", 1, 9, &merged());
    assert_eq!(server_of(&gate, 1, "BTCUSDT"), Server::Answered);
}

/// Once the core archive answered, the ChartServer half is due at once — a chart read that comes
/// by sends it — and nothing is due once it answered.
#[test]
fn the_chart_server_half_is_offered_after_the_core_archive_and_then_never_again() {
    let gate = ArchiveGate::default();
    let now = Instant::now();
    claim(
        &gate,
        1,
        "BTCUSDT",
        ArchiveRequest::new(1, Outcome::Answered),
    );
    assert_eq!(gate.retry_at(1, "BTCUSDT", 1, now), Some(now));

    claim(&gate, 1, "BTCUSDT", downloading(1, 9));
    assert_eq!(gate.retry_at(1, "BTCUSDT", 1, now), None);
    gate.answered(1, "BTCUSDT", 1, 9, &merged());
    assert_eq!(gate.retry_at(1, "BTCUSDT", 1, now), None);
}

/// A core older than N6 (400) or without the license (403) refuses every market alike: asking it
/// for each further chart would only collect the same refusal, so it is asked no more under that
/// connection — and asked again after a reconnect, which may meet an updated core.
#[test]
fn a_core_wide_refusal_stops_chart_server_asks_for_that_connection_only() {
    for code in [400, 403] {
        let gate = ArchiveGate::default();
        let now = Instant::now();
        claim(&gate, 1, "BTCUSDT", downloading(1, 9));
        claim(
            &gate,
            1,
            "ETHUSDT",
            ArchiveRequest::new(1, Outcome::Answered),
        );
        gate.answered(1, "BTCUSDT", 1, 9, &refused_with(code));

        assert_eq!(server_of(&gate, 1, "BTCUSDT"), Server::Answered);
        assert_eq!(gate.retry_at(1, "ETHUSDT", 1, now), None, "code {code}");
        assert!(gate.replay_settled(1, "ETHUSDT", 1));
        let state = gate.state.lock().unwrap();
        assert!(!state.server_open(1, 1));
        assert!(state.server_open(1, 2), "a new connection may ask again");
    }
}

/// A busy core (503) is asked again after the wait; a 404 for one market is final for it alone.
#[test]
fn a_busy_answer_waits_and_a_missing_market_does_not_close_the_core() {
    let gate = ArchiveGate::default();
    claim(&gate, 1, "BTCUSDT", downloading(1, 9));
    gate.answered(1, "BTCUSDT", 1, 9, &refused_with(503));
    let Server::Busy { tries: 1, at } = server_of(&gate, 1, "BTCUSDT") else {
        panic!("a busy answer must leave the market waiting for a retry");
    };
    assert_eq!(
        gate.retry_at(1, "BTCUSDT", 1, at),
        Some(at + server::SERVER_BUSY_RETRY)
    );

    claim(&gate, 1, "ETHUSDT", downloading(1, 10));
    gate.answered(1, "ETHUSDT", 1, 10, &refused_with(404));
    assert_eq!(server_of(&gate, 1, "ETHUSDT"), Server::Answered);
    assert!(gate.state.lock().unwrap().server_open(1, 1));
}

/// No more than [`SERVER_IN_FLIGHT`] downloads per core: the core refuses a fifth with 503, and
/// its other clients share the same four.
#[test]
fn chart_server_downloads_per_core_are_capped() {
    let gate = ArchiveGate::default();
    for (i, market) in ["A", "B", "C"].into_iter().enumerate() {
        claim(&gate, 1, market, downloading(1, i as u64));
    }
    let state = gate.state.lock().unwrap();
    assert!(!state.server_open(1, 1));
    assert!(
        state.server_open(2, 1),
        "another core has its own downloads"
    );
}

/// The tape reader copies the ring once the core's archive AND its ChartServer download are in;
/// a download still on its way holds it until the answer.
#[test]
fn a_tape_reader_waits_for_the_chart_server_download_too() {
    let gate = std::sync::Arc::new(ArchiveGate::default());
    claim(&gate, 1, "BTCUSDT", downloading(1, 9));
    let answering = gate.clone();
    let answer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        answering.answered(1, "BTCUSDT", 1, 9, &merged());
    });
    let started = Instant::now();
    let waited = gate.wait_for_answer(
        1,
        "BTCUSDT",
        1,
        started + Duration::from_secs(10),
        || true,
        (|| {}, || {}),
    );
    answer.join().unwrap();
    assert_eq!(waited, ArchiveWait::Answered);
    assert_eq!(server_of(&gate, 1, "BTCUSDT"), Server::Answered);
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// A download that outlives the deadline still lets the reader copy the core's archive, and the
/// next reader of the market does not sit the deadline out again.
#[test]
fn a_late_chart_server_download_is_waited_out_once() {
    let gate = ArchiveGate::default();
    claim(&gate, 1, "BTCUSDT", downloading(1, 9));
    let first = Instant::now();
    assert_eq!(
        gate.wait_for_answer(
            1,
            "BTCUSDT",
            1,
            first + Duration::from_millis(50),
            || true,
            (|| {}, || {})
        ),
        ArchiveWait::Answered
    );
    let second = Instant::now();
    assert_eq!(
        gate.wait_for_answer(
            1,
            "BTCUSDT",
            1,
            second + Duration::from_secs(10),
            || true,
            (|| {}, || {})
        ),
        ArchiveWait::Answered
    );
    assert!(second.elapsed() < Duration::from_secs(1));
}

/// The reader offers the ChartServer half once; a half that stays unasked (spacing, the core's
/// switch off) does not hold the copy back.
#[test]
fn a_tape_reader_offers_the_chart_server_half_once_and_does_not_wait_on_it() {
    let gate = ArchiveGate::default();
    claim(
        &gate,
        1,
        "BTCUSDT",
        ArchiveRequest::new(1, Outcome::Answered),
    );
    let mut offers = 0;
    let started = Instant::now();
    let waited = gate.wait_for_answer(
        1,
        "BTCUSDT",
        1,
        started + Duration::from_secs(10),
        || true,
        (|| {}, || offers += 1),
    );
    assert_eq!(waited, ArchiveWait::Answered);
    assert_eq!(offers, 1);
    assert!(started.elapsed() < Duration::from_secs(1));
}

/// A manual load is answered by its own ticket on its own provider: its result reaches the toast
/// queue with the core the user clicked, and the market's automatic state does not move.
#[test]
fn a_manual_load_reports_its_own_answer_and_leaves_the_market_alone() {
    let gate = ArchiveGate::default();
    claim(&gate, 1, "BTCUSDT", accepted(1));
    gate.state.lock().unwrap().manual.insert(
        (1, 42),
        ManualAsk {
            core: 3,
            market: "BTCUSDT".to_string(),
        },
    );
    // Another provider's ticket 42 is not this load.
    gate.answered(2, "BTCUSDT", 1, 42, &merged());
    assert!(gate.take_results().is_empty());

    gate.answered(1, "BTCUSDT", 1, 42, &refused_with(403));
    assert_eq!(
        gate.take_results(),
        vec![ServerChartResult {
            core: 3,
            market: "BTCUSDT".to_string(),
            answer: refused_with(403),
        }]
    );
    assert_eq!(
        gate.state.lock().unwrap().markets[&1]["BTCUSDT"].outcome,
        Outcome::Accepted,
        "the manual answer is not the core archive the market waits for"
    );
    assert!(gate.take_results().is_empty());
}

/// A market waiting behind a full in-flight cap still gets a time to come back: a reader that
/// reads only on its own schedule would otherwise never ask once a download finished.
#[test]
fn a_market_behind_the_in_flight_cap_is_re_offered_later() {
    let gate = ArchiveGate::default();
    let now = Instant::now();
    for (i, market) in ["A", "B", "C"].into_iter().enumerate() {
        claim(&gate, 1, market, downloading(1, i as u64));
    }
    claim(&gate, 1, "D", ArchiveRequest::new(1, Outcome::Answered));
    let at = gate.retry_at(1, "D", 1, now).expect("re-offered");
    assert!(at > now && at <= now + server::SERVER_BUSY_RETRY);
}

/// A confirmed same-market restart keeps the client, so the gate is told it serves a new process:
/// what the departed process answered or refused is asked again, a ChartServer refusal no longer
/// holds, and what MoonProto still owns — an unanswered core request it re-sends itself, a
/// ChartServer download in flight, a manual load — is left alone. Breaks when the restart is not
/// reopened (the restart's hole stays), when an open request is re-asked (a duplicate transfer
/// beside MoonProto's own re-send), or when an in-flight download loses its ticket.
#[test]
fn a_new_process_reopens_what_the_departed_one_settled_and_keeps_what_is_open() {
    let gate = ArchiveGate::default();
    let now = Instant::now();
    claim(&gate, 1, "ANSWERED", downloading(1, 9));
    gate.answered(1, "ANSWERED", 1, 9, &refused_with(403));
    claim(&gate, 1, "OPEN", accepted(1));
    claim(&gate, 1, "DOWNLOADING", downloading(1, 11));
    claim(&gate, 1, "REFUSED", refused(1, ARCHIVE_MAX_REFUSALS, now));
    claim(&gate, 2, "OTHER", ArchiveRequest::new(1, Outcome::Answered));
    gate.state.lock().unwrap().manual.insert(
        (1, 30),
        ManualAsk {
            core: 1,
            market: "ANSWERED".to_string(),
        },
    );
    assert!(!gate.state.lock().unwrap().server_open(1, 1));

    gate.new_process(1);

    let state = gate.state.lock().unwrap();
    assert!(
        state.server_open(1, 1),
        "the new process may answer ChartServer"
    );
    for market in ["ANSWERED", "REFUSED"] {
        assert_eq!(
            decide(state.current(1, market, 1), 1, now),
            Decision::SendNewProcess,
            "{market} is asked of the new process"
        );
    }
    assert_eq!(state.markets[&1]["ANSWERED"].server, Server::Unasked);
    assert_eq!(
        decide(state.current(1, "OPEN", 1), 1, now),
        Decision::SkipAccepted,
        "MoonProto re-sends an open request itself"
    );
    assert!(matches!(
        state.markets[&1]["DOWNLOADING"].server,
        Server::Accepted { ticket: 11, .. }
    ));
    assert!(
        state.manual.contains_key(&(1, 30)),
        "a manual load keeps its toast"
    );
    assert_eq!(
        state.markets[&2]["OTHER"].outcome,
        Outcome::Answered,
        "another provider is untouched"
    );
    drop(state);
    assert_eq!(
        gate.retry_at(1, "ANSWERED", 1, now),
        Some(now),
        "a reader that schedules itself comes back for it"
    );
}

/// A market held back because the core's switch was off is not re-read on every chart read; the
/// core's config turning the switch on reopens it, and only it. Breaks when the switch-off state
/// latches for the whole connection again (the market never loads once the user turns the switch
/// on, the manual row being hidden then), or when a send refusal is reopened with it.
#[test]
fn a_market_held_back_by_the_switch_is_reopened_when_it_turns_on() {
    let now = Instant::now();
    let gate = ArchiveGate::default();
    let held = ArchiveRequest {
        server: Server::SwitchedOff,
        ..ArchiveRequest::new(1, Outcome::Answered)
    };
    assert!(
        !held.server_due(now),
        "nothing re-reads the switch per frame"
    );
    claim(&gate, 1, "HELD", held);
    claim(
        &gate,
        1,
        "REFUSED",
        ArchiveRequest {
            server: Server::Skipped,
            ..ArchiveRequest::new(1, Outcome::Answered)
        },
    );

    gate.switch_turned_on(1);

    assert_eq!(server_of(&gate, 1, "HELD"), Server::Unasked);
    assert_eq!(server_of(&gate, 1, "REFUSED"), Server::Skipped);
    assert_eq!(gate.retry_at(1, "HELD", 1, now), Some(now));
}
