//! Synthetic dated files and run evidence. No logger or live run is installed.

use super::*;
use crate::applog::LogLine;
use crate::feed::CoreLogLine;
use runs::{CrashRecord, Fact, Facts, Incident, PreviousRun, RunRecord, State};
use std::fs;
use std::io::{self, Write};
use std::path::Path;

const MIDNIGHT: i64 = 1_704_153_600_000;
const MINUTE: i64 = 60_000;
const BUDGET: usize = 3_000_000;

/// Unless a fixture supplies a cursor explicitly, its slice is the entire insertion history.
pub(in crate::problem_report) fn collect_in(
    dir: &Path,
    request: &LogRequest,
    runs: &[PreviousRun],
    live: Option<&str>,
    terminal: &[LogLine],
    budget: usize,
    clean: impl FnMut(Source, &str) -> Option<String>,
    mut progress: impl FnMut(usize, usize),
) -> Vec<LogBlock> {
    source::collect_in(
        dir,
        request,
        runs,
        live,
        (terminal, terminal.len() as u64),
        budget,
        clean,
        |done, total, _| progress(done, total),
    )
}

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
            recovered: None,
            last_alive: end,
            quitting_at: Some(end),
            freeze: None,
            opening_report: false,
            seen: false,
            disk_logging: true,
            disk_changes: None,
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
        offsets: Vec::new(),
        memory: Vec::new(),
        clock: CoreTimeOffsetStatus {
            offset_secs: Some(0),
            observed_at_utc: MIDNIGHT,
            ..Default::default()
        },
    }
}

/// At the clean boundary the first source is readable and the next source is still pending.
#[test]
fn partial_progress_contains_only_finished_clean_records() -> io::Result<()> {
    let mut last = None;
    let start = std::time::Instant::now();
    for (ms, expect) in [
        (0, true),
        (1, false),
        (499, false),
        (500, true),
        (680, false),
        (1_000, true),
    ] {
        assert_eq!(
            source::prefix_due(&mut last, start + std::time::Duration::from_millis(ms)),
            expect
        );
    }
    let dir = tempfile::tempdir()?;
    let end = MIDNIGHT + WINDOW_MS;
    let mut run = launch(MIDNIGHT, end);
    writer(&mut run, 7, "CORE_A");
    let mut req = LogRequest::ending_at(end, &Verdict::None);
    req.cores.push(core(7, "CORE_A"));
    fs::write(
        dir.path().join("2024-01-02_app.log"),
        "00:01:00.000\tINFO\tapp\tPRIVATE\n",
    )?;
    let mut seen = false;
    source::collect_in(
        dir.path(),
        &req,
        std::slice::from_ref(&run),
        Some(&run.id),
        (&[], 0),
        BUDGET,
        |_, line| Some(line.replace("PRIVATE", "cleaned")),
        |done, total, partial| {
            if done == 3 && total == 4 {
                let blocks = partial.unwrap();
                assert_eq!(blocks.len(), 1);
                assert_eq!(blocks[0].source, Source::Terminal);
                assert!(blocks[0].records[0].text.contains("cleaned"));
                seen = true;
            } else {
                assert!(partial.is_none());
            }
        },
    );
    assert!(seen);
    Ok(())
}

/// Use the production collection path with a transparent fixture cleaner.
fn read(dir: &Path, req: &LogRequest, runs: &[PreviousRun], budget: usize) -> Vec<LogBlock> {
    collect_in(
        dir,
        req,
        runs,
        None,
        &[],
        budget,
        |_, s| Some(s.into()),
        |_, _| {},
    )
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
    assert_eq!(blocks[0].notes.unlabelled, 1);
    assert_eq!(blocks[0].notes.labelled_from, Some(t + 100));
    assert_eq!(blocks[0].notes.outside_writer, 1);
    let gap = blocks[0].notes.between_launches.as_ref().unwrap();
    assert_eq!((gap.lines, gap.from_ms, gap.to_ms), (1, t + 50, t + 50));
    assert_eq!(blocks[0].state, CoverageState::Cut);
    Ok(())
}

/// A fresh mtime is not an anchor if another launch or writer could have refreshed it.
#[test]
fn restarted_unmeasured_writer_is_not_an_anchor() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let end = MIDNIGHT + WINDOW_MS;
    let mut run = launch(MIDNIGHT, end);
    writer(&mut run, 1, "A");
    let mut req = LogRequest::ending_at(end, &Verdict::Crash { at: end });
    req.terminal = false;
    req.cores.push(core(1, "A"));
    req.cores[0].clock.offset_secs = None;
    fs::write(
        dir.path().join("2024-01-02_A.log"),
        "00:32:00.000\tINFO\t\trestarted\n",
    )?;
    let mut later = launch(end + MINUTE, end + WINDOW_MS);
    writer(&mut later, 1, "A");
    let mut runs = vec![run, later];
    let b = read(dir.path(), &req, &runs, BUDGET);
    assert!(b[0].records.is_empty());
    assert!(b[0].notes.ownership_unproven);
    runs.pop();
    runs[0]
        .run
        .as_mut()
        .unwrap()
        .facts
        .entries
        .push(Fact::LogFile {
            uid: 2,
            file: "A".into(),
            from: end + MINUTE,
            to: None,
        });
    let b = read(dir.path(), &req, &runs, BUDGET);
    assert!(b[0].records.is_empty());
    assert_eq!(b[0].notes.outside_writer, 1);
    Ok(())
}

/// Writers that never ran concurrently can overlap on the calendar of the same file.
#[test]
fn wall_clock_collisions_include_earlier_launches() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let start = MIDNIGHT + 60 * MINUTE;
    let mut old = launch(MIDNIGHT, MIDNIGHT + 15 * MINUTE);
    writer(&mut old, 2, "A_B");
    writer(&mut old, 3, "app");
    let mut current = launch(start, start + WINDOW_MS);
    writer(&mut current, 1, "A_B");
    let runs = [old, current];
    let mut req = LogRequest::ending_at(start + WINDOW_MS, &Verdict::None);
    req.cores = vec![core(1, "A B"), core(2, "A_B"), core(3, "app")];
    for label in ["A_B", "app"] {
        fs::write(
            dir.path().join(format!("2024-01-02_{label}.log")),
            "01:10:00.000\tINFO\t\tuncertain\n01:20:00.000\tINFO\t\tknown\n",
        )?;
    }
    for c in &mut req.cores[1..] {
        c.clock.offset_secs = Some(3600);
    }
    let blocks = read(dir.path(), &req, &runs, BUDGET);
    for b in &blocks[..2] {
        assert_eq!(lines(b), ["01:20:00.000\tINFO\t\tknown"]);
        assert_eq!(b.notes.outside_writer, 1);
        assert_eq!(b.state, CoverageState::Cut);
    }
    req.cores.truncate(1);
    let blocks = read(dir.path(), &req, &runs, BUDGET);
    assert_eq!(
        blocks[0].state,
        CoverageState::NotTaken(Reason::TerminalCollision)
    );
    assert_eq!(blocks[1].state, CoverageState::NotTaken(Reason::Shared));
    Ok(())
}

/// Neither a complete later row nor a parseable torn tail can change pre-click coverage.
#[test]
fn quiet_live_clock_stops_at_click() -> io::Result<()> {
    for (tail, incomplete) in [
        ("00:30:02.000\tINFO\t\tlater\n", 0),
        ("00:30:02.000", 0),
        ("00:29:59.999\tINFO", 1),
        ("unknown", 1),
    ] {
        let b = live_log(
            MIDNIGHT,
            core(1, "A"),
            &format!("00:29:00.000\tINFO\t\tbefore\n{tail}"),
        )?;
        assert_eq!(lines(&b), ["00:29:00.000\tINFO\t\tbefore"]);
        assert_eq!(b.notes.incomplete, incomplete);
        assert_eq!(b.notes.unresolved_near_window, 0);
        assert_eq!(
            b.state,
            if incomplete == 0 {
                CoverageState::Whole
            } else {
                CoverageState::Cut
            }
        );
    }
    Ok(())
}

/// The same wall stamp before the window and after a fallback needs ordering evidence.
#[test]
fn repeated_hour_needs_a_turn_or_receipt() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let end = MIDNIGHT + 75 * MINUTE;
    let mut run = launch(MIDNIGHT, end);
    writer(&mut run, 1, "A");
    let mut req = LogRequest::ending_at(end, &Verdict::None);
    req.terminal = false;
    let mut c = core(1, "A");
    c.offsets.push(OffsetSegment {
        from_utc: MIDNIGHT / 1000,
        offset_secs: 7200,
    });
    c.clock.offset_secs = Some(3600);
    c.clock.observed_at_utc = MIDNIGHT + 60 * MINUTE;
    req.cores.push(c);
    let file = dir.path().join("2024-01-02_A.log");
    fs::write(
        &file,
        "02:05:00.000\tINFO\t\told\n02:55:00.000\tINFO\t\tbefore\n02:05:00.000\tINFO\t\tnew\n",
    )?;
    let b = read(dir.path(), &req, std::slice::from_ref(&run), BUDGET);
    assert_eq!(
        lines(&b[0]),
        ["00:55:00.000\tINFO\t\tbefore", "01:05:00.000\tINFO\t\tnew"]
    );
    assert!(!b[0].notes.clock_ran_back);
    assert!(b[0].notes.clock_shifted);
    fs::write(&file, "02:05:00.000\tINFO\t\tunresolved\n")?;
    let b = read(dir.path(), &req, &[run], BUDGET);
    assert!(b[0].records.is_empty());
    assert_eq!(b[0].notes.unresolved_near_window, 1);
    Ok(())
}

