//! Large synthetic inventories keep explicit core numbers even when the evidence is folded.
use super::*;

/// A non-contiguous set of ids prevents accidental ranges or row ordinals.
fn fleet() -> ReportInput {
    let mut i = input();
    for uid in (2..=114).step_by(2) {
        let mut c = CoreFacts {
            uid,
            link: Some(Link::Ready),
            ..Default::default()
        };
        let start = CLICK - 16_000;
        let ready = CLICK - 14_000;
        c.history.complete_from_ms = Some(start);
        c.history.unwatched.push(Unwatched {
            from_ms: start,
            to_ms: ready,
        });
        c.drops.complete_from_ms = Some(ready);
        c.drops.unwatched.clone_from(&c.history.unwatched);
        i.cores.push(c);
    }
    i
}

/// The same renderer supplies both the preview and the file.
fn findings(i: &ReportInput) -> String {
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    notes::render(i, None, None, None, &mut cleaner, &[])
}

/// Startup is not an outage. Even unequal observed durations share the common blind interval.
#[test]
fn first_connections_are_quiet() {
    let mut i = fleet();
    i.cores[0].history.complete_from_ms = Some(CLICK - 12_000);
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let report = compose(&i, &mut cleaner, &[]);
    assert!(findings(&i).contains("явных отклонений не видно"));
    let ids = (1..=57)
        .map(|j| (j * 2).to_string())
        .collect::<Vec<_>>()
        .join(", ");
    assert_eq!(report.text.matches("ОРДЕРА, Ядр").count(), 1);
    assert!(report.text.contains(&format!(
        "ОРДЕРА, Ядра {ids}, история за 12–14 с, без потока 11:22:00 .. 11:22:02"
    )));
    i.cores[1].history.unwatched.clear();
    i.cores[1]
        .history
        .grace_intervals
        .push(crate::problem_report::history::GraceInterval {
            from_ms: CLICK - 1000,
            to_ms: CLICK,
        });
    let text = history::render(&i, &mut cleaner);
    assert_eq!(text.len(), 1);
    assert!(text[0].contains("4 (история за 16 с, после подключения"));
    assert_eq!(text[0].matches("без потока").count(), 1);
}

/// Never connected, a blind interval after startup and a recovered drop are separate facts.
#[test]
fn later_gaps_and_unconnected_cores_remain() {
    let mut i = fleet();
    let c = &mut i.cores[0];
    c.link = Some(Link::Connecting);
    c.drops.complete_from_ms = None;
    c.drops.unwatched[0].to_ms = CLICK;
    i.cores[1].drops.unwatched = vec![Unwatched {
        from_ms: CLICK - 3000,
        to_ms: CLICK - 1000,
    }];
    for (index, ago) in [(2, 3000), (3, 3000), (4, 14_000)] {
        let d = &mut i.cores[index].drops;
        d.count = 1;
        d.drops.push(LinkDrop {
            lost_ms: CLICK - ago,
            back_ms: Some(CLICK - 1000),
            ended_ms: None,
        });
    }
    let text = findings(&i);
    assert!(text.contains("!!  Ядро 2       идёт подключение"), "{text}");
    assert!(text.contains("Ядро 4       наблюдение за 12 с, без потока 11:22:13 .. 11:22:15"));
    assert!(text.contains("Ядра 6, 8: связь рвалась"));
    assert_eq!(text.matches("связь рвалась").count(), 2);
    assert_eq!(text.lines().count(), 5);
}

