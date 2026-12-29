//! Evidence must survive missing files, torn writes and repeated panics.

use super::*;

/// Separate test processes because Windows can deny access when temporary names collide.
fn scratch_file() -> io::Result<File> {
    Ok(tempfile::Builder::new()
        .prefix(&format!("run-{}-", std::process::id()))
        .tempfile()?
        .into_file())
}

/// A later heartbeat must never replace a clean exit, even with an older timestamp.
#[test]
fn round_trip_and_monotonic_shutdown() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let run = RunRecord::new(1, "test");
    let path = dir.path().join(&run.id).with_extension("run");
    let mut owner = RunOwner {
        writer: record::Writer::create(File::create_new(&path)?, run.clone())?,
    };
    assert_eq!(record::read(File::open(&path)?, &run.id), Some(run.clone()));
    owner.checkpoint(11, Some(10), None, false, 0)?;
    owner.shutdown(12, false, 7)?;
    assert_eq!(
        record::read(File::open(&path)?, &run.id).unwrap().recovered,
        Some(7)
    );
    owner.checkpoint(13, Some(13), None, true, 0)?;
    owner.shutdown(14, true, 7)?;
    owner.shutdown(15, false, 7)?;
    let saved = record::read(File::open(path)?, &run.id).unwrap();
    assert_eq!(
        (saved.state, saved.ui, saved.quitting_at, saved.last_alive),
        (State::Clean, Some(10), Some(12), 14)
    );
    Ok(())
}

/// Reconnecting a thousand times must not evict an idle core or enlarge its neighbour's history.
#[test]
fn retry_and_freeze_churn_keep_open_logs() -> io::Result<()> {
    let mut facts = Facts::default();
    facts.open_log(1, "alpha".into(), 1);
    for now in 2..1002 {
        let start = facts.open_log(2, "beta".into(), now);
        facts.close_log(2, start, now);
    }
    assert_eq!(facts.open_log(2, "beta".into(), 1002), 2);
    assert_eq!(facts.entries.len(), 2);
    for i in 1..=500 {
        let end = i * DAY / 500;
        facts.push(Fact::Freeze {
            since: end - 1500,
            end,
            operation: Some("paint".repeat(700)),
        });
    }
    let file = scratch_file()?;
    let run = RunRecord::new(1, "test");
    let mut writer = record::Writer::create(file.try_clone()?, run.clone())?;
    writer.save(Some(facts), false)?;
    let kept = record::read(file, &run.id).unwrap().facts;
    assert!(kept.omitted);
    assert!(matches!(
        &kept.entries[..2],
        [
            Fact::LogFile {
                uid: 1,
                from: 1,
                to: None,
                ..
            },
            Fact::LogFile {
                uid: 2,
                from: 2,
                to: None,
                ..
            }
        ]
    ));
    assert!(matches!(
        kept.entries.last(),
        Some(Fact::Freeze { end: DAY, .. })
    ));
    Ok(())
}

/// A second owner inside a retry gap must keep the original intervals disjoint.
#[test]
fn alternating_writers_and_expiration() {
    let mut facts = Facts::default();
    for (uid, at) in [(1, 10), (2, 20), (1, 30)] {
        let start = facts.open_log(uid, "shared".into(), at);
        facts.close_log(uid, start, at + 5);
    }
    assert_eq!(facts.entries.len(), 3);
    facts.push(Fact::LinkDrop {
        observation_ended: None,
        uid: 2,
        from: 5,
        to: Some(50),
    });
    facts.push(Fact::Freeze {
        since: 55,
        end: 100,
        operation: None,
    });
    facts.expire(1_800_100);
    assert_eq!(facts.entries.len(), 3);
    facts.expire(DAY + 26);
    assert!(matches!(
        facts.entries.as_slice(),
        [Fact::LogFile {
            uid: 1,
            from: 30,
            ..
        }]
    ));
}

/// A long outage ending recently must survive count pressure from older short observations.
#[test]
fn eviction_uses_end_time_and_never_takes_an_open_drop() {
    let mut facts = Facts::default();
    facts.push(Fact::LinkDrop {
        observation_ended: None,
        uid: 1,
        from: 1,
        to: Some(5000),
    });
    facts.push(Fact::LinkDrop {
        observation_ended: None,
        uid: 2,
        from: 2,
        to: None,
    });
    for at in 3..=1025 {
        facts.push(Fact::Memory { at, rss_mb: 5 });
    }
    assert!(facts.omitted);
    assert!(matches!(
        facts.entries[..3],
        [
            Fact::LinkDrop { uid: 1, .. },
            Fact::LinkDrop { uid: 2, .. },
            Fact::Memory { at: 4, .. }
        ]
    ));
}

