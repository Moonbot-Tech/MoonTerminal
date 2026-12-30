//! Combine only comparable observations. The first loss anchors each ten-second window.

use super::*;
use crate::problem_report::link_drops::DropSnapshot;
use group::{clock, limits, outages};

/// A prior run may describe a different fleet. Count all only on an exact match.
fn subject(input: &ReportInput, ids: Vec<u64>) -> String {
    if let [uid] = ids.as_slice() {
        return format!("Ядро {uid}");
    }
    let n = ids.len();
    if n == input.cores.len()
        && input
            .cores
            .iter()
            .all(|c| ids.binary_search(&c.uid).is_ok())
    {
        let noun = plural(n as u64, ["ядро", "ядра", "ядер"]);
        return format!("Все {n} {noun}: ");
    }
    format!("Ядра {}: ", group::ids(&ids))
}

/// Preserve the original precision of a single core, even for long outages.
fn elapsed<T>(batch: &[T], measure: impl Fn(&T) -> i64) -> String {
    if let [row] = batch {
        duration(measure(row))
    } else {
        group::elapsed(limits(batch, measure))
    }
}

/// A missing timestamp never borrows the age of a neighbouring core.
pub(super) fn silent(out: &mut Notes, input: &ReportInput, rows: Vec<(u64, i64)>) {
    for batch in outages(rows, |r| r.1, |r| r.0) {
        let ages = elapsed(&batch, |r| input.pressed_at.saturating_sub(r.1));
        let label = subject(input, batch.iter().map(|r| r.0).collect());
        out.push("!!", &label, || format!("нет ответа {ages}"));
    }
}

/// A known gap ending is not proof of completeness. Never combine it with an open one.
pub(super) fn order_gaps(out: &mut Notes, input: &ReportInput) {
    let click = input.pressed_at;
    let mut groups: Vec<(_, Vec<_>)> = Vec::new();
    let mut older: Vec<(_, Values)> = Vec::new();
    for core in &input.cores {
        let gaps = &core.history.order_gaps;
        let omitted = gaps.len().saturating_sub(HISTORY_PER_CORE);
        for gap in &gaps[omitted..] {
            bucket(&mut groups, gap.until_ms.is_some()).push((core.uid, *gap));
        }
        if omitted != 0 {
            let noun = plural(
                omitted as u64,
                ["предупреждение", "предупреждения", "предупреждений"],
            );
            bucket(&mut older, omitted).add(core.uid, format!("ещё {omitted} {noun} об ордерах"));
        }
    }
    for (closed, rows) in groups {
        for batch in outages(rows, |r| r.1.since_ms, |r| r.0) {
            let label = subject(input, batch.iter().map(|r| r.0).collect());
            let start = clock(limits(&batch, |r| r.1.since_ms), click);
            let when = if closed {
                let end = clock(
                    limits(&batch, |r| r.1.until_ms.unwrap_or(r.1.since_ms)),
                    click,
                );
                format!("с {start} до {end} терминал знал")
            } else {
                format!("с {start} терминал знает")
            };
            out.push(if closed { "!" } else { "!!" }, &label, || {
                format!("{when}, что часть ордеров могла не дойти или устареть")
            });
        }
    }
    for (_, values) in older {
        out.values("…", &values, None);
    }
}

/// Only a current link snapshot can supply the number of losses and measured coverage.
struct Loss<'a> {
    uid: u64,
    from: i64,
    to: Option<i64>,
    stopped: bool,
    current: Option<&'a DropSnapshot>,
}

/// Keep the exact observation span for single cores. Grouped counts are never summed.
fn summary(d: &DropSnapshot, click: i64) -> String {
    let span = history::coverage(d.covered_ms(click), &d.unwatched, click);
    if d.count == 0 {
        return format!("наблюдение {span}");
    }
    let noun = plural(d.count, ["раз", "раза", "раз"]);
    format!("связь рвалась {} {noun} {span}", d.count)
}

