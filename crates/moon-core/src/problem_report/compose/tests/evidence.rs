//! Contradictions, partial observations and the final byte boundary.

use super::*;
use crate::problem_report::{
    history::GraceInterval,
    logs::{CleanRecord, CoverageState, Omission, Source},
};

/// Compose independent inputs with no private dictionary.
fn text(i: &ReportInput, blocks: &[LogBlock]) -> String {
    compose(i, &mut Cleaner::new(Default::default()).unwrap(), blocks).text
}

/// An abort wins the verdict but cannot erase a contradictory checkpoint.
#[test]
fn panic_exit_and_ui_are_independent() {
    let mut i = case("panic");
    let facts = i.last_crash.as_mut().unwrap();
    facts.crash.panics[0].aborted = true;
    facts.crash.panics[0].sequence = 2;
    let r = facts.run.as_mut().unwrap();
    r.state = runs::State::Clean;
    r.ui = Some(at(11, 19, 41));
    let report = text(&i, &[]);
    assert!(report.contains("паника, есть отметка штатного выхода, после паники окно отвечало"));
    assert!(report.contains("clean exit recorded, UI activity recorded after panic"));
    let r = i.last_crash.as_mut().unwrap().run.as_mut().unwrap();
    r.state = runs::State::Running;
    r.ui = Some(at(11, 19, 39));
    r.recovered = Some(2);
    assert!(text(&i, &[]).contains("нет отметки штатного выхода, после паники окно отвечало"));
    i.last_crash.as_mut().unwrap().run = None;
    let orphan = text(&i, &[]);
    assert!(orphan.contains("паника, данных о выходе и работе окна нет"));
    assert!(orphan.contains("exit and UI activity unknown"));
    assert!(!orphan.contains("no clean exit"));
}

/// Neither pruning nor a burst of short stalls may be presented as complete history.
#[test]
fn partial_history_includes_the_bound_and_evicted_stalls() {
    let mut i = case("windows");
    i.system.crashes_in_day = CrashCount::AtLeast(1);
    i.freezes.resize(5, i.freezes[0].clone());
    i.system.omitted_freezes = 7;
    let report = text(&i, &[]);
    assert!(report.contains("за сутки не меньше 1, последнее:"));
    assert!(
        report
            .lines()
            .any(|line| line.contains("Интерфейс") && line.ends_with("ещё 9"))
    );
}

/// A seen crash can be newer than the one the report was opened for.
#[test]
fn attached_and_latest_have_separate_evidence() {
    let mut i = case("windows");
    let earlier = i.last_crash.take().unwrap();
    i.origin = Origin::AttachedCrash {
        at: at(11, 19, 40),
        facts: Box::new(earlier),
    };
    assert!(text(&i, &[]).contains("за сутки одно: 27.12 11:19:40, запись ниже"));
    let mut latest = fixtures::crash("panic");
    latest.crash.id = "second".into();
    latest.crash.panics[0].at = at(11, 20, 45);
    let r = latest.run.as_mut().unwrap();
    r.id = "second".into();
    r.build = "abcdef123".into();
    r.seen = true;
    i.last_crash = Some(latest);
    i.system.crashes_in_day = CrashCount::Exact(2);
    let report = text(&i, &[]);
    assert!(report.contains("Сбой    27.12.2026 11:19:40 UTC"));
    assert!(report.contains("сборка       та же, v0.74.1 (1a41606af)"));
    assert!(report.contains("место        moonterminal+0x1A4F2C"));
    assert!(report.contains("Ядро 4       связь прервалась в 11:16:02"));
    assert!(report.contains("за сутки 2, последнее: 27.12 11:20:45, запись ниже"));
    assert!(report.contains("27.12 11:19:40 UTC ====\nNATIVE CRASH"));
    assert!(report.contains("27.12 11:20:45 UTC ====\nPANIC at"));
    assert!(report.contains("build: moonterminal=abcdef123"));
    assert_eq!(report.matches("ЗАПИСЬ О ПАДЕНИИ").count(), 2);
    assert!(!report.contains("первый запуск"));
    i.last_crash.as_mut().unwrap().crash.panics[0].at = at(11, 18, 30);
    assert!(text(&i, &[]).contains("за сутки 2, последнее: 27.12 11:19:40, запись ниже"));
}