/// The first facts page must stand alone if the process dies before the minute refresh.
#[test]
fn short_run_records_logs_and_registered_links() -> io::Result<()> {
    use crate::problem_report::feed_record::{Registry, all_drops, register};
    let registry = Registry::default();
    let mut facts = Facts::default();
    for uid in [1, 2] {
        let handle = register(&registry, uid, ("A", "A"), 1).unwrap();
        handle.status(10, true);
        handle.status(20, false);
        facts.open_log(uid, format!("file{uid}"), 10);
    }
    set_link_drops(&mut facts, all_drops(&registry, 30));
    registry.lock().unwrap()[&1].status(40, true);
    set_link_drops(&mut facts, all_drops(&registry, 50));
    let mut retired = Facts::default();
    let snapshot = super::super::link_drops::DropSnapshot {
        count: 65,
        drops: vec![super::super::link_drops::LinkDrop {
            lost_ms: 20,
            back_ms: None,
            ended_ms: Some(45),
        }],
        ..Default::default()
    };
    set_link_drops(&mut retired, vec![(2, snapshot)]);
    assert!(retired.omitted);
    assert!(matches!(
        retired.entries.as_slice(),
        [Fact::LinkDrop {
            to: Some(45),
            observation_ended: Some(true),
            ..
        }]
    ));
    let file = scratch_file()?;
    let run = RunRecord::new(1, "test");
    let mut writer = record::Writer::create(file.try_clone()?, run.clone())?;
    writer.save(Some(facts), false)?;
    writer.run().last_alive = 40_000;
    writer.save(None, false)?;
    let kept = record::read(file, &run.id).unwrap().facts;
    assert_eq!(kept.entries.len(), 4);
    for uid in [1, 2] {
        assert!(kept.entries.contains(&Fact::LogFile {
            uid,
            file: format!("file{uid}"),
            from: 10,
            to: None
        }));
        assert!(kept.entries.contains(&Fact::LinkDrop {
            observation_ended: None,
            uid,
            from: 20,
            to: (uid == 1).then_some(40)
        }));
    }
    Ok(())
}

/// A late panic on another thread must not overwrite an already appended native fault.
#[test]
fn native_before_panic_survives() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("10-3.crash");
    let log = CrashLog::create(&path, "10-3")?;
    log.native(12, 4, None, Some((22, 33)));
    std::thread::scope(|s| {
        s.spawn(|| log.panic(13, "other", None, "work", "panic"))
            .join()
            .unwrap()
    })?;
    let record = crash::read(File::open(path)?, "10-3").unwrap();
    assert_eq!(record.panics[0].at, 13);
    assert_eq!(
        verdict(None, Some(&record)).verdict,
        Verdict::Crash { at: 12 }
    );
    Ok(())
}

/// Corrupt the newer header then both. Arbitrary bytes cannot prove a crash.
#[test]
fn torn_and_foreign_slots() -> io::Result<()> {
    use std::io::Write;
    let mut file = scratch_file()?;
    let run = RunRecord::new(100, "test");
    let mut writer = record::Writer::create(file.try_clone()?, run.clone())?;
    writer.run().state = State::Running;
    writer.save(None, false)?;
    assert_eq!(
        record::read(file.try_clone()?, &run.id).unwrap().state,
        State::Running
    );
    assert!(record::read(file.try_clone()?, "foreign").is_none());
    use std::io::Seek;
    file.rewind()?;
    file.write_all(b"broken")?;
    assert_eq!(record::read(file.try_clone()?, &run.id), Some(run.clone()));
    file.set_len(6)?;
    assert!(record::read(file, &run.id).is_none());
    Ok(())
}

