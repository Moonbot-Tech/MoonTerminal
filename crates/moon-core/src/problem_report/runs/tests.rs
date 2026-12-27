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
    owner.checkpoint(11, Some(10), None, false, false)?;
    owner.shutdown(12, false)?;
    owner.checkpoint(13, Some(13), None, true, false)?;
    owner.shutdown(14, true)?;
    owner.shutdown(15, false)?;
    let saved = record::read(File::open(path)?, &run.id).unwrap();
    assert_eq!(
        (saved.state, saved.ui, saved.quitting_at, saved.last_alive),
        (State::Clean, Some(10), Some(12), 14)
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
    assert!(previous_runs(dir.path())?.is_empty());
    for at in 1..=10 {
        log.panic(at, "worker", "test", "message\nrun=10-3 utc=55 kind=native")?;
    }
    let size = path.metadata()?.len();
    for at in 11..=100_000 {
        log.panic(at, "worker", "test", "last")?;
    }
    log.panic_details(100_000, Some("rss=8"), &["moonterminal sample".into()]);
    assert_eq!(path.metadata()?.len(), size);
    assert!(size < 100 * 1024);
    log.native(101_000, 4, Some((22, 33)));
    log.native_field("dump", "failed");
    let pair = previous_runs(dir.path())?.pop().unwrap();
    assert!(pair.run.is_none());
    let crash = pair.crash.unwrap();
    assert_eq!(crash.count, 100_000);
    assert_eq!(
        crash.panics.iter().map(|p| p.at).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5, 6, 7, 8, 100_000]
    );
    assert_eq!(crash.panics.last().unwrap().frames, ["moonterminal sample"]);
    let native = crash.native.unwrap();
    assert_eq!(
        (native.at, native.dump.as_deref()),
        (101_000, Some("failed"))
    );
    Ok(())
}
