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
        let measured = h.covered_ms(input.pressed_at);
        let mut suffix = intervals(&h.unwatched, input.pressed_at);
        for grace in &h.grace_intervals {
            suffix.push_str(&format!(
                ", после подключения задержку ордеров не измеряли {} .. {}",
                moment(grace.from_ms, input.pressed_at),
                moment(grace.to_ms, input.pressed_at)
            ));
        }
        if no_events {
            let groups = if h.order_gaps.is_empty() {
                &mut quiet
            } else {
                suffix.push_str(&format!(
                    ", предупреждений о возможных пропусках в ордерах: {}",
                    h.order_gaps.len()
                ));
                &mut gap_only
            };
            group::bucket(groups, (measured.is_some(), suffix)).push((c.uid, measured));
            continue;
        }
        let span = coverage(measured, &[], input.pressed_at) + &suffix;
        let mut lines = vec![format!("ОРДЕРА, Ядро {}, история {span}", c.uid)];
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
        for ((_, suffix), cores) in groups {
            let times = cores.iter().filter_map(|(_, ms)| *ms);
            let span = match (times.clone().min(), times.max()) {
                (Some(a), Some(b)) if a / 1000 != b / 1000 => {
                    format!("за {}–{} с", a / 1000, b / 1000)
                }
                (ms, _) => coverage(ms, &[], input.pressed_at),
            };
            for (uid, _) in cores {
                values.add(uid, format!("история {span}{suffix}"));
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