/// Dropping an arbitrary suffix would hide the observations nearest the fault.
#[test]
fn escaped_facts_keep_the_newest_within_budget() -> io::Result<()> {
    let file = scratch_file()?;
    let run = RunRecord::new(100, "test");
    let mut writer = record::Writer::create(file.try_clone()?, run.clone())?;
    let mut facts = Facts::default();
    for at in (0..100).rev() {
        facts.push(Fact::Freeze {
            since: at,
            end: at + 1,
            operation: Some("\"".repeat(300)),
        });
    }
    writer.save(Some(facts), false)?;
    let kept = record::read(file, &run.id).unwrap().facts;
    assert!(kept.omitted);
    assert!(serde_json::to_vec(&kept)?.len() <= 32 * 1024);
    assert!(matches!(
        kept.entries.last(),
        Some(Fact::Freeze { end: 100, .. })
    ));
    Ok(())
}

/// A torn run must not erase the native record, and a panic cannot inject a native header.
#[test]
fn crash_alone_and_bounded_panic_flood() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("10-3.crash");
    fs::write(path.with_extension("run"), "foreign")?;
    let log = CrashLog::create(&path, "10-3")?;
    let unreadable = previous_runs(dir.path())?;
    assert_eq!(unreadable.len(), 1);
    assert!(unreadable[0].run.is_none() && unreadable[0].crash.is_none());
    assert!(newest_unseen(&unreadable, 20).is_none());
    for at in 1..=10 {
        log.panic(
            at,
            "worker",
            None,
            "test",
            "message\nrun=10-3 utc=55 kind=native",
        )?;
    }
    let size = path.metadata()?.len();
    for at in 11..=1_000 {
        log.panic(at, "worker", None, "test", "last")?;
    }
    log.panic_details(1_000, Some("rss=8"), &["moonterminal sample".into()]);
    assert_eq!(path.metadata()?.len(), size);
    assert!(size < 100 * 1024);
    log.native(1_100, 4, None, Some((22, 33)));
    log.native_field("dump", "failed");
    let pair = previous_runs(dir.path())?.pop().unwrap();
    assert!(pair.run.is_none());
    let crash = pair.crash.unwrap();
    assert_eq!(crash.count, 1_000);
    assert_eq!(
        crash.panics.iter().map(|p| p.at).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5, 6, 7, 8, 1_000]
    );
    assert_eq!(crash.panics.last().unwrap().frames, ["moonterminal sample"]);
    let native = crash.native.unwrap();
    assert_eq!((native.at, native.dump.as_deref()), (1_100, Some("failed")));
    Ok(())
}

/// Only a later UI observation can retire an uncaught panic across a wall-clock step.
#[test]
fn caught_flood_cannot_fabricate_or_hide_a_crash() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("10-3.crash");
    let log = CrashLog::create(&path, "10-3")?;
    let read = || crash::read(File::open(&path).unwrap(), "10-3").unwrap();
    let flood = |start| {
        for at in start..start + 100 {
            assert!(
                catch_unwind(|| {
                    log.panic(at, "ui", None, "render", "skipped").unwrap();
                    std::panic::resume_unwind(Box::new(()));
                })
                .is_err()
            );
        }
    };
    flood(10);
    assert!(!catching());
    let caught = read();
    assert!(caught.panics.iter().all(|p| p.caught));
    let mut run = RunRecord::new(1, "test");
    assert_eq!(verdict(None, Some(&caught)).verdict, Verdict::None);
    assert_eq!(verdict(Some(&run), Some(&caught)).verdict, Verdict::None);
    let count = log.panic(110, "worker", None, "work", "fatal")?;
    let expected = Verdict::Crash { at: 110 };
    assert_eq!(verdict(None, Some(&read())).verdict, expected);
    flood(111);
    log.panic_details(count, Some("rss=8"), &[]);
    let mixed = read();
    let result = verdict(Some(&run), Some(&mixed));
    assert_eq!(result.verdict, expected);
    assert_eq!(result.survived.len(), 9);
    assert!(result.survived.iter().all(|p| p.caught));
    assert_eq!(mixed.panics[8].process.as_deref(), Some("rss=8"));
    run.ui = Some(500);
    assert_eq!(verdict(Some(&run), Some(&mixed)).verdict, expected);
    run.ui = Some(50);
    run.recovered = Some(count);
    assert_eq!(verdict(Some(&run), Some(&mixed)).verdict, Verdict::None);
    Ok(())
}

