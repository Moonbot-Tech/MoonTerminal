//! Full-file oracles and boundary cases for the preview and clipboard.

mod evidence;
mod fixtures;
mod outage;
mod shorter;

use super::*;
use crate::problem_report::{
    history::{EventKind, HistoryEvent, Unwatched},
    link_drops::LinkDrop,
    tests::{CLICK, at, input, run},
};
use fixtures::case;

/// Exercise the cleaned rows that both the report preview and saved file display.
fn log_text(lines: &[&str]) -> String {
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let source = logs::Source::Core(3);
    let records = lines
        .iter()
        .map(|line| logs::CleanRecord {
            at_ms: CLICK,
            text: clean_record(&mut cleaner, source, line).expect("retained row"),
            dropped_bytes: 0,
            memory: false,
            receipt: false,
        })
        .collect();
    let block = LogBlock {
        source,
        state: logs::CoverageState::Whole,
        notes: logs::Notes::default(),
        records,
    };
    compose(&input(), &mut cleaner, &[block]).text
}

/// A wrapped or reversed pair of clocks differs by a second only at the exact boundary.
#[test]
fn log_clocks() {
    let text = log_text(&[
        "23:59:59.901\tINFO\t\t00:00:00.900  next",
        "10:00:00.100\tINFO\t\t09:59:59.101  prior",
        "10:00:00.100\tINFO\t\t09:59:59.100  delayed",
        "10:00:00.100\tINFO\t\t10:00:01.100  early",
        "10:00:00.100\tINFO\t\t25:00:00.100  odd",
    ]);
    assert_eq!(text.matches("INFO").count(), 1, "{text}");
    assert!(text.contains("23:59:59.901  next\n10:00:00.100  prior"));
    for keep in [
        "09:59:59.100  delayed",
        "10:00:01.100  early",
        "25:00:00.100  odd",
    ] {
        assert!(text.contains(keep), "{text}");
    }
}

/// Repetition is local to consecutive messages with the same source, target and level.
#[test]
fn log_runs() {
    let text = log_text(&[
        "10:00:01.000\tINFO\t\t10:00:01.020  Prepare WS_API",
        "10:00:02.000\tINFO\t\t10:00:02.020  Prepare WS_API",
        "10:00:03.000\tINFO\t\tPrepare WS_API",
        "10:00:04.000\tWARN\t\t10:00:04.007  Prepare WS_API",
        "10:00:04.500\tWARN\t\t10:00:04.503  Prepare WS_API",
        "10:00:05.000\tINFO\t\tPrepare WS_API",
        "10:00:06.000\tINFO\tfeed\tPrepare WS_API",
    ]);
    assert!(
        text.contains("10:00:01.000  Prepare WS_API [x3, 10:00:03.000]\n10:00:04.000  WARN"),
        "{text}"
    );
    assert_eq!(text.matches("Prepare WS_API").count(), 4);
    assert!(text.contains("WARN    Prepare WS_API [x2, 10:00:04.500]"));
    assert!(text.contains("10:00:05.000  Prepare WS_API\n10:00:06.000  feed  Prepare WS_API"));
}

/// The success projection keeps both request and exchange identities and exact price digits.
#[test]
fn log_success_replies() {
    let text = log_text(&[
        "10:00:01.000\tINFO\t\tWS_API 17 => {\"id\":17,\"status\":200,\"result\":{\"orderId\":871,\"price\":\"1.2300\",\"status\":\"NEW\",\"origQty\":\"982.1\",\"clientOrderId\":\"AbcDefGhIjk1LmNoPq2Rs3\"}}",
        "10:00:02.000\tINFO\t\t==> {\"code\":\"00000\",\"msg\":\"success\",\"requestTime\":1700000000000,\"data\":{\"orderId\":\"882\",\"price\":\"1.234\",\"state\":\"filled\"}}",
    ]);
    assert!(
        text.contains("WS_API 17 => 200 orderId=871 price=1.2300 NEW <ордер 1>"),
        "{text}"
    );
    assert!(
        text.contains("==> 00000 orderId=882 price=1.234 filled"),
        "{text}"
    );
    assert!(!text.contains("982.1") && !text.contains("requestTime"));
}

