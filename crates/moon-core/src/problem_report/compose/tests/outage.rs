//! Staggered observations of the same disconnection across independent clients.
use super::*;
use crate::problem_report::history::OrderGap;

const START: i64 = CLICK - 120_000;

/// The first and last client have different delays, both for detection and for recovery.
fn fleet() -> ReportInput {
    let mut i = input();
    for index in 0..57 {
        let start = START + index * 4000 / 56;
        let end = start + (1 + index % 9) * 1000;
        let mut c = CoreFacts {
            uid: 2 * index as u64 + 1,
            link: Some(Link::Ready),
            ..Default::default()
        };
        c.drops.count = 1 + index as u64 % 3;
        c.drops.complete_from_ms = Some(CLICK - 1_800_000);
        c.drops.drops.push(LinkDrop {
            lost_ms: start,
            back_ms: Some(end),
            ended_ms: None,
        });
        c.history.complete_from_ms = c.drops.complete_from_ms;
        c.history.unwatched.push(Unwatched {
            from_ms: start,
            to_ms: end,
        });
        c.history.order_gaps.push(OrderGap {
            since_ms: start,
            until_ms: Some(end),
        });
        i.cores.push(c);
    }
    i.cores.reverse();
    i
}

/// Isolate the findings block from the tabular sections where the same cores recur.
fn findings(i: &ReportInput, previous: Option<&runs::RunRecord>) -> String {
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    notes::render(i, None, previous, None, &mut cleaner, &[])
}

/// An ordinary network outage should require one line per symptom, even with no identical stamps.
#[test]
fn staggered_recovery_keeps_real_count_and_duration_extrema() {
    let mut i = fleet();
    let text = findings(&i, None);
    assert!(text.lines().count() <= 30, "{text}");
    assert_eq!(text.matches("связь рвалась").count(), 1);
    assert_eq!(text.matches("терминал знал").count(), 1);
    assert_eq!(text.matches("Все 57 ядер").count(), 2);
    assert!(
        text.contains("от 1 до 3 раз, последний раз в 11:20:16 .. 11:20:20 на 1–9 с"),
        "{text}"
    );
    assert!(!text.contains("за 30 минут"));
    for c in &mut i.cores {
        c.drops.count = 2;
    }
    assert!(findings(&i, None).contains("Все 57 ядер: связь рвалась 2 раза"));
}

/// A late loss stays exact. Open, recovered and retired links have incompatible outcomes.
#[test]
fn late_loss_and_unresolved_losses_do_not_share_recovery() {
    let mut i = fleet();
    for c in &mut i.cores {
        if c.uid == 1 {
            c.drops.drops[0].lost_ms += 60_000;
            c.drops.drops[0].back_ms = Some(START + 61_000);
        } else if c.uid <= 9 {
            c.drops.drops[0].back_ms = None;
            c.history.order_gaps[0].until_ms = None;
        } else if c.uid <= 13 {
            let d = &mut c.drops.drops[0];
            d.ended_ms = d.back_ms.take();
        }
    }
    let text = findings(&i, None);
    assert_eq!(text.matches("связь рвалась").count(), 4, "{text}");
    assert!(
        text.contains(
            "Ядро 1       связь рвалась 1 раз за 30 минут, последний раз в 11:21:16 на 1 с"
        )
    );
    let down = text
        .lines()
        .find(|line| line.contains("ещё не восстановлена"))
        .unwrap();
    assert!(down.contains("Ядра 3, 5, 7, 9:") && !down.contains(" на "));
    assert_eq!(text.matches("наблюдение остановлено").count(), 1);
    assert_eq!(text.matches("терминал знает").count(), 1);
    assert_eq!(text.matches("терминал знал").count(), 1);
    assert!(!text.contains("Все 57"));
}