/// A killed draw stays fatal until an independent checkpoint covers that exact sequence.
#[test]
fn interrupted_guarded_draw_is_fatal() -> io::Result<()> {
    if let Some(path) = std::env::var_os("RUN_DRAW_FIXTURE") {
        let log = CrashLog::create(Path::new(&path), "10-3")?;
        std::panic::set_hook(Box::new(move |_| {
            let _ = log.panic(10, "ui", None, "render", "draw failed");
            std::process::exit(42);
        }));
        let _ = catch_unwind(|| panic!("draw failed"));
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("10-3.crash");
    let child = std::process::Command::new(std::env::current_exe()?)
        .arg("--exact")
        .arg("problem_report::runs::tests::interrupted_guarded_draw_is_fatal")
        .env("RUN_DRAW_FIXTURE", &path)
        .current_dir(dir.path())
        .output()?;
    assert_eq!(child.status.code(), Some(42));
    let record = crash::read(File::open(path)?, "10-3").unwrap();
    assert!(record.panics[0].caught);
    let mut run = RunRecord::new(1, "test");
    run.ui = Some(20);
    run.recovered = Some(0);
    let result = verdict(Some(&run), Some(&record));
    assert_eq!(result.verdict, Verdict::Crash { at: 10 });
    assert!(result.survived.is_empty());
    assert_eq!(result.unresolved, record.panics);
    for sequence in [1, 2] {
        run.recovered = Some(sequence);
        let result = verdict(Some(&run), Some(&record));
        assert_eq!(result.verdict, Verdict::None);
        assert_eq!(result.survived, record.panics);
    }
    Ok(())
}

/// Late frames must leave the return mark intact, and a delayed return must spare a newer draw.
#[test]
fn returned_mark_is_bound_to_one_slot_generation() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("10-3.crash");
    let log = CrashLog::create(&path, "10-3")?;
    let frames = vec!["x".repeat(512); 20];
    let long = "x".repeat(2048);
    for at in 1..=8 {
        assert!(
            catch_unwind(|| {
                let count = log.panic(at, &long, None, &long, &long).unwrap();
                log.panic_details(count, Some(&long), &frames);
                std::panic::resume_unwind(Box::new(()));
            })
            .is_err()
        );
        log.panic_details(at as u64, Some(&long), &frames);
    }
    assert!(
        catch_unwind(|| {
            log.panic(9, "ui", None, "outer", "skipped").unwrap();
            catch_unwind(|| log.panic(10, "ui", None, "inner", "unfinished"))
                .unwrap()
                .unwrap();
            std::panic::resume_unwind(Box::new(()));
        })
        .is_err()
    );
    let record = crash::read(File::open(path)?, "10-3").unwrap();
    let result = verdict(None, Some(&record));
    assert_eq!(result.survived.len(), 8);
    assert!(result.survived.iter().all(|p| !p.frames.is_empty()));
    assert_eq!(result.verdict, Verdict::Crash { at: 10 });
    Ok(())
}

/// A newer uncaught slot cannot hide the previous guarded sample, nor the other way round.
#[test]
fn displaced_abort_keeps_the_same_threads_cause() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("10-3.crash");
    let log = CrashLog::create(&path, "10-3")?;
    for at in 1..=9 {
        log.panic(at, "ui", None, "click", "original")?;
    }
    std::thread::scope(|s| {
        s.spawn(|| {
            let _ = catch_unwind(|| log.panic(10, "other", None, "draw", "guarded"));
            log.panic(11, "other", None, "task", "later")
        })
        .join()
        .unwrap()
    })?;
    log.panic(
        12,
        "ui",
        None,
        "ffi",
        "panic in a function that cannot unwind",
    )?;
    log.panic(13, "other", None, "task", "after abort")?;
    let record = crash::read(File::open(path)?, "10-3").unwrap();
    assert!(record.panics.iter().any(|p| p.sequence == 10 && p.caught));
    let cause = record.panics.iter().find(|p| p.aborted).unwrap();
    assert_eq!(
        (cause.sequence, cause.text.as_deref()),
        (9, Some("original"))
    );
    let mut run = RunRecord::new(1, "test");
    run.state = State::Clean;
    assert_eq!(
        verdict(Some(&run), Some(&record)).verdict,
        Verdict::Crash { at: 9 }
    );
    Ok(())
}