/// A replacement needs the order on each leg. Futures metadata must not defeat compaction.
#[test]
fn log_multiple_order_replies() {
    let text = log_text(&[
        "10:00:00.000\tINFO\t\tWS_API 9 => {\"status\":200,\"result\":{\"orderId\":451,\"avgPrice\":\"1.23\",\"price\":\"1.234\",\"cumQty\":\"25\",\"cumQuote\":\"23\",\"reduceOnly\":true,\"closePosition\":false,\"positionSide\":\"SHORT\",\"stopPrice\":\"0\",\"workingType\":\"MARK_PRICE\",\"priceProtect\":false,\"origType\":\"LIMIT\",\"status\":\"FILLED\"}}",
        "10:00:00.001\tINFO\t\tWS_API 10 => {\"status\":200,\"result\":{\"cancelResult\":\"SUCCESS\",\"newOrderResult\":\"SUCCESS\",\"cancelResponse\":{\"orderId\":451,\"status\":\"CANCELED\"},\"newOrderResponse\":{\"orderId\":452,\"price\":\"1.245\",\"status\":\"NEW\",\"fills\":[]}}}",
    ]);
    assert!(
        text.contains("WS_API 9 => 200 orderId=451 price=1.234 FILLED"),
        "{text}"
    );
    assert!(
        text.contains(
            "WS_API 10 => 200 cancel orderId=451 CANCELED new orderId=452 price=1.245 NEW"
        ),
        "{text}"
    );
}

/// A success-like field in a warning, error, partial response or malformed row proves nothing.
#[test]
fn log_unusual_and_failed_replies() {
    for msg in [
        r#"WS_API 17 => {"status":400,"error":{"code":-7,"msg":"slow"}}"#,
        r#"WS_API 17 => {"status":400,"result":{"orderId":8}}"#,
        r#"==> {"code":"40001","msg":"success","data":{"orderId":"88"}}"#,
        r#"WS_API 17 => {"status":200,"result":{"cancelResult":"SUCCESS","newOrderResult":"FAILURE","cancelResponse":{"orderId":7},"newOrderResponse":{"orderId":8}}}"#,
        r#"WS_API 17 => {"status":200,"result":{"orderId":8,"error":"partial"}}"#,
        r#"==> {"code":"00000","msg":"failure","data":{"orderId":"88"}}"#,
        r#"==> {"code":"00000","msg":"success","data":[{"orderId":7}]}"#,
        r#"WS_API 17 => {"status":200,"result":{"orderId":8}} trailing evidence"#,
        r#"WS_API 17 => {"status":200,"result":{"orderId":8},"status":403}"#,
    ] {
        let line = format!("10:00:00.000\tINFO\t\t{msg}");
        assert!(log_text(&[&line]).contains(msg), "{msg}");
    }
    let warning = "10:00:00.000\tWARN\t\tWS_API 17 => {\"status\":200,\"result\":{\"orderId\":8}}";
    let odd = "an unusual line with no clock";
    let text = log_text(&[warning, odd]);
    assert!(text.contains(&warning.replace('\t', "  ")), "{text}");
    assert!(text.ends_with(odd), "{text}");
}

/// Both endpoints are core-local without a measurement, even when the raw seconds look plausible.
#[test]
fn unmeasured_trade_is_never_on_the_utc_timeline() {
    for name in ["trade", "deal"] {
        let mut i = case(name);
        let trade = match &mut i.origin {
            Origin::TradeRow(trade) | Origin::Deal { trade, .. } => trade,
            _ => unreachable!(),
        };
        trade.offset_secs = None;
        let report = file(name, &i);
        assert_eq!(
            report
                .text
                .matches("по часам ядра, часы ядра не сверены")
                .count(),
            2
        );
        let measured = file(name, &case(name));
        assert!(measured.text.contains("часы ядра +0 с к UTC"));
        assert!(!measured.text.contains("часы ядра не сверены"));
    }
}

/// A partial entry must never read as either an empty or a completed fill.
#[test]
fn tiny_partial_entries_remain_partial() {
    assert_eq!(
        entry_fill("BuySet", 0.04),
        "вход исполнен <0.1 %, остаток >99.9 %"
    );
    assert_eq!(
        entry_fill("BuySet", 99.96),
        "вход исполнен >99.9 %, остаток <0.1 %"
    );
}

/// Repeated ordinals are local to the group window that published the panel.
#[test]
fn another_group_cannot_claim_the_press() {
    let mut i = case("hidden");
    let table = i.table.as_mut().unwrap();
    table.copy = Some(2);
    table.in_press_window = Some(false);
    i.charts.push(Chart {
        in_press_window: Some(true),
        copy: Some(2),
        core: 3,
        coin: Some("XALPHA".into()),
        retaken_ms: None,
        updated_ms: None,
        absent: vec![82],
    });
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let text = compose(&i, &mut cleaner, &[]).text;
    assert!(!text.contains("Таблица при нажатии"));
    assert!(text.contains("Таблица «Ордера, 2-я копия» в другом окне"));
    assert!(text.contains("График, 2-я копия в окне нажатия, Ядро 3"));
}

