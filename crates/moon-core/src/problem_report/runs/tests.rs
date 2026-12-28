//! Evidence must survive missing files, torn writes and repeated panics.

use super::*;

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
    owner.shutdown(12, false)?;
    owner.checkpoint(13, Some(13), None, true, 0)?;
    owner.shutdown(14, true)?;
    owner.shutdown(15, false)?;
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
    let file = tempfile::tempfile()?;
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
        uid: 1,
        from: 1,
        to: Some(5000),
    });
    facts.push(Fact::LinkDrop {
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
    let file = tempfile::tempfile()?;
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
    log.native(12, 4, Some((22, 33)));
    std::thread::scope(|s| {
        s.spawn(|| log.panic(13, "other", "work", "panic"))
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
    let mut file = tempfile::tempfile()?;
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
    let file = tempfile::tempfile()?;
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
        log.panic(at, "worker", "test", "message\nrun=10-3 utc=55 kind=native")?;
    }
    let size = path.metadata()?.len();
    for at in 11..=1_000 {
        log.panic(at, "worker", "test", "last")?;
    }
    log.panic_details(1_000, Some("rss=8"), &["moonterminal sample".into()]);
    assert_eq!(path.metadata()?.len(), size);
    assert!(size < 100 * 1024);
    log.native(1_100, 4, Some((22, 33)));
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
        catch_unwind(|| {
            for at in start..start + 100 {
                log.panic(at, "ui", "render", "skipped").unwrap();
            }
            assert!(catch_unwind(|| panic!("inner")).is_err());
            assert!(catching());
        })
        .unwrap()
    };
    flood(10);
    assert!(!catching());
    let caught = read();
    assert!(caught.panics.iter().all(|p| p.caught));
    assert_eq!(verdict(None, Some(&caught)).verdict, Verdict::None);
    let count = log.panic(110, "worker", "work", "fatal")?;
    let expected = Verdict::Crash { at: 110 };
    assert_eq!(verdict(None, Some(&read())).verdict, expected);
    flood(111);
    log.panic_details(count, Some("rss=8"), &[]);
    let mixed = read();
    let result = verdict(None, Some(&mixed));
    assert_eq!(result.verdict, expected);
    assert_eq!(result.survived.len(), 9);
    assert!(result.survived.iter().all(|p| p.caught));
    assert_eq!(mixed.panics[8].process.as_deref(), Some("rss=8"));
    let mut run = RunRecord::new(1, "test");
    run.ui = Some(500);
    assert_eq!(verdict(Some(&run), Some(&mixed)).verdict, expected);
    run.ui = Some(50);
    run.recovered = Some(count);
    assert_eq!(verdict(Some(&run), Some(&mixed)).verdict, Verdict::None);
    Ok(())
}
