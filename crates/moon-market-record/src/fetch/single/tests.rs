use super::*;
use crate::fetch::venue_caps::KlineRoute;

const HOST: &str = "single.synthetic.invalid";

/// Asks `host` through `gate`; it answers `status` with `headers`, and the caller reads `verdict` of the host.
fn ask_host(
    gate: &ReplayGate,
    host: &'static str,
    status: u16,
    headers: &[(&str, &str)],
    verdict: Result<(), HostState>,
) {
    let mut response = Response::builder().status(status);
    for (name, value) in headers {
        response = response.header(*name, *value);
    }
    let response = response.body(Body::builder().data("{}")).unwrap();
    let _ = ask(
        gate,
        host,
        (Duration::ZERO, 0),
        || Ok(response),
        |_| verdict,
        |state| *state,
    );
}

/// How long `gate` keeps `host` closed.
fn closed(gate: &ReplayGate, host: &'static str) -> Option<u32> {
    gate.refused_for(host, Instant::now())
}

/// A host closed by any other caller gets nothing from this one.
#[test]
fn a_closed_host_is_not_asked() {
    let gate = ReplayGate::new();
    gate.honour_retry_after(HOST, Instant::now(), 90);
    let asked = ask(
        &gate,
        HOST,
        (Duration::ZERO, 0),
        || panic!("a request went to a closed host"),
        |_| Ok::<(), HostState>(()),
        |state| *state,
    );
    assert!(matches!(asked, Err(AskError::Closed(1..=90))));
}

/// What the host answered here stops everyone else: its own wait as it named it, the curve for an
/// outage and for a refusal inside an HTTP 200; a wrong request or an unlisted symbol
/// closes nothing.
#[test]
fn the_answer_reaches_the_shared_gate() {
    let failing = || Err(HostState::Failing);
    for (status, headers, verdict, wait) in [
        (429, &[("retry-after", "77")][..], failing(), Some(77)),
        (429, &[], failing(), Some(30)),
        (503, &[], failing(), Some(30)),
        (200, &[], failing(), Some(30)),
        (200, &[], Err(HostState::Unknown), None),
        (400, &[], Err(HostState::Answering), None),
        (200, &[], Ok(()), None),
    ] {
        let gate = ReplayGate::new();
        let case = format!("HTTP {status} {headers:?} {verdict:?}");
        ask_host(&gate, HOST, status, headers, verdict);
        assert_eq!(closed(&gate, HOST), wait, "{case}");
    }
}

/// Bybit answers an address over its limit with 403 and lifts the ban after ten minutes; the same
/// status elsewhere is an outage like any other.
#[test]
fn a_bybit_ban_is_waited_out_whole() {
    let gate = ReplayGate::new();
    let bybit = KlineRoute::Bybit.host();
    for host in [bybit, HOST] {
        ask_host(&gate, host, 403, &[], Err(HostState::Failing));
    }
    assert_eq!(closed(&gate, bybit), Some(600));
    assert_eq!(closed(&gate, HOST), Some(30));
}

/// A request that never got an answer closes the host like an outage.
#[test]
fn a_transport_failure_closes_the_host() {
    let gate = ReplayGate::new();
    let asked = ask(
        &gate,
        HOST,
        (Duration::ZERO, 0),
        || Err(ureq::Error::ConnectionFailed),
        |_| Ok::<(), HostState>(()),
        |state| *state,
    );
    assert!(matches!(asked, Err(AskError::Transport(_))));
    assert_eq!(closed(&gate, HOST), Some(30));
}

/// Only an answer ends the backoff an outage started; a reply that tells nothing of the host leaves
/// it a step further along.
#[test]
fn only_an_answer_ends_the_backoff() {
    for (verdict, next) in [
        (Ok(()), 30),
        (Err(HostState::Answering), 30),
        (Err(HostState::Unknown), 60),
    ] {
        let gate = ReplayGate::new();
        gate.refuse(HOST, Instant::now() - Duration::from_secs(31));
        ask_host(&gate, HOST, 200, &[], verdict);
        ask_host(&gate, HOST, 503, &[], Err(HostState::Failing));
        assert_eq!(closed(&gate, HOST), Some(next), "{verdict:?}");
    }
}