/// The object, warnings and per-table counts must not silently revert to registration order.
#[test]
fn panel_ordinals_survive_composition() {
    let mut i = case("hidden");
    i.table.as_mut().unwrap().copy = Some(2);
    i.origin = Origin::OrderRow {
        order: Order {
            uid: 3,
            copy: Some(PanelCopy::Orders(2)),
            ..Default::default()
        },
        price: None,
        state: None,
    };
    i.charts.push(Chart {
        in_press_window: None,
        copy: Some(3),
        core: 3,
        coin: Some("XALPHA".into()),
        retaken_ms: None,
        updated_ms: None,
        absent: vec![82],
    });
    let display = DisplayFacts {
        other_panels: vec![PanelFacts {
            table: TableFacts {
                copy: Some(1),
                kind: Some(OrderKind::Emulated),
                rows: vec![TableRow {
                    uid: 3,
                    shown: Some(2),
                    hidden: Some(3),
                    ..Default::default()
                }],
                ..Default::default()
            },
            filters: vec![],
        }],
        ..Default::default()
    };
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let words = clean_words(&i, &mut cleaner);
    let text = with_display(&i, &mut cleaner, &[], &words, &display).text;
    let object = text
        .split_once("ОТКРЫТО ИЗ")
        .unwrap()
        .1
        .split_once("ЯДРА")
        .unwrap()
        .0;
    assert!(object.contains("Ордера, 2-я копия"));
    assert!(text.contains("Ордера, 1-я копия: скрыто 3"));
    assert!(text.contains("Ордера, 2-я копия: 2 ордера скрыты"));
    assert!(text.contains("Таблица при нажатии: Ордера, 2-я копия"));
    let extra = text.split_once("Таблица «Ордера, 1-я копия»").unwrap().1;
    assert!(extra.contains("вид эмуляторные") && extra.contains("в таблице 2, скрыто 3"));
    assert!(text.contains("График, 3-я копия, Ядро 3, при нажатии: линия (82)"));
    let mut trade = case("trade");
    let Origin::TradeRow(row) = &mut trade.origin else {
        unreachable!()
    };
    row.order.copy = Some(PanelCopy::Report(2));
    assert!(
        compose(&trade, &mut cleaner, &[])
            .text
            .contains("Отчёт, 2-я копия")
    );
}

/// Independent windows and a later capture must not rewrite the incident or imply a remote count.
#[test]
fn pictured_markets_and_published_tables_stay_separate() {
    let mut i = case("hidden");
    i.origin = Origin::StatusBar;
    i.cores[0].open = Some(0);
    i.cores[0].emulator = Some(0);
    i.system.screens.push(Screen {
        pixels: None,
        scale: None,
        main: None,
    });
    i.charts.push(Chart {
        in_press_window: None,
        copy: None,
        core: 8,
        coin: Some("SOL".into()),
        retaken_ms: Some(at(11, 25, 0)),
        updated_ms: None,
        absent: vec![111],
    });
    let mut facts = DisplayFacts {
        chart_core: Some(3),
        status_window: Some(Window::Orders { grouped: true }),
        ..Default::default()
    };
    facts.other_panels.push(PanelFacts {
        filters: vec![],
        table: TableFacts {
            rows: vec![TableRow {
                uid: 3,
                hidden: Some(1),
                hidden_by: Some(Filter::Kind(OrderKind::Real)),
                only_store: vec![22],
                only_panel: vec![23],
                ..Default::default()
            }],
            ..Default::default()
        },
    });
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let words = clean_words(&i, &mut cleaner);
    let text = with_display(&i, &mut cleaner, &[], &words, &facts).text;
    for label in [
        "у терминала",
        "0  неизвестно",
        "График показывает Ядро 3",
        "отдельное окно «Ордера · группа», без объекта",
        "Ядро 3, при нажатии",
        "Ядро 8, повторный снимок 11:25:00",
        "линия (111)",
        "таблица 2: скрыто 1",
        "(22) только у терминала",
        "(23) только в данных панели",
        "размер неизвестен",
    ] {
        assert!(text.contains(label), "{label}");
    }
    assert!(!text.contains("Объект отчёта"));
}

