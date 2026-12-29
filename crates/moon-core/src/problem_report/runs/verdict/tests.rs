//! A missing clean mark is insufficient evidence of an incident.

use super::*;
use crate::problem_report::runs::OpenFreeze;

/// Use increasing sequences independent of the run's UI timestamp.
fn event(at: i64) -> Incident {
    Incident {
        at,
        sequence: at as u64,
        ..Default::default()
    }
}

/// A weekend hang is newer than a Saturday crash if the watchdog was alive on Sunday.
#[test]
fn long_freeze_is_dated_by_last_life() {
    let now = 3 * DAY;
    let mut run = RunRecord::new(1, "test");
    run.state = State::Running;
    run.freeze = Some(OpenFreeze {
        since: DAY,
        operation: None,
    });
    run.last_alive = now - 60_000;
    let pairs = [
        PreviousRun {
            id: run.id.clone(),
            run: Some(run),
            crash: None,
        },
        PreviousRun {
            id: "2-1".into(),
            run: None,
            crash: Some(CrashRecord {
                native: Some(event(now - HOUR)),
                ..Default::default()
            }),
        },
    ];
    assert!(matches!(
        newest_unseen(&pairs, now).unwrap().1.verdict,
        Verdict::Frozen { since: DAY, .. }
    ));
}

/// Corruption must neither leak files forever nor lose a recent run before its first hour.
#[test]
fn unreadable_files_age_by_name() {
    let runs = (1..=21)
        .map(|start| PreviousRun {
            id: format!("{start}-1"),
            run: None,
            crash: None,
        })
        .collect::<Vec<_>>();
    assert!(expired(&runs, HOUR).is_empty());
    assert_eq!(expired(&runs, HOUR + 1), ["1-1"]);
}

/// Every row of the startup decision table, with both UI and watchdog times.
#[test]
fn decision_table() {
    use Verdict::*;
    let frozen = Frozen {
        since: 30,
        last_alive: 50,
        operation: Some("paint".into()),
    };
    for (native, panic, clean, alive, open, expected, survived) in [
        (true, true, true, true, true, Crash { at: 40 }, 1),
        (false, true, false, false, true, Crash { at: 20 }, 0),
        (false, true, true, false, true, None, 1),
        (false, true, false, true, false, None, 1),
        (false, true, false, true, true, frozen.clone(), 1),
        (false, false, false, true, true, frozen, 0),
        (false, false, true, true, true, None, 0),
        (false, false, false, true, false, None, 0),
        (false, false, true, true, false, None, 0),
    ] {
        let mut run = RunRecord::new(1, "test");
        run.state = if clean { State::Clean } else { State::Running };
        run.recovered = Some(if alive { 20 } else { 0 });
        run.ui = Some(if alive { 30 } else { 10 });
        run.last_alive = 50;
        run.freeze = open.then(|| OpenFreeze {
            since: 30,
            operation: Some("paint".into()),
        });
        let crash = CrashRecord {
            native: native.then(|| event(40)),
            panics: panic.then(|| event(20)).into_iter().collect(),
            ..Default::default()
        };
        let result = verdict(Some(&run), Some(&crash));
        assert_eq!(result.verdict, expected);
        assert_eq!(result.survived.len(), survived);
        run.state = State::Quitting;
        let quitting = if native {
            Crash { at: 40 }
        } else if panic && !alive {
            Crash { at: 20 }
        } else {
            None
        };
        assert_eq!(verdict(Some(&run), Some(&crash)).verdict, quitting);
    }
}

/// A heartbeat between panics cannot clear the second, even while quitting.
#[test]
fn only_the_last_panic_can_end_the_run() {
    let mut run = RunRecord::new(1, "test");
    run.state = State::Running;
    run.ui = Some(15);
    run.recovered = Some(10);
    let crash = CrashRecord {
        panics: vec![event(10), event(20)],
        ..Default::default()
    };
    let result = verdict(Some(&run), Some(&crash));
    assert_eq!(result.verdict, Verdict::Crash { at: 20 });
    assert_eq!(result.survived, [event(10)]);
    assert_eq!(result.unresolved, [event(20)]);
    run.state = State::Quitting;
    run.quitting_at = Some(18);
    run.ui = Some(21);
    assert_eq!(
        verdict(Some(&run), Some(&crash)).verdict,
        Verdict::Crash { at: 20 }
    );
    run.freeze = Some(OpenFreeze {
        since: 10,
        operation: None,
    });
    assert_eq!(verdict(Some(&run), None).verdict, Verdict::None);
    run.state = State::Starting;
    assert_eq!(verdict(Some(&run), None).verdict, Verdict::None);
}

