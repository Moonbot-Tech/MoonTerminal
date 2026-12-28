//! The attached object and its own timeline. Do not mix builds across restarts.

use super::*;
use crash_text::Platform;

/// A build hash alone does not establish a release base unless the launches match.
fn build(input: &ReportInput, run: Option<&runs::RunRecord>, cleaner: &mut Cleaner) -> String {
    let Some(run) = run else {
        return UNKNOWN.into();
    };
    let same = input.system.build.as_ref() == Some(&run.build)
        && !run.build.is_empty()
        && !matches!(run.build.as_str(), "?" | "unknown");
    if same {
        format!(
            "та же, {}",
            system::version(
                Some(&run.build),
                input.system.release_base.as_deref(),
                cleaner
            )
        )
    } else {
        quote(cleaner, Some(&run.build))
    }
}

/// Task and side precede both the order and the trade details.
fn order_fields(lines: &mut Vec<String>, order: &Order, cleaner: &mut Cleaner) {
    lines.push(key(
        "задача",
        order
            .task
            .map_or_else(|| UNKNOWN.into(), crate::applog::task_marker),
    ));
    lines.push(key("сторона", quote(cleaner, order.side.as_deref())));
}

/// A numeric strategy id is safe even when its private name is a common word.
fn strategy(order: &Order) -> String {
    key(
        "стратегия",
        order
            .strategy
            .map_or_else(|| UNKNOWN.into(), |id| format!("Стратегия {id}")),
    )
}

/// Report only native fields the writer reached.
fn crash(
    lines: &mut Vec<String>,
    facts: &CrashFacts,
    event: &runs::Incident,
    cleaner: &mut Cleaner,
) {
    let thread = flag(facts.main_thread, "главный", "не главный");
    if facts.crash.native.is_none() {
        lines.push(key("место", field(cleaner, crash_text::location(event))));
        lines.push(key(
            "поток",
            if facts.main_thread.is_some() {
                thread
            } else {
                quote(cleaner, event.thread.as_deref())
            },
        ));
        return;
    }
    let place = event
        .address
        .as_ref()
        .and_then(|v| v.parse::<u64>().ok())
        .map_or_else(|| UNKNOWN.into(), |v| format!("0x{v:016X}"));
    let tid = event
        .thread
        .as_ref()
        .and_then(|v| v.parse::<u64>().ok())
        .map_or_else(|| UNKNOWN.into(), |v| format!("0x{v:X}"));
    lines.push(key("место", format!("{place}, поток {tid} ({thread})")));
    if facts.platform == Platform::Windows {
        lines.push(key(
            "дамп",
            match event.dump.as_deref() {
                Some("written") => "есть, лежит у трейдера и сюда не вложен",
                Some("failed") => "не удалось записать",
                _ => UNKNOWN,
            },
        ));
    }
}

/// Display details only for the object that actually opened this report.
pub(super) fn render(
    input: &ReportInput,
    attached: Option<&(&CrashFacts, runs::Incident)>,
    cleaner: &mut Cleaner,
) -> String {
    let mut lines = vec!["ОТКРЫТО ИЗ".into()];
    match &input.origin {
        Origin::StatusBar => lines.push("  главное окно, без объекта".into()),
        Origin::Hotkey { window } => lines.push(format!(
            "  {}, горячая клавиша",
            quote(cleaner, window.as_deref())
        )),
        Origin::CoreFault {
            uid,
            reason,
            last_line_ms,
        } => {
            lines.push(format!("  карточка сбоя, Ядро {uid}"));
            lines.push(key("причина", quote(cleaner, reason.as_deref())));
            lines.push(key(
                "последнее",
                last_line_ms.map_or_else(
                    || UNKNOWN.into(),
                    |at| format!("{}, строка лога ядра", time(at)),
                ),
            ));
        }
        Origin::OrderRow {
            order,
            price,
            state,
        } => {
            lines.push(format!(
                "  строка ордера, Ядро {}, {}",
                order.uid,
                quote(cleaner, order.coin.as_deref())
            ));
            order_fields(&mut lines, order, cleaner);
            lines.push(key("цена", quote(cleaner, price.as_deref())));
            lines.push(key("размер", "<сумма>"));
            lines.push(strategy(order));
            lines.push(key("состояние", quote(cleaner, state.as_deref())));
        }
        Origin::TradeRow(trade) | Origin::Deal { trade, .. } => {
            let uid = trade.order.uid;
            let coin = quote(cleaner, trade.order.coin.as_deref());
            lines.push(if matches!(input.origin, Origin::TradeRow(_)) {
                format!("  строка Отчёта, Ядро {uid}, {coin}")
            } else {
                format!("  окно сделки {coin}, Ядро {uid}")
            });
            order_fields(&mut lines, &trade.order, cleaner);
            lines.push(key(
                "открыта",
                trade.opened.map_or_else(|| UNKNOWN.into(), time),
            ));
            let clock = trade.offset_secs.map_or_else(
                || "часы ядра не сверены".into(),
                |s| format!("часы ядра {s:+} с к UTC"),
            );
            lines.push(key(
                "закрыта",
                format!(
                    "{}, {clock}",
                    trade.closed.map_or_else(|| UNKNOWN.into(), time)
                ),
            ));
            lines.push(strategy(&trade.order));
            if let Origin::Deal { display: d, .. } = &input.origin {
                lines.push(key("на экране", quote(cleaner, d.screen.as_deref())));
                for (k, v) in [
                    ("причина", &d.reason),
                    ("свечи", &d.candles),
                    ("тики", &d.ticks),
                    ("", &d.exchange_ticks),
                ] {
                    if v.is_some() {
                        lines.push(key(k, quote(cleaner, v.as_deref())));
                    }
                }
            }
        }
        Origin::Crash { .. } => {
            lines.push("  первый запуск после падения".into());
            let run = attached.and_then(|(f, _)| f.run.as_ref().filter(|r| r.id == f.crash.id));
            lines.push(key("сборка", build(input, run, cleaner)));
            if let Some((facts, event)) = attached {
                crash(&mut lines, facts, event, cleaner);
            } else {
                lines.push(key("место", UNKNOWN));
            }
        }
        Origin::Frozen { since, run } => {
            lines.push("  первый запуск после зависания".into());
            lines.push(key("сборка", build(input, Some(run), cleaner)));
            lines.push(key(
                "началось",
                format!(
                    "{}, через {} после запуска",
                    time(*since),
                    uptime(since.saturating_sub(run.start))
                ),
            ));
            lines.push(key(
                "на чём",
                quote(
                    cleaner,
                    run.freeze.as_ref().and_then(|f| f.operation.as_deref()),
                ),
            ));
            lines.push(key(
                "конец",
                format!(
                    "последний признак жизни {}, штатного выхода не было",
                    time(run.last_alive)
                ),
            ));
            lines.push(key("чем кончил", UNKNOWN));
        }
    }
    lines.join("\n")
}