/// Drive the actual disk and memory paths with independent launch evidence.
fn file(name: &str, input: &ReportInput) -> Report {
    let dir = tempfile::tempdir().unwrap();
    let mut r = run();
    let mut memory = Vec::new();
    if name == "core_log" {
        r.facts.entries.push(runs::Fact::LogFile {
            uid: 3,
            file: "CORE_A".into(),
            from: r.start,
            to: None,
        });
        std::fs::write(
            dir.path().join("2026-12-27_CORE_A.log"),
            "14:17:58.004\tINFO\t\t(48190) SOLUSDT position opened side=short\n",
        )
        .unwrap();
    }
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
    let mut launches = Vec::new();
    if name == "update" {
        let mut old = run();
        old.id = "before".into();
        old.state = runs::State::Clean;
        old.labels = 0;
        old.last_alive = r.start - 1;
        launches.push(runs::PreviousRun {
            id: old.id.clone(),
            run: Some(old),
            crash: None,
        });
    }
    launches.push(runs::PreviousRun {
        id: "run".into(),
        run: Some(r),
        crash: None,
    });
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let blocks = logs::collect_in(
        dir.path(),
        &input.logs,
        &launches,
        Some("run"),
        &memory,
        budget(input, &mut cleaner),
        |s, l| clean_record(&mut cleaner, s, l),
        |_, _| {},
    );
    compose(input, &mut cleaner, &blocks)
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
    let last = if name == "core_log" {
        "Лог ядра 3"
    } else {
        "Лог терминала"
    };
    assert_eq!(report.sections.last().unwrap().title, last);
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
    no_cores, no_disk, update, second, empty, order, trade, fault, core_log
);

/// Both replica and archive identifiers survive final cleaning independently of the task.
#[test]
fn trade_identity_survives_the_final_file() {
    let mut input = case("trade");
    let Origin::TradeRow(trade) = &mut input.origin else {
        panic!("trade fixture")
    };
    trade.newrecid = Some(34678);
    trade.report_uid = Some(8623450123456789);
    let text = file("trade", &input).text;
    assert!(text.contains("newrecid     34678"));
    assert!(text.contains("report_uid   8623450123456789"));
    let Origin::TradeRow(trade) = &mut input.origin else {
        unreachable!()
    };
    trade.newrecid = None;
    trade.report_uid = Some(0);
    let text = file("trade", &input).text;
    assert!(text.contains("newrecid     неизвестно"));
    assert!(text.contains("report_uid   неизвестно"));
}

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

/// The faulting image and stack images must both lose private names but keep their offsets.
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
    event.frames = vec![
        "private/HiddenModule +0x01234".into(),
        r"private\nvwgf2umx.dll+0x1A2B".into(),
    ];
    event.location = Some(r"private\HiddenModule+0xABCD".into());
    let mut cleaner = Cleaner::new(clean::KnownValues {
        servers: vec!["HiddenModule".into()],
        ..Default::default()
    })
    .unwrap();
    let text = compose(&i, &mut cleaner, &[]).text;
    assert!(text.contains("nvwgf2umx.dll+0x1A2B"));
    assert!(text.contains("<адрес>+0x01234"));
    assert!(text.contains("место        <адрес>+0xABCD, поток"));
    assert!(text.contains("at instruction 0x00007FF6A1BA4F2C (<адрес>+0xABCD)"));
    assert!(!text.contains("HiddenModule"));
    assert!(!text.contains("private"));
}

/// A jump outside every image has an instruction address even when the handler has a module.
#[test]
fn windows_instruction_without_location() {
    let mut i = case("windows");
    let event = i
        .last_crash
        .as_mut()
        .unwrap()
        .crash
        .native
        .as_mut()
        .unwrap();
    event.location = None;
    event.address = Some("0".into());
    let text = file("windows", &i).text;
    assert!(text.contains("место        0x0000000000000000, поток"));
    assert!(text.contains("at instruction 0x0000000000000000\n"));
    assert!(text.contains("0: moonterminal+0xC1180"));
}

/// A partial fill must keep the live bid visible without disclosing either quantity.
#[test]
fn partly_filled_order() {
    let mut i = case("order");
    let Origin::OrderRow { state, .. } = &mut i.origin else {
        unreachable!()
    };
    *state = Some(OrderState::Entry {
        phase: "BuySet",
        percent: 30.,
    });
    assert_eq!(
        file("order", &i).text,
        include_str!("order.txt").trim_end().replace(
            "вход исполнен 0 %, остаток 100 %",
            "вход исполнен 30 %, остаток 70 %"
        )
    );
}

