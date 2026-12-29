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
    for (index, ago) in [(2, 4000), (3, 4000), (4, 5000)] {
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
