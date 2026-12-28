//! Synthetic UI and service clocks avoid wall-clock timing assumptions.

use super::state::{Changes, Monitor, Ticks, Time, Update};

/// Poll independently of the stamp producer.
fn tick(m: &mut Monitor, ticks: &Ticks, now: i64, writing: i64, hung: bool) -> Update {
    m.advance(
        Time {
            mono: now,
            utc: now,
        },
        ticks.take(now),
        writing,
        Changes::default(),
        || Some("render view".into()),
        || hung,
    )
}

/// A short stall goes into history without ever becoming a startup incident.
#[test]
fn short_freeze_then_a_confirmed_open_and_recovery() {
    let mut m = Monitor::new(0);
    let ticks = Ticks::new();
    ticks.stamp(100);
    for now in (100..4800).step_by(250) {
        tick(&mut m, &ticks, now, 0, true);
        assert!(m.open.is_none());
    }
    ticks.stamp(4800);
    let short = tick(&mut m, &ticks, 4800, 0, true).finished.unwrap();
    assert_eq!((short.since, short.end), (100, 4800));
    assert_eq!(short.operation.as_deref(), Some("render view"));
    for now in (5050..9800).step_by(250) {
        tick(&mut m, &ticks, now, 0, true);
    }
    assert!(tick(&mut m, &ticks, 9800, 0, true).save);
    assert_eq!(m.open.as_ref().unwrap().since, 4800);
    tick(&mut m, &ticks, 13_050, 3000, true);
    assert_eq!(m.open.as_ref().unwrap().since, 4800);
    ticks.stamp(13_100);
    let recovery = tick(&mut m, &ticks, 13_200, 0, true);
    assert!(recovery.save && m.open.is_none());
    assert_eq!(recovery.finished.unwrap().since, 4800);
}

/// A password prompt, suspend and a responsive native message loop cannot leave an open freeze.
#[test]
fn no_stamp_sleep_and_modal_loop() {
    let mut m = Monitor::new(0);
    let ticks = Ticks::new();
    for now in (0..600_000).step_by(250) {
        let update = tick(&mut m, &ticks, now, 0, true);
        assert!(m.open.is_none() && update.finished.is_none());
    }
    ticks.stamp(600_000);
    tick(&mut m, &ticks, 600_000, 0, true);
    tick(&mut m, &ticks, 610_000, 0, true);
    ticks.stamp(610_250);
    assert!(tick(&mut m, &ticks, 610_250, 0, true).finished.is_none());
    for now in (610_500..616_000).step_by(250) {
        tick(&mut m, &ticks, now, 0, false);
    }
    assert!(m.open.is_none());
    ticks.stamp(616_000);
    assert!(tick(&mut m, &ticks, 616_000, 0, true).finished.is_none());
}

/// A slow write must not reset a real freeze, and the watchdog alone cannot clear a panic.
#[test]
fn slow_disk_and_panic_recovery() {
    let mut m = Monitor::new(0);
    let ticks = Ticks::new();
    ticks.stamp(1);
    tick(&mut m, &ticks, 1, 0, true);
    tick(&mut m, &ticks, 5501, 5250, true);
    assert!(m.open.is_some());
    ticks.stamp(5700);
    let recovered = m.advance(
        Time {
            mono: 5751,
            utc: 5751,
        },
        ticks.take(5751),
        0,
        Changes {
            recovery: true,
            ..Default::default()
        },
        || None,
        || true,
    );
    assert!(recovered.save);
    assert_eq!(recovered.finished.unwrap().end, 5700);
    let backwards = m.advance(
        Time {
            mono: 6001,
            utc: 4500,
        },
        ticks.take(6001),
        0,
        Changes {
            recovery: true,
            ..Default::default()
        },
        || None,
        || true,
    );
    assert!(backwards.save);
}

/// A writer opening after the first stamp must reach a short run without moving the minute sample.
#[test]
fn writer_open_at_1500_reaches_a_forty_second_run() {
    let mut m = Monitor::new(0);
    let ticks = Ticks::new();
    let mut pages = Vec::new();
    for now in (100..=60_100).step_by(100) {
        ticks.stamp(now);
        let update = m.advance(
            Time {
                mono: now,
                utc: now,
            },
            ticks.take(now),
            0,
            Changes {
                logs: u64::from(now >= 1500),
                ..Default::default()
            },
            || None,
            || true,
        );
        if update.facts && update.save {
            pages.push(now);
        }
        if now == 40_000 {
            assert_eq!(pages, [100, 3500]);
        }
    }
    assert_eq!(pages, [100, 3500, 60_100]);
}

/// Late polls, a blocked checkpoint and a wall-clock step cannot create gaps between UI ticks.
#[test]
fn only_stamp_gaps_count() {
    let mut m = Monitor::new(0);
    let ticks = Ticks::new();
    for now in (100..=3500).step_by(100) {
        ticks.stamp(now);
        if matches!(now, 100 | 1600 | 3500) {
            let update = m.advance(
                Time {
                    mono: now,
                    utc: now + if now >= 3500 { 1500 } else { 0 },
                },
                ticks.take(now),
                if now == 3500 { 1700 } else { 0 },
                Changes::default(),
                || None,
                || true,
            );
            assert!(update.finished.is_none() && m.open.is_none());
        }
    }
    ticks.stamp(5100);
    ticks.stamp(6200);
    assert_eq!(ticks.take(6300).gap, Some((3500, 5100)));
}

/// A killed hook has no recovery, even when a faster concurrent hook already finished.
#[test]
fn only_a_stamp_after_hook_return_and_grace_recovers_a_panic() {
    let recovery = super::Recovery::default();
    recovery.begin();
    recovery.begin();
    recovery.end(2, 100);
    assert!(!recovery.stamp(2500));
    recovery.end(1, 2600);
    assert!(!recovery.stamp(3599));
    assert!(recovery.stamp(3600));
    assert_eq!(
        recovery
            .recovered
            .load(std::sync::atomic::Ordering::Acquire),
        2
    );
    assert!(!recovery.stamp(4000));
}