/// A later core's outage must precede every disabled stream and less severe observation.
#[test]
fn notes_rank_observations_across_cores() {
    let mut i = case("order");
    let c = &mut i.cores[0];
    c.feed_on = Some(false);
    c.drops.count = 1;
    c.ping_ms = Some(500);
    c.loss_percent = Some(3);
    for (uid, link) in [
        (4, Link::Connecting),
        (5, Link::Offline),
        (6, Link::Disabled),
    ] {
        i.cores.push(CoreFacts {
            uid,
            link: Some(link),
            ..Default::default()
        });
    }
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let notes = notes::render(&i, None, None, None, &mut cleaner, &[]);
    let mut lines = notes.lines().skip(1);
    for expected in [
        "Ядро 4       идёт подключение",
        "Ядро 5       нет связи",
        "Ядро 6       подключение выключено",
        "поток ордеров выключен",
        "про остальные 4 неизвестно",
        "связь рвалась 1 раз",
        "потери 3 %",
        "пинг 500 мс",
    ] {
        assert!(lines.next().unwrap().contains(expected), "{expected}");
    }
    assert_eq!(lines.next(), None);
}

/// Unknown or balanced table counts and measurements below threshold cannot justify warnings.
#[test]
fn notes_need_known_discrepancies() {
    let mut i = case("order");
    i.cores[0].loss_percent = Some(2);
    i.cores[0].ping_ms = Some(499);
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    for shown in [None, Some(7), Some(usize::MAX)] {
        i.table.as_mut().unwrap().rows[0].shown = shown;
        assert!(
            notes::render(&i, None, None, None, &mut cleaner, &[])
                .ends_with("явных отклонений не видно, таблицы ниже")
        );
    }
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
            if expected.starts_with("client/src/") {
                Field::Code(expected.into())
            } else {
                Field::ForCleaner(expected.into())
            }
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
    let report = compose(&i, &mut cleaner, &[]);
    assert_eq!(report.text.matches("EXCHANGE_LONG_").count(), 60);
    assert!(report.text.contains("10060"));
    assert!(report.text.contains(&format!("{}…", "я".repeat(7999))));
    assert!(report.text.contains("… ещё 54"));
    assert!(report.text.contains("Ядро 1       ещё 145"));
    assert_eq!(report.text.matches("впервые увидел").count(), 5 + 96);
    assert!(report.text.len() < 3_000_000);
    assert_eq!(report.sections.len(), 1);
}

/// An oversized head is still previewable, with a valid final UTF-8 byte range.
#[test]
fn head_alone_exceeds_limit() {
    let mut i = input();
    i.system.os = Some("я".repeat(1_501_000));
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let report = compose(&i, &mut cleaner, &[]);
    assert!(report.text.len() <= 3_000_000);
    assert!(report.text[report.sections[0].range.clone()].ends_with("… файл урезан"));
}

/// A refusal or an unknown gap cannot silently turn into a complete or disabled log.
#[test]
fn unavailable_sources_have_one_explanation_each() {
    use logs::{CoverageState, Reason};
    let blocks: Vec<_> = [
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
    let report = compose(&input(), &mut cleaner, &blocks);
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
    let text = compose(&i, &mut cleaner, &[block]).text;
    assert!(text.contains("07:52 (UTC-3:30)"));
    assert_eq!(text.matches("10:58:10 .. 11:09:40").count(), 2);
    assert!(text.contains("выброшено 18 204 строки"));
    assert!(text.contains("убрано 11 строк, похожих на секрет"));
    assert_eq!(text.matches("защищённые строки со старого края").count(), 2);
}

/// The snapshot and retained logs must outlive the UI call that starts collection.
#[test]
fn worker_owns_all_inputs() {
    /// Reject borrowed handles or thread-local state at compile time.
    fn transferable<T: Send + 'static>() {}
    transferable::<ReportInput>();
    transferable::<Vec<LogBlock>>();
}

/// Rejoining the preview must reproduce every byte even at a cut inside a scalar.
fn preview(report: &Report) {
    assert!(report.text.len() <= 3_000_000);
    let slices = report
        .sections
        .iter()
        .map(|s| &report.text[s.range.clone()])
        .collect::<Vec<_>>();
    assert_eq!(slices.join("\n\n\n"), report.text);
}

/// An edit cannot consume the newest row of any previously complete log.
#[test]
fn edited_words_keep_all_sources() {
    let mut i = input();
    i.words = "ok".into();
    let mut launch = run();
    for uid in 1..=2 {
        i.logs.cores.push(crate::problem_report::tests::source(
            uid,
            "UNIT",
            &mut launch,
        ));
    }
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let cap = budget(&i, &mut cleaner);
    let blocks: Vec<_> = [
        logs::Source::Terminal,
        logs::Source::Core(1),
        logs::Source::Core(2),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, source)| {
        let records = (0..cap / 3 / 2000)
            .map(|row| logs::CleanRecord {
                at_ms: CLICK,
                text: format!("{index}:{row:04} {}", "я".repeat(996)),
                dropped_bytes: 0,
                memory: false,
                receipt: false,
            })
            .collect();
        LogBlock {
            source,
            records,
            state: logs::CoverageState::Whole,
            notes: logs::Notes {
                offset_secs: Some(0),
                ..Default::default()
            },
        }
    })
    .collect();
    let size = blocks.iter().map(LogBlock::bytes).sum::<usize>();
    assert!((2_940_000..=cap).contains(&size));
    for words in ["ok".into(), "я".repeat(8000), "🟢".repeat(8000)] {
        i.words = words;
        assert_eq!(cap, budget(&i, &mut cleaner));
        let report = compose(&i, &mut cleaner, &blocks);
        preview(&report);
        assert!(report.text.contains(&i.words));
        assert_eq!(report.sections.len(), 4);
        assert_eq!(report.text.matches("полный").count(), 1);
        assert_eq!(
            report.text.matches("всё, что дошло до терминала").count(),
            2
        );
        for (index, (block, section)) in blocks.iter().zip(&report.sections[1..]).enumerate() {
            let (_, rows) = report.text[section.range.clone()].split_once('\n').unwrap();
            let rows = if index == 0 {
                rows.strip_prefix("Строки без уровня — INFO.\n").unwrap()
            } else {
                rows
            };
            assert!(
                rows.lines()
                    .eq(block.records.iter().map(|r| r.text.as_str()))
            );
        }
    }
}