/// An isolated delay or a backlog between on-time observations must not move the disk.
#[test]
fn transient_transport_delay_is_not_a_correction() -> io::Result<()> {
    let t = MIDNIGHT + MINUTE;
    for samples in [
        vec![raw(t, t + 5000, "delayed")],
        vec![
            raw(t - 1000, t - 1000, "first"),
            raw(t, t + 5000, "delayed"),
            raw(t + 1000, t + 6000, "batch"),
            raw(t + 7000, t + 7000, "last"),
        ],
    ] {
        let mut c = core(1, "A");
        c.memory = samples;
        let b = live_log(
            MIDNIGHT,
            c,
            "00:00:20.000\tINFO\t\tdisk\n00:01:00.000\tINFO\t\tdelayed\n",
        )?;
        assert_eq!(b.records[0].at_ms, MIDNIGHT + 20_000);
        assert!(lines(&b).contains(&"00:01:00.000\tINFO\t\tdelayed"));
        assert!(!b.notes.clock_shifted);
    }
    Ok(())
}

/// Numeric coincidences cannot displace the selected core's task or recent context.
#[test]
fn task_priority_requires_the_attached_core() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let end = MIDNIGHT + WINDOW_MS;
    let mut run = launch(MIDNIGHT, end);
    writer(&mut run, 1, "A");
    writer(&mut run, 2, "B");
    let mut req = LogRequest::ending_at(end, &Verdict::None);
    req.attached = Some(Attached { uid: 1, task: 42 });
    req.cores = vec![core(1, "A"), core(2, "B")];
    let task = "00:01:00.000\tINFO\t\t(42)\n00:28:00.000\tINFO\t\trecent\n";
    let named = "00:02:00.000\tINFO\tapp\tcore 1 «CORE_A» (42)\n";
    fs::write(dir.path().join("2024-01-02_A.log"), task)?;
    fs::write(
        dir.path().join("2024-01-02_B.log"),
        "00:29:00.000\tINFO\t\t(42)\n",
    )?;
    fs::write(
        dir.path().join("2024-01-02_app.log"),
        format!("{named}00:29:00.000\tINFO\tapp\t(42)\n00:29:01.000\tINFO\tapp\tcore 10 (42)\n"),
    )?;
    let b = read(dir.path(), &req, &[run], task.len() + named.len());
    assert_eq!(lines(&b[0]), [named.trim_end()]);
    assert_eq!(lines(&b[1]), task.lines().collect::<Vec<_>>());
    assert!(b[2].records.is_empty());
    Ok(())
}

/// Charge shortened sizes before either budget and evict by time across A, B, A.
#[test]
fn long_markers_survive_by_time_after_cleaning() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let end = MIDNIGHT + WINDOW_MS;
    let mut run = launch(MIDNIGHT, end);
    for (i, label) in ["A", "B", "A"].iter().enumerate() {
        let start = MIDNIGHT + i as i64 * 10 * MINUTE;
        run.run.as_mut().unwrap().facts.entries.push(Fact::LogFile {
            uid: 1,
            file: (*label).into(),
            from: start,
            to: Some(start + 9 * MINUTE),
        });
    }
    let mut req = LogRequest::ending_at(end, &Verdict::None);
    req.terminal = false;
    req.cores.push(core(1, "A"));
    req.attached = Some(Attached { uid: 1, task: 42 });
    let row = |minute| {
        format!(
            "00:{minute:02}:00.000\tINFO\t\t(42){}secret\n",
            "x".repeat(8192)
        )
    };
    fs::write(dir.path().join("2024-01-02_A.log"), row(2) + &row(22))?;
    fs::write(dir.path().join("2024-01-02_B.log"), row(12))?;
    for (budget, count) in [(7000, 3), (6000, 2), (2100, 1)] {
        let b = collect_in(
            dir.path(),
            &req,
            std::slice::from_ref(&run),
            None,
            &[],
            budget,
            |_, line| {
                assert!(line.len() > 8192);
                Some(line.replace("secret", "clean"))
            },
            |_, _| {},
        );
        assert_eq!(b[0].notes.shortened, count);
        assert!(b[0].records.iter().all(|r| r.text.ends_with("clean")));
        assert_eq!(b[0].records.last().unwrap().at_ms, MIDNIGHT + 22 * MINUTE);
        assert_eq!(
            b[0].notes.protected.as_ref().map_or(0, |o| o.lines),
            3 - count
        );
        assert!(b[0].bytes() <= budget);
    }
    Ok(())
}

/// Partial disk and stream switches cannot explain away the rest of the window.
#[test]
fn resumed_logging_retains_the_other_intervals() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let t = MIDNIGHT;
    let end = t + WINDOW_MS;
    let mut run = launch(t, end);
    run.run.as_mut().unwrap().disk_changes =
        Some(vec![(t + MINUTE, false), (t + 2 * MINUTE, true)]);
    let mut req = LogRequest::ending_at(end, &Verdict::None);
    let b = read(dir.path(), &req, &[run], BUDGET);
    assert_eq!(b[0].state, CoverageState::NotTaken(Reason::NoRunLog));
    assert_eq!(b[0].notes.disk_on_from, Some(t + 2 * MINUTE));
    let mut old = launch(t, t + MINUTE);
    old.run.as_mut().unwrap().disk_logging = false;
    let mut later = launch(t + 2 * MINUTE, end);
    writer(&mut later, 1, "A");
    let mut c = core(1, "A");
    c.stream_on = false;
    c.memory.push(raw(t + 4 * MINUTE, t + 4 * MINUTE, "memory"));
    req.cores.push(c);
    fs::write(
        dir.path().join("2024-01-02_A.log"),
        "00:03:00.000\tINFO\t\tfile\n",
    )?;
    let id = later.id.clone();
    let b = collect_in(
        dir.path(),
        &req,
        &[old, later],
        Some(&id),
        &[],
        BUDGET,
        |_, s| Some(s.into()),
        |_, _| {},
    );
    assert_eq!(b[0].notes.disk_on_from, Some(t + 2 * MINUTE));
    assert_eq!(b[1].state, CoverageState::Cut);
    assert_eq!(
        lines(&b[1]),
        ["00:03:00.000\tINFO\t\tfile", "00:04:00.000\tINFO\t\tmemory"]
    );
    Ok(())
}

/// A 100-row ring can have lost its join, or contain the entire launch exactly.
#[test]
fn terminal_cursor_proves_eviction() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let end = MIDNIGHT + WINDOW_MS;
    let run = launch(MIDNIGHT, end);
    let req = LogRequest::ending_at(end, &Verdict::None);
    fs::write(
        dir.path().join("2024-01-02_app.log"),
        "00:01:00.000\tINFO\tapp\tdisk\n",
    )?;
    let memory = vec![LogLine::core(MIDNIGHT + 2 * MINUTE, "memory".into()); 100];
    for pushed in [100, 150] {
        let b = source::collect_in(
            dir.path(),
            &req,
            std::slice::from_ref(&run),
            Some(&run.id),
            (&memory, pushed),
            BUDGET,
            |_, s| Some(s.into()),
            |_, _, _| {},
        );
        assert_eq!(b[0].notes.join_unproven, pushed == 150);
        assert_eq!(
            b[0].state,
            if pushed == 150 {
                CoverageState::Cut
            } else {
                CoverageState::Whole
            }
        );
        assert!(b[0].notes.memory_is_tail);
        assert_eq!(b[0].notes.memory_lines, 100);
    }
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
    assert_eq!(b[0].notes.unlabelled, 0);
    assert_eq!(b[0].notes.outside_writer, 1);
    assert!(b[0].notes.labelled_from.is_none());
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
    c.memory = vec![raw(MIDNIGHT, t, "second"), raw(MIDNIGHT + 1, t + 1, "tail")];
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
    let blocks = collect_in(
        dir.path(),
        &req,
        std::slice::from_ref(&run),
        Some(&run.id),
        &[],
        BUDGET,
        |_, s| Some(s.into()),
        |_, _| {},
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
    let blocks = collect_in(
        dir.path(),
        &req,
        &[run],
        None,
        &[],
        BUDGET,
        |_, _| panic!("unsafe record"),
        |_, _| {},
    );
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
    c.memory = vec![raw(MIDNIGHT, MIDNIGHT, "ok"); 205];
    req.cores = vec![c, core(2, "CORE_B")];
    req.cores[1].stream_on = false;
    let mut memory = vec![LogLine::core(MIDNIGHT, "ok".into()); 405];
    memory[401].target = "core.cmd".into();
    memory[402].msg = "input-trace: private".into();
    let load = |live| {
        collect_in(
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
            |_, _| {},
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
    let b = collect_in(
        dir.path(),
        &req,
        &[run],
        None,
        &[],
        BUDGET,
        |_, s| {
            assert_eq!(s.len(), input.len());
            Some(s.replace("token", "safe"))
        },
        |_, _| {},
    );
    let line = &b[0].records[0];
    assert!(line.text.ends_with("safe"));
    assert!(line.text.len() <= 2048 + 22);
    assert!(line.dropped_bytes > 5_000_000);
    assert_eq!(b[0].state, CoverageState::Cut);
    Ok(())
}

/// Keep recent context from the new edge and the last marker even when it predates the noise.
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
        "00:01:00.000\tINFO\t\t(42)\n00:02:00.000\tINFO\t\t(42)\n00:26:00.000\tINFO\t\told\n00:29:00.000\tINFO\t\tnew\n",
    )?;
    let runs = [run];
    let b = read(dir.path(), &req, &runs, 71);
    assert_eq!(
        lines(&b[0]),
        [
            "00:01:00.000\tINFO\t\t(42)",
            "00:02:00.000\tINFO\t\t(42)",
            "00:29:00.000\tINFO\t\tnew"
        ]
    );
    assert_eq!(b[0].bytes(), 71);
    let b = read(dir.path(), &req, &runs, 24);
    assert_eq!(lines(&b[0]), ["00:02:00.000\tINFO\t\t(42)"]);
    assert_eq!(b[0].notes.protected.as_ref().unwrap().lines, 3);
    let b = read(dir.path(), &req, &runs, 0);
    assert_eq!(b[0].bytes(), 0);
    assert_eq!(b[0].notes.protected.as_ref().unwrap().lines, 4);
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
    let blocks = read(dir.path(), &req, std::slice::from_ref(&run), 71);
    assert_eq!(blocks[1].state, CoverageState::Cut);
    assert!(blocks[1].notes.size_only);
    // A real source issue must dominate a concurrent budget cut.
    req.cores[0].stream_on = false;
    let interrupted = read(dir.path(), &req, &[run], 71);
    assert_eq!(interrupted[1].state, CoverageState::Cut);
    assert!(interrupted[1].notes.middle.is_some());
    assert!(!interrupted[1].notes.size_only);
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
fn noisy(
    dir: &Path,
    count: u64,
    mib: usize,
    width: usize,
) -> io::Result<(LogRequest, PreviousRun)> {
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
        let payload = "x".repeat(width - 24);
        let rows = mib * 1024 * 1024 / width;
        for i in 0..rows {
            let minute = if i >= rows * 7 / 8 { "29" } else { "10" };
            let tag = if uid == 1 && i == rows / 2 {
                "(42)"
            } else {
                "idle"
            };
            writeln!(file, "00:{minute}:00.000\tINFO\t\t{tag}{payload}")?;
        }
        file.flush()?;
    }
    Ok((req, run))
}

