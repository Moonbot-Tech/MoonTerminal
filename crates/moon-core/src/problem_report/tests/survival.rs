//! Cross the complete report boundary with the same private vocabulary in every writer.

use super::*;
use crate::feed::{core_snapshot_label, group_label, preset_label, strat_label};
use crate::problem_report::{
    clean::{Cleaner, KnownValues},
    compose::{budget, clean_record, compose},
    crash_text::Platform,
    freezes::Freeze,
    runs::{CrashRecord, Incident, OpenFreeze},
};
use std::{fs, path::Path, time::Instant};

const LONG: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789AB";
const PRIVATE: &[&str] = &[
    "A»B",
    "A>B",
    LONG,
    "SAMPLE RED",
    "SAMPLE RED 1",
    "sample red",
    "SAMPLE\u{200b} RED",
    "Quiet Falcon",
    "Hidden Desk",
    "Night Kit",
    "Work Zone",
    "Remote Box",
    "login_test",
    "host_test",
    "example.org",
    "192.0.2.31",
    "2001:db8",
    "key_TEST!72",
    "Seed Test!93",
    "09871234",
    "2749.61",
    "7912.46",
    "Secret Folder",
    "PrivateFile",
    "person_test",
    "«Binance»",
    "«1»",
    "core=Binance",
    "core=1 ",
    "unknown_test",
    "pass_TEST!88",
    "AmberRune",
    "RavenStone",
    "Raven Stone",
    "Amber  Rune",
    "Falcon Wing",
    "Falcon\tWing",
    "Removed Fox",
    "01_02_03",
];

/// Prefix collisions, weak names and a delimiter used by the label writer.
fn values() -> KnownValues {
    KnownValues {
        cores: ["Binance", "1", "A»B", LONG, "SAMPLE RED", "SAMPLE RED 1"]
            .into_iter()
            .enumerate()
            .map(|(i, name)| (i as u64 + 1, name.into()))
            .collect(),
        strategies: vec![(3, 73, "Quiet Falcon".into())],
        groups: vec![
            "Hidden Desk".into(),
            "Falcon Wing".into(),
            "01_02_03".into(),
        ],
        own_presets: vec!["Night Kit".into()],
        workspaces: vec!["Work Zone".into()],
        servers: vec!["Remote Box".into()],
        logins: vec!["login_test".into()],
        hosts: vec!["host_test".into()],
        secrets: vec![
            "key_TEST!72".into(),
            "Seed Test!93".into(),
            "AmberRune".into(),
            "RavenStone".into(),
        ],
        exchanges: vec!["Binance".into()],
        coins: vec!["SOL".into()],
        ..Default::default()
    }
}

/// Actual labels, prose, fields, credentials and platform-specific paths.
fn payload() -> Vec<String> {
    let mut rows: Vec<_> = values()
        .cores
        .into_iter()
        .map(|(uid, name)| core_snapshot_label(uid, &name).to_string())
        .collect();
    rows.extend([
        strat_label(Some(73), "Quiet Falcon").to_string(),
        group_label("Hidden Desk").to_string(),
        preset_label("Night Kit").to_string(),
        LONG.into(),
    ]);
    rows.extend(
        [
            "A»B SAMPLE RED 1 Quiet Falcon Hidden Desk Night Kit Work Zone Remote Box",
            "SAMPLE RED 12 lost",
            "sample red",
            "SAMPLE\u{200b} RED",
            "Falcon\tWing",
            "01_02_03",
            "(strategy <Removed Fox>)",
            r"<temp>\Secret Folder\PrivateFile.log",
            "«Binance» «1»",
            "core=Binance",
            "core=1 ",
            "login_test host_test key_TEST!72 Seed Test!93",
            "login=unknown_test: denied",
            "apikey=pass_TEST!88",
            "host=192.0.2.31:4000",
            "https://private.example.org",
            "[2001:db8::1]:4000",
            "chat_id=-10009871234",
            "chat 10009871234",
            "@person_test",
            "price=122 size=2749.61 usd=7912.46",
            "11:22 2749.61 $",
            "$7912.46",
            r"C:\Users\Secret Folder\PrivateFile.log",
            "/home/Secret Folder/PrivateFile.txt",
            r"\\nas\Secret Folder\PrivateFile.db",
            "../Secret Folder/PrivateFile.log",
        ]
        .map(String::from),
    );
    rows
}

/// One dated file per source, with no global path override.
fn disk(
    dir: &Path,
    input: &mut ReportInput,
    own: &str,
    core: &str,
    cores: u64,
) -> runs::PreviousRun {
    let mut r = run();
    fs::write(dir.join("2026-12-27_app.log"), own).unwrap();
    for uid in 1..=cores {
        let label = format!("UNIT_{uid}");
        fs::write(
            dir.join(crate::applog::file_name("2026-12-27", &label)),
            core,
        )
        .unwrap();
        input.logs.cores.push(source(uid, &label, &mut r));
    }
    runs::PreviousRun {
        id: "run".into(),
        run: Some(r),
        crash: None,
    }
}