/// A tiny remainder moves the cut marker into the preceding section, otherwise it gets its own.
#[test]
fn cut_before_or_inside_the_next_section() {
    for size in [2_999_999, 3_000_001] {
        let mut r = Report::default();
        assert!(r.append("head", "abc"));
        let body = format!("x{}", "я".repeat((size - 7) / 2));
        if r.append("log", &body) {
            assert_eq!(r.text.len(), 2_999_999);
            assert!(!r.append("next", "lost"));
        }
        assert_eq!(r.sections.len(), 2);
        preview(&r);
        assert!(r.text.ends_with("… файл урезан"));
    }
}

/// A single large build must not overflow Rust's width or pad the other rows to its size.
#[test]
fn oversized_foreign_cell() {
    let mut i = case("compact");
    i.cores[0].build = Some("я".repeat(70_000));
    i.cores.push(CoreFacts {
        uid: 8,
        exchange: Some("а".repeat(65)),
        ..Default::default()
    });
    let text = file("compact", &i).text;
    for ch in ["я", "а"] {
        assert!(text.contains(&format!("{}…", ch.repeat(63))));
    }
    assert!(text.len() < 5000);
}

/// Private names may coincide with product labels. No caption can supply a private group name.
#[test]
fn fixed_words_survive_vocabulary_collisions() {
    let mut i = case("hidden");
    i.table.as_mut().unwrap().rows[0].hidden_by = Some(Filter::Strategy);
    i.origin = case("trade").origin;
    i.system.windows = vec![
        Window::Main {
            mode: crate::config::presets::PresetMode::Manual,
            layout: Layout::Personal,
        },
        Window::Orders { grouped: true },
    ];
    let mut cleaner = Cleaner::new(clean::KnownValues {
        groups: vec!["BTC".into()],
        coins: vec!["BTC".into()],
        strategies: ["LONG", "реальные", "все", "светлая", "русский"]
            .into_iter()
            .enumerate()
            .map(|(n, word)| (3, n as u64, word.into()))
            .collect(),
        ..Default::default()
    })
    .unwrap();
    let report = compose(&i, &mut cleaner, &[]);
    for expected in [
        "сторона      LONG",
        "фильтром «стратегия: есть»",
        "вид реальные",
        "происхождение все",
        "тема светлая, русский",
        "главное (MANUAL, свой пресет), Ордера · группа",
    ] {
        assert!(report.text.contains(expected), "{expected}");
    }
    assert!(!report.text.contains("BTC"));
}

/// An unresolved panic precedes the abort without proving what caused it.
#[test]
fn aborted_panic_owns_the_origin() {
    let mut i = case("panic");
    let crash = &mut i.last_crash.as_mut().unwrap().crash;
    crash.panics[0].sequence = 2;
    crash.panics[0].aborted = true;
    crash.panics.push(runs::Incident {
        at: at(11, 19, 39),
        sequence: 1,
        text: Some("first cause".into()),
        location: Some("client/src/root.rs:1:2".into()),
        ..Default::default()
    });
    crash.count = 2;
    crash.native = fixtures::crash("windows").crash.native;
    i.pressed_at += 86_400_000;
    i.system.crashes_in_day = CrashCount::Exact(0);
    let text = file("panic", &i).text;
    assert!(text.contains("27.12 11:19:40, паника"));
    assert!(text.contains("место        moon-ui-gpui/src/panels/report/rows.rs:218:31"));
    assert!(text.contains("earlier unresolved panic at client/src/root.rs:1:2: first cause"));
    assert!(!text.contains("за сутки одно"));
}

