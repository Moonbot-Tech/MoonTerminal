//! Exercise startup and acknowledgement against the real alternating slots and crash records.

use super::*;
use crate::problem_report::runs::{CrashLog, DAY, HOUR, OpenFreeze, RunRecord, previous_runs};
use std::fs::{self, File};

/// A quick restart can append older-looking rows. Only the pre-restart bytes may
/// reach either incident's text, regardless of the new launch's logging setting.
#[test]
fn composed_incidents_stop_at_the_last_owned_row() -> io::Result<()> {
    use crate::problem_report::{
        clean::Cleaner,
        compose, logs, runs,
        tests::{at, input, source},
    };
    use std::io::Write;
    let end = at(11, 19, 40);
    for frozen in [true, false] {
        for enabled in [true, false] {
            for restarted in [true, false] {
                let dir = tempfile::tempdir()?;
                let dir = dir.path();
                let start = end - logs::WINDOW_MS;
                let (mut owner, log) = launch(dir, start)?;
                let mut facts = runs::Facts::default();
                facts.open_log(1, "CORE_A".into(), start);
                let old = owner.writer.run();
                old.disk_logging = enabled;
                old.state = State::Running;
                old.last_alive = end;
                if frozen {
                    old.freeze = Some(OpenFreeze {
                        since: end - 10_000,
                        operation: None,
                    });
                } else {
                    assert!(log.native(end, 1, None, None));
                }
                owner.writer.save(Some(facts), true)?;
                let app = dir.join("2026-12-27_app.log");
                let core = dir.join("2026-12-27_CORE_A.log");
                if enabled {
                    fs::write(&app, "11:19:40.000\tINFO\tapp\tterminal boundary\n")?;
                    fs::write(&core, "11:19:40.000\tINFO\t\tfeed boundary\n")?;
                }
                let now = end + 20_000;
                let (mut next, _) = launch(dir, now)?;
                let pending = next.review_in(dir, now)?.unwrap();
                let mut i = input();
                i.pressed_at = now;
                i.origin = next.begin_report(&pending)?;
                let mut later = runs::Facts::default();
                later
                    .prefixes
                    .extend(runs::log_prefixes(dir, "CORE_A", now));
                later.open_log(1, "CORE_A".into(), now);
                next.writer.run().disk_logging = restarted;
                next.writer.save(Some(later), true)?;
                if restarted {
                    let append = |p| OpenOptions::new().append(true).create(true).open(p);
                    writeln!(append(&app)?, "11:20:00.000\tINFO\tapp\tnew terminal")?;
                    writeln!(append(&core)?, "11:19:35.000\tINFO\t\tnew slow core")?;
                    writeln!(append(&core)?, "11:20:00.000\tINFO\t\tnew fast core")?;
                }
                next.paint_report(&pending)?;
                next.release_report()?;
                let entries = previous_runs(dir)?;
                let old = entries
                    .iter()
                    .find(|p| p.id == owner.writer.run().id)
                    .unwrap();
                let result = verdict(old.run.as_ref(), old.crash.as_ref());
                i.logs = logs::LogRequest::ending_at(now, &result.verdict);
                i.logs
                    .cores
                    .push(source(1, "CORE_A", &mut read(dir, start)));
                let mut cleaner = Cleaner::new(Default::default()).unwrap();
                let blocks = logs::collect_in(
                    dir,
                    &i.logs,
                    &entries,
                    Some(&next.writer.run().id),
                    &[],
                    100_000,
                    |src, line| compose::clean_record(&mut cleaner, src, line),
                    |_, _| {},
                );
                let text = compose(&i, &mut cleaner, &blocks).text;
                assert!(text.contains("Собрано"));
                assert!(
                    !text.contains("new terminal")
                        && !text.contains("new slow core")
                        && !text.contains("new fast core")
                );
                assert_eq!(text.contains("terminal boundary"), enabled);
                assert_eq!(text.contains("feed boundary"), enabled);
                assert_eq!(text.contains("Лога того запуска нет"), !enabled);
                for block in blocks {
                    assert_eq!(block.notes.last_ms, enabled.then_some(end));
                    assert_eq!(
                        block.state,
                        if enabled {
                            logs::CoverageState::Whole
                        } else {
                            logs::CoverageState::DiskOff
                        }
                    );
                }
            }
        }
    }
    Ok(())
}

