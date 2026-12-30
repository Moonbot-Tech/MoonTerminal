//! Receipt facts from the feed. A time difference alone does not establish a fault.

use super::*;
use crate::problem_report::history::{EventKind, HistoryEvent, Unwatched};

const EVENTS: usize = 96;

/// Do not round a partial observation up to a full half hour.
pub(super) fn coverage(ms: Option<i64>, gaps: &[Unwatched], click: i64) -> String {
    let mut span = match ms {
        None => "время наблюдения неизвестно".into(),
        Some(ms) if ms >= 60_000 && ms % 60_000 == 0 => {
            let n = (ms / 60_000) as u64;
            format!("за {n} {}", plural(n, ["минуту", "минуты", "минут"]))
        }
        Some(ms) if ms >= 60_000 => format!("за {} мин {} с", ms / 60_000, ms / 1000 % 60),
        Some(ms) => format!("за {} с", ms / 1000),
    };
    span.push_str(&intervals(gaps, click));
    span
}

/// These intervals qualify the duration even when no events were received.
fn intervals(gaps: &[Unwatched], click: i64) -> String {
    let mut span = String::new();
    for gap in gaps {
        span.push_str(&format!(
            ", без потока {} .. {}",
            moment(gap.from_ms, click),
            moment(gap.to_ms, click)
        ));
    }
    span
}

/// Include the core's raw wall clock and the terminal's UTC receipt time together.
pub(super) fn receipt(event: &HistoryEvent, click: i64, cleaner: &mut Cleaner) -> Option<String> {
    let EventKind::FirstSeen {
        uid,
        coin,
        created_ms,
        with_new_market,
        skew_ms,
    } = &event.kind
    else {
        return None;
    };
    let mut text = format!(
        "ордер ({uid}) {} открыт на ядре в {} (часы ядра), терминал впервые увидел его в {}",
        quote(cleaner, Some(coin)),
        moment(*created_ms, click),
        moment(event.at_ms, click)
    );
    if *with_new_market {
        text.push_str(", в той же пачке пришёл новый рынок");
    }
    if skew_ms.is_none() {
        text.push_str(", часы ядра не сверены");
    }
    Some(text)
}

/// History preserves each interruption. Only a finding can also cite the current queue.
pub(super) fn interruption(
    event: &HistoryEvent,
    click: i64,
    cleaner: &mut Cleaner,
    times: u64,
    queue: Option<&Waiting>,
) -> Option<String> {
    let EventKind::WaitInterrupted {
        uid,
        coin,
        since_ms,
    } = &event.kind
    else {
        return None;
    };
    let repeat = if times > 1 {
        let noun = plural(times, ["раз", "раза", "раз"]);
        format!(" {times} {noun}, последний раз")
    } else {
        String::new()
    };
    let outcome = if queue.is_some_and(|q| q.orders.iter().any(|order| order.uid == *uid)) {
        "после переподключения снова ждёт"
    } else {
        "чем кончилось, неизвестно"
    };
    Some(format!(
        "ордер ждал рынок с {}, наблюдение прервано{repeat} в {}, {outcome}: {} ({uid})",
        moment(*since_ms, click),
        moment(event.at_ms, click),
        quote(cleaner, Some(coin))
    ))
}

/// Combine consecutive queue changes from the same observation into one line.
fn queue_line(events: &[HistoryEvent], cleaner: &mut Cleaner) -> String {
    let mut names = Vec::new();
    let mut action = "";
    for event in events {
        match &event.kind {
            EventKind::Waiting { uid, coin, .. } => {
                action = "ждут рынок";
                names.push(format!("{} ({uid})", quote(cleaner, Some(coin))));
            }
            EventKind::Released { uid, coin } => {
                action = if events.len() == 1 {
                    "больше не ждёт рынок"
                } else {
                    "больше не ждут рынок"
                };
                names.push(format!("{} ({uid})", quote(cleaner, Some(coin))));
            }
            _ => {}
        }
    }
    format!("{action:<12}  {}   {}", names.len(), names.join(", "))
}

/// The retained queue can outlive its first appearance in the event ring.
pub(super) fn waiting_names(waiting: &Waiting, cleaner: &mut Cleaner) -> String {
    let mut names = waiting
        .orders
        .iter()
        .map(|w| format!("{} ({})", quote(cleaner, Some(&w.coin)), w.uid))
        .collect::<Vec<_>>();
    if waiting.count > names.len() {
        names.push(format!("ещё {}", waiting.count - names.len()));
    }
    names.join(", ")
}

/// Corresponding blind and grace intervals may start at slightly different times.
/// Keep the two endpoint ranges separate so neither claims a common continuous gap.
fn interval_range(
    rows: &[&CoreFacts],
    click: i64,
    select: impl Fn(&CoreFacts) -> (i64, i64),
) -> String {
    let a = group::limits(rows, |c| select(c).0);
    let b = group::limits(rows, |c| select(c).1);
    let from = group::clock(a, click);
    let until = group::clock(b, click);
    if a.0 == a.1 && b.0 == b.1 {
        format!("{from} .. {until}")
    } else {
        format!("(начало {from}, конец {until})")
    }
}