/// Re-raising a worker panic across a callback must preserve its cause despite a clean mark.
#[test]
fn callback_abort_keeps_the_worker_panic() {
    let mut run = RunRecord::new(1, "test");
    run.state = State::Clean;
    run.recovered = Some(10);
    let worker = Incident {
        thread: Some("worker".into()),
        ..event(20)
    };
    let abort = Incident {
        thread: Some("ui".into()),
        aborted: true,
        ..event(30)
    };
    let crash = CrashRecord {
        panics: vec![event(10), abort.clone(), worker.clone()],
        ..Default::default()
    };
    let result = verdict(Some(&run), Some(&crash));
    assert_eq!(result.verdict, Verdict::Crash { at: 30 });
    assert_eq!(result.survived, [event(10)]);
    assert_eq!(result.unresolved, [worker, abort]);
}

/// Crashing inside the report cannot cause an automatic restart loop.
#[test]
fn skip_seen_opening_and_expired_runs_but_keep_orphan_crashes() {
    let now = DAY * 2;
    let runs = [now - 4, now - 1, now - 2, now - DAY, now + 1]
        .into_iter()
        .enumerate()
        .map(|(i, at)| {
            let mut run = RunRecord::new(at - 1, "test");
            run.seen = i == 1;
            run.opening_report = i == 2;
            PreviousRun {
                id: run.id.clone(),
                run: (i != 0).then_some(run),
                crash: Some(CrashRecord {
                    native: Some(event(at)),
                    ..Default::default()
                }),
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(
        newest_unseen(&runs, now).unwrap().1.verdict,
        Verdict::Crash { at: now - 4 }
    );
    assert!(newest_unseen(&runs[1..], now).is_none());
    assert!(verdict(runs[2].run.as_ref(), runs[2].crash.as_ref()).opening_report);
}

/// Beyond the base twenty launches, retain just the latest twenty older pending incidents.
#[test]
fn extra_unseen_incidents_are_bounded_by_incident_time() {
    let pairs = (1..=45)
        .map(|start| {
            let mut run = RunRecord::new(start, "test");
            run.state = State::Running;
            run.last_alive = 100 - start;
            run.freeze = Some(OpenFreeze {
                since: start,
                operation: None,
            });
            PreviousRun {
                id: run.id.clone(),
                run: Some(run),
                crash: None,
            }
        })
        .collect::<Vec<_>>();
    let expired = expired(&pairs, 2 * HOUR);
    assert_eq!(expired.len(), 5);
    for pair in &pairs[20..25] {
        assert!(expired.contains(&pair.id.as_str()));
    }
}

/// Thirty later launches must not erase a 23-hour-old crash or any run in the last hour.
#[test]
fn retention_reserves_recent_crashes_and_busy_hours() {
    let now = DAY * 2;
    let mut runs = (0..31)
        .map(|i| {
            let at = if i == 0 {
                now - 23 * HOUR
            } else {
                now - 2 * HOUR + i
            };
            let run = RunRecord::new(at, "test");
            PreviousRun {
                id: run.id.clone(),
                run: Some(run),
                crash: (i == 0).then(|| CrashRecord {
                    native: Some(event(at)),
                    ..Default::default()
                }),
            }
        })
        .collect::<Vec<_>>();
    let removed = expired(&runs, now);
    assert_eq!(removed.len(), 10);
    assert!(!removed.contains(&runs[0].id.as_str()));
    assert_eq!(expired(&runs, now + HOUR).len(), 11);
    for pair in runs.iter_mut().skip(1) {
        pair.run.as_mut().unwrap().last_alive = now - 1;
    }
    assert!(expired(&runs, now).is_empty());
}