/// Neither a handler frame nor the signal address proves the fault site on macOS.
#[test]
fn different_revision_and_foreign_frame() {
    let mut i = case("linux");
    let facts = i.last_crash.as_mut().unwrap();
    facts.run.as_mut().unwrap().build = "abcdef123".into();
    facts.posix_system = Some(PosixSystem::MacOs);
    facts
        .crash
        .native
        .as_mut()
        .unwrap()
        .frames
        .insert(0, "other +0x40".into());
    let text = file("linux", &i).text;
    assert!(text.contains("место        неизвестно, стек ниже, главный поток"));
    assert!(text.contains("0: other+0x40"));
    assert!(text.contains("отчёт мог сделать сам macOS"));
    assert!(text.contains("release_base=неизвестно moonui=неизвестно"));
}

/// Only retained core records warrant a pointer to a previous run's log.
#[test]
fn previous_run_with_core_log() {
    let i = case("frozen");
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let mut block = LogBlock {
        source: logs::Source::Core(1),
        state: logs::CoverageState::NoLines,
        notes: Default::default(),
        records: Vec::new(),
    };
    assert!(
        compose(&i, &mut cleaner, std::slice::from_ref(&block))
            .text
            .contains("связь и ордера неизвестны")
    );
    block.state = logs::CoverageState::Whole;
    block.notes.offset_secs = Some(0);
    block.records.push(logs::CleanRecord {
        at_ms: at(11, 17, 58),
        text: "started".into(),
        dropped_bytes: 0,
        memory: false,
        receipt: false,
    });
    let report = compose(&i, &mut cleaner, &[block]);
    assert!(
        report
            .text
            .contains("обрывов не записано, смотри лог ниже; ордера неизвестны")
    );
    assert!(report.text.contains("==== ЛОГ ядро 1"));
}

/// Stopping observation does not establish recovery or a continuing outage.
#[test]
fn stopped_observation_in_both_runs() {
    let mut i = case("compact");
    i.cores[0].drops.count = 1;
    i.cores[0].drops.drops.push(LinkDrop {
        lost_ms: CLICK - 3000,
        back_ms: None,
        ended_ms: Some(CLICK - 1000),
    });
    let mut r = run();
    r.facts.entries.push(runs::Fact::LinkDrop {
        uid: 3,
        from: CLICK - 3000,
        to: Some(CLICK - 1000),
        observation_ended: Some(true),
    });
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    for origin in [
        Origin::StatusBar,
        Origin::Frozen {
            since: CLICK,
            run: Box::new(r),
        },
    ] {
        i.origin = origin;
        let text = compose(&i, &mut cleaner, &[]).text;
        assert!(text.contains("наблюдение остановлено в 11:22:15"));
        assert!(!text.contains("ещё не восстановлена"));
        assert!(!text.contains("связь и ордера неизвестны"));
    }
    i.origin = Origin::Frozen {
        since: CLICK,
        run: Box::new(run()),
    };
    assert!(
        compose(&i, &mut cleaner, &[])
            .text
            .contains("связь и ордера неизвестны")
    );
}

/// Only both memory thresholds together warrant a warning, with exact comparisons at the boundary.
#[test]
fn memory_growth_thresholds() {
    let mut i = input();
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    for (start, end, expected) in [
        (1434, 1435, false),
        (1000, 1511, false),
        (2049, 2561, false),
        (2048, 2560, true),
    ] {
        i.memory = vec![
            MemorySample {
                at: CLICK - 5000,
                rss_mb: start,
            },
            MemorySample {
                at: CLICK,
                rss_mb: end,
            },
        ];
        assert_eq!(
            compose(&i, &mut cleaner, &[]).text.contains("выросла"),
            expected
        );
    }
}