/// A destructor notice alone must be fatal even when the thread has no previous sample.
#[test]
fn destructor_notice_without_a_cause_is_itself_fatal() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("10-3.crash");
    let log = CrashLog::create(&path, "10-3")?;
    log.panic(
        11,
        "ui",
        None,
        "draw",
        "panic in a destructor during cleanup",
    )?;
    let record = crash::read(File::open(path)?, "10-3").unwrap();
    assert_eq!(record.count, 1);
    assert!(record.panics[0].aborted);
    let mut run = RunRecord::new(1, "test");
    run.state = State::Clean;
    assert_eq!(
        verdict(Some(&run), Some(&record)).verdict,
        Verdict::Crash { at: 11 }
    );
    Ok(())
}

/// Exercise both runtime abort paths in the test binary, isolated from the harness.
#[test]
fn abort_notices_keep_the_callee_and_drop_causes() -> io::Result<()> {
    /// An input handler panics below the window procedure.
    #[inline(never)]
    fn click() {
        panic!("click failed");
    }

    /// Model a callback crossing a window procedure boundary.
    extern "system" fn window_proc() {
        click();
    }
    /// A destructor can panic while an earlier chart panic unwinds.
    struct Draw;
    impl Drop for Draw {
        /// The cleanup panic must never appear recovered.
        fn drop(&mut self) {
            panic!("draw cleanup failed");
        }
    }
    if let Some(path) = std::env::var_os("RUN_ABORT_FIXTURE") {
        let log = CrashLog::create(Path::new(&path), "10-3")?;
        std::panic::set_hook(Box::new(move |info| {
            let _ = log.panic(
                10,
                "ui",
                None,
                "callback",
                info.payload_as_str().unwrap_or("?"),
            );
        }));
        if std::env::var_os("RUN_ABORT_DRAW").is_some() {
            let _ = catch_unwind(|| {
                let _draw = Draw;
                panic!("draw failed");
            });
        } else {
            window_proc();
        }
        return Ok(());
    }
    for (draw, expected) in [(false, "click failed"), (true, "draw cleanup failed")] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("10-3.crash");
        let mut command = std::process::Command::new(std::env::current_exe()?);
        command
            .arg("problem_report::runs::tests::abort_notices_keep_the_callee_and_drop_causes")
            .arg("--exact")
            .env("RUN_ABORT_FIXTURE", &path)
            .current_dir(dir.path());
        if draw {
            command.env("RUN_ABORT_DRAW", "1");
        }
        assert!(!command.output()?.status.success());
        let record = crash::read(File::open(path)?, "10-3").unwrap();
        let cause = record.panics.last().unwrap();
        // MSVC terminates a double unwind after the second panic, without a third hook.
        if !draw || !cfg!(target_env = "msvc") {
            assert!(cause.aborted);
        }
        if draw {
            assert!(record.panics[0].caught);
            assert_eq!(record.panics[0].text.as_deref(), Some("draw failed"));
            let result = verdict(None, Some(&record));
            assert!(result.survived.is_empty());
            assert_eq!(result.unresolved, record.panics);
        }
        assert_eq!(cause.text.as_deref(), Some(expected));
        assert!(!cause.caught);
        assert_eq!(record.panics.len(), if draw { 2 } else { 1 });
        assert_eq!(
            verdict(None, Some(&record)).verdict,
            Verdict::Crash { at: 10 }
        );
    }
    Ok(())
}

/// An unsavable header must leave the previous lifecycle available for retry.
#[test]
fn failed_shutdown_can_retry_and_retention_keeps_the_pair() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let run = RunRecord::new(1, "test");
    let path = dir.path().join(&run.id).with_extension("run");
    let mut owner = RunOwner {
        writer: record::Writer::create(File::create_new(&path)?, run.clone())?,
    };
    owner.writer.run().build = "x".repeat(4096);
    assert!(owner.shutdown(2, false, 0).is_err());
    assert_eq!(owner.writer.run().state, State::Starting);
    owner.writer.run().build = run.build;
    owner.shutdown(3, false, 7)?;
    assert_eq!(
        record::read(File::open(&path)?, &run.id)
            .unwrap()
            .quitting_at,
        Some(3)
    );
    owner.shutdown(4, true, 8)?;
    drop(owner);
    fs::create_dir(path.with_extension("crash"))?;
    remove_pair(dir.path(), &run.id);
    assert_eq!(
        record::read(File::open(path)?, &run.id).unwrap().state,
        State::Clean
    );
    Ok(())
}