/// A lone crash file only invalidates a daily count while its last write is in the day.
#[test]
fn old_lone_crash_beside_complete_pairs_allows_an_exact_count() -> io::Result<()> {
    use crate::problem_report::runs::scan_history;
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    let (mut owner, log) = launch(dir, 1)?;
    let base = dir.join(&owner.writer.run().id);
    drop((owner, log));
    fs::remove_file(base.with_extension("run"))?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(base.with_extension("crash"))?
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(2 * HOUR as u64))?;
    launch(dir, DAY)?;
    assert!(scan_history(dir, DAY)?.unreadable);
    let history = scan_history(dir, DAY + 2 * HOUR)?;
    assert!(!history.unreadable);
    assert!(!history.pruned_in_day(DAY + 2 * HOUR));
    assert_eq!(history.entries.len(), 2);
    Ok(())
}

/// A failed retention watermark leaves all the evidence and still offers the newest crash.
#[test]
fn review_continues_when_retention_cannot_commit() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    for start in 1..=27 {
        let (mut owner, log) = launch(dir, start)?;
        if start <= 6 || start == 27 {
            assert!(log.native(start + 1, 1, None, None));
            owner.writer.run().seen = start <= 6;
            owner.writer.save(None, true)?;
        }
    }
    let (mut next, _) = launch(dir, 2 * HOUR)?;
    next.writer.run().build = "x".repeat(4096);
    let report = next.review_in(dir, 2 * HOUR)?.expect("pending crash");
    assert_eq!(report.through, 28);
    assert_eq!(previous_runs(dir)?.len(), 28);
    assert_eq!(next.writer.run().facts.pruned_through, None);
    next.writer.run().build = "test".into();
    assert!(next.review_in(dir, 2 * HOUR)?.is_some());
    assert!(previous_runs(dir)?.len() < 28);
    Ok(())
}

/// A UTC-5 core can have a Monday file when Tuesday's crash is reviewed on Wednesday.
/// Missing every boundary for the label must still refuse that same file.
#[test]
fn earlier_core_calendar_date_is_not_a_lost_boundary() -> io::Result<()> {
    use crate::problem_report::{logs, runs, tests::source};
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    let end = 1_704_153_600_000 + 2 * HOUR;
    let start = end - logs::WINDOW_MS;
    let (mut owner, log) = launch(dir, start)?;
    let mut facts = runs::Facts::default();
    facts.open_log(1, "CORE_A".into(), start);
    owner.writer.run().disk_logging = true;
    owner.writer.save(Some(facts), true)?;
    assert!(log.native(end, 1, None, None));
    fs::write(
        dir.join("2024-01-01_CORE_A.log"),
        "21:00:00.000\tINFO\t\tprevious\n",
    )?;
    let now = end + 23 * HOUR;
    let (mut next, _) = launch(dir, now)?;
    let mut later = runs::Facts::default();
    later.open_log(1, "CORE_A".into(), now);
    let mut request = logs::LogRequest::ending_at(now, &Verdict::Crash { at: end });
    request.terminal = false;
    let mut core = source(1, "CORE_A", &mut read(dir, start));
    core.clock.offset_secs = Some(-18000);
    core.clock.observed_at_utc = start;
    request.cores.push(core);
    for known in [false, true] {
        let label = if known { "CORE_A" } else { "OTHER_CORE_A" };
        later.prefixes.extend(runs::log_prefixes(dir, label, now));
        next.writer.save(Some(later.clone()), true)?;
        let blocks = logs::collect_in(
            dir,
            &request,
            &previous_runs(dir)?,
            Some(&next.writer.run().id),
            &[],
            100_000,
            |_, s| Some(s.into()),
            |_, _| {},
        );
        if known {
            assert_eq!(blocks[0].records[0].text, "02:00:00.000\tINFO\t\tprevious");
        } else {
            assert_eq!(
                blocks[0].state,
                logs::CoverageState::NotTaken(logs::Reason::UnknownWriter)
            );
        }
    }
    Ok(())
}

