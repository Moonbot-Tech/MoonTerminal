//! Full-file oracles and boundary cases for the preview and clipboard.

mod fixtures;

use super::*;
use crate::problem_report::{
    history::{EventKind, HistoryEvent, Unwatched},
    link_drops::LinkDrop,
    tests::{CLICK, at, input, run},
};
use fixtures::case;

/// Drive the actual disk and memory paths with independent launch evidence.
fn file(name: &str, input: &ReportInput) -> Report {
    let dir = tempfile::tempdir().unwrap();
    let mut r = run();
    let mut memory = Vec::new();
    if name == "no_disk" {
        r.disk_logging = false;
        memory.push(crate::applog::LogLine {
            ts: "2026-12-27 11:17:58.004".into(),
            level: log::Level::Info,
            target: "moonterminal::startup".into(),
            msg: "started".into(),
        });
    } else {
        let mut data = String::new();
        if name == "update" {
            r.start = at(11, 5, 0);
            data.push_str("11:04:59.999\tINFO\tapp\told build\n");
        }
        data.push_str("11:17:58.004\tINFO\tmoonterminal::startup\tstarted\n");
        std::fs::write(dir.path().join("2026-12-27_app.log"), data).unwrap();
    }
    let previous = runs::PreviousRun {
        id: "run".into(),
        run: Some(r),
        crash: None,
    };
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let blocks = logs::collect_in(
        dir.path(),
        &input.logs,
        &[previous],
        Some("run"),
        &memory,
        budget(input, &mut cleaner),
        |s, l| clean_record(&mut cleaner, s, l),
        |_, _| {},
    );
    compose(input, &mut cleaner, blocks)
}

/// Show the first differing line without dumping a whole report to the console.
fn compare(name: &str, expected: &str) {
    let report = file(name, &case(name));
    let expected = expected.strip_suffix('\n').unwrap();
    if expected != report.text {
        let first = expected
            .lines()
            .zip(report.text.lines())
            .position(|(a, b)| a != b)
            .unwrap_or_else(|| expected.lines().count().min(report.text.lines().count()));
        assert_eq!(
            report.text.lines().nth(first),
            expected.lines().nth(first),
            "{name} line {}",
            first + 1
        );
        panic!("different final line ending in {name}");
    }
    let slices = report
        .sections
        .iter()
        .map(|s| &report.text[s.range.clone()])
        .collect::<Vec<_>>();
    assert_eq!(slices.join("\n\n\n"), report.text);
    assert_eq!(report.sections.last().unwrap().title, "Лог терминала");
}

/// Each independently reviewed file is the entire export, including section separators.
macro_rules! golden {
    ($($name:ident),*) => {$(
        /// A change in spacing, order, known facts or redaction must change the file.
        #[test]
        fn $name() {
            compare(stringify!($name),include_str!(concat!(stringify!($name),".txt")));
        }
    )*};
}

golden!(
    deal, badtime, windows, linux, panic, frozen, waiting, hidden, silent, feed_off, compact,
    no_cores, no_disk, update, second, empty
);

/// A build label or system default must never supply an unrelated measured value.
#[test]
fn one_measurement_changes_only_its_cell() {
    let mut i = case("hidden");
    i.cores[0].ping_ms = Some(88);
    assert_eq!(
        file("hidden", &i).text,
        include_str!("hidden.txt")
            .trim_end()
            .replace("61 мс", "88 мс")
    );
}

/// The latest retained panic can be a later recovery, including at the same timestamp.
#[test]
fn caught_after_fatal() {
    let mut i = case("panic");
    let crash = &mut i.last_crash.as_mut().unwrap().crash;
    crash.panics.push(runs::Incident {
        at: at(11, 19, 40),
        caught: true,
        returned: true,
        text: Some("caught later".into()),
        ..Default::default()
    });
    crash.count += 1;
    let report = file("panic", &i);
    assert!(report.text.contains("index out of bounds"));
    assert!(!report.text.contains("caught later"));
    assert_eq!(report.sections[1].title, "Запись о падении");
    i.origin = Origin::StatusBar;
    i.pressed_at = at(11, 19, 40) + 86_400_000;
    assert!(!file("panic", &i).text.contains("ЗАПИСЬ О ПАДЕНИИ"));
}

/// Preserve the offset without turning a private module name into a literal.
#[test]
fn native_module_is_still_cleaned() {
    let mut i = case("windows");
    let event = i
        .last_crash
        .as_mut()
        .unwrap()
        .crash
        .native
        .as_mut()
        .unwrap();
    event.frames = vec!["private/HiddenModule +0x01234".into()];
    let mut cleaner = Cleaner::new(clean::KnownValues {
        servers: vec!["HiddenModule".into()],
        ..Default::default()
    })
    .unwrap();
    let text = compose(&i, &mut cleaner, Vec::new()).text;
    assert!(text.contains("<адрес>+0x01234"));
    assert!(!text.contains("HiddenModule"));
    assert!(!text.contains("private/"));
}

/// Keep only the writer's relative crate path. Traversals and absolute folders never survive.
#[test]
fn location_paths() {
    for (path, expected) in [
        (
            "client/src/chart/line.rs:3:7",
            "client/src/chart/line.rs:3:7",
        ),
        ("private/client/src/chart/line.rs:3:7", "line.rs:3:7"),
        ("client/src/../chart/line.rs:3:7", "line.rs:3:7"),
        ("crates/user/file.rs:4", "file.rs:4"),
    ] {
        let event = runs::Incident {
            location: Some(path.into()),
            ..Default::default()
        };
        assert_eq!(
            crash_text::location(&event),
            Field::ForCleaner(expected.into())
        );
    }
}