/// A manual report must not declare the system healthy beside a recent crash.
#[test]
fn manual_crash_and_signal_names() {
    for (number, name) in [(4, "SIGILL"), (5, "SIGTRAP"), (8, "SIGFPE")] {
        let mut i = case("linux");
        i.last_crash
            .as_mut()
            .unwrap()
            .crash
            .native
            .as_mut()
            .unwrap()
            .code = Some(number.to_string());
        let report = text(&i, &[]);
        assert!(report.contains(&format!("сигнал {name}")));
        assert!(report.contains(&format!("NATIVE CRASH: {name} ({number})")));
        i.origin = Origin::StatusBar;
        let manual = text(&i, &[]);
        assert!(manual.contains("!!  Падение      11:19:40, запись ниже"));
        assert!(!manual.contains("явных отклонений"));
    }
}

/// A recent crash leads the notes only while the requested log still covers it.
#[test]
fn current_outage_outranks_an_older_crash() {
    let mut i = case("compact");
    i.cores[0].link = Some(Link::Offline);
    i.last_crash = Some(fixtures::crash("windows"));
    let recent = text(&i, &[]);
    assert!(recent.find("!!  Падение").unwrap() < recent.find("!!  Ядро 3").unwrap());
    i.logs.window_ms = 60_000;
    let older = text(&i, &[]);
    assert!(older.find("!!  Ядро 3").unwrap() < older.find("!   Падение").unwrap());
}

/// Waiting orders are outside the seven attached orders, even when their count fits the loss.
#[test]
fn waiting_rows_are_accounted_once() {
    let mut i = case("hidden");
    i.cores[0].history.waiting = case("waiting").cores.remove(0).history.waiting;
    let report = text(&i, &[]);
    assert!(report.contains("два ждут рынок"));
    assert!(report.contains("2 ордера скрыты"));
    assert!(report.contains("про остальные 2 неизвестно"));
    i.cores[0].open = Some(6);
    assert!(
        text(&i, &[])
            .contains("у терминала 6, в таблице 3, скрыто 2, про оставшийся ордер неизвестно")
    );
    i.cores[0].open = Some(8);
    assert!(text(&i, &[]).contains("про остальные 3 неизвестно"));
    i.cores[0].history.waiting = None;
    assert!(text(&i, &[]).contains("про остальные 3 неизвестно"));
}

/// The warning names the observation interval, without implying that recovery proves completeness.
#[test]
fn queue_and_gap_evidence_reaches_the_preview_and_export() {
    use crate::problem_report::history::OrderGap;
    let mut i = case("waiting");
    let before = text(&i, &[]);
    assert!(!before.contains("часть ордеров"));
    let h = &mut i.cores[0].history;
    h.waiting.as_mut().unwrap().emulator = 1;
    h.order_gaps = vec![
        OrderGap {
            since_ms: at(11, 10, 0),
            until_ms: Some(at(11, 11, 0)),
        },
        OrderGap {
            since_ms: at(11, 20, 0),
            until_ms: None,
        },
    ];
    let report = file("waiting", &i);
    let preview = report
        .sections
        .iter()
        .map(|s| &report.text[s.range.clone()])
        .collect::<Vec<_>>()
        .join("\n\n\n");
    assert_eq!(preview, report.text);
    let notes = preview.split_once("\nЯДРА").unwrap().0;
    let active = notes
        .find("с 11:20:00 терминал знает, что часть ордеров могла не дойти или устареть")
        .unwrap();
    let ended = notes.find("с 11:10:00 до 11:11:00 терминал знал").unwrap();
    assert!(active < ended);
    assert!(preview.contains("7, из них эмулятор 2  2, из них эмулятор 1"));
    assert!(preview.contains("больше не ждёт рынок  1   SUIUSDT (48201)"));
    assert!(!preview.contains("пришёл новый рынок"));
}