/// A slower restart and a previous writer with a nearby clock must both be excluded.
#[test]
fn raw_core_clock_uses_only_the_pre_restart_prefix() -> io::Result<()> {
    use crate::problem_report::logs::CoverageState;
    let block = raw_core_log(true, "04:59:50.000\tINFO\t\tlast old\n")?;
    assert_eq!(block.records.len(), 1);
    assert_eq!(block.records[0].text, "04:59:50.000\tINFO\t\tlast old");
    assert_eq!(block.notes.offset_secs, None);
    assert_eq!(block.state, CoverageState::Cut);
    Ok(())
}

/// A later append refreshes the mtime even when the crashed writer never logged a row.
#[test]
fn silent_crashed_writer_cannot_borrow_either_neighbour() -> io::Result<()> {
    use crate::problem_report::logs::{CoverageState, Reason};
    // A torn row leaves a nonempty interval, but still no complete anchor.
    for row in ["", "04:59:50.000\tINFO\t\ttorn"] {
        let silent = raw_core_log(true, row)?;
        assert!(silent.records.is_empty());
        assert_eq!(silent.state, CoverageState::NotTaken(Reason::NoRunLog));
    }
    let unknown = raw_core_log(false, "04:59:50.000\tINFO\t\tunproven\n")?;
    assert!(unknown.records.is_empty());
    assert_eq!(
        unknown.state,
        CoverageState::NotTaken(Reason::UnknownWriter)
    );
    Ok(())
}

/// Three runs share a dated file and only the middle one crashes.
fn raw_core_log(boundary: bool, row: &str) -> io::Result<crate::problem_report::logs::LogBlock> {
    use crate::problem_report::{logs, runs, tests::source};
    use std::io::Write;
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    let end = 1_704_153_600_000 + 2 * HOUR;
    let start = end - logs::WINDOW_MS;
    let file = dir.join("2024-01-02_CORE_A.log");
    let (mut first, _) = launch(dir, start - HOUR)?;
    let mut earlier = runs::Facts::default();
    earlier.open_log(1, "CORE_A".into(), start - HOUR);
    first.writer.save(Some(earlier), true)?;
    fs::write(&file, "04:59:40.000\tINFO\t\tprevious writer\n")?;
    first.shutdown(start - 1, true, 0)?;
    let (mut owner, log) = launch(dir, start)?;
    let mut facts = runs::Facts::default();
    facts.open_log(1, "CORE_A".into(), start);
    if boundary {
        facts
            .prefixes
            .extend(runs::log_prefixes(dir, "CORE_A", start));
    }
    owner.writer.run().disk_logging = true;
    owner.writer.save(Some(facts), true)?;
    if !row.is_empty() {
        OpenOptions::new()
            .append(true)
            .open(&file)?
            .write_all(row.as_bytes())?;
    }
    assert!(log.native(end, 1, None, None));
    let now = end + 10_000;
    let (mut next, _) = launch(dir, now)?;
    let mut later = runs::Facts::default();
    later.open_log(1, "CORE_A".into(), now);
    later
        .prefixes
        .extend(runs::log_prefixes(dir, "CORE_A", now));
    next.writer.save(Some(later), true)?;
    writeln!(
        OpenOptions::new().append(true).open(&file)?,
        "04:59:30.000\tINFO\t\tfirst new"
    )?;
    let mut request = logs::LogRequest::ending_at(now, &Verdict::Crash { at: end });
    request.terminal = false;
    let mut core = source(1, "CORE_A", &mut read(dir, start));
    core.clock.offset_secs = None;
    request.cores.push(core);
    let blocks = logs::collect_in(
        dir,
        &request,
        &previous_runs(dir)?,
        Some(&next.writer.run().id),
        &[],
        100_000,
        |_, s| Some(s.into()),
        |_, _| {},
    );
    Ok(blocks.into_iter().next().unwrap())
}

/// Isolate each simulated process from the process-wide crash hooks.
fn launch(dir: &Path, start: i64) -> io::Result<(RunOwner, CrashLog)> {
    let run = RunRecord::new(start, "test");
    let base = dir.join(&run.id);
    let log = CrashLog::create(&base.with_extension("crash"), &run.id)?;
    let writer = record::Writer::create(File::create_new(base.with_extension("run"))?, run)?;
    Ok((RunOwner { writer }, log))
}

/// Reopening a file catches in-memory transitions that never actually reached disk.
fn read(dir: &Path, start: i64) -> RunRecord {
    previous_runs(dir)
        .unwrap()
        .into_iter()
        .filter_map(|p| p.run)
        .find(|r| r.start == start)
        .unwrap()
}