/// A disabled feed is neither thirty minutes of evidence nor an explanation for a receipt.
#[test]
fn partial_history_and_unchecked_clocks() {
    let mut i = case("compact");
    let c = &mut i.cores[0];
    c.history.complete_from_ms = Some(CLICK - 1_800_000);
    c.history.unwatched.push(Unwatched {
        from_ms: at(11, 0, 0),
        to_ms: at(11, 9, 0),
    });
    c.history.events.push(HistoryEvent {
        at_ms: at(11, 19, 40),
        kind: EventKind::FirstSeen {
            uid: 48201,
            coin: "SUIUSDT".into(),
            created_ms: at(11, 14, 2),
            with_new_market: true,
            skew_ms: None,
        },
    });
    c.drops.complete_from_ms = c.history.complete_from_ms;
    c.drops.unwatched = c.history.unwatched.clone();
    c.drops.count = 1;
    c.drops.drops.push(LinkDrop {
        lost_ms: at(11, 19, 40),
        back_ms: Some(at(11, 19, 51)),
        ended_ms: None,
    });
    let text = file("compact", &i).text;
    assert_eq!(
        text.matches("за 21 минуту, без потока 11:00:00 .. 11:09:00")
            .count(),
        2
    );
    assert!(!text.contains("за 30 минут"));
    assert!(text.contains("ордер (48201) SUIUSDT открыт на ядре в 11:14:02 (часы ядра), терминал впервые увидел его в 11:19:40, в той же пачке пришёл новый рынок, часы ядра не сверены"));
    assert!(text.contains("последний раз в 11:19:40 на 11 с"));
}

/// All sixty rows survive even with wider columns and a full observation buffer.
#[test]
fn bounded_tables_and_multibyte_words() {
    let mut i = input();
    i.words = "я".repeat(9000);
    for uid in 1..=60 {
        i.cores.push(CoreFacts {
            uid,
            exchange: Some(format!("EXCHANGE_LONG_{uid}")),
            open: Some(10000 + uid as usize),
            ..Default::default()
        });
    }
    i.cores[0].history.events = vec![
        HistoryEvent {
            at_ms: CLICK,
            kind: EventKind::FirstSeen {
                uid: 9,
                coin: "TEST".into(),
                created_ms: CLICK - 100_000,
                with_new_market: false,
                skew_ms: Some(0)
            }
        };
        150
    ];
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let report = compose(&i, &mut cleaner, vec![]);
    assert_eq!(report.text.matches("EXCHANGE_LONG_").count(), 60);
    assert!(report.text.contains("10060"));
    assert!(report.text.contains(&format!("{}…", "я".repeat(7999))));
    assert!(report.text.contains("… ещё 54"));
    assert!(report.text.contains("… ещё 55"));
    assert!(report.text.len() < 3_000_000);
    assert_eq!(report.sections.len(), 1);
}

/// An oversized head is still previewable, with a valid final UTF-8 byte range.
#[test]
fn head_alone_exceeds_limit() {
    let mut i = input();
    i.system.windows = vec!["я".repeat(1_501_000)];
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let report = compose(&i, &mut cleaner, vec![]);
    assert!(report.text.len() <= 3_000_000);
    assert!(report.text[report.sections[0].range.clone()].ends_with("… файл урезан"));
}

/// A refusal or an unknown gap cannot silently turn into a complete or disabled log.
#[test]
fn unavailable_sources_have_one_explanation_each() {
    use logs::{CoverageState, Reason};
    let blocks = [
        CoverageState::NoLines,
        CoverageState::Busy,
        CoverageState::StreamOff,
        CoverageState::NotTaken(Reason::Shared),
        CoverageState::NotTaken(Reason::NoRunLog),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, state)| LogBlock {
        source: logs::Source::Core(10 + i as u64),
        state,
        notes: Default::default(),
        records: Vec::new(),
    })
    .collect();
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let report = compose(&input(), &mut cleaner, blocks);
    for (uid, expected) in [
        (10, "строк нет, причина неизвестна"),
        (11, "занят другой программой"),
        (12, "поток выключен"),
        (13, "не взят: один файл у нескольких ядер"),
        (14, "не взят: лога того запуска нет"),
    ] {
        let line = report
            .text
            .lines()
            .find(|line| line.starts_with(&format!("  ядро {uid} ")))
            .unwrap();
        assert!(line.ends_with(expected));
    }
    assert!(!report.text.contains("ниже в этом же файле"));
    assert_eq!(report.sections.len(), 1);
}

/// Counts, omitted intervals and unavailable sources remain distinct at export.
#[test]
fn gaps_in_summary_and_body() {
    let mut i = input();
    i.offset_secs = Some(-12600);
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let block = logs::LogBlock {
        source: logs::Source::Terminal,
        state: logs::CoverageState::Cut,
        notes: logs::Notes {
            middle: Some(logs::Omission {
                lines: 18204,
                from_ms: at(10, 58, 10),
                to_ms: at(11, 9, 40),
            }),
            protected: Some(logs::Omission {
                lines: 1,
                from_ms: at(11, 18, 0),
                to_ms: at(11, 18, 0),
            }),
            cleaner_drops: 11,
            ..Default::default()
        },
        records: Vec::new(),
    };
    let text = compose(&i, &mut cleaner, vec![block]).text;
    assert!(text.contains("07:52 (UTC-3:30)"));
    assert_eq!(text.matches("10:58:10 .. 11:09:40").count(), 2);
    assert!(text.contains("выброшено 18 204 строки"));
    assert!(text.contains("убрано 11 строк, похожих на секрет"));
    assert_eq!(text.matches("защищённые строки со старого края").count(), 2);
}
