//! Synthetic dated files and run evidence. No logger or process-wide configuration is changed.

use super::*;
use runs::{CrashRecord, Fact, Facts, Incident, PreviousRun, RunRecord, State};
use std::fs;
use std::io::{self, Write};
use std::path::Path;

const MIDNIGHT: i64 = 1_704_153_600_000;
const MINUTE: i64 = 60_000;
const BUDGET: usize = 3_000_000;

/// Produce a launch without touching the actual run registry.
fn launch(start: i64, end: i64) -> PreviousRun {
    let id = start.to_string();
    PreviousRun {
        id: id.clone(),
        run: Some(RunRecord {
            version: 1,
            id,
            pid: 1,
            build: "test".into(),
            labels: 1,
            start,
            state: State::Clean,
            ui: None,
            last_alive: end,
            quitting_at: Some(end),
            freeze: None,
            opening_report: false,
            seen: false,
            disk_logging: true,
            facts: Facts::default(),
        }),
        crash: None,
    }
}

/// One independent writer for the duration of a run.
fn writer(run: &mut PreviousRun, uid: u64, label: &str) {
    let run = run.run.as_mut().unwrap();
    run.facts.entries.push(Fact::LogFile {
        uid,
        file: label.into(),
        from: run.start,
        to: None,
    });
}

/// A measured UTC core, with the offset changed explicitly by clock tests.
fn core(uid: u64, label: &str) -> CoreSource {
    CoreSource {
        uid,
        label: label.into(),
        stream_on: true,
        memory: Vec::new(),
        clock: CoreTimeOffsetStatus {
            offset_secs: Some(0),
            observed_at_utc: MIDNIGHT,
            ..Default::default()
        },
    }
}

/// Use the production collection path with a transparent fixture cleaner.
fn read(dir: &Path, req: &LogRequest, runs: &[PreviousRun], budget: usize) -> Vec<LogBlock> {
    source::collect_in(dir, req, runs, None, &[], budget, |_, s| Some(s.into()))
}

/// Check the actual exported text, including the clock written in front of each message.
fn lines(block: &LogBlock) -> Vec<&str> {
    block.records.iter().map(|r| r.text.as_str()).collect()
}

/// A downgrade between marked runs and the gap after a crash must not expose old names.
#[test]
fn midnight_gaps_and_fatal_edge() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let t = MIDNIGHT;
    let a = launch(t - 3 * MINUTE, t - MINUTE);
    let mut b = launch(t - MINUTE, t);
    b.run.as_mut().unwrap().labels = 0;
    let mut c = launch(t + 100, t + 200);
    c.crash = Some(CrashRecord {
        native: Some(Incident {
            at: t + 500,
            ..Default::default()
        }),
        ..Default::default()
    });
    fs::write(
        dir.path().join("2024-01-01_app.log"),
        "23:55:00.000\tINFO\tx\told\n23:59:00.000\tINFO\tx\tedge\n23:59:30.000\tINFO\tx\told\n",
    )?;
    fs::write(
        dir.path().join("2024-01-02_app.log"),
        "00:00:00.050\tINFO\tx\tgap\n00:00:00.500\tINFO\tx\tfatal\n00:00:00.501\tINFO\tx\tlater\n",
    )?;
    let req = LogRequest::ending_at(t + 5000, &Verdict::Crash { at: t + 500 });
    let blocks = read(dir.path(), &req, &[a, b, c], BUDGET);
    assert_eq!(
        lines(&blocks[0]),
        [
            "23:59:00.000\tINFO\tx\tedge",
            "00:00:00.500\tINFO\tx\tfatal"
        ]
    );
    assert_eq!(blocks[0].notes.unlabelled, 3);
    assert_eq!(blocks[0].notes.labelled_from, Some(t - 3 * MINUTE));
    assert_eq!(blocks[0].state, CoverageState::Cut);
    Ok(())
}