/// A task buried in the middle must survive even when the file is twenty times the budget.
#[test]
fn noisy_core_retains_task() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let (req, run) = noisy(dir.path(), 1, 60, 1024)?;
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
        b[0].notes.middle.as_ref().unwrap().lines
            + b[0].notes.protected.as_ref().unwrap().lines
            + b[0].records.len(),
        60 * 1024
    );
    assert!(!b[0].notes.read_limit);
    Ok(())
}

/// Measure the bounded path including a real cleaner and a full synthetic vocabulary.
#[test]
#[ignore = "manual 3 and 60 source report timing"]
fn three_logs_timing() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    for (count, mib, width) in [(3, 20, 1024), (3, 20, 100), (60, 6, 100), (3, 20, 8192)] {
        let (req, run) = noisy(dir.path(), count, mib, width)?;
        use crate::problem_report::clean::{Cleaner, KnownValues, Source as Origin};
        let known = KnownValues {
            cores: (1..=60).map(|id| (id, format!("CORE_{id}"))).collect(),
            strategies: (1..=500).map(|id| (1, id, format!("UNIT_{id}"))).collect(),
            ..Default::default()
        };
        let start = std::time::Instant::now();
        let mut cleaner = Cleaner::new(known).unwrap();
        let mut bytes = 0;
        let b = collect_in(
            dir.path(),
            &req,
            &[run],
            None,
            &[],
            BUDGET,
            |_, line| {
                bytes += line.len() + 1;
                let result = cleaner.log(&format!("{line}\n"), Origin::Core);
                (result.dropped == 0).then(|| result.text.trim_end_matches('\n').to_owned())
            },
            |_, _| {},
        );
        println!(
            "{count} logs ({mib} MiB each, {width} bytes per row): {:?}",
            start.elapsed()
        );
        if width == 8192 {
            assert!((BUDGET..=12 * 1024 * 1024).contains(&bytes));
        } else {
            assert!((BUDGET..=2 * BUDGET).contains(&bytes));
        }
        assert!(b.iter().map(LogBlock::bytes).sum::<usize>() <= BUDGET);
        assert!(b.iter().all(|v| !v.records.is_empty()));
    }
    Ok(())
}

/// Build a raw feed event independently of the current UTC correction.
fn raw(time_ms: i64, recv_ms: i64, msg: &str) -> CoreLogLine {
    CoreLogLine {
        time_ms,
        recv_ms,
        msg: msg.into(),
    }
}

/// Unknown wall clocks on opposite sides of midnight must never be treated as UTC.
#[test]
fn unknown_clock_anchors_to_latest_and_uses_receipt_for_memory() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let t = MIDNIGHT;
    let mut run = launch(t, t + WINDOW_MS);
    writer(&mut run, 1, "EAST");
    writer(&mut run, 2, "WEST");
    let mut req = LogRequest::ending_at(t + WINDOW_MS, &Verdict::None);
    req.terminal = false;
    req.cores = vec![core(1, "EAST"), core(2, "WEST")];
    for c in &mut req.cores {
        c.clock.offset_secs = None;
    }
    req.cores[0].memory = vec![
        raw(t + 3 * 3_600_000, t - 1, "stale"),
        raw(t + 3 * 3_600_000 + WINDOW_MS, t + WINDOW_MS, "same"),
        raw(t + 3 * 3_600_000 + WINDOW_MS, t + WINDOW_MS, "tail"),
    ];
    fs::write(
        dir.path().join("2024-01-02_EAST.log"),
        "02:59:59.999\tINFO\t\told\n03:00:00.000\tINFO\t\tfirst\n03:30:00.000\tINFO\t\tsame\n",
    )?;
    fs::write(
        dir.path().join("2024-01-01_WEST.log"),
        "18:59:59.999\tINFO\t\told\n19:00:00.000\tINFO\t\tfirst\n19:30:00.000\tINFO\t\tlast\n",
    )?;
    let mut progress = Vec::new();
    let blocks = collect_in(
        dir.path(),
        &req,
        std::slice::from_ref(&run),
        Some(&run.id),
        &[],
        BUDGET,
        |_, s| Some(s.into()),
        |i, n| progress.push((i, n)),
    );
    assert_eq!(progress, [(1, 4), (2, 4), (3, 4), (4, 4)]);
    assert_eq!(
        lines(&blocks[0]),
        [
            "03:00:00.000\tINFO\t\tfirst",
            "00:30:00.000\tINFO\t\tsame",
            "00:30:00.000\tINFO\t\ttail"
        ]
    );
    assert_eq!(
        lines(&blocks[1]),
        ["19:00:00.000\tINFO\t\tfirst", "19:30:00.000\tINFO\t\tlast"]
    );
    assert_eq!(blocks[0].notes.memory_lines, 1);
    assert_eq!(blocks[0].notes.receipt_rows, 2);
    assert_eq!(blocks[0].notes.last_ms, Some(t + WINDOW_MS));
    assert!(blocks[0].notes.memory_is_tail);
    assert_eq!(blocks[1].notes.receipt_rows, 0);
    for b in blocks {
        assert_eq!(b.notes.offset_secs, None);
        assert!(b.notes.ownership_unproven);
        assert_eq!(b.state, CoverageState::Cut);
    }
    Ok(())
}

/// A new observation must not shift older rows into a different day or discard equal-ms events.
#[test]
fn segment_change_and_equal_time_tail() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let t = MIDNIGHT;
    let mut run = launch(t, t + WINDOW_MS);
    writer(&mut run, 1, "A");
    let mut req = LogRequest::ending_at(t + WINDOW_MS, &Verdict::None);
    req.terminal = false;
    let mut c = core(1, "A");
    c.offsets.push(OffsetSegment {
        from_utc: t / 1000,
        offset_secs: -3600,
    });
    c.clock.observed_at_utc = t + 20 * MINUTE;
    c.memory = vec![
        raw(t - 41 * MINUTE, t + 19 * MINUTE, "before"),
        raw(t + 21 * MINUTE, t + 21 * MINUTE, "after"),
        raw(t + 21 * MINUTE, t + 21 * MINUTE, "more"),
        raw(t + 21 * MINUTE, t + 21 * MINUTE, "after"),
    ];
    req.cores.push(c);
    fs::write(
        dir.path().join("2024-01-01_A.log"),
        "23:19:00.000\tINFO\t\tbefore\n",
    )?;
    fs::write(
        dir.path().join("2024-01-02_A.log"),
        "00:21:00.000\tINFO\t\tafter\n",
    )?;
    let b = collect_in(
        dir.path(),
        &req,
        std::slice::from_ref(&run),
        Some(&run.id),
        &[],
        BUDGET,
        |_, s| Some(s.into()),
        |_, _| {},
    );
    assert_eq!(
        lines(&b[0]),
        [
            "00:19:00.000\tINFO\t\tbefore",
            "00:21:00.000\tINFO\t\tafter",
            "00:21:00.000\tINFO\t\tmore",
            "00:21:00.000\tINFO\t\tafter"
        ]
    );
    assert_eq!(b[0].notes.memory_lines, 2);
    Ok(())
}