/// A freeze has two times. Log its start and exclude the private operation even after a prior loop.
#[test]
fn verdict_log_omits_private_operation_and_distinguishes_suppression() {
    let mut run = RunRecord::new(1, "private build");
    run.state = State::Running;
    run.last_alive = 90;
    run.freeze = Some(OpenFreeze {
        since: 20,
        operation: Some("private operation".into()),
    });
    assert_eq!(
        review_line(Some(&verdict(Some(&run), None)), true),
        "run verdict=freeze utc_ms=20"
    );
    assert_eq!(review_line(None, false), "run verdict=none");
    assert_eq!(
        review_line(None, true),
        "run verdict=suppressed_interrupted_opening"
    );
}

/// A lost heartbeat alone must never open the window, even following a recovered panic.
#[test]
fn startup_decision_table_from_disk() -> io::Result<()> {
    use State::*;
    for (state, native, panic, recovered, freeze, expected) in [
        (Starting, true, false, false, false, "crash"),
        (Clean, true, true, true, false, "crash"),
        (Running, false, true, false, true, "crash"),
        (Running, false, true, false, false, "crash"),
        (Clean, false, true, false, false, "none"),
        (Running, false, true, true, false, "none"),
        (Running, false, true, true, true, "freeze"),
        (Running, false, false, false, true, "freeze"),
        (Running, false, false, false, false, "none"),
        (Clean, false, false, false, true, "none"),
        (Clean, false, false, false, false, "none"),
        (Quitting, false, false, false, true, "none"),
        (Quitting, false, true, false, false, "crash"),
    ] {
        let dir = tempfile::tempdir()?;
        let dir = dir.path();
        let (mut owner, log) = launch(dir, 1)?;
        if panic {
            log.panic(10, "main", None, "test.rs:1", "sample")?;
        }
        if native {
            assert!(log.native(40, 1, None, None));
        }
        if state != Starting {
            owner.checkpoint(
                30,
                Some(20),
                Some(OpenFreeze {
                    since: 20,
                    operation: None,
                }),
                false,
                u64::from(recovered),
            )?;
            if !freeze {
                owner.checkpoint(35, Some(35), None, false, u64::from(recovered))?;
            }
        }
        if state >= Quitting {
            owner.shutdown(45, state == Clean, 0)?;
        }
        let (mut next, _) = launch(dir, 50)?;
        let report = next.review_in(dir, 50)?;
        let fatal_at = if native { 40 } else { 10 };
        let actual = match report.map(|r| r.origin) {
            None => "none",
            Some(Origin::AttachedCrash { at, .. }) if at == fatal_at => "crash",
            Some(Origin::Frozen { since: 20, run }) if run.last_alive == 30 => "freeze",
            _ => panic!("unexpected report"),
        };
        assert_eq!(
            actual, expected,
            "{state:?} native={native} panic={panic} recovered={recovered} freeze={freeze}"
        );
    }
    Ok(())
}

/// A tray-only launch leaves history intact. A paint retires both incidents but no future crash.
#[test]
fn only_the_first_paint_acknowledges_history() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    for start in [1, 10] {
        let (_, log) = launch(dir, start)?;
        assert!(log.native(start + 1, 1, None, None));
    }
    let (mut hidden, _) = launch(dir, 20)?;
    assert!(hidden.review_in(dir, 20)?.is_some());
    hidden.shutdown(21, true, 0)?;
    let (mut owner, log) = launch(dir, 30)?;
    let report = owner.review_in(dir, 30)?.unwrap();
    assert!(!read(dir, 30).opening_report);
    let origin = owner.begin_report(&report)?;
    assert!(matches!(origin, Origin::AttachedCrash { at: 11, .. }));
    assert!(read(dir, 30).opening_report);
    assert!(!read(dir, 1).seen && !read(dir, 10).seen);
    owner.paint_report(&report)?;
    assert!(read(dir, 30).opening_report);
    assert!(read(dir, 1).seen && read(dir, 10).seen);
    owner.release_report()?;
    assert!(!read(dir, 30).opening_report);
    let (mut next, _) = launch(dir, 50)?;
    assert!(next.review_in(dir, 50)?.is_none());
    assert!(log.native(40, 1, None, None));
    assert!(matches!(
        next.review_in(dir, 50)?.unwrap().origin,
        Origin::AttachedCrash { at: 40, .. }
    ));
    Ok(())
}