/// Repeated counts must stay per-core in both the findings and the explanation below the table.
#[test]
fn mixed_filter_counts_keep_every_id() {
    let mut i = fleet();
    let mut display = DisplayFacts::default();
    let mut table = TableFacts::default();
    let by = Filter::Kind(OrderKind::Real);
    for c in &mut i.cores {
        let n = match c.uid {
            2 | 4 | 6 => 18,
            8 => 17,
            _ => 2,
        };
        c.open = Some(n);
        table.rows.push(TableRow {
            uid: c.uid,
            shown: Some(0),
            hidden: Some(n),
            hidden_by: Some(by),
            ..Default::default()
        });
        display.filters.push((c.uid, by, n));
    }
    i.table = Some(table);
    let rest = (5..=57)
        .map(|j| (j * 2).to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let expected = format!(
        "Ядра 2, 4, 6 (по 18), 8 (17), {rest} (по 2): ордера скрыты фильтром «вид: реальные»"
    );
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let words = clean_words(&i, &mut cleaner);
    let report = with_display(&i, &mut cleaner, &[], &words, &display);
    assert_eq!(report.text.matches(&expected).count(), 2);
    assert_eq!(findings(&i).lines().count(), 2);
    i.table.as_mut().unwrap().rows.truncate(3);
    assert!(findings(&i).contains("Ядра 2, 4, 6: по 18 ордеров скрыты фильтром «вид: реальные»"));
}

/// Keep network metrics distinct, and order all critical conditions before warnings.
#[test]
fn repeated_conditions_share_only_their_own_reason() {
    let mut i = fleet();
    let mut table = TableFacts::default();
    for c in &mut i.cores {
        c.link = Some(match c.uid % 8 {
            0 => Link::Silent,
            2 => Link::Offline,
            4 => Link::Connecting,
            _ => Link::Disabled,
        });
        c.feed_on = Some(false);
        c.open = Some(5);
        c.ping_ms = Some(if c.uid == 2 { 530 } else { 820 });
        c.loss_percent = Some(5);
        table.rows.push(TableRow {
            uid: c.uid,
            shown: Some(1),
            hidden: Some(0),
            ..Default::default()
        });
    }
    i.table = Some(table);
    let text = findings(&i);
    assert_eq!(text.lines().count(), 9, "{text}");
    for label in [
        "нет ответа",
        "нет связи",
        "идёт подключение",
        "подключение выключено",
        "поток ордеров выключен",
        "про остальные 4 неизвестно",
        "потери 5 %",
        "2 (пинг 530 мс)",
        "114 (пинг 820 мс)",
    ] {
        assert_eq!(text.matches(label).count(), 1, "{text}");
    }
    assert!(text.lines().skip(1).take(6).all(|s| s.starts_with("  !!")));
}

/// An unmeasured display must not acquire its neighbour's scale.
#[test]
fn missing_geometry_is_reported_once() {
    let mut i = input();
    i.system.screens = vec![
        Screen {
            pixels: None,
            scale: None,
            main: Some(false),
        },
        Screen {
            pixels: Some((1600, 900)),
            scale: Some(1.25),
            main: Some(true),
        },
    ];
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let text = compose(&i, &mut cleaner, &[]).text;
    assert!(
        text.contains("размер неизвестен, 1600x900 x1.25 (главное окно)"),
        "{text}"
    );
}

/// A simultaneous client replacement must not turn a missing outcome into a release.
#[test]
fn interrupted_waits_keep_their_own_starts_and_bound_the_findings() {
    let mut i = fleet();
    for c in &mut i.cores {
        c.history.events.push(HistoryEvent {
            at_ms: at(11, 17, 10),
            kind: EventKind::WaitInterrupted {
                uid: 500 + c.uid,
                coin: "XALPHA".into(),
                since_ms: at(11, 14, 2),
            },
        });
    }
    let text = findings(&i);
    assert_eq!(text.matches("наблюдение прервано").count(), 5);
    assert!(text.contains("ещё за 52 ордерами, номера ядер: 12, 14, 16"));
    assert!(text.ends_with("110, 112, 114"));
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let report = compose(&i, &mut cleaner, &[]);
    assert_eq!(report.text.matches("чем кончилось, неизвестно").count(), 62);
    assert!(!report.text.contains("больше не жд"));
    assert!(report.text.contains("ордер ждал рынок с 11:14:02, наблюдение прервано в 11:17:10, чем кончилось, неизвестно: XALPHA (614)"));
    i.cores.truncate(1);
    let h = &mut i.cores[0].history;
    h.events.push(HistoryEvent {
        at_ms: at(11, 18, 0),
        kind: EventKind::Waiting {
            uid: 502,
            coin: "XALPHA".into(),
            created_ms: None,
        },
    });
    h.waiting = Some(Waiting {
        count: 1,
        emulator: 0,
        orders: vec![WaitingOrder {
            uid: 502,
            coin: "XALPHA".into(),
        }],
    });
    let text = findings(&i);
    assert!(text.contains("один ждёт рынок: XALPHA (502)"));
    assert!(text.contains("ждал рынок с 11:14:02, наблюдение прервано в 11:17:10, после переподключения снова ждёт: XALPHA (502)"));
    assert!(!text.contains("чем кончилось, неизвестно"));
    assert!(!text.contains("больше не жд"));
    i.cores[0].history.waiting.as_mut().unwrap().orders[0].uid = 503;
    let text = findings(&i);
    assert!(text.contains("чем кончилось, неизвестно: XALPHA (502)"));
    assert!(!text.contains("после переподключения снова ждёт"));
}

/// Queue details are bounded only in findings. Gap times, missing rows and filters stay independent.
#[test]
fn queued_and_incomplete_orders_fit_a_large_inventory() {
    use crate::problem_report::history::OrderGap;
    let mut i = fleet();
    let mut table = TableFacts::default();
    for c in &mut i.cores {
        if c.uid <= 18 {
            c.history.waiting = Some(Waiting {
                count: 1,
                emulator: 0,
                orders: vec![WaitingOrder {
                    uid: 7000 + c.uid,
                    coin: "XALPHA".into(),
                }],
            });
            c.open = Some(3);
            table.rows.push(TableRow {
                uid: c.uid,
                shown: Some(1),
                hidden: Some(1),
                hidden_by: Some(Filter::Coin),
                ..Default::default()
            });
        }
        if matches!(c.uid, 2 | 20 | 22) {
            c.history.order_gaps.push(OrderGap {
                since_ms: CLICK - 11_000,
                until_ms: Some(CLICK - 9000),
            });
        }
        if matches!(c.uid, 4 | 24 | 26 | 28) {
            c.history.order_gaps.push(OrderGap {
                since_ms: if c.uid == 28 {
                    CLICK - 4000
                } else {
                    CLICK - 5000
                },
                until_ms: None,
            });
        }
    }
    i.table = Some(table);
    let text = findings(&i);
    assert!(text.lines().count() <= 30, "{text}");
    assert_eq!(text.matches("терминал знает").count(), 1);
    assert_eq!(text.matches("терминал знал").count(), 1);
    let active = text
        .find("!!  Ядра 4, 24, 26, 28: с 11:22:11 .. 11:22:12 терминал знает")
        .unwrap();
    let closed = text
        .find("!   Ядра 2, 20, 22: с 11:22:05 до 11:22:07 терминал знал")
        .unwrap();
    assert!(active < closed);
    assert_eq!(text.matches("ждёт рынок: XALPHA").count(), 5);
    assert!(text.contains("ещё на 4 ядрах: 12, 14, 16, 18"));
    assert!(text.contains("16, 18: по 1 ордер скрыт фильтром «монета: есть»"));
    assert!(
        text.contains(
            "16, 18: у терминала 3, в таблице 1, скрыто 1, про оставшийся ордер неизвестно"
        )
    );
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let report = compose(&i, &mut cleaner, &[]);
    assert!(
        report
            .text
            .contains("при нажатии ждут рынок: 1   XALPHA (7018)")
    );
    assert!(report.text.contains("ОРДЕРА, Ядра 20, 22 (история"));
    assert!(report.text.contains("24, 26, 28 (история"));
    assert!(
        report
            .text
            .contains("предупреждений о возможных пропусках в ордерах: 1")
    );
    assert!(report.text.contains("ОРДЕРА, Ядра 30, 32, 34"));
    assert_eq!(
        report
            .sections
            .iter()
            .map(|section| &report.text[section.range.clone()])
            .collect::<Vec<_>>()
            .join("\n\n\n"),
        report.text
    );
}

/// Repeated reconnects do not manufacture extra orders, even outside the five detailed findings.
#[test]
fn eight_interruptions_count_once_per_core_and_order() {
    let mut i = fleet();
    i.cores.truncate(7);
    for c in &mut i.cores {
        for minute in 0..8 {
            c.history.events.push(HistoryEvent {
                at_ms: at(11, 10 + minute, 45),
                kind: EventKind::WaitInterrupted {
                    uid: 700,
                    coin: "XALPHA".into(),
                    since_ms: at(11, 10 + minute, 1),
                },
            });
        }
    }
    let text = findings(&i);
    assert_eq!(
        text.matches("наблюдение прервано 8 раз, последний раз в 11:17:45")
            .count(),
        5
    );
    assert!(text.contains("ещё за 2 ордерами, номера ядер: 12, 14"));
    i.cores.truncate(1);
    let text = findings(&i);
    assert_eq!(text.lines().count(), 2);
    assert!(
        text.contains("ждал рынок с 11:17:01, наблюдение прервано 8 раз, последний раз в 11:17:45")
    );
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let timelines = history::render(&i, &mut cleaner);
    assert_eq!(timelines[0].matches("наблюдение прервано в").count(), 8);
}