/// Use both writer names from the crashed launch, never the current request's spelling.
#[test]
fn renamed_writer_and_inactive_collisions() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let t = MIDNIGHT;
    let mut run = launch(t, t + WINDOW_MS);
    let r = run.run.as_mut().unwrap();
    r.facts.entries = vec![
        Fact::LogFile {
            uid: 1,
            file: "OLD".into(),
            from: t,
            to: Some(t + 14 * MINUTE),
        },
        Fact::LogFile {
            uid: 1,
            file: "NEW".into(),
            from: t + 15 * MINUTE,
            to: None,
        },
    ];
    run.crash = Some(CrashRecord {
        native: Some(Incident {
            at: t + WINDOW_MS,
            ..Default::default()
        }),
        ..Default::default()
    });
    let mut req = LogRequest::ending_at(t + WINDOW_MS, &Verdict::Crash { at: t + WINDOW_MS });
    req.cores = vec![core(1, "AFTER"), core(2, "NEW"), core(3, "App")];
    fs::write(
        dir.path().join("2024-01-02_app.log"),
        "00:02:00.000\tINFO\tx\tok\n00:03:00.000\tINFO\tcore.cmd\tsecret\n",
    )?;
    fs::write(
        dir.path().join("2024-01-02_OLD.log"),
        "00:14:30.000\tINFO\t\tlate\n00:16:00.000\tINFO\t\twrong\n",
    )?;
    fs::write(
        dir.path().join("2024-01-02_NEW.log"),
        "00:15:00.000\tINFO\t\tnew\n",
    )?;
    let b = read(dir.path(), &req, std::slice::from_ref(&run), BUDGET);
    assert_eq!(
        lines(&b[1]),
        ["00:14:30.000\tINFO\t\tlate", "00:15:00.000\tINFO\t\tnew"]
    );
    assert_eq!(b[1].notes.outside_writer, 1);
    let b = collect_in(
        dir.path(),
        &req,
        std::slice::from_ref(&run),
        Some(&run.id),
        &[],
        BUDGET,
        |_, s| Some(s.into()),
        |_, _| {},
    );
    assert_eq!(b[0].notes.commands, 1);
    assert_eq!(b[0].state, CoverageState::Whole);
    assert_eq!(b[1].records.len(), 2);
    Ok(())
}

/// A setting change cannot hide an older disk interval or produce a false whole window.
#[test]
fn disk_transitions_fill_early_rows_from_memory() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let t = MIDNIGHT;
    let mut run = launch(t, t + WINDOW_MS);
    let mut req = LogRequest::ending_at(t + WINDOW_MS, &Verdict::None);
    req.terminal = false;
    writer(&mut run, 1, "A");
    let mut c = core(1, "A");
    c.memory = vec![
        raw(t, t, "early"),
        raw(t + 26 * MINUTE, t + 26 * MINUTE, "file"),
    ];
    req.cores.push(c);
    fs::write(
        dir.path().join("2024-01-02_A.log"),
        "00:26:00.000\tINFO\t\tfile\n",
    )?;
    for off in [false, true] {
        let r = run.run.as_mut().unwrap();
        r.disk_changes = Some(vec![(t + 25 * MINUTE, true)]);
        r.disk_logging = !off;
        if off {
            r.disk_changes
                .as_mut()
                .unwrap()
                .push((t + 29 * MINUTE, false));
        }
        let b = collect_in(
            dir.path(),
            &req,
            std::slice::from_ref(&run),
            Some(&run.id),
            &[],
            BUDGET,
            |_, s| Some(s.into()),
            |_, _| {},
        );
        assert_eq!(
            lines(&b[0]),
            ["00:00:00.000\tINFO\t\tearly", "00:26:00.000\tINFO\t\tfile"]
        );
        assert_eq!(b[0].notes.memory_lines, 1);
        assert!(!b[0].notes.memory_is_tail);
        assert_eq!(b[0].notes.disk_on_from, Some(t + 25 * MINUTE));
        assert_eq!(
            b[0].notes.disk_off_from,
            Some(if off { t + 29 * MINUTE } else { t })
        );
        assert_eq!(b[0].state, CoverageState::Cut);
    }
    Ok(())
}

/// Yesterday needs no file when this launch began today. A live idle stream is not a failure.
#[test]
fn no_run_yesterday_and_live_writer_without_lines() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut run = launch(MIDNIGHT, MIDNIGHT + MINUTE);
    writer(&mut run, 1, "A");
    let mut req = LogRequest::ending_at(MIDNIGHT + MINUTE, &Verdict::None);
    req.cores.push(core(1, "A"));
    fs::write(
        dir.path().join("2024-01-02_app.log"),
        "00:00:01.000\tINFO\tx\tstart\n",
    )?;
    let blocks = collect_in(
        dir.path(),
        &req,
        std::slice::from_ref(&run),
        Some(&run.id),
        &[],
        BUDGET,
        |_, s| Some(s.into()),
        |_, _| {},
    );
    assert_eq!(blocks[0].state, CoverageState::Whole);
    assert!(blocks[0].notes.skipped_days.is_empty());
    assert_eq!(blocks[1].state, CoverageState::NoLines);
    Ok(())
}

/// A lost closed writer taints the inclusive prefix only. Even the boundary is refused.
#[test]
fn older_writer_loss_does_not_hide_the_proven_suffix() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let t = MIDNIGHT;
    let mut run = launch(t, t + WINDOW_MS);
    writer(&mut run, 1, "A");
    let facts = &mut run.run.as_mut().unwrap().facts;
    facts.omitted = true;
    facts.writers = Some(runs::WriterHistory::LostThrough(t + MINUTE));
    fs::write(
        dir.path().join("2024-01-02_A.log"),
        "00:01:00.000\tINFO\t\tunsafe\n00:01:00.001\tINFO\t\tsafe\n",
    )?;
    let mut req = LogRequest::ending_at(t + WINDOW_MS, &Verdict::None);
    req.terminal = false;
    req.cores.push(core(1, "A"));
    let b = read(dir.path(), &req, std::slice::from_ref(&run), BUDGET);
    assert_eq!(lines(&b[0]), ["00:01:00.001\tINFO\t\tsafe"]);
    assert_eq!(b[0].state, CoverageState::Cut);
    req.window_ms -= MINUTE + 1;
    let b = read(dir.path(), &req, &[run], BUDGET);
    assert_eq!(b[0].state, CoverageState::Whole);
    Ok(())
}

/// A one-hour rollback in a large file and stray old rows at block boundaries cannot
/// hide the first in-window event from the backward scan.
#[test]
fn large_rollback_and_late_old_rows() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let t = MIDNIGHT + 60 * MINUTE;
    let mut run = launch(t, t + WINDOW_MS);
    writer(&mut run, 1, "A");
    let mut req = LogRequest::ending_at(t + WINDOW_MS, &Verdict::None);
    req.terminal = false;
    let mut c = core(1, "A");
    c.offsets.push(OffsetSegment {
        from_utc: t / 1000,
        offset_secs: 3600,
    });
    c.clock.observed_at_utc = t + 20 * MINUTE;
    req.cores.push(c);
    let mut log = String::from("02:01:00.000\tINFO\t\tfirst\n");
    let old = "00:02:00.000\tINFO\t\told\n";
    let header = "01:25:00.000\tINFO\t\t";
    let payload = "x".repeat(65536 - 2 * old.len() - header.len() - 1);
    for _ in 0..18 {
        log.push_str(old);
        log.push_str(old);
        log.push_str(header);
        log.push_str(&payload);
        log.push('\n');
    }
    fs::write(dir.path().join("2024-01-02_A.log"), log)?;
    let b = read(dir.path(), &req, &[run], BUDGET);
    assert_eq!(b[0].records.len(), 19);
    assert_eq!(b[0].records[0].text, "01:01:00.000\tINFO\t\tfirst");
    assert!(b[0].notes.clock_ran_back);
    assert_eq!(b[0].state, CoverageState::Cut);
    Ok(())
}

/// A second rename back to the original file must not place its tail before the other file.
#[test]
fn returning_to_a_label_restores_writer_order() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let t = MIDNIGHT;
    let mut run = launch(t, t + WINDOW_MS);
    for (i, label) in ["A", "B", "A"].iter().enumerate() {
        let start = t + i as i64 * 10 * MINUTE;
        run.run.as_mut().unwrap().facts.entries.push(Fact::LogFile {
            uid: 1,
            file: (*label).into(),
            from: start,
            to: Some(start + 9 * MINUTE),
        });
    }
    fs::write(
        dir.path().join("2024-01-02_A.log"),
        "00:02:00.000\tINFO\t\tfirst\n00:22:00.000\tINFO\t\tlast\n",
    )?;
    fs::write(
        dir.path().join("2024-01-02_B.log"),
        "00:12:00.000\tINFO\t\tmiddle\n",
    )?;
    let mut req = LogRequest::ending_at(t + WINDOW_MS, &Verdict::None);
    req.terminal = false;
    req.cores.push(core(1, "A"));
    let b = read(dir.path(), &req, std::slice::from_ref(&run), BUDGET);
    assert_eq!(
        lines(&b[0]),
        [
            "00:02:00.000\tINFO\t\tfirst",
            "00:12:00.000\tINFO\t\tmiddle",
            "00:22:00.000\tINFO\t\tlast"
        ]
    );
    assert_eq!(b[0].state, CoverageState::Whole);
    fs::write(
        dir.path().join("2024-01-02_A.log"),
        "00:02:00.000\tINFO\t\tfirst\n00:29:00.000\tINFO\t\tlast\n",
    )?;
    req.cores[0].clock.offset_secs = None;
    let b = read(dir.path(), &req, &[run], BUDGET);
    assert_eq!(
        lines(&b[0]),
        [
            "00:02:00.000\tINFO\t\tfirst",
            "00:12:00.000\tINFO\t\tmiddle",
            "00:29:00.000\tINFO\t\tlast"
        ]
    );
    assert!(b[0].notes.ownership_unproven);
    Ok(())
}

