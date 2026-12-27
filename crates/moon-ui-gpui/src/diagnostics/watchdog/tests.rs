//! Synthetic coordination and service clocks avoid wall-clock timing assumptions.

use super::state::{Monitor, Update};

/// A quarter-second poll while an operation is stalled.
fn tick(monitor: &mut Monitor, now: i64, stamp: i64) -> Update {
    monitor.advance(
        now,
        Some(stamp),
        0,
        0,
        || Some("render view".into()),
        || true,
    )
}

/// A short stall goes into history without ever becoming a startup incident.
#[test]
fn short_freeze_then_a_confirmed_open_and_recovery() {
    let mut m = Monitor::new(0);
    for now in (100..4800).step_by(250) {
        tick(&mut m, now, 100);
        assert!(m.open.is_none());
    }
    let short = tick(&mut m, 4800, 4800).finished.unwrap();
    assert_eq!((short.since, short.end), (100, 4800));
    assert_eq!(short.operation.as_deref(), Some("render view"));
    for now in (5050..9800).step_by(250) {
        tick(&mut m, now, 4800);
    }
    assert!(tick(&mut m, 9800, 4800).save);
    assert_eq!(m.open.as_ref().unwrap().since, 4800);
    let recovery = tick(&mut m, 10_050, 10_050);
    assert!(recovery.save && m.open.is_none());
    assert_eq!(recovery.finished.unwrap().since, 4800);
}

/// A password prompt, suspend and a responsive native message loop cannot leave an open freeze.
#[test]
fn no_stamp_sleep_and_modal_loop() {
    let mut m = Monitor::new(0);
    for now in (0..600_000).step_by(250) {
        let update = m.advance(now, None, 0, 0, || None, || panic!("no UI"));
        assert!(m.open.is_none() && update.finished.is_none());
    }
    tick(&mut m, 600_000, 600_000);
    tick(&mut m, 610_000, 600_000);
    assert!(tick(&mut m, 610_250, 610_250).finished.is_none());
    for now in (610_500..616_000).step_by(250) {
        m.advance(now, Some(610_250), 0, 0, || None, || false);
    }
    assert!(m.open.is_none());
}

/// A slow write must not reset a real freeze, and the watchdog alone cannot clear a panic.
#[test]
fn slow_disk_and_panic_recovery() {
    let mut m = Monitor::new(1);
    tick(&mut m, 1, 1);
    let blocked = m.advance(5501, Some(1), 5250, 30, || None, || true);
    assert!(!blocked.recovery && m.open.is_some());
    let recovered = m.advance(5751, Some(5700), 0, 30, || None, || true);
    assert!(recovered.recovery && recovered.save);
    assert_eq!(recovered.finished.unwrap().end, 5700);
}

/// Turning off timing diagnostics must not hide a nested operation or lose its parent.
#[test]
fn nested_spans_restore_the_parent() {
    use crate::diag::stall::{self, StallKind};
    stall::watch_ui();
    let outer = stall::span(StallKind::Tick, "outer");
    {
        let _inner = stall::span(StallKind::Render, "inner");
        assert_eq!(stall::operation().as_deref(), Some("render inner"));
    }
    assert_eq!(stall::operation().as_deref(), Some("tick outer"));
    drop(outer);
    assert!(stall::operation().is_none());
}