/// A failed guard write cannot authorize the window or acknowledge its trigger.
#[test]
fn failed_guard_is_not_an_opening() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    let (_, log) = launch(dir, 1)?;
    assert!(log.native(2, 1, None, None));
    let (mut owner, _) = launch(dir, 10)?;
    let report = owner.review_in(dir, 10)?.unwrap();
    owner.writer.run().build = "x".repeat(4096);
    assert!(owner.begin_report(&report).is_err());
    assert!(!owner.writer.run().opening_report);
    assert!(!read(dir, 10).opening_report && !read(dir, 1).seen);
    owner.writer.run().build = "test".into();
    owner.begin_report(&report)?;
    owner.release_report()?;
    assert!(!read(dir, 10).opening_report && !read(dir, 1).seen);
    Ok(())
}

/// A lost header must not replay the same offer. A clean pre-paint quit permits a retry.
#[test]
fn guarded_exit_without_a_verdict() -> io::Result<()> {
    for (clean, fatal) in [(false, false), (true, false), (true, true)] {
        let dir = tempfile::tempdir()?;
        let dir = dir.path();
        let (_, log) = launch(dir, 1)?;
        assert!(log.native(2, 1, None, None));
        let (mut owner, current) = launch(dir, 10)?;
        let pending = owner.review_in(dir, 10)?.unwrap();
        owner.begin_report(&pending)?;
        if clean {
            owner.shutdown(11, true, 0)?;
        }
        if fatal {
            assert!(current.native(12, 1, None, None));
        }
        for start in [20, 30, 40] {
            let (mut next, _) = launch(dir, start)?;
            assert_eq!(next.review_in(dir, start)?.is_some(), clean && !fatal);
        }
        assert!(!read(dir, 1).seen);
    }
    Ok(())
}

/// A fault before paint must suppress the original trigger as well as the new fault.
#[test]
fn interrupted_opening_cannot_replay_its_trigger() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    let (_, log) = launch(dir, 1)?;
    assert!(log.native(2, 1, None, None));
    let (mut owner, log) = launch(dir, 10)?;
    let report = owner.review_in(dir, 10)?.unwrap();
    owner.begin_report(&report)?;
    assert!(log.native(12, 1, None, None));
    let (mut next, third) = launch(dir, 20)?;
    assert!(next.review_in(dir, 20)?.is_none());
    assert!(!read(dir, 1).seen);
    assert_eq!(
        previous_runs(dir)?
            .iter()
            .filter(|r| r.crash.is_some())
            .count(),
        2
    );
    assert!(third.native(22, 1, None, None));
    let (mut fourth, _) = launch(dir, 30)?;
    assert!(matches!(
        fourth.review_in(dir, 30)?.unwrap().origin,
        Origin::AttachedCrash { at: 22, .. }
    ));
    Ok(())
}

/// A lost host can rearm the same incident repeatedly. A collector crash after paint stays guarded.
#[test]
fn retry_until_visible_then_crash_during_collection() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    let (_, log) = launch(dir, 1)?;
    assert!(log.native(2, 1, None, None));
    let (mut owner, current) = launch(dir, 10)?;
    let report = owner.review_in(dir, 10)?.unwrap();
    for _ in 0..3 {
        assert!(matches!(
            owner.begin_report(&report)?,
            Origin::AttachedCrash { at: 2, .. }
        ));
        owner.release_report()?;
        assert!(!read(dir, 10).opening_report && !read(dir, 1).seen);
    }
    owner.begin_report(&report)?;
    owner.paint_report(&report)?;
    assert!(current.native(15, 1, None, None));
    let (mut next, _) = launch(dir, 20)?;
    assert!(next.review_in(dir, 20)?.is_none());
    Ok(())
}

/// A late frame acknowledges the trigger without suppressing a later crash.
#[test]
fn paint_after_timeout_never_rearms_the_guard() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    let (_, log) = launch(dir, 1)?;
    assert!(log.native(2, 1, None, None));
    let (mut owner, _) = launch(dir, 10)?;
    let report = owner.review_in(dir, 10)?.unwrap();
    owner.begin_report(&report)?;
    owner.release_report()?;
    assert!(!read(dir, 10).opening_report && !read(dir, 1).seen);
    owner.paint_report(&report)?;
    assert!(!read(dir, 10).opening_report && read(dir, 1).seen);
    let (mut next, _) = launch(dir, 40_000)?;
    assert!(next.review_in(dir, 40_000)?.is_none());
    Ok(())
}