/// Grace alone warrants a section, even across midnight and with no observed lateness.
#[test]
fn grace_is_not_a_stream_outage() {
    let mut i = case("compact");
    i.pressed_at = at(0, 3, 0);
    let h = &mut i.cores[0].history;
    h.complete_from_ms = Some(i.pressed_at - 300_000);
    h.grace_intervals.push(GraceInterval {
        from_ms: at(23, 59, 41) - DAY_MS,
        to_ms: at(0, 0, 41),
    });
    let report = text(&i, &[]);
    assert!(report.contains("история за 5 минут, после подключения задержку ордеров не измеряли 26.12 23:59:41 .. 00:00:41"));
    assert!(!report.contains("без потока"));
}

/// A single log row is sufficient to exercise both the heading and summary.
fn core_block(uid: u64) -> LogBlock {
    LogBlock {
        source: Source::Core(uid),
        state: CoverageState::Whole,
        records: vec![CleanRecord {
            at_ms: at(11, 18, 0),
            text: "ok".into(),
            dropped_bytes: 0,
            memory: false,
            receipt: false,
        }],
        notes: logs::Notes {
            offset_secs: Some(0),
            ..Default::default()
        },
    }
}

/// A leading omission must not consume the level explanation needed by the first real row.
#[test]
fn info_note_follows_omission_only_blocks() {
    let mut gap = core_block(1);
    gap.records.clear();
    gap.state = CoverageState::Cut;
    gap.notes.middle = Some(Omission {
        lines: 1,
        from_ms: CLICK,
        to_ms: CLICK,
    });
    let mut rows = core_block(2);
    rows.records[0].text = "10:00:01.000\tINFO\t\tready".into();
    let note = "Строки без уровня — INFO.";
    assert!(!text(&input(), std::slice::from_ref(&gap)).contains(note));
    let report = text(&input(), &[gap, rows, core_block(3)]);
    assert_eq!(report.matches(note).count(), 1);
    let (_, logs) = report.split_once("==== ЛОГ ядро 2,").unwrap();
    assert!(logs.contains("====\nСтроки без уровня — INFO.\n10:00:01.000  ready"));
}

/// Neither a row from another launch nor a lost facts page proves link history.
#[test]
fn previous_links_require_the_matching_page() {
    let mut i = case("frozen");
    let mut block = core_block(1);
    block.records[0].at_ms = at(6, 9, 49);
    assert!(text(&i, std::slice::from_ref(&block)).contains("связь и ордера неизвестны"));
    block.records[0].at_ms = at(11, 18, 0);
    let Origin::Frozen { run, .. } = &mut i.origin else {
        unreachable!()
    };
    run.facts.omitted = true;
    let report = text(&i, std::slice::from_ref(&block));
    assert!(report.contains("часть наблюдений запуска со сбоем утрачена"));
    assert!(report.contains("связь и ордера неизвестны"));
    i.origin = Origin::Crash { at: at(11, 19, 40) };
    assert!(text(&i, &[block]).contains("связь и ордера неизвестны"));
}

/// The clock of the last segment, receipt timestamps and memory order are separate facts.
#[test]
fn coverage_distinguishes_clock_and_memory_evidence() {
    let i = case("compact");
    let mut block = core_block(3);
    block.state = CoverageState::Cut;
    block.notes.clock_shifted = true;
    block.notes.memory_lines = 1;
    block.notes.join_unproven = true;
    block.notes.between_launches = Some(Omission {
        lines: 5,
        from_ms: at(11, 0, 10),
        to_ms: at(11, 0, 18),
    });
    let report = text(&i, std::slice::from_ref(&block));
    assert_eq!(
        report
            .matches("часы ядра UTC+0, поправлены и пересчитаны в UTC")
            .count(),
        2
    );
    assert_eq!(report.matches("по часам ядра").count(), 1);
    assert!(report.contains("1 строка из памяти, между файлом и памятью могут быть пропуски"));
    assert!(!report.contains("последняя строка"));
    assert!(report.contains("5 строк между запусками не взяты, 11:00:10 .. 11:00:18"));
    assert!(!report.contains("до обновления"));
    block.notes.offset_secs = None;
    block.notes.receipt_rows = 1;
    block.notes.clock_shifted = false;
    block.notes.memory_is_tail = true;
    let report = text(&i, &[block]);
    assert_eq!(
        report
            .matches("часы ядра не сверены, время получения терминалом у 1 строки")
            .count(),
        2
    );
    assert!(report.contains("последняя строка этого запуска из памяти"));
}

