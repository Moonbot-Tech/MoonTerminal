//! Historical ownership cannot be inferred from today's list of servers.
use super::*;
use moon_core::{db::OffsetSegment, problem_report::logs::CoreSource};

const HOUR: i64 = 3_600_000;

/// Independent of the reader, set up a labelled launch with a native fault.
fn previous(at: i64) -> runs::PreviousRun {
    let id = format!("{}-1", at - 1000);
    runs::PreviousRun {
        run: Some(runs::RunRecord {
            version: 1,
            id: id.clone(),
            pid: 1,
            build: "test".into(),
            labels: 1,
            start: at - 1000,
            state: runs::State::Running,
            ui: Some(at - 500),
            recovered: None,
            last_alive: at,
            quitting_at: None,
            freeze: None,
            opening_report: false,
            seen: false,
            disk_logging: false,
            disk_changes: None,
            facts: Default::default(),
        }),
        crash: Some(runs::CrashRecord {
            id: id.clone(),
            native: Some(runs::Incident {
                at,
                ..Default::default()
            }),
            ..Default::default()
        }),
        id,
    }
}

/// Inspect the actual Russian file, including the cleaner and the composer's own age check.
fn manual(entries: Vec<runs::PreviousRun>) -> String {
    use moon_core::problem_report::{clean::Cleaner, compose};
    let mut input = crate::problem_report::work::tests::input(String::new());
    input.pressed_at = 48 * HOUR;
    input.logs = LogRequest::ending_at(input.pressed_at, &Verdict::None);
    apply_runs(
        &mut input,
        &mut HashSet::new(),
        runs::RunHistory {
            entries,
            unreadable: false,
        },
        Some("current"),
        None,
        false,
    );
    compose(&input, &mut Cleaner::new(Default::default()).unwrap(), &[]).text
}

/// A failed read must not claim there were no crashes, even with no visible incident.
#[test]
fn unreadable_history_cannot_report_zero() {
    use moon_core::problem_report::{clean::Cleaner, compose};
    let mut i = crate::problem_report::work::tests::input(String::new());
    let history = runs::RunHistory {
        entries: vec![],
        unreadable: true,
    };
    apply_runs(&mut i, &mut HashSet::new(), history, None, None, false);
    let text = compose(&i, &mut Cleaner::new(Default::default()).unwrap(), &[]).text;
    assert!(text.contains("падения      за сутки неизвестно"));
    assert!(manual(vec![]).contains("падения      за сутки нет"));
}

/// An unresolved panic makes the daily total unknown even alongside a proven death.
#[test]
fn orphan_panic_has_one_unknown_outcome_line() {
    use moon_core::problem_report::{clean::Cleaner, compose};
    let at = 49 * HOUR;
    let mut pair = previous(at);
    pair.run = None;
    let crash = pair.crash.as_mut().unwrap();
    crash.native = None;
    crash.panics.push(runs::Incident {
        at,
        sequence: 1,
        text: Some("example\nmessage".into()),
        ..Default::default()
    });
    let mut i = crate::problem_report::work::tests::input(String::new());
    i.pressed_at = at + HOUR;
    i.logs = LogRequest::ending_at(i.pressed_at, &Verdict::None);
    apply_runs(
        &mut i,
        &mut HashSet::new(),
        runs::RunHistory {
            entries: vec![pair.clone()],
            unreadable: false,
        },
        None,
        None,
        false,
    );
    assert_eq!(i.system.crashes_in_day, CrashCount::Unknown);
    assert!(i.last_crash.is_none() && i.survived_panics.is_empty());
    let text = compose(&i, &mut Cleaner::new(Default::default()).unwrap(), &[]).text;
    assert_eq!(
        text.lines()
            .filter(|s| s.contains("исход неизвестен"))
            .collect::<Vec<_>>(),
        ["  !   Терминал     паника 01:00:00, исход неизвестен, example message"]
    );
    assert!(!text.contains("ЗАПИСЬ О ПАДЕНИИ"));
    assert!(
        text.lines()
            .any(|s| s == "  падения      за сутки неизвестно")
    );

    let mut i = crate::problem_report::work::tests::input(String::new());
    i.pressed_at = at + HOUR;
    i.logs = LogRequest::ending_at(i.pressed_at, &Verdict::None);
    apply_runs(
        &mut i,
        &mut HashSet::new(),
        runs::RunHistory {
            entries: vec![pair, previous(48 * HOUR)],
            unreadable: false,
        },
        None,
        None,
        false,
    );
    let text = compose(&i, &mut Cleaner::new(Default::default()).unwrap(), &[]).text;
    assert!(text.lines().any(|s| {
        s == "  падения      за сутки неизвестно, последнее: 03.01 00:00:00, запись ниже"
    }));
    assert_eq!(text.matches("==== ЗАПИСЬ О ПАДЕНИИ").count(), 1);
}

/// Closing an automatic report or crashing inside it cannot erase the last day's evidence.
#[test]
fn manual_crash_ignores_opening_and_seen_but_expires() {
    for (age, seen, opening, expected) in [
        (23, true, false, 1),
        (23, false, true, 1),
        (24, false, false, 0),
        (25, false, false, 0),
    ] {
        let mut pair = previous((48 - age) * HOUR);
        let run = pair.run.as_mut().unwrap();
        run.seen = seen;
        run.opening_report = opening;
        let text = manual(vec![pair]);
        assert_eq!(text.matches("==== ЗАПИСЬ О ПАДЕНИИ").count(), expected);
    }
}

/// A recovered panic gets one note. A later unresponsive UI cannot turn it into a crash.
#[test]
fn manual_keeps_survival_separate_from_a_killed_freeze() {
    let at = 47 * HOUR;
    let mut pair = previous(at);
    let crash = pair.crash.as_mut().unwrap();
    crash.native = None;
    crash.panics.push(runs::Incident {
        at: at - 800,
        sequence: 1,
        text: Some("sample panic".into()),
        ..Default::default()
    });
    pair.run.as_mut().unwrap().recovered = Some(1);
    for frozen in [false, true] {
        pair.run.as_mut().unwrap().freeze = frozen.then_some(runs::OpenFreeze {
            since: at - 500,
            operation: None,
        });
        let text = manual(vec![pair.clone()]);
        assert_eq!(text.matches("терминал поймал сбой").count(), 1);
        assert!(!text.contains("ЗАПИСЬ О ПАДЕНИИ"));
    }
    let text = manual(vec![pair, previous(46 * HOUR)]);
    assert_eq!(text.matches("==== ЗАПИСЬ О ПАДЕНИИ").count(), 1);
}

/// The deleted peer still shared the source file before its clock change.
#[test]
fn keep_removed_peer_boundaries_and_separate_selected_clocks() {
    let before = OffsetSegment {
        from_utc: 10,
        offset_secs: 7200,
    };
    let after = OffsetSegment {
        from_utc: 90,
        offset_secs: 3600,
    };
    let axis = ReportAxis::from_measured(
        [(1, vec![before]), (17, vec![before, after])].into(),
        jiff::tz::TimeZone::UTC,
    );
    let mut request = LogRequest::ending_at(100_000, &Verdict::None);
    request.cores.push(CoreSource {
        uid: 1,
        label: "CORE_A".into(),
        stream_on: true,
        clock: Default::default(),
        offsets: Vec::new(),
        memory: Vec::new(),
    });
    apply_offsets(&mut request, &axis);
    assert_eq!(request.cores[0].offsets, [before]);
    assert_eq!(request.peers, [(17, vec![before, after])]);
}