/// A bad clock must neither hide a genuine later crash nor pin a future file forever.
#[test]
fn interrupted_future_launch_has_no_veto() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    for start in [HOUR, 2 * DAY] {
        let (mut future, log) = launch(dir, start)?;
        future.writer.run().opening_report = true;
        future.writer.save(None, true)?;
        assert!(log.native(start + 1, 1, None, None));
    }
    let (_, old) = launch(dir, 1)?;
    assert!(old.native(2, 1, None, None));
    let (mut owner, _) = launch(dir, 10)?;
    assert!(matches!(
        owner.review_in(dir, 10)?.unwrap().origin,
        Origin::AttachedCrash { at: 2, .. }
    ));
    let pairs = previous_runs(dir)?;
    assert!(pairs.iter().any(|r| r.start() == Some(HOUR)));
    assert!(!pairs.iter().any(|r| r.start() == Some(2 * DAY)));
    Ok(())
}

/// An unavailable historical file may return after paint. Even after normal retention,
/// the carrier must still acknowledge that run without hiding a newer incident.
#[test]
fn paint_receipt_survives_a_failed_historical_write() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    let (_, old) = launch(dir, 1)?;
    assert!(old.native(2, 1, None, None));
    let (mut owner, _) = launch(dir, 10)?;
    let report = owner.review_in(dir, 10)?.unwrap();
    owner.begin_report(&report)?;
    let path = dir.join(&read(dir, 1).id).with_extension("run");
    let held = path.with_extension("held");
    fs::rename(&path, &held)?;
    assert!(owner.paint_report(&report).is_err());
    owner.release_report()?;
    owner.checkpoint(11, Some(11), None, true, 0)?;
    owner.shutdown(12, true, 0)?;
    fs::rename(held, path)?;
    assert!(!read(dir, 1).seen);
    for start in 20..42 {
        launch(dir, start)?;
    }
    let (mut next, log) = launch(dir, 23 * HOUR)?;
    assert!(next.review_in(dir, 23 * HOUR)?.is_none());
    assert!(newest_unseen(&previous_runs(dir)?, 23 * HOUR).is_none());
    assert!(!read(dir, 1).seen);
    assert!(log.native(23 * HOUR + 1, 1, None, None));
    let (mut later, _) = launch(dir, 23 * HOUR + 2)?;
    assert!(later.review_in(dir, 23 * HOUR + 2)?.is_some());
    Ok(())
}

/// Only five extra seen crashes survive retention. The sixth must qualify later counts
/// even after the carrier itself drops out of the newest twenty launches.
#[test]
fn retention_loss_survives_restart_until_the_removed_crash_expires() -> io::Result<()> {
    use crate::problem_report::runs::scan_history;
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    for start in 1..=26 {
        let (mut owner, log) = launch(dir, start)?;
        if start <= 6 {
            assert!(log.native(start + 1, 1, None, None));
            owner.writer.run().seen = true;
            owner.writer.save(None, true)?;
        }
    }
    let (mut next, _) = launch(dir, 2 * HOUR)?;
    assert!(next.review_in(dir, 2 * HOUR)?.is_none());
    next.checkpoint(2 * HOUR + 1, None, None, true, 0)?;
    let history = scan_history(dir, 2 * HOUR)?;
    assert!(!history.unreadable);
    assert_eq!(
        history.entries.iter().filter(|p| p.crash.is_some()).count(),
        5
    );
    assert!(history.pruned_in_day(2 * HOUR));
    for start in 1..=20 {
        launch(dir, 2 * HOUR + start)?;
    }
    let (mut later, _) = launch(dir, 4 * HOUR)?;
    assert!(later.review_in(dir, 4 * HOUR)?.is_none());
    let history = scan_history(dir, 4 * HOUR)?;
    assert!(history.pruned_in_day(DAY + 1));
    assert!(!history.pruned_in_day(DAY + 2));
    Ok(())
}