/// A manual report can include a separate recent crash with an untrusted message.
fn populated(text: &str) -> ReportInput {
    let mut i = input();
    i.words = format!("Binance в прозе, 1 раз\n{text}");
    i.cores.push(CoreFacts {
        uid: 1,
        exchange: Some(text.into()),
        build: Some(text.into()),
        history: crate::problem_report::history::HistorySnapshot {
            waiting: Some(Waiting {
                count: 1,
                emulator: 0,
                orders: vec![WaitingOrder {
                    uid: 82,
                    coin: text.into(),
                }],
            }),
            ..Default::default()
        },
        ..Default::default()
    });
    i.system.os = Some(text.into());
    i.system.windows.push(Window::Deal { coin: text.into() });
    i.system.release_base = Some("Quiet Falcon".into());
    i.system.moon_ui = Some("Hidden Desk".into());
    i.system.build = Some(text.into());
    i.charts.push(Chart {
        in_press_window: None,
        copy: None,
        core: 1,
        retaken_ms: None,
        absent: vec![],
        coin: Some(text.into()),
        updated_ms: Some(CLICK),
    });
    i.table = Some(TableFacts {
        kind: Some(OrderKind::Real),
        source: Some(OrderSource::All),
        rows: vec![TableRow {
            uid: 1,
            hidden: Some(1),
            hidden_by: Some(Filter::Strategy),
            ..Default::default()
        }],
        ..Default::default()
    });
    let event = Incident {
        at: CLICK - 1000,
        location: Some("private/Secret Folder/SAMPLE RED.rs:21:9".into()),
        thread: Some(text.into()),
        text: Some(text.into()),
        frames: vec!["moon_core moon_core::SAMPLE RED".into()],
        ..Default::default()
    };
    i.survived_panics.push(event.clone());
    i.freezes.push(Freeze {
        since: CLICK - 5000,
        end: CLICK - 1000,
        operation: Some(text.into()),
    });
    let mut r = run();
    r.build = text.into();
    i.last_crash = Some(CrashFacts {
        run: Some(r),
        crash: CrashRecord {
            id: "run".into(),
            panics: vec![event],
            count: 1,
            native: None,
        },
        platform: Platform::Windows,
        posix_system: None,
        main_thread: None,
    });
    i
}

/// Every route has distinct fields and therefore a distinct opportunity to leak.
fn origins(text: &str) -> Vec<Origin> {
    let order = || Order {
        chart_market: None,
        copy: None,
        uid: 1,
        coin: Some(text.into()),
        side: Some(Side::Long),
        task: Some(48190),
        strategy: Some(73),
    };
    let trade = || Trade {
        newrecid: None,
        report_uid: None,
        order: order(),
        opened: None,
        closed: None,
        offset_secs: None,
    };
    let mut r = run();
    r.build = text.into();
    r.freeze = Some(OpenFreeze {
        since: CLICK - 5000,
        operation: Some(text.into()),
    });
    vec![
        Origin::StatusBar,
        Origin::Hotkey {
            window: Some(Window::Deal { coin: text.into() }),
        },
        Origin::Deal {
            trade: trade(),
            display: DealDisplay {
                local_screen: Some("PRIVATE_EDITOR_ONLY".into()),
                screen: Some(text.into()),
                failure: Some(text.into()),
                reason: Some(text.into()),
                candles: Some(text.into()),
                ticks: Some(text.into()),
            },
        },
        Origin::OrderRow {
            order: order(),
            price: Some(77717.0),
            state: Some(OrderState::Entry {
                phase: "BuySet",
                percent: 0.,
            }),
        },
        Origin::TradeRow(trade()),
        Origin::CoreFault {
            uid: 1,
            reason: Some(text.into()),
        },
        Origin::Crash { at: CLICK - 1000 },
        Origin::Frozen {
            since: CLICK - 5000,
            run: Box::new(r),
        },
    ]
}

