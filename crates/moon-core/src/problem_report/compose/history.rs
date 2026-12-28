//! Receipt facts from the feed. A time difference alone does not establish a fault.

use super::*;
use crate::problem_report::history::{EventKind, HistoryEvent, Unwatched};
use std::collections::HashMap;

const EVENTS: usize = 96;

/// Do not round a partial observation up to a full half hour.
pub(super) fn coverage(ms: Option<i64>, gaps: &[Unwatched]) -> String {
    let Some(ms) = ms else {
        return "время наблюдения неизвестно".into();
    };
    let mut span = if ms >= 60_000 && ms % 60_000 == 0 {
        let n = (ms / 60_000) as u64;
        format!("за {n} {}", plural(n, ["минуту", "минуты", "минут"]))
    } else {
        format!("за {} с", ms / 1000)
    };
    for gap in gaps {
        span.push_str(&format!(
            ", без потока {} .. {}",
            time(gap.from_ms),
            time(gap.to_ms)
        ));
    }
    span
}

/// Include the core's raw wall clock and the terminal's UTC receipt time together.
pub(super) fn receipt(event: &HistoryEvent, cleaner: &mut Cleaner) -> Option<String> {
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
        time(*created_ms),
        time(event.at_ms)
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
fn queue_line(
    events: &[HistoryEvent],
    waiting: &mut HashMap<u64, String>,
    cleaner: &mut Cleaner,
) -> String {
    let mut names = Vec::new();
    let mut action = "";
    for event in events {
        match &event.kind {
            EventKind::Waiting { uid, coin, .. } => {
                action = "ждут рынок";
                let coin = quote(cleaner, Some(coin));
                names.push(format!("{coin} ({uid})"));
                waiting.insert(*uid, coin);
            }
            EventKind::Released { uid } => {
                action = "отпущены";
                let coin = waiting.remove(uid).unwrap_or_else(|| UNKNOWN.into());
                names.push(format!("{coin} ({uid})"));
            }
            _ => {}
        }
    }
    format!("{action:<14}{}   {}", names.len(), names.join(", "))
}

/// Keep the latest events, naming any earlier detail left out of the report.
pub(super) fn render(input: &ReportInput, cleaner: &mut Cleaner) -> Vec<String> {
    let mut sections = Vec::new();
    for c in &input.cores {
        let h = &c.history;
        let row = orders::row(input, c.uid);
        let change = row.and_then(|r| r.changed_ms.zip(r.shown));
        if h.events.is_empty() && change.is_none() && h.unwatched.is_empty() {
            continue;
        }
        let span = coverage(h.covered_ms(input.pressed_at), &h.unwatched);
        let mut lines = vec![format!("ОРДЕРА, Ядро {}, история {span}", c.uid)];
        let omitted = h.events.len().saturating_sub(EVENTS);
        if omitted != 0 {
            lines.push(format!("  … ещё {omitted}"));
        }
        let mut rest = &h.events[omitted..];
        let mut waiting = HashMap::new();
        while let Some((event, tail)) = rest.split_first() {
            let at = time(event.at_ms);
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
                    receipt(event, cleaner).unwrap_or_else(|| UNKNOWN.into())
                }
                EventKind::Removed { uid } => format!("ордер ({uid}) удалён"),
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
                time(at)
            ));
        }
        sections.push(lines.join("\n"));
    }
    sections
}