/// A preallocated empty file is valid. An invalid crash or run file spoils the count.
#[test]
fn incomplete_run_pairs_do_not_establish_zero_crashes() -> io::Result<()> {
    use crate::problem_report::runs::scan_history;
    for ext in ["run", "crash"] {
        let dir = tempfile::tempdir()?;
        let (mut owner, log) = launch(dir.path(), 1)?;
        assert!(!scan_history(dir.path(), 2 * HOUR)?.unreadable);
        let path = dir.path().join(&owner.writer.run().id).with_extension(ext);
        drop((owner, log));
        fs::write(path, "torn")?;
        // The fallback clock for a torn header is the surviving files' modification time.
        for entry in fs::read_dir(dir.path())? {
            std::fs::OpenOptions::new()
                .write(true)
                .open(entry?.path())?
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(1))?;
        }
        assert!(scan_history(dir.path(), 2 * HOUR)?.unreadable);
        for start in 2..=21 {
            launch(dir.path(), start)?;
        }
        let (mut next, _) = launch(dir.path(), 2 * HOUR)?;
        assert!(next.review_in(dir.path(), 2 * HOUR)?.is_none());
        assert!(scan_history(dir.path(), 2 * HOUR)?.unreadable);
        assert!(next.review_in(dir.path(), DAY + 1)?.is_none());
        assert!(!scan_history(dir.path(), DAY + 1)?.unreadable);
    }
    Ok(())
}

/// Only independent fatal evidence can promote an orphan panic to an opening.
#[test]
fn orphan_panics_require_native_or_abort_evidence() -> io::Result<()> {
    for (native, aborted) in [(false, false), (true, false), (false, true)] {
        let dir = tempfile::tempdir()?;
        let dir = dir.path();
        let log = CrashLog::create(&dir.join("1-1.crash"), "1-1")?;
        log.panic(2, "main", None, "test.rs:1", "sample")?;
        if native {
            assert!(log.native(3, 1, None, None));
        }
        if aborted {
            log.panic(
                3,
                "main",
                None,
                "test.rs:1",
                "panic in a function that cannot unwind",
            )?;
        }
        let (mut next, _) = launch(dir, 10)?;
        assert_eq!(next.review_in(dir, 10)?.is_some(), native || aborted);
    }
    Ok(())
}

/// An orphan stays available for manual reports and expires with its own crash file.
#[test]
fn orphan_receipt_survives_restart_and_retention() -> io::Result<()> {
    for torn in [true, false] {
        let dir = tempfile::tempdir()?;
        let dir = dir.path();
        let id = "1-1";
        let log = CrashLog::create(&dir.join("1-1.crash"), id)?;
        assert!(log.native(2, 1, None, None));
        if torn {
            fs::write(dir.join("1-1.run"), b"bad")?;
        }
        let (mut owner, _) = launch(dir, 10)?;
        let report = owner.review_in(dir, 10)?.unwrap();
        owner.begin_report(&report)?;
        owner.paint_report(&report)?;
        owner.release_report()?;
        let runs = previous_runs(dir)?;
        assert!(newest_unseen(&runs, 20).is_none());
        let orphan = runs.iter().find(|r| r.id == id).unwrap();
        assert_eq!(
            verdict(None, orphan.crash.as_ref()).verdict,
            Verdict::Crash { at: 2 }
        );
        for start in 20..40 {
            launch(dir, start)?;
        }
        let runs = previous_runs(dir)?;
        assert!(!verdict::expired(&runs, 23 * HOUR).contains(&id));
        assert!(verdict::expired(&runs, DAY + 2).contains(&id));
    }
    Ok(())
}

/// The selected incident owns its thread identity. Old files cannot infer it from a name.
#[test]
fn crash_thread_role_survives_disk_and_incident_selection() -> io::Result<()> {
    for native in [true, false] {
        for role in [Some(true), Some(false), None] {
            let dir = tempfile::tempdir()?;
            let (_owner, log) = launch(dir.path(), 1)?;
            if native {
                assert!(log.native(2, 7, role, None));
                log.panic(3, "main", role.map(|v| !v), "task", "later")?;
            } else {
                log.panic(2, "main", role, "task", "failure")?;
            }
            drop(log);
            let record = previous_runs(dir.path())?.pop().expect("record");
            let facts = record.into_crash_facts().expect("crash");
            assert_eq!(facts.main_thread, role);
        }
    }
    Ok(())
}