/// A background thread killed inside the hook never publishes a recovery sequence.
#[test]
fn background_hook_interruption_and_quit() -> io::Result<()> {
    if let Some(path) = std::env::var_os("RUN_BACKGROUND_FIXTURE") {
        let log = CrashLog::create(Path::new(&path), "10-3")?;
        std::panic::set_hook(Box::new(move |_| {
            let _ = log.panic(10, "worker", None, "work", "background");
            if std::env::var_os("RUN_INTERRUPT_HOOK").is_some() {
                std::process::exit(42);
            }
        }));
        let _ = std::thread::spawn(|| panic!("background")).join();
        return Ok(());
    }
    for interrupted in [true, false] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("10-3.crash");
        let mut command = std::process::Command::new(std::env::current_exe()?);
        command
            .arg("problem_report::runs::tests::background_hook_interruption_and_quit")
            .arg("--exact")
            .env("RUN_BACKGROUND_FIXTURE", &path)
            .current_dir(dir.path());
        if interrupted {
            command.env("RUN_INTERRUPT_HOOK", "1");
        }
        assert_eq!(
            command.output()?.status.code(),
            Some(if interrupted { 42 } else { 0 })
        );
        let crash = crash::read(File::open(path)?, "10-3").unwrap();
        let mut run = RunRecord::new(1, "test");
        run.ui = Some(5000);
        run.state = State::Quitting;
        run.recovered = Some(u64::from(!interrupted));
        let expected = if interrupted {
            Verdict::Crash { at: 10 }
        } else {
            Verdict::None
        };
        assert_eq!(verdict(Some(&run), Some(&crash)).verdict, expected);
    }
    Ok(())
}

/// A day of retries and sixty full drop rings must leave the healthy stream attributable
/// both before the watchdog flush and after reopening the checkpoint.
#[test]
fn log_evidence_survives_retry_and_link_pressure() -> io::Result<()> {
    use crate::problem_report::link_drops::{DropSnapshot, LinkDrop};
    use crate::problem_report::logs::{CoreSource, CoverageState, LogRequest, collect_in};
    let dir = tempfile::tempdir()?;
    let t = 1_704_153_600_000;
    let mut facts = Facts::default();
    facts.open_log(1, "HEALTHY".into(), t - DAY);
    for now in (t - DAY..t).step_by(45_000) {
        let start = facts.open_log(2, "OFFLINE".into(), now);
        facts.close_log(2, start, now + 1);
    }
    assert_eq!(facts.entries.len(), 2);
    let mut run = RunRecord::new(t - DAY, "test");
    run.last_alive = t + 60_000;
    run.state = State::Clean;
    run.disk_logging = true;
    fs::write(
        dir.path().join("2024-01-02_HEALTHY.log"),
        "00:00:11.000\tINFO\t\thealthy\n",
    )?;
    let mut request = LogRequest::ending_at(run.last_alive, &Verdict::None);
    request.terminal = false;
    request.cores.push(CoreSource {
        uid: 1,
        label: "HEALTHY".into(),
        stream_on: true,
        memory: vec![],
        offsets: vec![],
        clock: crate::feed::CoreTimeOffsetStatus {
            offset_secs: Some(0),
            ..Default::default()
        },
    });
    let verify = |record: RunRecord, live| {
        let pair = PreviousRun {
            id: record.id.clone(),
            run: Some(record),
            crash: None,
        };
        let b = collect_in(
            dir.path(),
            &request,
            &[pair],
            live,
            &[],
            3000,
            |_, text| Some(text.into()),
            |_, _| {},
        );
        assert_eq!(b[0].records.len(), 1);
        assert!(b[0].records[0].text.ends_with("healthy"));
        assert_ne!(
            b[0].state,
            CoverageState::NotTaken(crate::problem_report::logs::Reason::UnknownWriter)
        );
    };
    for feeds in [0, 1, 60] {
        if feeds > 0 {
            let snapshots = (1..=feeds)
                .map(|uid| {
                    (
                        uid,
                        DropSnapshot {
                            count: 65,
                            drops: (0..64)
                                .map(|i| LinkDrop {
                                    lost_ms: t + i * 10,
                                    back_ms: Some(t + i * 10 + 1),
                                    ended_ms: None,
                                })
                                .collect(),
                            ..Default::default()
                        },
                    )
                })
                .collect();
            set_link_drops(&mut facts, snapshots);
            assert!(facts.omitted);
            assert_eq!(facts.writers, Some(WriterHistory::Complete));
        }
        run.facts = facts.clone();
        verify(run.clone(), Some(&run.id));
        let file = scratch_file()?;
        let mut writer = record::Writer::create(file.try_clone()?, run.clone())?;
        writer.save(Some(facts.clone()), false)?;
        verify(record::read(file, &run.id).unwrap(), None);
    }
    Ok(())
}