/// Thread scheduling can invert milliseconds. Even filtered stamps must reveal a real rollback.
#[test]
fn clock_step_uses_every_parsed_stamp() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("2024-01-02_app.log");
    let end = MIDNIGHT + WINDOW_MS;
    let req = LogRequest::ending_at(end, &Verdict::None);
    let runs = [launch(MIDNIGHT, end)];
    for (stamps, stepped) in [
        (&["00:20:00.005", "00:20:00.000"][..], false),
        (&["00:20:04.000", "00:20:02.000", "00:20:00.000"], true),
        (&["01:19:00.000", "00:20:00.000"], true),
    ] {
        fs::write(
            &path,
            stamps
                .iter()
                .map(|s| format!("{s}\tINFO\tapp\tline\n"))
                .collect::<String>(),
        )?;
        let b = read(dir.path(), &req, &runs, BUDGET);
        assert_eq!(b[0].notes.clock_ran_back, stepped);
        assert_eq!(
            b[0].state,
            if stepped {
                CoverageState::Cut
            } else {
                CoverageState::Whole
            }
        );
    }
    Ok(())
}

/// Both copies use the same estimated clock and host mask, including a ring-only tail.
#[test]
fn fast_live_clock_joins_masked_ring_before_cleaning() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let end = MIDNIGHT + WINDOW_MS;
    let mut run = launch(MIDNIGHT, end);
    writer(&mut run, 1, "CORE_A");
    let mut req = LogRequest::ending_at(end, &Verdict::None);
    req.terminal = false;
    let mut c = core(1, "CORE_A");
    c.clock.offset_secs = Some(10_800);
    applog::redact::remember_endpoints(["collector-fixture.example:3000"]);
    c.memory = vec![
        raw(
            end + 10_839_000,
            end - 1000,
            "joined collector-fixture.example:3000",
        ),
        raw(end + 10_840_000, end, "tail collector-fixture.example:3000"),
    ];
    req.cores.push(c);
    fs::write(
        dir.path().join("2024-01-02_CORE_A.log"),
        "03:30:38.000\tINFO\t\tdisk\n03:30:39.000\tINFO\t\tjoined <addr>\n03:30:41.000\tINFO\t\tunknown\n",
    )?;
    let b = collect_in(
        dir.path(),
        &req,
        std::slice::from_ref(&run),
        Some(&run.id),
        &[],
        BUDGET,
        |_, line| {
            assert!(!line.contains("collector-fixture"));
            Some(line.into())
        },
        |_, _| {},
    );
    assert_eq!(
        lines(&b[0]),
        [
            "00:29:58.000\tINFO\t\tdisk",
            "00:29:59.000\tINFO\t\tjoined <addr>",
            "00:30:00.000\tINFO\t\ttail <addr>",
        ]
    );
    assert_eq!(b[0].notes.memory_lines, 1);
    assert_eq!(b[0].notes.offset_secs, Some(10_800));
    assert_eq!(b[0].notes.unresolved_near_window, 0);
    assert_eq!(b[0].state, CoverageState::Whole);
    Ok(())
}

/// A fast tail can cross midnight but cannot cross the next possible owner.
#[test]
fn fast_crashed_clock_respects_later_owners() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let end = MIDNIGHT - 20_000;
    let mut run = launch(end - WINDOW_MS, end);
    writer(&mut run, 1, "CORE_A");
    run.crash = Some(CrashRecord {
        native: Some(Incident {
            at: end,
            ..Default::default()
        }),
        ..Default::default()
    });
    let mut req = LogRequest::ending_at(end, &Verdict::Crash { at: end });
    req.terminal = false;
    req.cores.push(core(1, "CORE_A"));
    fs::write(
        dir.path().join("2024-01-01_CORE_A.log"),
        "23:59:30.000\tINFO\t\tbefore\n",
    )?;
    fs::write(
        dir.path().join("2024-01-02_CORE_A.log"),
        "00:00:20.000\tINFO\t\tlast\n00:00:40.000\tINFO\t\tnext\n00:07:10.001\tINFO\t\tuncertain\n",
    )?;
    let mut runs = vec![run];
    let b = read(dir.path(), &req, &runs, BUDGET);
    assert_eq!(
        lines(&b[0]),
        [
            "23:59:30.000\tINFO\t\tbefore",
            "00:00:20.000\tINFO\t\tlast",
            "00:00:40.000\tINFO\t\tnext"
        ]
    );
    assert_eq!(b[0].notes.unresolved_near_window, 0);
    assert_eq!(b[0].state, CoverageState::Whole);
    let mut later = launch(end + MINUTE, end + WINDOW_MS);
    writer(&mut later, 1, "CORE_A");
    let check = |req: &LogRequest, runs: &[PreviousRun]| {
        let b = read(dir.path(), req, runs, BUDGET);
        assert_eq!(
            lines(&b[0]),
            ["23:59:30.000\tINFO\t\tbefore", "00:00:20.000\tINFO\t\tlast"]
        );
        assert_eq!(b[0].notes.outside_writer, 0);
        assert_eq!(b[0].notes.unresolved_near_window, 1);
        assert_eq!(b[0].state, CoverageState::Cut);
    };
    runs.push(later);
    check(&req, &runs);
    runs.pop();
    runs[0]
        .run
        .as_mut()
        .unwrap()
        .facts
        .entries
        .push(Fact::LogFile {
            uid: 2,
            file: "CORE_A".into(),
            from: end + MINUTE,
            to: None,
        });
    let b = read(dir.path(), &req, &runs, BUDGET);
    assert!(b[0].records.is_empty());
    assert_eq!(b[0].notes.unresolved_near_window, 2);
    assert_eq!(b[0].state, CoverageState::Cut);
    assert_eq!(b[0].notes.outside_writer, 1);
    req.peers.push((
        2,
        vec![OffsetSegment {
            from_utc: end / 1000,
            offset_secs: 0,
        }],
    ));
    check(&req, &runs);
    Ok(())
}

/// Collect a single core with an active writer and a real dated disk file.
fn live_log(start: i64, c: CoreSource, log: &str) -> io::Result<LogBlock> {
    let dir = tempfile::tempdir()?;
    let end = MIDNIGHT + WINDOW_MS;
    let mut run = launch(start, end);
    writer(&mut run, c.uid, &c.label);
    let mut req = LogRequest::ending_at(end, &Verdict::None);
    req.terminal = false;
    fs::write(dir.path().join(format!("2024-01-02_{}.log", c.label)), log)?;
    req.cores.push(c);
    Ok(collect_in(
        dir.path(),
        &req,
        std::slice::from_ref(&run),
        Some(&run.id),
        &[],
        BUDGET,
        |_, s| Some(s.into()),
        |_, _| {},
    )
    .remove(0))
}

/// A full copy needs a disk anchor before the first recovered occurrence. A partial
/// copy reaches the beginning of the launch even when it has no disk match.
#[test]
fn recovered_lines_need_a_contiguous_prefix() -> io::Result<()> {
    let prefix = "00:01:00.000\tINFO\t\tdisk\n";
    let first = "00:02:00.000\tINFO\t\tfirst\n";
    let last = "00:02:00.199\tINFO\t\tlast\n";
    for (count, overlap, expected, recovered) in [
        (199, String::new(), CoverageState::Whole, 199),
        (200, String::new(), CoverageState::Cut, 200),
        (200, first.to_string(), CoverageState::Whole, 199),
        (200, format!("{first}{last}"), CoverageState::Whole, 198),
        (200, last.to_string(), CoverageState::Cut, 199),
    ] {
        let mut c = core(1, "A");
        c.memory = (0..count)
            .map(|i| {
                let t = MIDNIGHT + 2 * MINUTE + i;
                raw(
                    t,
                    t,
                    match i {
                        0 => "first",
                        199 => "last",
                        _ => "middle",
                    },
                )
            })
            .collect();
        let b = live_log(MIDNIGHT, c, &format!("{prefix}{overlap}"))?;
        assert_eq!(b.notes.memory_lines, recovered);
        assert_eq!(b.records.len(), count as usize + 1);
        assert_eq!(b.state, expected, "{overlap:?}");
        assert_eq!(b.notes.join_unproven, expected == CoverageState::Cut);
    }
    Ok(())
}