/// Inspect the final bytes, allowing weak names in exactly the hand-written prose example.
fn survivors(vocabulary: KnownValues) -> std::collections::BTreeMap<&'static str, String> {
    let mut cleaner = Cleaner::new(vocabulary).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let rows = payload();
    let text = rows.join("\n");
    let mut i = populated(&text);
    let lines = |target: &str| {
        rows.iter()
            .map(|row| format!("11:17:58.004\tINFO\t{target}\t{row}\n"))
            .collect::<String>()
    };
    let launch = disk(dir.path(), &mut i, &lines("moon_core::feed"), &lines(""), 1);
    i.logs.cores[0].memory.push(crate::feed::CoreLogLine {
        time_ms: CLICK - 500,
        recv_ms: CLICK - 500,
        msg: "ring-core AmberRune Amber\r\nRune".into(),
    });
    let memory = [crate::applog::LogLine {
        ts: "2026-12-27 11:22:15.800".into(),
        level: log::Level::Info,
        target: "moonterminal::startup".into(),
        msg: "ring-terminal\nRavenStone Raven\nStone".into(),
    }];
    let mut found = std::collections::BTreeMap::new();
    for origin in origins(&text) {
        if matches!(origin, Origin::Crash { .. }) {
            let crash = &mut i.last_crash.as_mut().unwrap().crash;
            crash.native = Some(Incident {
                at: CLICK - 1000,
                thread: Some("Quiet Falcon".into()),
                process: Some("working_set=24MiB handles=Hidden Desk".into()),
                location: Some("Remote Box+0x1".into()),
                frames: vec!["folder/Remote Box +0x1234".into()],
                dump: Some("Night Kit".into()),
                ..Default::default()
            });
        }
        i.origin = origin;
        let blocks = logs::collect_in(
            dir.path(),
            &i.logs,
            std::slice::from_ref(&launch),
            Some("run"),
            &memory,
            budget(&i, &mut cleaner),
            |s, l| clean_record(&mut cleaner, s, l),
            |_, _| {},
        );
        let report = compose(&i, &mut cleaner, &blocks);
        assert_eq!(report.sections.len(), 4);
        assert!(report.text.contains("ring-core"));
        assert!(report.text.contains("ring-terminal"));
        if matches!(i.origin, Origin::Crash { .. }) {
            assert!(report.text.contains("NATIVE CRASH"));
            assert!(report.text.contains("+0x1234"));
        }
        assert!(report.text.contains("Binance в прозе, 1 раз"));
        let rest = report.text.replace("Binance в прозе, 1 раз", "");
        for value in PRIVATE.iter().copied().chain(["Binance"]) {
            if let Some(line) = rest.lines().find(|line| line.contains(value)) {
                found.entry(value).or_insert_with(|| line.to_owned());
            }
        }
    }
    found
}

/// Removing the vocabulary must expose private names, otherwise the harness could pass blind.
#[test]
fn empty_vocabulary_exposes_the_control() {
    let found = survivors(Default::default());
    for value in [
        "A»B",
        "SAMPLE RED",
        "SAMPLE RED 1",
        "sample red",
        "Quiet Falcon",
        "Hidden Desk",
        "Night Kit",
        "Work Zone",
        "Remote Box",
        "login_test",
        "host_test",
        "key_TEST!72",
        "AmberRune",
        "RavenStone",
        "«Binance»",
        "«1»",
    ] {
        assert!(
            found.contains_key(value),
            "missing control {value}: {:?}",
            found.keys()
        );
    }
}

/// A missing cleaner pass anywhere must be visible in the clipboard file.
#[test]
fn no_configured_secret_survives() {
    let found = survivors(values());
    assert!(found.is_empty(), "survivors: {found:?}");
}

/// Exactly 3 MB on disk across five actual sources. Each source repeats a single message.
#[test]
#[ignore = "disk to report timing"]
fn three_mb_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    let mut i = input();
    let data = |target: &str| {
        let mut row = format!("11:17:58.004\tINFO\t{target}\tcore 3 «A>B» market=SOLUSDT ");
        // A core's size field consumes the rest of the line. Keep the public payload before it.
        let suffix = " price=123.45 size=2749.61\n";
        row.push_str(&"x".repeat(200 - row.len() - suffix.len()));
        row.push_str(suffix);
        row.repeat(3000)
    };
    let launch = disk(dir.path(), &mut i, &data("moon_core::feed"), &data(""), 4);
    let start = Instant::now();
    let mut cleaner = Cleaner::new(values()).unwrap();
    let blocks = logs::collect_in(
        dir.path(),
        &i.logs,
        &[launch],
        None,
        &[],
        budget(&i, &mut cleaner),
        |s, l| clean_record(&mut cleaner, s, l),
        |_, _| {},
    );
    let report = compose(&i, &mut cleaner, &blocks);
    let elapsed = start.elapsed();
    eprintln!(
        "disk=3000000 sources=5 exported={} elapsed={elapsed:?}",
        report.text.len()
    );
    assert_eq!(report.sections.len(), 6);
    assert!(!report.text.contains("2749.61"));
    assert!(report.text.len() < 30_000);
    assert!(report.text.matches("[x").count() >= 5);
    assert!(report.text.contains("выброшено"));
}