/// A later downgrade with no run file must never extend the previous labelled interval.
#[test]
fn unmarked_tail_and_truncated_writer_evidence() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut run = launch(MIDNIGHT, MIDNIGHT + MINUTE);
    let req = LogRequest::ending_at(MIDNIGHT + WINDOW_MS, &Verdict::None);
    fs::write(
        dir.path().join("2024-01-02_app.log"),
        "00:01:00.000\tINFO\tapp\tlast\n00:01:00.001\tINFO\tapp\told build\n",
    )?;
    let b = read(dir.path(), &req, std::slice::from_ref(&run), BUDGET);
    assert_eq!(lines(&b[0]), ["00:01:00.000\tINFO\tapp\tlast"]);
    assert_eq!(b[0].notes.unlabelled, 1);
    run.run.as_mut().unwrap().facts.omitted = true;
    let b = read(dir.path(), &req, &[run], BUDGET);
    assert_eq!(b[0].state, CoverageState::NotTaken(Reason::UnknownWriter));
    assert!(b[0].records.is_empty());
    Ok(())
}

/// The watchdog can keep logging after the last UI stamp. Disk midnight is eight hours ahead.
#[test]
fn core_midnight_and_utc_memory() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let t = MIDNIGHT - 8 * 3_600_000;
    let mut run = launch(t - WINDOW_MS, t);
    writer(&mut run, 1, "CORE_A");
    let mut c = core(1, "CORE_A");
    c.clock.offset_secs = Some(28800);
    c.memory = vec![
        LogLine::core(t, "second".into()),
        LogLine::core(t + 1, "tail".into()),
    ];
    let mut req = LogRequest::ending_at(
        t + 10000,
        &Verdict::Frozen {
            since: t - 1,
            last_alive: t + 1,
            operation: None,
        },
    );
    req.terminal = false;
    req.cores.push(c);
    fs::write(
        dir.path().join("2024-01-01_CORE_A.log"),
        "23:59:59.999\tINFO\t\tfirst\n",
    )?;
    fs::write(
        dir.path().join("2024-01-02_CORE_A.log"),
        "00:00:00.000\tINFO\t\tsecond\n00:00:00.002\tINFO\t\tafter\n",
    )?;
    let blocks = source::collect_in(
        dir.path(),
        &req,
        std::slice::from_ref(&run),
        Some(&run.id),
        &[],
        BUDGET,
        |_, s| Some(s.into()),
    );
    assert_eq!(
        lines(&blocks[0]),
        [
            "15:59:59.999\tINFO\t\tfirst",
            "16:00:00.000\tINFO\t\tsecond",
            "16:00:00.001\tINFO\t\ttail"
        ]
    );
    assert_eq!(blocks[0].notes.memory_lines, 1);
    assert_eq!(blocks[0].notes.offset_secs, Some(28800));
    Ok(())
}

/// Never infer ownership from a filename or trust the request's subset of writers.
#[test]
fn collisions_and_missing_writer() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut run = launch(MIDNIGHT, MIDNIGHT + WINDOW_MS);
    writer(&mut run, 1, "A_B");
    writer(&mut run, 2, "A_B");
    let app = if cfg!(any(windows, target_os = "macos")) {
        "App"
    } else {
        "app"
    };
    writer(&mut run, 3, app);
    let mut req = LogRequest::ending_at(MIDNIGHT + WINDOW_MS, &Verdict::None);
    req.cores = vec![core(1, "A B"), core(3, app), core(4, "UNKNOWN")];
    for label in ["A_B", "app", "UNKNOWN"] {
        fs::write(
            dir.path().join(format!("2024-01-02_{label}.log")),
            "00:01:00.000\tINFO\t\tambiguous\n",
        )?;
    }
    let blocks = source::collect_in(dir.path(), &req, &[run], None, &[], BUDGET, |_, _| {
        panic!("unsafe record")
    });
    for (block, reason) in blocks.iter().zip([
        Reason::TerminalCollision,
        Reason::Shared,
        Reason::TerminalCollision,
        Reason::UnknownWriter,
    ]) {
        assert_eq!(block.state, CoverageState::NotTaken(reason));
    }
    Ok(())
}