/// Durations are paired before taking extrema: subtracting unrelated endpoints distorts the range.
fn links(out: &mut Notes, input: &ReportInput, rows: Vec<Loss<'_>>) {
    let click = input.pressed_at;
    let mut groups: Vec<(_, Vec<_>)> = Vec::new();
    for row in rows {
        bucket(&mut groups, (row.stopped, row.to.is_some())).push(row);
    }
    for ((stopped, ended), rows) in groups {
        for batch in outages(rows, |r| r.from, |r| r.uid) {
            let label = subject(input, batch.iter().map(|r| r.uid).collect());
            let first = &batch[0];
            let start = clock(limits(&batch, |r| r.from), click);
            let mut message = if let Some(d) = first.current {
                let prefix = if batch.len() == 1 {
                    summary(d, click)
                } else {
                    let (lo, hi) = limits(&batch, |r| r.current.map_or(d.count, |s| s.count));
                    let noun = plural(hi, ["раз", "раза", "раз"]);
                    if lo == hi {
                        format!("связь рвалась {hi} {noun}")
                    } else {
                        format!("связь рвалась от {lo} до {hi} раз")
                    }
                };
                format!("{prefix}, последний раз в {start}")
            } else {
                format!("связь прервалась в {start}")
            };
            let mark = if stopped {
                let end = if ended {
                    clock(limits(&batch, |r| r.to.unwrap_or(r.from)), click)
                } else {
                    UNKNOWN.into()
                };
                message.push_str(&format!(", наблюдение остановлено в {end}"));
                "!"
            } else if ended {
                let times = elapsed(&batch, |r| r.to.unwrap_or(r.from).saturating_sub(r.from));
                message.push_str(&format!(" на {times}"));
                "!"
            } else if first.current.is_some() {
                message.push_str(", ещё не восстановлена");
                "!"
            } else {
                message.push_str(", восстановление не записано");
                "!!"
            };
            out.push(mark, &label, || message);
        }
    }
}

/// Link coverage begins at the first Ready. A later blind interval is evidence.
pub(super) fn drops(out: &mut Notes, input: &ReportInput) {
    let mut rows = Vec::new();
    let mut blind = Vec::new();
    let mut unplaced = None;
    for core in &input.cores {
        let d = &core.drops;
        if d.count == 0 {
            if let Some(gap) = d.unwatched.last() {
                let first = d.unwatched.len() == 1
                    && (d.complete_from_ms == Some(gap.to_ms)
                        || d.complete_from_ms.is_none() && gap.to_ms == input.pressed_at);
                if !first {
                    blind.push((core, *gap));
                }
            }
        } else if let Some(last) = d.drops.last() {
            rows.push(Loss {
                uid: core.uid,
                from: last.lost_ms,
                to: last.back_ms.or(last.ended_ms),
                stopped: last.back_ms.is_none() && last.ended_ms.is_some(),
                current: Some(d),
            });
        } else {
            unplaced
                .get_or_insert_with(Values::default)
                .add(core.uid, summary(d, input.pressed_at));
        }
    }
    for batch in outages(blind, |r| r.1.from_ms, |r| r.0.uid) {
        let label = subject(input, batch.iter().map(|r| r.0.uid).collect());
        out.push("!", &label, || {
            if let [(c, _)] = batch.as_slice() {
                return summary(&c.drops, input.pressed_at);
            }
            let start = clock(limits(&batch, |r| r.1.from_ms), input.pressed_at);
            let end = clock(limits(&batch, |r| r.1.to_ms), input.pressed_at);
            format!("последний перерыв потока: начало {start}, конец {end}")
        });
    }
    if let Some(unplaced) = unplaced {
        out.values("!", &unplaced, None);
    }
    links(out, input, rows);
}

/// The saved page records individual outages, without continuous coverage or a total.
pub(super) fn previous_links(out: &mut Notes, input: &ReportInput, run: &runs::RunRecord) {
    let mut rows = Vec::new();
    for fact in &run.facts.entries {
        if let runs::Fact::LinkDrop {
            uid,
            from,
            to,
            observation_ended,
        } = fact
        {
            rows.push(Loss {
                uid: *uid,
                from: *from,
                to: *to,
                stopped: *observation_ended == Some(true),
                current: None,
            });
        }
    }
    links(out, input, rows);
    if run.facts.omitted {
        out.push("!", "Терминал", || {
            "часть наблюдений запуска со сбоем утрачена".into()
        });
    }
}
