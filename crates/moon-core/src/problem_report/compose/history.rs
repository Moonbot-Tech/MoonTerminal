//! Receipt facts from the feed. A time difference alone does not establish a fault.

use super::*;
use crate::problem_report::history::{EventKind, HistoryEvent, Unwatched};
use std::collections::HashMap;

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
fn queue_line<'a>(
    events: &'a [HistoryEvent],
    waiting: &mut HashMap<u64, &'a str>,
    cleaner: &mut Cleaner,
) -> String {
    let mut names = Vec::new();
    let mut action = "";
    for event in events {
        match &event.kind {
            EventKind::Waiting { uid, coin, .. } => {
                action = "ждут рынок";
                waiting.insert(*uid, coin);
                names.push(format!("{} ({uid})", quote(cleaner, Some(coin))));
            }
            EventKind::Released { uid } => {
                action = if events.len() == 1 {
                    "больше не ждёт рынок"
                } else {
                    "больше не ждут рынок"
                };
                let coin = quote(cleaner, waiting.remove(uid));
                names.push(format!("{coin} ({uid})"));
            }
            _ => {}
        }
    }
    format!("{action:<12}  {}   {}", names.len(), names.join(", "))
}

/// Keep the latest events, naming any earlier detail left out of the report.
pub(super) fn render(input: &ReportInput, cleaner: &mut Cleaner) -> Vec<String> {
    let mut sections = Vec::new();
    for c in &input.cores {
        let h = &c.history;
        let row = orders::row(input, c.uid);
        let change = row.and_then(|r| r.changed_ms.zip(r.shown));
        if h.events.is_empty()
            && change.is_none()
            && h.unwatched.is_empty()
            && h.grace_intervals.is_empty()
        {
            continue;
        }
        let mut span = coverage(
            h.covered_ms(input.pressed_at),
            &h.unwatched,
            input.pressed_at,
        );
        for grace in &h.grace_intervals {
            span.push_str(&format!(
                ", после подключения задержку ордеров не измеряли {} .. {}",
                moment(grace.from_ms, input.pressed_at),
                moment(grace.to_ms, input.pressed_at)
            ));
        }
        let mut lines = vec![format!("ОРДЕРА, Ядро {}, история {span}", c.uid)];
        let omitted = h.events.len().saturating_sub(EVENTS);
        if omitted != 0 {
            lines.push(format!("  … ещё {omitted}"));
        }
        let mut rest = &h.events[omitted..];
        let mut waiting: HashMap<u64, &str> = HashMap::new();
        // A release can be inside the retained tail even when its wait is not.
        for event in &h.events[..omitted] {
            match &event.kind {
                EventKind::Waiting { uid, coin, .. } => {
                    waiting.insert(*uid, coin);
                }
                EventKind::Released { uid } => {
                    waiting.remove(uid);
                }
                _ => {}
            }
        }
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
                    queue_line(&rest[..size], &mut waiting, cleaner)
                }
                EventKind::FirstSeen { .. } => {
                    receipt(event, input.pressed_at, cleaner).unwrap_or_else(|| UNKNOWN.into())
                }
                EventKind::Removed { uid } => format!("ордер ({uid}) пропал из набора терминала"),
                EventKind::OrderSetReset { count } => {
                    format!("набор ордеров сброшен, было {count}")
                }
                EventKind::ReconcileStarted => "сверка с ядром начата".into(),
                EventKind::ReconcileFinished => "сверка с ядром закончена".into(),
                EventKind::Overslept { ms } => format!("перерыв между опросами {}", duration(*ms)),
                EventKind::FeedStalled { ms } => {
                    format!("обработка потока заняла {}", duration(*ms))
                }
            };
            lines.push(format!("  {at}  {detail}"));
            rest = &rest[size..];
        }
        if let Some((at, n)) = change {
            lines.push(format!(
                "  {}  в таблице     {n}   больше не менялось",
                moment(at, input.pressed_at)
            ));
        }
        sections.push(lines.join("\n"));
    }
    sections
}