/// Missing, empty and exclusively held files must not all look like disabled logging.
#[test]
fn distinguish_file_states_and_unmeasured_clock() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("2024-01-02_CORE_A.log");
    let mut run = launch(MIDNIGHT, MIDNIGHT + WINDOW_MS);
    writer(&mut run, 1, "CORE_A");
    let mut req = LogRequest::ending_at(MIDNIGHT + WINDOW_MS, &Verdict::None);
    req.terminal = false;
    req.cores.push(core(1, "CORE_A"));
    req.cores[0].clock.offset_secs = None;
    let load = || read(dir.path(), &req, std::slice::from_ref(&run), BUDGET).remove(0);
    assert_eq!(load().state, CoverageState::NotTaken(Reason::NoRunLog));
    fs::write(&path, "")?;
    assert_eq!(load().state, CoverageState::NoLines);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let _held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)?;
        assert_eq!(load().state, CoverageState::Busy);
    }
    fs::write(
        &path,
        b"00:02:00.901\tINFO\t\tA\xff\n00:02:00.123\tINFO\t\tB\n00:02:00.999\tINFO\t\tunfinished",
    )?;
    let b = load();
    assert_eq!(b.notes.incomplete, 1);
    assert_eq!(b.notes.offset_secs, None);
    assert_eq!(
        lines(&b),
        ["00:02:00.901\tINFO\t\tA\u{fffd}", "00:02:00.123\tINFO\t\tB"]
    );
    Ok(())
}

/// Rings belong to the current launch only and must never leak command text or keystrokes.
#[test]
fn disabled_disk_and_memory_caps() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut run = launch(MIDNIGHT, MIDNIGHT + WINDOW_MS);
    run.run.as_mut().unwrap().disk_logging = false;
    let mut req = LogRequest::ending_at(MIDNIGHT + WINDOW_MS, &Verdict::None);
    let mut c = core(1, "CORE_A");
    c.memory = vec![LogLine::core(MIDNIGHT, "ok".into()); 205];
    req.cores = vec![c, core(2, "CORE_B")];
    req.cores[1].stream_on = false;
    let mut memory = vec![LogLine::core(MIDNIGHT, "ok".into()); 405];
    memory[401].target = "core.cmd".into();
    memory[402].msg = "input-trace: private".into();
    let load = |live| {
        source::collect_in(
            dir.path(),
            &req,
            std::slice::from_ref(&run),
            live,
            &memory,
            BUDGET,
            |_, s| {
                assert!(s.ends_with("ok"));
                Some(s.into())
            },
        )
    };
    let b = load(Some(&run.id));
    assert_eq!(b[0].state, CoverageState::DiskOff);
    assert_eq!(b[0].records.len(), 398);
    assert_eq!(b[0].notes.memory_lines, 398);
    assert_eq!(b[1].records.len(), 200);
    assert_eq!(b[2].state, CoverageState::StreamOff);
    assert!(load(None).iter().all(|block| block.records.is_empty()));
    Ok(())
}

/// Cutting before cleaning would expose the end of a secret or split a UTF-8 character.
#[test]
fn oversized_message_is_cleaned_whole() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let req = LogRequest::ending_at(MIDNIGHT + WINDOW_MS, &Verdict::None);
    let run = launch(MIDNIGHT, req.until_utc_ms);
    let input = format!(
        "00:01:00.000\tINFO\tapp\t{}token",
        "я".repeat(5 * 1024 * 512)
    );
    fs::write(dir.path().join("2024-01-02_app.log"), format!("{input}\n"))?;
    let b = source::collect_in(dir.path(), &req, &[run], None, &[], BUDGET, |_, s| {
        assert_eq!(s.len(), input.len());
        Some(s.replace("token", "safe"))
    });
    let line = &b[0].records[0];
    assert!(line.text.ends_with("safe"));
    assert!(line.text.len() <= 2048 + 22);
    assert!(line.dropped_bytes > 5_000_000);
    assert_eq!(b[0].state, CoverageState::Cut);
    Ok(())
}

/// Keep the newest protected lines even if the entire allowance is smaller than one block.
#[test]
fn only_protected_and_zero_budget() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut run = launch(MIDNIGHT, MIDNIGHT + WINDOW_MS);
    writer(&mut run, 1, "CORE_A");
    let mut req = LogRequest::ending_at(MIDNIGHT + WINDOW_MS, &Verdict::None);
    req.terminal = false;
    req.cores.push(core(1, "CORE_A"));
    req.attached = Some(Attached { uid: 1, task: 42 });
    fs::write(
        dir.path().join("2024-01-02_CORE_A.log"),
        "00:01:00.000\tINFO\t\t(42)\n00:26:00.000\tINFO\t\told\n00:29:00.000\tINFO\t\tnew\n",
    )?;
    let runs = [run];
    let b = read(dir.path(), &req, &runs, 23);
    assert_eq!(lines(&b[0]), ["00:29:00.000\tINFO\t\tnew"]);
    assert_eq!(b[0].notes.protected.as_ref().unwrap().lines, 2);
    let b = read(dir.path(), &req, &runs, 0);
    assert_eq!(b[0].bytes(), 0);
    assert_eq!(b[0].notes.protected.as_ref().unwrap().lines, 3);
    Ok(())
}