/// A history without order events can still contain measured gaps or a grace period.
fn heading(rows: &[&CoreFacts], click: i64) -> String {
    let measured = group::limits(rows, |c| c.history.covered_ms(click));
    let span = match measured {
        (Some(lo), Some(hi)) if lo != hi => format!("за {}", group::elapsed((lo, hi))),
        (ms, _) => coverage(ms, &[], click),
    };
    let mut text = format!("история {span}");
    let h = &rows[0].history;
    for i in 0..h.unwatched.len() {
        let when = interval_range(rows, click, |c| {
            let g = c.history.unwatched[i];
            (g.from_ms, g.to_ms)
        });
        text.push_str(&format!(", без потока {when}"));
    }
    for i in 0..h.grace_intervals.len() {
        let when = interval_range(rows, click, |c| {
            let g = c.history.grace_intervals[i];
            (g.from_ms, g.to_ms)
        });
        text.push_str(&format!(
            ", после подключения задержку ордеров не измеряли {when}"
        ));
    }
    text
}

/// Keep the latest events, naming any earlier detail left out of the report.
pub(super) fn render(input: &ReportInput, cleaner: &mut Cleaner) -> Vec<String> {
    let mut sections = Vec::new();
    let mut quiet: Vec<(_, Vec<_>)> = Vec::new();
    let mut gap_only: Vec<(_, Vec<_>)> = Vec::new();
    for c in &input.cores {
        let h = &c.history;
        let waiting = h.waiting.as_ref().filter(|w| w.count != 0);
        let no_events = h.events.is_empty() && waiting.is_none();
        if no_events
            && h.order_gaps.is_empty()
            && h.unwatched.is_empty()
            && h.grace_intervals.is_empty()
        {
            continue;
        }
        if no_events {
            let groups = if h.order_gaps.is_empty() {
                &mut quiet
            } else {
                &mut gap_only
            };
            let shape = (
                h.complete_from_ms.is_some(),
                h.unwatched.len(),
                h.grace_intervals.len(),
                h.order_gaps.len(),
                h.order_gaps
                    .last()
                    .is_some_and(|gap| gap.until_ms.is_none()),
            );
            group::bucket(groups, shape).push(c);
            continue;
        }
        let title = heading(&[c], input.pressed_at);
        let mut lines = vec![format!("ОРДЕРА, Ядро {}, {title}", c.uid)];
        if let Some(queue) = waiting.filter(|_| h.events.is_empty()) {
            lines.push(format!(
                "  при нажатии ждут рынок: {}   {}",
                queue.count,
                waiting_names(queue, cleaner)
            ));
        }
        let omitted = h.events.len().saturating_sub(EVENTS);
        if omitted != 0 {
            lines.push(format!("  … ещё {omitted}"));
        }
        let mut rest = &h.events[omitted..];
        while let Some((event, tail)) = rest.split_first() {
            let at = moment(event.at_ms, input.pressed_at);
            let mut size = 1;
            let detail = match &event.kind {
                EventKind::Waiting { .. } | EventKind::Released { .. } => {
                    size += tail
                        .iter()
                        .take_while(|e| {
                            e.at_ms == event.at_ms
                                && std::mem::discriminant(&e.kind)
                                    == std::mem::discriminant(&event.kind)
                        })
                        .count();
                    queue_line(&rest[..size], cleaner)
                }
                EventKind::WaitInterrupted { .. } => {
                    interruption(event, input.pressed_at, cleaner, 1, None)
                        .unwrap_or_else(|| UNKNOWN.into())
                }
                EventKind::FirstSeen { .. } => {
                    receipt(event, input.pressed_at, cleaner).unwrap_or_else(|| UNKNOWN.into())
                }
                EventKind::Removed { uid } => format!("ордер ({uid}) пропал из набора терминала"),
                EventKind::OrderSetReset { count } => {
                    format!("набор ордеров сброшен, было {count}")
                }
                EventKind::Overslept { ms } => format!("перерыв между опросами {}", duration(*ms)),
                EventKind::FeedStalled { ms } => {
                    format!("обработка потока заняла {}", duration(*ms))
                }
            };
            lines.push(format!("  {at}  {detail}"));
            rest = &rest[size..];
        }
        sections.push(lines.join("\n"));
    }
    for groups in [gap_only, quiet] {
        if groups.is_empty() {
            continue;
        }
        let mut values = group::Values::default();
        for ((_, blind, grace, gaps, active), cores) in groups {
            // Split each corresponding interval against its own earliest start.
            let mut batches = vec![cores];
            for index in 0..blind + grace + usize::from(gaps != 0) {
                let start = |c: &&CoreFacts| {
                    let h = &c.history;
                    if index < blind {
                        h.unwatched[index].from_ms
                    } else if index < blind + grace {
                        h.grace_intervals[index - blind].from_ms
                    } else {
                        h.order_gaps[gaps - 1].since_ms
                    }
                };
                batches = batches
                    .into_iter()
                    .flat_map(|rows| group::outages(rows, start, |c| c.uid))
                    .collect();
            }
            for batch in batches {
                let mut title = heading(&batch, input.pressed_at);
                if gaps > 0 {
                    title.push_str(&format!(
                        ", предупреждений о возможных пропусках в ордерах: {gaps}"
                    ));
                    if batch.len() > 1 {
                        let times =
                            group::limits(&batch, |c| c.history.order_gaps[gaps - 1].since_ms);
                        let state = if active {
                            "действует с"
                        } else {
                            "началось в"
                        };
                        title.push_str(&format!(
                            ", последнее {state} {}",
                            group::clock(times, input.pressed_at)
                        ));
                    }
                }
                values.separate(batch.iter().map(|c| c.uid).collect(), title);
            }
        }
        let (subject, detail) = values.subject();
        sections.push(if subject.is_empty() {
            format!("ОРДЕРА, {detail}")
        } else {
            format!("ОРДЕРА, {}, {detail}", subject.trim_end_matches(": "))
        });
    }
    sections
}