/// Raw wall stamps and measured UTC rows can coexist without a blanket UTC claim.
#[test]
fn mixed_clock_evidence_describes_each_source() {
    let i = case("compact");
    let mut unmeasured = core_block(3);
    unmeasured.notes.offset_secs = None;
    let raw = text(&i, std::slice::from_ref(&unmeasured));
    assert!(raw.contains("часы ядра не сверены, время в начале строк ядра, а не UTC"));
    assert!(!raw.contains("в начале строки UTC"));
    let mut late = core_block(4);
    late.notes.ahead_ms = Some(40_000);
    let mixed = text(&i, &[unmeasured, late]);
    assert!(mixed.contains("В остальных логах время в начале строки UTC"));
    assert_eq!(
        mixed
            .matches("последние строки на 40,0 с позже последней отметки терминала")
            .count(),
        2
    );
}

/// A feed can outlive a watchdog mark without either clock being wrong.
#[test]
fn rows_after_checkpoint_describe_only_the_gap() {
    let i = case("frozen");
    let mut block = core_block(3);
    for (ms, gap) in [
        (150, "меньше чем на секунду"),
        (7400, "на 7,4 с"),
        (61_980, "на 62,0 с"),
    ] {
        block.notes.ahead_ms = Some(ms);
        let report = text(&i, std::slice::from_ref(&block));
        let note = format!("последние строки {gap} позже последней отметки терминала");
        assert_eq!(report.matches(&note).count(), 2);
        assert!(!report.contains("спешили"));
    }
}

/// The current run's gap must not contaminate an older log, even for the same core.
#[test]
fn log_outages_follow_the_selected_run() {
    let mut i = case("compact");
    i.cores[0].history.unwatched.push(Unwatched {
        from_ms: at(10, 0, 0),
        to_ms: at(11, 0, 0),
    });
    let block = core_block(3);
    let live = text(&i, std::slice::from_ref(&block));
    assert!(live.contains("есть пропуски, без потока 10:52:16 .. 11:00:00"));
    assert!(!live.contains("часы ядра UTC+0"));
    i.cores[0].drops.drops.push(LinkDrop {
        lost_ms: at(11, 21, 0),
        back_ms: None,
        ended_ms: None,
    });
    i.cores[0].drops.count = 1;
    assert!(
        text(&i, std::slice::from_ref(&block))
            .contains("без связи с 11:21:00, ещё не восстановлена")
    );
    let mut r = run();
    r.facts.entries.push(runs::Fact::LinkDrop {
        uid: 3,
        from: at(11, 15, 2),
        to: Some(at(11, 18, 55)),
        observation_ended: Some(true),
    });
    i.origin = Origin::Frozen {
        since: CLICK,
        run: Box::new(r),
    };
    let previous = text(&i, &[block]);
    assert!(
        previous.contains("есть пропуски, без связи 11:15:02 .. 11:18:55, наблюдение остановлено")
    );
    assert!(!previous.contains("без потока"));
}