/// Applying a cap per file alone can exceed the report budget and displace quiet sources.
#[test]
fn shared_budget_removes_the_noisy_middle_first() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut run = launch(MIDNIGHT, MIDNIGHT + WINDOW_MS);
    writer(&mut run, 1, "CORE_A");
    let mut req = LogRequest::ending_at(MIDNIGHT + WINDOW_MS, &Verdict::None);
    req.cores.push(core(1, "CORE_A"));
    fs::write(
        dir.path().join("2024-01-02_app.log"),
        "00:02:00.000\tINFO\tapp\tok\n",
    )?;
    fs::write(
        dir.path().join("2024-01-02_CORE_A.log"),
        "00:01:00.000\tINFO\t\tAAA\n00:02:00.000\tINFO\t\tBBB\n00:03:00.000\tINFO\t\tCCC\n",
    )?;
    let blocks = read(dir.path(), &req, &[run], 71);
    assert_eq!(blocks[0].state, CoverageState::Whole);
    assert_eq!(
        lines(&blocks[1]),
        ["00:01:00.000\tINFO\t\tAAA", "00:03:00.000\tINFO\t\tCCC"]
    );
    let gap = blocks[1].notes.middle.as_ref().unwrap();
    assert_eq!(
        (gap.lines, gap.from_ms, gap.to_ms),
        (1, MIDNIGHT + 120_000, MIDNIGHT + 120_000)
    );
    assert_eq!(blocks.iter().map(LogBlock::bytes).sum::<usize>(), 71);
    Ok(())
}

/// Write fixed-size lines without allocating a file-sized fixture.
fn noisy(dir: &Path, count: u64, mib: usize) -> io::Result<(LogRequest, PreviousRun)> {
    let mut run = launch(MIDNIGHT, MIDNIGHT + WINDOW_MS);
    let mut req = LogRequest::ending_at(MIDNIGHT + WINDOW_MS, &Verdict::None);
    req.terminal = false;
    req.attached = Some(Attached { uid: 1, task: 42 });
    for uid in 1..=count {
        let name = format!("CORE_{uid}");
        req.cores.push(core(uid, &name));
        writer(&mut run, uid, &name);
        let mut file = io::BufWriter::new(fs::File::create(
            dir.join(format!("2024-01-02_{name}.log")),
        )?);
        let payload = "x".repeat(1000);
        for i in 0..mib * 1024 {
            let tag = if i == mib * 512 { "(42)" } else { "idle" };
            writeln!(file, "00:10:00.000\tINFO\t\t{tag}{payload}")?;
        }
        file.flush()?;
    }
    Ok((req, run))
}

/// A task buried in the middle must survive even when the file is twenty times the budget.
#[test]
fn noisy_core_retains_task() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let (req, run) = noisy(dir.path(), 1, 60)?;
    let b = read(dir.path(), &req, &[run], BUDGET);
    assert!(b[0].bytes() <= BUDGET);
    assert_eq!(
        b[0].records
            .iter()
            .filter(|r| r.text.contains("(42)"))
            .count(),
        1
    );
    assert_eq!(
        b[0].notes.middle.as_ref().unwrap().lines + b[0].records.len(),
        60 * 1024
    );
    assert!(!b[0].notes.read_limit);
    Ok(())
}

/// Measure collection and limiting only. Fixture creation and the separate cleaner are excluded.
#[test]
#[ignore = "manual 3 x 20 MiB report timing"]
fn three_logs_timing() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let (req, run) = noisy(dir.path(), 3, 20)?;
    let start = std::time::Instant::now();
    let b = read(dir.path(), &req, &[run], BUDGET);
    println!("three logs: {:?}", start.elapsed());
    assert!(b.iter().map(LogBlock::bytes).sum::<usize>() <= BUDGET);
    assert!(b.iter().all(|v| !v.records.is_empty()));
    Ok(())
}