/// A full page of open drops yields to writers. A full page of writers still saves the UI stamp.
#[test]
fn oversized_open_intervals_do_not_stop_heartbeats() -> io::Result<()> {
    let file = scratch_file()?;
    let run = RunRecord::new(1, "test");
    let mut writer = record::Writer::create(file.try_clone()?, run.clone())?;
    let mut facts = Facts::default();
    facts.open_log(1, "KEEP".into(), 1);
    for uid in 1..=900 {
        facts.push(Fact::LinkDrop {
            uid,
            from: 2,
            to: None,
            observation_ended: None,
        });
    }
    writer.save(Some(facts.clone()), false)?;
    let saved = record::read(file.try_clone()?, &run.id).unwrap();
    assert!(matches!(
        saved.facts.entries.first(),
        Some(Fact::LogFile { uid: 1, .. })
    ));
    assert_eq!(saved.facts.writers, Some(WriterHistory::Complete));
    facts.open_log(2, "X".repeat(33_000), 3);
    writer.run().state = State::Running;
    writer.run().ui = Some(4);
    writer.run().last_alive = 5;
    writer.save(Some(facts), false)?;
    let saved = record::read(file, &run.id).unwrap();
    assert_eq!(
        (saved.state, saved.ui, saved.last_alive),
        (State::Running, Some(4), 5)
    );
    assert_eq!(saved.facts.writers, Some(WriterHistory::OpenLost));
    Ok(())
}

/// Logging transitions are bounded and persist even without a new facts page.
#[test]
fn transitions_survive_header_only_updates() -> io::Result<()> {
    let file = scratch_file()?;
    let mut run = RunRecord::new(1, "test");
    run.disk_logging = false;
    let mut writer = record::Writer::create(file.try_clone()?, run.clone())?;
    let mut logging = record::Logging::default();
    for at in 1..=20 {
        logging.changed(at, at % 2 == 1);
    }
    logging.copy_to(writer.run());
    writer.save(None, false)?;
    let saved = record::read(file, &run.id).unwrap();
    assert!(!saved.disk_logging);
    assert_eq!(
        saved.disk_changes.unwrap(),
        (5..=20).map(|at| (at, at % 2 == 1)).collect::<Vec<_>>()
    );
    Ok(())
}

/// A partial write into the alternate page cannot suppress the heartbeat or poison its retry.
#[test]
fn full_disk_keeps_last_page_until_retry() -> io::Result<()> {
    use std::io::Write;
    let file = scratch_file()?;
    let run = RunRecord::new(1, "test");
    let mut writer = record::Writer::create(file.try_clone()?, run.clone())?;
    let mut facts = Facts::default();
    facts.open_log(1, "A".into(), 1);
    writer.save(Some(facts.clone()), false)?;
    let mut changed = facts.clone();
    changed.open_log(2, "B".into(), 2);
    writer.run().state = State::Running;
    writer.run().ui = Some(3);
    writer.run().last_alive = 4;
    let error = writer
        .save_with(Some(changed.clone()), true, |page, _| {
            page.write_all(b"partial")?;
            Err(io::ErrorKind::StorageFull.into())
        })
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::StorageFull);
    let saved = record::read(file.try_clone()?, &run.id).unwrap();
    assert_eq!(
        (saved.state, saved.ui, saved.last_alive),
        (State::Running, Some(3), 4)
    );
    assert_eq!(saved.facts.entries, facts.entries);
    assert_eq!(saved.facts.writers, Some(WriterHistory::OpenLost));
    writer.run().last_alive = 5;
    writer.save(Some(changed.clone()), false)?;
    let saved = record::read(file, &run.id).unwrap();
    assert_eq!(saved.last_alive, 5);
    assert_eq!(saved.facts, changed);
    Ok(())
}
