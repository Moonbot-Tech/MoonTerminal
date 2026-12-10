//! Regression coverage for the silent-provider mark.

use super::*;

const CORE: CoreId = 7;

/// A provider whose trade mark does not move for the whole limit is marked silent, and not a
/// millisecond earlier: an early mark would move a healthy group's tape on a quiet second.
#[test]
fn a_provider_is_silent_only_once_the_limit_passes_without_a_trade() {
    let start = Instant::now();
    let mut silent = SilentProviders::default();
    silent.observe(CORE, Some(100), start);
    silent.observe(
        CORE,
        Some(100),
        start + SILENCE_LIMIT - Duration::from_millis(1),
    );
    assert!(!silent.is_silent(CORE));
    silent.observe(CORE, Some(100), start + SILENCE_LIMIT);
    assert!(silent.is_silent(CORE));
}

/// A trade restarts the window, and a silent core that delivers one is no longer silent — the
/// only way a core that kept its seat (no other Ready core) earns its rank back.
#[test]
fn a_trade_restarts_the_window_and_clears_the_mark() {
    let start = Instant::now();
    let mut silent = SilentProviders::default();
    silent.observe(CORE, None, start);
    silent.observe(
        CORE,
        Some(5),
        start + SILENCE_LIMIT - Duration::from_millis(1),
    );
    silent.observe(
        CORE,
        Some(5),
        start + SILENCE_LIMIT + Duration::from_secs(1),
    );
    assert!(!silent.is_silent(CORE), "the trade restarted the window");
    silent.observe(CORE, Some(5), start + SILENCE_LIMIT * 2);
    assert!(silent.is_silent(CORE));
    silent.observe(
        CORE,
        Some(6),
        start + SILENCE_LIMIT * 2 + Duration::from_secs(1),
    );
    assert!(!silent.is_silent(CORE));
}

/// A core that leaves the seat and takes it again starts from a fresh baseline: the time it spent
/// account-only, unsubscribed, is not silence.
#[test]
fn a_new_watch_starts_from_a_fresh_baseline() {
    let start = Instant::now();
    let mut silent = SilentProviders::default();
    silent.observe(CORE, Some(1), start);
    silent.watch_only(|_| false);
    silent.observe(CORE, Some(1), start + SILENCE_LIMIT * 3);
    silent.observe(
        CORE,
        Some(1),
        start + SILENCE_LIMIT * 3 + Duration::from_secs(1),
    );
    assert!(!silent.is_silent(CORE));
}

/// Leaving the watch keeps the mark — an account-only core receives no trades and cannot prove
/// itself — while a rebuilt feed or a removed core forgets it.
#[test]
fn the_mark_outlives_the_watch_but_not_the_connection() {
    let start = Instant::now();
    let mut silent = SilentProviders::default();
    silent.observe(CORE, None, start);
    silent.observe(CORE, None, start + SILENCE_LIMIT);
    silent.watch_only(|_| false);
    assert!(silent.is_silent(CORE));
    silent.forget(CORE);
    assert!(!silent.is_silent(CORE));

    silent.observe(CORE, None, start);
    silent.observe(CORE, None, start + SILENCE_LIMIT);
    silent.retain(|core| core != CORE);
    assert!(!silent.is_silent(CORE));
}

/// A new client inside one connection slot stamps with its own clock, starting near zero: its
/// first trades read LOWER than the old client's newest stamp and must still count, or a healthy
/// provider is marked silent after every in-feed reconnect.
#[test]
fn a_lower_stamp_from_a_new_client_counts_as_a_trade() {
    let start = Instant::now();
    let mut silent = SilentProviders::default();
    silent.observe(CORE, Some(9_000_000), start);
    silent.observe(
        CORE,
        Some(40),
        start + SILENCE_LIMIT - Duration::from_secs(1),
    );
    silent.observe(
        CORE,
        Some(40),
        start + SILENCE_LIMIT + Duration::from_secs(1),
    );
    assert!(!silent.is_silent(CORE));
}