/// Only a missing in-window receipt proves loss, even when disk has a later record.
#[test]
fn post_click_disk_rows_are_not_missing_receipts() -> io::Result<()> {
    let end = MIDNIGHT + WINDOW_MS;
    for missing in [false, true] {
        let mut c = core(1, "A");
        c.memory.push(raw(end, end, "joined"));
        if missing {
            c.memory.push(raw(end + 600_000, end, "unresolved"));
        }
        let b = live_log(
            MIDNIGHT,
            c,
            "00:30:00.000\tINFO\t\tjoined\n00:30:00.001\tINFO\t\tlater\n",
        )?;
        assert_eq!(lines(&b), ["00:30:00.000\tINFO\t\tjoined"]);
        assert_eq!(b.notes.unresolved_near_window, usize::from(missing));
        assert_eq!(
            b.state,
            if missing {
                CoverageState::Cut
            } else {
                CoverageState::Whole
            }
        );
    }
    Ok(())
}

/// Only a restart within the fast-clock allowance creates uncertain rows.
#[test]
fn restart_after_crash_bounds_the_tail() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let end = MIDNIGHT + WINDOW_MS;
    let mut req = LogRequest::ending_at(end, &Verdict::Crash { at: end });
    req.terminal = false;
    req.cores.push(core(1, "A"));
    for (delay, next) in [(20_000, "00:30:20"), (10 * MINUTE, "00:40:00")] {
        let mut run = launch(MIDNIGHT, end);
        writer(&mut run, 1, "A");
        run.crash = Some(CrashRecord {
            native: Some(Incident {
                at: end,
                ..Default::default()
            }),
            ..Default::default()
        });
        let mut later = launch(end + delay, end + WINDOW_MS);
        writer(&mut later, 1, "A");
        fs::write(
            dir.path().join("2024-01-02_A.log"),
            format!("00:30:00.000\tINFO\t\tlast\n{next}.000\tINFO\t\trestart\n"),
        )?;
        let b = read(dir.path(), &req, &[run, later], BUDGET);
        assert_eq!(lines(&b[0]), ["00:30:00.000\tINFO\t\tlast"]);
        let uncertain = delay == 20_000;
        assert_eq!(b[0].notes.unresolved_near_window, usize::from(uncertain));
        assert_eq!(
            b[0].state,
            if uncertain {
                CoverageState::Cut
            } else {
                CoverageState::Whole
            },
            "{:?}",
            b[0].notes
        );
    }
    Ok(())
}

/// A backward scan can include a clock step hours before this report.
#[test]
fn old_step_is_outside_the_window() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let end = MIDNIGHT + 180 * MINUTE;
    let req = LogRequest::ending_at(end, &Verdict::None);
    fs::write(
        dir.path().join("2024-01-02_app.log"),
        "01:00:00.000\tINFO\tapp\told\n00:59:00.000\tINFO\tapp\tolder\n02:55:00.000\tINFO\tapp\tcurrent\n",
    )?;
    let b = read(dir.path(), &req, &[launch(MIDNIGHT, end)], BUDGET);
    assert_eq!(b[0].state, CoverageState::Whole);
    Ok(())
}

/// The autumn hour changes the writer's calendar without stepping UTC backwards.
#[test]
fn explained_zone_change_is_not_a_rollback() -> io::Result<()> {
    let mut c = core(1, "A");
    c.offsets.push(OffsetSegment {
        from_utc: MIDNIGHT / 1000,
        offset_secs: 3600,
    });
    c.clock.observed_at_utc = MIDNIGHT + 20 * MINUTE;
    let b = live_log(
        MIDNIGHT,
        c,
        "01:19:00.000\tINFO\t\tfirst\n00:21:00.000\tINFO\t\tlast\n",
    )?;
    assert_eq!(
        lines(&b),
        ["00:19:00.000\tINFO\t\tfirst", "00:21:00.000\tINFO\t\tlast"]
    );
    assert_eq!(b.state, CoverageState::Whole);
    Ok(())
}

/// Diluting a correction with older ring samples prints recent events too early.
#[test]
fn live_clock_correction_keeps_each_shift() -> io::Result<()> {
    let mut c = core(1, "A");
    let first = MIDNIGHT + MINUTE;
    let last = MIDNIGHT + 25 * MINUTE;
    c.memory = vec![
        raw(first + 40_000, first, "first"),
        raw(first + 41_000, first + 1000, "confirmed"),
        raw(last, last, "last"),
        raw(last + 1000, last + 2500, "tail"),
        raw(last + 70_000, last + MINUTE, "later"),
        raw(last + 71_000, last + MINUTE + 1000, "later confirmed"),
    ];
    let b = live_log(
        MIDNIGHT,
        c,
        "00:01:40.000\tINFO\t\tfirst\n00:25:00.000\tINFO\t\tlast\n00:25:01.000\tINFO\t\ttail\n",
    )?;
    assert_eq!(
        lines(&b),
        [
            "00:01:00.000\tINFO\t\tfirst",
            "00:01:01.000\tINFO\t\tconfirmed",
            "00:25:00.000\tINFO\t\tlast",
            "00:25:01.000\tINFO\t\ttail",
            "00:26:00.000\tINFO\t\tlater",
            "00:26:01.000\tINFO\t\tlater confirmed"
        ]
    );
    assert_eq!(b.state, CoverageState::Whole);
    assert!(b.notes.clock_shifted);
    assert_eq!(b.notes.offset_secs, Some(0));
    Ok(())
}

/// A fast clock needs a full correction interval on both clocks before changing the last shift.
#[test]
fn trailing_drop_requires_sustained_receipts_and_stamps() -> io::Result<()> {
    let first = MIDNIGHT + MINUTE;
    let last = MIDNIGHT + 25 * MINUTE;
    for (stamp_span, receipt_span, accepted) in [
        (1000, 2500, false),
        (40_000, 41_000, false),
        (41_000, 41_000, true),
    ] {
        let mut c = core(1, "A");
        c.memory = vec![
            raw(first + 40_000, first, "first"),
            raw(first + 41_000, first + 1000, "confirmed"),
            raw(last, last, "last"),
            raw(last + stamp_span, last + receipt_span, "tail"),
        ];
        let disk = format!(
            "00:01:40.000\tINFO\t\tfirst\n00:25:00.000\tINFO\t\tlast\n00:25:{:02}.000\tINFO\t\ttail\n",
            stamp_span / 1000
        );
        let b = live_log(MIDNIGHT, c, &disk)?;
        assert_eq!(b.records.len(), 4);
        assert_eq!(b.records[0].at_ms, first);
        assert_eq!(b.records[1].at_ms, first + 1000);
        let at = if accepted { last } else { last - 40_000 };
        assert_eq!(b.records[2].at_ms, at);
        assert_eq!(b.records[3].at_ms, at + stamp_span);
        assert_eq!(b.notes.clock_shifted, accepted);
        assert_eq!(b.notes.unresolved_near_window, if accepted { 0 } else { 2 });
        assert_eq!(
            b.state,
            if accepted {
                CoverageState::Whole
            } else {
                CoverageState::Cut
            }
        );
    }
    Ok(())
}

/// The unaligned history before launch cannot claim the slow writer's first seconds.
#[test]
fn slow_live_writer_at_launch() -> io::Result<()> {
    let start = MIDNIGHT + 10 * MINUTE;
    let mut c = core(1, "A");
    c.memory.push(raw(start + 20_000, start + MINUTE, "joined"));
    c.memory
        .push(raw(start + 21_000, start + MINUTE + 1000, "confirmed"));
    let b = live_log(
        start,
        c,
        "00:09:20.000\tINFO\t\tfirst\n00:10:20.000\tINFO\t\tjoined\n",
    )?;
    assert_eq!(
        lines(&b),
        [
            "00:10:00.000\tINFO\t\tfirst",
            "00:11:00.000\tINFO\t\tjoined",
            "00:11:01.000\tINFO\t\tconfirmed"
        ]
    );
    assert!(!b.notes.clock_shifted);
    assert_eq!(b.state, CoverageState::Whole);
    Ok(())
}