/// Fill the collector allowance exactly, including two omission markers and hundreds of gaps.
#[test]
fn long_status_never_evicts_the_newest_record() {
    let mut i = case("core_log");
    i.logs.terminal = false;
    i.words = "🟢".repeat(8000);
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let before = budget(&i, &mut cleaner);
    for n in 0..160 {
        let from_ms = CLICK - (n + 1) * 5000;
        i.cores[0].history.unwatched.push(Unwatched {
            from_ms,
            to_ms: from_ms + 1000,
        });
    }
    let cap = budget(&i, &mut cleaner);
    assert!(cap < before - 10_000);
    let mut block = core_block(3);
    block.state = CoverageState::Cut;
    block.notes.middle = Some(Omission {
        lines: 7,
        from_ms: CLICK - 500,
        to_ms: CLICK - 300,
    });
    block.notes.protected = Some(Omission {
        lines: 1,
        from_ms: CLICK - 200,
        to_ms: CLICK - 200,
    });
    block.records.clear();
    let tail = "newest (48190)";
    let mut left = cap - tail.len() - 1;
    while left > 0 {
        let size = left.min(1000);
        block.records.push(CleanRecord {
            at_ms: CLICK - 1000,
            text: "\t".repeat(size - 1),
            dropped_bytes: 0,
            memory: false,
            receipt: false,
        });
        left -= size;
    }
    block.records.push(CleanRecord {
        at_ms: CLICK,
        text: tail.into(),
        dropped_bytes: 0,
        memory: false,
        receipt: false,
    });
    let report = compose(&i, &mut cleaner, std::slice::from_ref(&block));
    preview(&report);
    assert!(report.text.ends_with(tail));
    assert_eq!(report.text.matches("без потока").count(), 320);
    assert!(report.text.contains("выброшено 7 строк"));
    assert!(report.text.contains("выброшено 1 строка"));
    assert_eq!(
        report.text.matches('\t').count(),
        cap - tail.len() - block.records.len()
    );
}

/// Fill the shared byte allowance with all sixty rings and every retained outage.
#[test]
fn all_sources_keep_their_newest_rows_at_capacity() {
    let mut i = input();
    i.words = "🟢".repeat(8000);
    let mut launch = run();
    launch.disk_logging = false;
    for uid in 1..=60 {
        let mut core = CoreFacts {
            uid,
            ..Default::default()
        };
        core.drops.count = 64;
        for n in 1..=64 {
            let lost_ms = CLICK - n * 10_000;
            core.drops.drops.push(LinkDrop {
                lost_ms,
                back_ms: Some(lost_ms + 1000),
                ended_ms: None,
            });
        }
        i.cores.push(core);
        let mut source =
            crate::problem_report::tests::source(uid, &format!("UNIT_{uid}"), &mut launch);
        for n in 0..32 {
            let at = CLICK - (31 - n) * 1000;
            source.memory.push(crate::feed::CoreLogLine {
                time_ms: at,
                recv_ms: at,
                msg: format!("{} tail-{uid}-{n}", "x".repeat(1900)),
            });
        }
        i.logs.cores.push(source);
    }
    let terminal = [crate::applog::LogLine {
        ts: "2026-12-27 11:22:15.800".into(),
        level: log::Level::Info,
        target: "moonterminal".into(),
        msg: "terminal tail".into(),
    }];
    let dir = tempfile::tempdir().unwrap();
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let cap = budget(&i, &mut cleaner);
    let blocks = logs::collect_in(
        dir.path(),
        &i.logs,
        &[runs::PreviousRun {
            id: launch.id.clone(),
            run: Some(launch),
            crash: None,
        }],
        Some("run"),
        &terminal,
        cap,
        |s, line| clean_record(&mut cleaner, s, line),
        |_, _| {},
    );
    let size = blocks.iter().map(LogBlock::bytes).sum::<usize>();
    assert!((cap - 2048..=cap).contains(&size), "{size} of {cap}");
    let report = compose(&i, &mut cleaner, &blocks);
    preview(&report);
    assert_eq!(report.sections.len(), 62);
    assert_eq!(report.text.matches("без связи ").count(), 60 * 64);
    assert!(report.text.contains("terminal tail"));
    for uid in 1..=60 {
        assert!(
            report.text.contains(&format!("tail-{uid}-31")),
            "core {uid}"
        );
    }
}
