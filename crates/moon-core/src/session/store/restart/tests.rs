use super::*;

const SENT_MS: i64 = 1_000_000;

const WAIT: CoreRestart = CoreRestart {
    request: 0xAB,
    conn_epoch: 4,
    sent_ms: SENT_MS,
};

/// A core that accepted and never left must not hold the row and the menu forever, but a slow
/// shutdown inside the limit must not be cut short; a clock stepped back is never an expiry.
#[test]
fn the_wait_expires_only_past_the_limit() {
    assert!(!WAIT.expired(SENT_MS + RESTART_WAIT_MS - 1));
    assert!(WAIT.expired(SENT_MS + RESTART_WAIT_MS));
    assert!(!WAIT.expired(SENT_MS - 60_000));
}

/// The core is still up on the link the request left over: whatever its status, it has not
/// restarted yet. Ending the wait here would call a restart done before the core even stopped.
#[test]
fn not_finished_while_the_link_never_dropped() {
    assert!(!WAIT.finished(4, &ConnStatus::Ready, CoreStartupState::Ready));
}

/// The link dropped and came back, but the core is still starting: not back yet.
#[test]
fn not_finished_until_status_and_startup_are_both_ready() {
    assert!(!WAIT.finished(
        5,
        &ConnStatus::Stage("reconnecting…".into()),
        CoreStartupState::Ready
    ));
    assert!(!WAIT.finished(5, &ConnStatus::Ready, CoreStartupState::Initializing));
}

/// A dropped link followed by a ready, fully started core ends the wait.
#[test]
fn finished_after_a_drop_and_a_ready_return() {
    assert!(WAIT.finished(5, &ConnStatus::Ready, CoreStartupState::Ready));
}

/// Only a receipt for THIS request with a reason refuses it; an acceptance or someone else's
/// receipt leaves the wait open.
#[test]
fn only_this_requests_receipt_with_a_reason_refuses() {
    assert!(WAIT.refused_by(0xAB, "core is busy"));
    assert!(!WAIT.refused_by(0xAB, ""));
    assert!(!WAIT.refused_by(0xAB, "  "));
    assert!(!WAIT.refused_by(0xCD, "core is busy"));
}