/// A change in placement must preserve both exported times and the explanation of any loss.
#[test]
fn ordinary_days() -> io::Result<()> {
    use CoverageState::{Cut, NotTaken, Whole};
    use Day::*;
    /// Common changes in ownership and clock evidence across the report window.
    #[derive(Debug, Clone, Copy)]
    enum Day {
        Busy,
        Quiet,
        RestartedUnknown,
        Renamed,
        Readded,
        CoreRestart,
        TwoLaunches,
        OldBuild,
        FastPair,
        FastSingle,
        FastCrash,
        Turn,
        NoTurn,
    }

    // Scenario, displayed time and message, state, (receipts, outside, unresolved, gap, unproven).
    for (scenario, expected, state, notes) in [
        (Busy, "02:19 old,00:30 joined", Cut, (1, 0, 0, 0, true)),
        (Quiet, "02:19 old,00:20 joined", Cut, (1, 0, 0, 0, true)),
        (
            RestartedUnknown,
            "",
            NotTaken(Reason::UnknownWriter),
            (0, 0, 0, 0, true),
        ),
        (
            Renamed,
            "00:05 first,00:20 last",
            Whole,
            (0, 0, 0, 0, false),
        ),
        (Readded, "00:20 last", Cut, (0, 1, 0, 0, false)),
        (
            CoreRestart,
            "00:05 first,00:20 last",
            Whole,
            (0, 0, 0, 0, false),
        ),
        (
            TwoLaunches,
            "00:05 first,00:20 last",
            Cut,
            (0, 0, 0, 1, false),
        ),
        (OldBuild, "00:20 last", Cut, (0, 1, 0, 0, false)),
        (
            FastPair,
            "00:29 joined,00:30 last",
            Whole,
            (0, 0, 0, 0, false),
        ),
        (FastSingle, "00:29 joined", Cut, (0, 0, 1, 0, false)),
        (
            FastCrash,
            "00:29 joined,00:30 last",
            Whole,
            (0, 0, 0, 0, false),
        ),
        (Turn, "00:55 first,01:05 last", Whole, (0, 0, 0, 0, false)),
        (NoTurn, "", Cut, (0, 0, 1, 0, false)),
    ] {
        let dir = tempfile::tempdir()?;
        let t = MIDNIGHT;
        let end = t + if matches!(scenario, Turn | NoTurn) {
            75 * MINUTE
        } else {
            WINDOW_MS
        };
        let mut req = LogRequest::ending_at(end, &Verdict::None);
        req.terminal = matches!(scenario, TwoLaunches);
        let mut c = core(1, "CORE_A");
        let mut run = launch(t, end);
        let mut runs = Vec::new();
        let mut live = true;
        let split = t + 15 * MINUTE;
        let log = match scenario {
            Busy | Quiet => {
                c.clock.offset_secs = None;
                let at = if matches!(scenario, Quiet) {
                    t + 20 * MINUTE
                } else {
                    end
                };
                c.memory.push(raw(at + 120 * MINUTE, at, "joined"));
                if matches!(scenario, Quiet) {
                    "02:19:00.000\tINFO\t\told\n02:20:00.000\tINFO\t\tjoined\n"
                } else {
                    "02:19:00.000\tINFO\t\told\n02:30:00.000\tINFO\t\tjoined\n"
                }
            }
            RestartedUnknown => {
                live = false;
                c.clock.offset_secs = None;
                let mut later = launch(end + MINUTE, end + WINDOW_MS);
                writer(&mut later, 1, "CORE_A");
                runs.push(later);
                "00:32:00.000\tINFO\t\trestart\n"
            }
            Renamed | Readded | CoreRestart => {
                let first = if matches!(scenario, Renamed) {
                    "CORE_B"
                } else {
                    "CORE_A"
                };
                let old = if matches!(scenario, Readded) { 2 } else { 1 };
                run.run.as_mut().unwrap().facts.entries = vec![
                    Fact::LogFile {
                        uid: old,
                        file: first.into(),
                        from: t,
                        to: Some(split - 1),
                    },
                    Fact::LogFile {
                        uid: 1,
                        file: "CORE_A".into(),
                        from: split,
                        to: None,
                    },
                ];
                match scenario {
                    Renamed => {
                        fs::write(
                            dir.path().join("2024-01-02_CORE_B.log"),
                            "00:05:00.000\tINFO\t\tfirst\n",
                        )?;
                        "00:20:00.000\tINFO\t\tlast\n"
                    }
                    Readded => {
                        live = false;
                        c.clock.offset_secs = Some(7200);
                        req.peers.push((
                            2,
                            vec![OffsetSegment {
                                from_utc: t / 1000,
                                offset_secs: 7200,
                            }],
                        ));
                        "02:05:00.000\tINFO\t\tfirst\n02:20:00.000\tINFO\t\tlast\n"
                    }
                    _ => "00:05:00.000\tINFO\t\tfirst\n00:20:00.000\tINFO\t\tlast\n",
                }
            }
            TwoLaunches => {
                runs.push(launch(t, split - MINUTE));
                run = launch(split, end);
                "00:05:00.000\tINFO\tapp\tfirst\n00:14:30.000\tINFO\tapp\tgap\n00:20:00.000\tINFO\tapp\tlast\n"
            }
            OldBuild => {
                run = launch(split, end);
                "00:05:00.000\tINFO\t\tfirst\n00:20:00.000\tINFO\t\tlast\n"
            }
            FastPair | FastSingle | FastCrash => {
                live = !matches!(scenario, FastCrash);
                if matches!(scenario, FastPair) {
                    c.memory.push(raw(end - 20_000, end - MINUTE, "joined"));
                }
                if live {
                    c.memory.push(raw(end + 40_000, end, "last"));
                }
                "00:29:40.000\tINFO\t\tjoined\n00:30:40.000\tINFO\t\tlast\n"
            }
            Turn | NoTurn => {
                c.offsets.push(OffsetSegment {
                    from_utc: t / 1000,
                    offset_secs: 7200,
                });
                c.clock.offset_secs = Some(3600);
                c.clock.observed_at_utc = t + 60 * MINUTE;
                if matches!(scenario, Turn) {
                    "02:55:00.000\tINFO\t\tfirst\n02:05:00.000\tINFO\t\tlast\n"
                } else {
                    "02:05:00.000\tINFO\t\tlast\n"
                }
            }
        };
        if !live {
            run.crash = Some(CrashRecord {
                native: Some(Incident {
                    at: end,
                    ..Default::default()
                }),
                ..Default::default()
            });
        }
        let label = if req.terminal { "app" } else { "CORE_A" };
        fs::write(dir.path().join(format!("2024-01-02_{label}.log")), log)?;
        if !req.terminal {
            if run.run.as_ref().unwrap().facts.entries.is_empty() {
                writer(&mut run, 1, label);
            }
            req.cores.push(c);
        }
        let id = run.id.clone();
        runs.push(run);
        let b = collect_in(
            dir.path(),
            &req,
            &runs,
            live.then_some(id.as_str()),
            &[],
            BUDGET,
            |_, s| Some(s.into()),
            |_, _| {},
        )
        .remove(0);
        let result = lines(&b)
            .iter()
            .map(|s| format!("{} {}", &s[..5], s.rsplit('\t').next().unwrap()))
            .collect::<Vec<_>>()
            .join(",");
        let n = &b.notes;
        assert_eq!(result, expected, "{scenario:?} {n:?}");
        assert_eq!(b.state, state, "{scenario:?} {n:?}");
        assert_eq!(
            (
                n.receipt_rows,
                n.outside_writer,
                n.unresolved_near_window,
                n.between_launches.as_ref().map_or(0, |gap| gap.lines),
                n.ownership_unproven
            ),
            notes,
            "{scenario:?}"
        );
        assert!(!n.clock_ran_back, "{scenario:?}");
        match scenario {
            Quiet => assert_eq!(n.last_ms, Some(t + 20 * MINUTE)),
            TwoLaunches => {
                let gap = n.between_launches.as_ref().unwrap();
                assert_eq!((gap.from_ms, gap.to_ms), (split - 30_000, split - 30_000));
            }
            FastPair => assert_eq!(b.records[0].at_ms, end - MINUTE),
            FastCrash => {
                assert_eq!(n.last_ms, Some(end + 40_000));
                assert_eq!(n.ahead_ms, Some(40_000));
            }
            _ => {}
        }
    }
    Ok(())
}

/// A lost checkpoint cannot establish either silence or exclusive ownership after a restart.
#[test]
fn short_off_stream_and_offline_restart() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let end = MIDNIGHT + WINDOW_MS;
    let mut req = LogRequest::ending_at(end, &Verdict::None);
    req.terminal = false;
    req.cores.push(core(1, "CORE_A"));
    req.cores[0].stream_on = false;
    let mut run = launch(end - MINUTE, end);
    for live in [true, false] {
        let b = collect_in(
            dir.path(),
            &req,
            std::slice::from_ref(&run),
            live.then_some(run.id.as_str()),
            &[],
            BUDGET,
            |_, s| Some(s.into()),
            |_, _| {},
        );
        assert_eq!(b[0].state, CoverageState::StreamOff);
        assert!(b[0].notes.skipped_days.is_empty());
    }
    run.run.as_mut().unwrap().facts.omitted = true;
    assert_eq!(
        read(dir.path(), &req, std::slice::from_ref(&run), BUDGET)[0].state,
        CoverageState::NotTaken(Reason::UnknownWriter)
    );
    run.run.as_mut().unwrap().facts.omitted = false;
    writer(&mut run, 1, "CORE_A");
    req.cores[0].stream_on = true;
    req.cores[0].clock.offset_secs = None;
    fs::write(
        dir.path().join("2024-01-02_CORE_A.log"),
        "02:29:30.000\tINFO\t\tlast\n",
    )?;
    let mut later = launch(end + MINUTE, end + WINDOW_MS);
    writer(&mut later, 2, "CORE_B");
    let mut runs = [run, later];
    let b = read(dir.path(), &req, &runs, BUDGET);
    assert_eq!(lines(&b[0]), ["02:29:30.000\tINFO\t\tlast"]);
    assert_eq!(b[0].state, CoverageState::Cut);
    runs[1].run.as_mut().unwrap().facts.omitted = true;
    assert_eq!(
        read(dir.path(), &req, &runs, BUDGET)[0].state,
        CoverageState::NotTaken(Reason::UnknownWriter)
    );
    runs[1].run = None;
    runs[1].id = format!("{}-1", end + MINUTE);
    assert_eq!(
        read(dir.path(), &req, &runs, BUDGET)[0].state,
        CoverageState::NotTaken(Reason::UnknownWriter)
    );
    Ok(())
}