/// Inclusive ten seconds from the earliest detection, even in reverse inventory order.
#[test]
fn silence_and_losses_do_not_chain_across_the_boundary() {
    let mut i = fleet();
    i.cores.truncate(4);
    for (c, offset) in i.cores.iter_mut().zip([20_000, 10_001, 10_000, 0]) {
        let start = CLICK - 25_000 + offset;
        c.link = Some(Link::Silent);
        c.since_ms = Some(start);
        let d = &mut c.drops.drops[0];
        d.lost_ms = start;
        d.back_ms = None;
        c.history.order_gaps = vec![OrderGap {
            since_ms: start,
            until_ms: None,
        }];
    }
    let text = findings(&i, None);
    for label in ["нет ответа", "связь рвалась", "терминал знает"]
    {
        assert_eq!(text.matches(label).count(), 2, "{text}");
    }
    assert!(text.contains("Ядра 107, 109: нет ответа 15–25 с"));
    assert!(text.contains("Ядра 111, 113: нет ответа 5–15,0 с"));
}

/// Subsecond jitter matters below one minute only to the precision of the single-core display.
#[test]
fn indistinguishable_endpoints_collapse_at_display_precision() {
    assert_eq!(group::elapsed((15_237, 25_812)), "15,2–25,8 с");
    assert_eq!(group::elapsed((15_210, 15_237)), "15,2 с");
    assert_eq!(
        group::elapsed((1_791_418, 1_799_020)),
        "29 мин 51 с–29 мин 59 с"
    );
    assert_eq!(group::elapsed((1_791_418, 1_791_999)), "29 мин 51 с");
    assert_eq!(group::elapsed((60_001, 60_500)), "1 мин");
}

/// Quiet headings must not repeat all 57 clocks or claim one shared continuous blind interval.
#[test]
fn quiet_outage_keeps_minute_spans_and_clock_bounds() {
    let mut i = fleet();
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    for only_blind in [false, true] {
        if only_blind {
            for c in &mut i.cores {
                c.history.order_gaps.clear();
            }
        }
        let sections = history::render(&i, &mut cleaner);
        assert_eq!(sections.len(), 1);
        let text = &sections[0];
        assert_eq!(text.matches("история за").count(), 1, "{text}");
        assert!(text.contains("история за 29 мин 51 с–29 мин 59 с"));
        assert!(text.contains("начало 11:20:16 .. 11:20:20, конец"));
    }
    for (n, c) in i.cores.iter_mut().enumerate() {
        c.history.unwatched.clear();
        c.history.complete_from_ms = Some(CLICK - if n == 0 { 1_680_000 } else { 1_800_000 });
        c.history.order_gaps.push(OrderGap {
            since_ms: START + n as i64,
            until_ms: None,
        });
    }
    assert!(history::render(&i, &mut cleaner)[0].contains("история за 28–30 мин"));
}

/// A saved page can contain multiple outages on each core, with unrelated recovery delays.
#[test]
fn previous_page_keeps_two_distinct_outages() {
    let mut i = fleet();
    let mut prior = run();
    for c in &i.cores {
        let d = c.drops.drops[0];
        for shift in [60_000, 0] {
            prior.facts.entries.push(runs::Fact::LinkDrop {
                uid: c.uid,
                from: d.lost_ms + shift,
                to: if shift == 0 { d.back_ms } else { None },
                observation_ended: None,
            });
        }
    }
    i.origin = Origin::Crash { at: CLICK };
    let text = findings(&i, Some(&prior));
    assert_eq!(text.matches("связь прервалась").count(), 2, "{text}");
    assert!(text.contains(
        "!!  Все 57 ядер: связь прервалась в 11:21:16 .. 11:21:20, восстановление не записано"
    ));
    assert!(text.contains("!   Все 57 ядер: связь прервалась в 11:20:16 .. 11:20:20 на 1–9 с"));
    i.cores.clear();
    let text = findings(&i, Some(&prior));
    assert!(!text.contains("Все 57"));
    assert!(text.contains("Ядра 1, 3, 5, 7, 9, 11"));
}