/// A busy core cannot evict other findings, and a release keeps its coin across the detail cut.
#[test]
fn repeated_receipts_leave_room_for_other_observations() {
    let mut i = case("compact");
    let h = &mut i.cores[0].history;
    h.complete_from_ms = Some(CLICK - 1_043_000);
    h.events.push(HistoryEvent {
        at_ms: CLICK - 1000,
        kind: EventKind::Waiting {
            uid: 31,
            coin: "SOLUSDT".into(),
            created_ms: None,
        },
    });
    for uid in 100..200 {
        h.events.push(HistoryEvent {
            at_ms: CLICK - 500,
            kind: EventKind::FirstSeen {
                uid,
                coin: "SOL".into(),
                created_ms: at(23, 50, 0) - 86_400_000,
                with_new_market: false,
                skew_ms: Some(0),
            },
        });
    }
    h.events.push(HistoryEvent {
        at_ms: CLICK,
        kind: EventKind::Released {
            uid: 31,
            coin: "SOLUSDT".into(),
        },
    });
    let other = case("windows");
    i.survived_panics = other.survived_panics;
    i.memory = other.memory;
    i.freezes = other.freezes;
    i.system.ram_mb = Some(32678);
    let text = file("compact", &i).text;
    let (notes, _) = text.split_once("\nЯДРА").unwrap();
    assert!(notes.contains("ордер (196) SOL открыт на ядре в 26.12 23:50:00"));
    assert!(!notes.contains("ордер (195)"));
    assert!(notes.find("ещё 96").unwrap() < notes.find("выросла с").unwrap());
    for expected in ["ещё 96", "терминал поймал сбой", "замер на", "выросла с"]
    {
        assert!(notes.contains(expected));
    }
    assert!(text.contains("история за 17 мин 23 с"));
    assert!(text.contains("больше не ждёт рынок  1   SOLUSDT (31)"));
    assert!(text.contains("16 потоков, 32 ГБ"));
}

/// Losing an order from the local set does not establish a cancellation on the exchange.
#[test]
fn removed_order_is_only_a_local_observation() {
    let mut i = case("waiting");
    i.cores[0].history.events.push(HistoryEvent {
        at_ms: CLICK,
        kind: EventKind::Removed { uid: 48201 },
    });
    assert!(
        file("waiting", &i)
            .text
            .contains("ордер (48201) пропал из набора терминала")
    );
}

/// Log headings, disk switches and the last response can all predate the click.
#[test]
fn log_times_cross_midnight() {
    let mut i = case("silent");
    i.pressed_at = at(0, 10, 0);
    i.logs.until_utc_ms = i.pressed_at;
    let last = at(23, 55, 0) - 86_400_000;
    let block = LogBlock {
        source: logs::Source::Core(4),
        state: logs::CoverageState::DiskOff,
        notes: logs::Notes {
            disk_on_from: Some(last - 60_000),
            disk_off_from: Some(last),
            last_ms: Some(last),
            offset_secs: Some(0),
            ..Default::default()
        },
        records: vec![logs::CleanRecord {
            at_ms: last,
            text: "ok".into(),
            dropped_bytes: 0,
            memory: false,
            receipt: false,
        }],
    };
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let text = compose(&i, &mut cleaner, &[block]).text;
    for expected in [
        "26.12 23:40:00 .. 00:10:00 UTC",
        "включена с 26.12 23:54:00",
        "выключена с 26.12 23:55:00",
        "последняя строка в 26.12 23:55:00",
    ] {
        assert!(text.contains(expected), "{expected}");
    }
}

/// Ring-only rows still need a clock warning. Each independent loss must be named.
#[test]
fn coverage_explains_clock_and_owner_gaps() {
    let block = LogBlock {
        source: logs::Source::Core(3),
        state: logs::CoverageState::Cut,
        notes: logs::Notes {
            memory_lines: 1,
            outside_writer: 1234,
            clock_ran_back: true,
            disk_off_from: Some(CLICK),
            disk_on_from: Some(CLICK - 5000),
            unresolved_near_window: 7,
            ownership_unproven: true,
            ..Default::default()
        },
        records: vec![logs::CleanRecord {
            at_ms: CLICK,
            text: "ok".into(),
            dropped_bytes: 0,
            memory: false,
            receipt: false,
        }],
    };
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let text = compose(&input(), &mut cleaner, &[block]).text;
    assert_eq!(text.matches("часы ядра не сверены").count(), 2);
    for expected in [
        "строк без известного источника: 1 234",
        "часы переведены назад",
        "включена с 11:22:11",
        "выключена с 11:22:16",
        "без подтверждённого времени: 7",
        "чей это лог, не доказано",
    ] {
        assert!(text.contains(expected), "{expected}");
    }
}

/// Wrapped secrets must pass the cleaner as a single record, including continuation lines.
#[test]
fn multiline_record_is_cleaned_before_export() {
    let mut cleaner = Cleaner::new(clean::KnownValues {
        secrets: vec!["AmberRune".into()],
        ..Default::default()
    })
    .unwrap();
    for source in [logs::Source::Terminal, logs::Source::Core(1)] {
        let line = clean_record(
            &mut cleaner,
            source,
            "11:00:00.000\tINFO\tapp\tstart Amber\n  Rune end",
        )
        .unwrap();
        assert!(line.contains("start") && line.contains("end"));
        assert!(!line.contains("Amber") && !line.contains("Rune"));
    }
}