/// A receipt under the previous label must anchor both files, including the newer suffix.
#[test]
fn quiet_rename_uses_the_joined_clock_across_files() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let end = MIDNIGHT + WINDOW_MS;
    let mut req = LogRequest::ending_at(end, &Verdict::None);
    req.terminal = false;
    let mut c = core(1, "CORE_B");
    c.clock.offset_secs = None;
    c.memory.push(raw(
        MIDNIGHT + 125 * MINUTE,
        MIDNIGHT + 5 * MINUTE,
        "joined",
    ));
    req.cores.push(c);
    let mut run = launch(MIDNIGHT, end);
    let split = MIDNIGHT + 15 * MINUTE;
    run.run.as_mut().unwrap().facts.entries = vec![
        Fact::LogFile {
            uid: 1,
            file: "CORE_A".into(),
            from: MIDNIGHT,
            to: Some(split - 1),
        },
        Fact::LogFile {
            uid: 1,
            file: "CORE_B".into(),
            from: split,
            to: None,
        },
    ];
    fs::write(
        dir.path().join("2024-01-02_CORE_A.log"),
        "01:59:00.000\tINFO\t\tstale\n02:05:00.000\tINFO\t\tjoined\n",
    )?;
    fs::write(
        dir.path().join("2024-01-02_CORE_B.log"),
        "02:20:00.000\tINFO\t\tlast\n",
    )?;
    let b = collect_in(
        dir.path(),
        &req,
        std::slice::from_ref(&run),
        Some(&run.id),
        &[],
        BUDGET,
        |_, s| Some(s.into()),
        |_, _| {},
    );
    assert_eq!(
        lines(&b[0]),
        ["00:05:00.000\tINFO\t\tjoined", "02:20:00.000\tINFO\t\tlast"]
    );
    assert_eq!(b[0].notes.last_ms, Some(MIDNIGHT + 140 * MINUTE));
    assert_eq!(b[0].notes.receipt_rows, 1);
    assert!(!b[0].notes.clock_ran_back);
    Ok(())
}

/// Only a matched suffix can clear an unknown peer, and only after that peer closed.
#[test]
fn receipt_clears_only_a_closed_peer() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let end = MIDNIGHT + WINDOW_MS;
    let open = MIDNIGHT + 10 * MINUTE;
    let mut req = LogRequest::ending_at(end, &Verdict::None);
    req.terminal = false;
    let mut c = core(1, "CORE_A");
    c.memory.push(raw(open + MINUTE, open + MINUTE, "joined"));
    req.cores.push(c);
    fs::write(
        dir.path().join("2024-01-02_CORE_A.log"),
        "00:10:01.000\tINFO\t\tprefix\n00:11:00.000\tINFO\t\tjoined\n00:12:00.000\tINFO\t\tsuffix\n",
    )?;
    for close in [open - 1, open, end] {
        let mut run = launch(MIDNIGHT, end);
        run.run.as_mut().unwrap().facts.entries = vec![
            Fact::LogFile {
                uid: 2,
                file: "CORE_A".into(),
                from: MIDNIGHT,
                to: Some(close),
            },
            Fact::LogFile {
                uid: 1,
                file: "CORE_A".into(),
                from: open,
                to: None,
            },
        ];
        let b = collect_in(
            dir.path(),
            &req,
            std::slice::from_ref(&run),
            Some(&run.id),
            &[],
            BUDGET,
            |_, s| Some(s.into()),
            |_, _| {},
        );
        if close < open {
            assert_eq!(
                lines(&b[0]),
                [
                    "00:11:00.000\tINFO\t\tjoined",
                    "00:12:00.000\tINFO\t\tsuffix"
                ]
            );
            assert_eq!(b[0].notes.outside_writer, 1);
            assert_eq!(b[0].notes.memory_lines, 0);
        } else {
            assert_eq!(lines(&b[0]), ["00:11:00.000\tINFO\t\tjoined"]);
            assert_eq!(b[0].notes.outside_writer, 3);
            assert_eq!(b[0].notes.memory_lines, 1);
        }
        assert_eq!(b[0].state, CoverageState::Cut);
    }
    Ok(())
}

/// Neither a draining backlog nor a stall just before the click proves a new clock.
#[test]
fn delayed_groups_use_the_accepted_baseline() -> io::Result<()> {
    for deltas in [[-20, -20, -15, -15, 0, 0], [0, 0, 0, 0, -20, -20]] {
        let mut c = core(1, "CORE_A");
        for (i, delta) in deltas.into_iter().enumerate() {
            let recv = MIDNIGHT + (i as i64 + 1) * MINUTE;
            c.memory.push(raw(recv + delta * 1000, recv, "event"));
        }
        let b = live_log(
            MIDNIGHT,
            c,
            "00:03:30.000\tINFO\t\tfirst\n00:05:30.000\tINFO\t\tlast\n",
        )?;
        assert!(lines(&b).contains(&"00:03:30.000\tINFO\t\tfirst"));
        assert!(lines(&b).contains(&"00:05:30.000\tINFO\t\tlast"));
        assert!(!b.notes.clock_shifted);
        if deltas[0] == 0 {
            assert_eq!(b.notes.unresolved_near_window, 2);
            assert_eq!(b.state, CoverageState::Cut);
        }
    }
    Ok(())
}

/// Treating a partially drained queue as two clock corrections shifts its last rows.
#[test]
fn stepped_backlog_at_ring_end() -> io::Result<()> {
    let mut c = core(1, "CORE_A");
    let first = MIDNIGHT + MINUTE;
    let receipt = MIDNIGHT + 25 * MINUTE;
    c.memory = vec![
        raw(first, first, "first"),
        raw(first + 1000, first + 1000, "confirmed"),
        raw(receipt - 20_000, receipt, "a"),
        raw(receipt - 19_900, receipt, "b"),
        raw(receipt - 10_000, receipt, "c"),
        raw(receipt - 9900, receipt, "d"),
    ];
    let b = live_log(MIDNIGHT, c, "00:01:00.000\tINFO\t\tfirst\n")?;
    assert_eq!(b.notes.unresolved_near_window, 4);
    assert_eq!(b.state, CoverageState::Cut);
    assert!(!b.notes.clock_shifted);
    assert_eq!(
        b.records.iter().map(|row| row.at_ms).collect::<Vec<_>>(),
        [
            first,
            first + 1000,
            receipt - 20_000,
            receipt - 19_900,
            receipt - 10_000,
            receipt - 9900
        ]
    );
    Ok(())
}

/// Appending across a block boundary cannot change the measured offsets or rows.
#[test]
fn repeated_pass_uses_the_same_byte_range() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("2024-01-02_CORE_A.log");
    let prefix = "00:01:00.000\tINFO\t\told\n".repeat(16_000);
    let first = "02:55:00.000\tINFO\t\tfirst\n";
    fs::write(
        &file,
        format!("{prefix}{first}02:05:00.000\tINFO\t\tsecond\n"),
    )?;
    let mut notes = Notes::default();
    let mut snapshot = read::Snapshot::open(&file, 120 * MINUTE, None, &mut notes)?;
    for _ in 0..2 {
        let mut offsets = Vec::new();
        snapshot.visit(&mut notes, |offset, time, _, _| {
            if time >= 120 * MINUTE {
                offsets.push(offset);
            }
        })?;
        assert_eq!(
            offsets,
            [prefix.len() as u64, (prefix.len() + first.len()) as u64]
        );
        fs::OpenOptions::new()
            .append(true)
            .open(&file)?
            .write_all(first.repeat(3000).as_bytes())?;
    }
    Ok(())
}

/// A small reserve must drop long rows before invoking the cleaner on complete TSV lines.
#[test]
fn long_rows_only_clean_reserve_survivors() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let (req, run) = noisy(dir.path(), 1, 1, 8192)?;
    let mut calls = 0;
    let b = collect_in(
        dir.path(),
        &req,
        &[run],
        None,
        &[],
        2100,
        |_, row| {
            calls += 1;
            assert!(row.starts_with("00:") && row.len() > 8100);
            Some(row.to_owned())
        },
        |_, _| {},
    );
    assert_eq!(calls, 2);
    assert_eq!(b[0].records.len(), 1);
    assert!(b[0].records[0].text.contains("(42)"));
    assert_eq!(b[0].notes.shortened, 1);
    Ok(())
}

/// A silent, unmeasured launch must not adopt a file left by an earlier owner.
#[test]
fn unmeasured_clock_skips_old_file() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let end = MIDNIGHT + WINDOW_MS;
    let mut run = launch(MIDNIGHT, end);
    writer(&mut run, 1, "CORE_A");
    let mut req = LogRequest::ending_at(end, &Verdict::None);
    req.terminal = false;
    req.cores.push(core(1, "CORE_A"));
    req.cores[0].clock.offset_secs = None;
    let path = dir.path().join("2024-01-02_CORE_A.log");
    fs::write(&path, "00:01:00.000\tINFO\t\told\n")?;
    fs::File::options().write(true).open(path)?.set_modified(
        std::time::UNIX_EPOCH + std::time::Duration::from_millis((MIDNIGHT - MINUTE) as u64),
    )?;
    let b = read(dir.path(), &req, &[run], BUDGET);
    assert!(b[0].records.is_empty());
    assert_eq!(b[0].state, CoverageState::NotTaken(Reason::NoRunLog));
    Ok(())
}
