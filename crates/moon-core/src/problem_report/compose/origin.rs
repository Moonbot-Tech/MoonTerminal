//! The attached object and its own timeline. Do not mix builds across restarts.

use super::*;
use crash_text::Platform;

/// A build hash alone does not establish a release base unless the launches match.
fn build(input: &ReportInput, run: Option<&runs::RunRecord>, cleaner: &mut Cleaner) -> String {
    let Some(run) = run else {
        return UNKNOWN.into();
    };
    if input.system.same_build(run) {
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

/// A copy is identified by its public position when the trader opened the menu.
fn order_fields(lines: &mut Vec<String>, order: &Order) {
    if let Some(copy) = order.copy {
        lines.push(key("панель", orders::caption(copy)));
    }
    lines.push(key(
        "задача",
        order
            .task
            .map_or_else(|| UNKNOWN.into(), crate::applog::task_marker),
    ));
    lines.push(key(
        "сторона",
        match order.side {
            Some(Side::Buy) => "BUY",
            Some(Side::Sell) => "SELL",
            Some(Side::Long) => "LONG",
            Some(Side::Short) => "SHORT",
            None => UNKNOWN,
        },
    ));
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

/// Handler frames and POSIX si_addr cannot identify the faulting instruction.
fn crash(lines: &mut Vec<String>, selected: &Crash<'_>, cleaner: &mut Cleaner) {
    let Crash { facts, event, kind } = selected;
    let thread = flag(facts.main_thread, "главный", "не главный");
    if *kind == runs::Kind::Panic {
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
    let place = match crash_text::native_location(event) {
        Some(place) => field(cleaner, place),
        None if facts.platform == Platform::Posix => {
            if event.frames.is_empty() {
                UNKNOWN.into()
            } else {
                format!("{UNKNOWN}, стек ниже")
            }
        }
        None => event
            .address
            .as_ref()
            .and_then(|v| v.parse::<u64>().ok())
            .map_or_else(|| UNKNOWN.into(), |v| format!("0x{v:016X}")),
    };
    let tid = event
        .thread
        .as_ref()
        .and_then(|v| v.parse::<u64>().ok())
        .map_or_else(|| UNKNOWN.into(), |v| format!("0x{v:X}"));
    if facts.platform == Platform::Windows {
        lines.push(key("место", format!("{place}, поток {tid} ({thread})")));
        let metric = |name| number(crash_text::counter(event.process.as_deref(), name), "");
        lines.push(key(
            "процесс",
            format!(
                "working_set {} МиБ, handles {}, user_objects {}, gdi_objects {}",
                metric("working_set"),
                metric("handles"),
                metric("user_objects"),
                metric("gdi_objects")
            ),
        ));
        lines.push(key(
            "дамп",
            match event.dump.as_deref() {
                Some("written") => "есть, лежит у трейдера и сюда не вложен",
                Some("failed") => "не удалось записать",
                _ => UNKNOWN,
            },
        ));
    } else {
        let thread = flag(facts.main_thread, "главный поток", "фоновый поток");
        lines.push(key("место", format!("{place}, {thread}")));
        let os = match facts.posix_system {
            Some(PosixSystem::Linux) => "Linux",
            Some(PosixSystem::MacOs) => "macOS",
            None => "Linux или macOS",
        };
        lines.push(key(
            "дамп",
            format!("терминал его здесь не пишет, отчёт мог сделать сам {os}"),
        ));
    }
}

/// Display details only for the object that actually opened this report.
pub(super) fn render(
    input: &ReportInput,
    attached: Option<&Crash<'_>>,
    cleaner: &mut Cleaner,
    status_window: Option<&Window>,
) -> String {
    let mut lines = vec!["ОТКРЫТО ИЗ".into()];
    let mut detached =
        |window: &Window| ["отдельное окно «", &system::window(window, cleaner), "»"].concat();
    match &input.origin {
        Origin::Ticker => lines.push("  окно графика, без сделки".into()),
        Origin::StatusBar => match status_window {
            Some(Window::Main { .. }) | None => lines.push("  главное окно, без объекта".into()),
            Some(window) => lines.push(format!("  {}, без объекта", detached(window))),
        },
        Origin::Hotkey { window } => lines.push(format!(
            "  {}, горячая клавиша",
            match window {
                Some(Window::Main { .. }) => "главное окно".into(),
                Some(w) => detached(w),
                None => UNKNOWN.into(),
            }
        )),
        Origin::CoreFault {
            uid,
            reason,
            last_line_ms,
        } => {
            lines.push(format!("  карточка сбоя, Ядро {uid}"));
            lines.push(key("причина", fault_reason(reason.as_deref())));
            if let Some(at) = last_line_ms {
                lines.push(key(
                    "последнее",
                    format!("{}, строка лога ядра", moment(*at, input.pressed_at)),
                ));
            }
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
            order_fields(&mut lines, order);
            lines.push(key("цена", number(price.filter(|v| v.is_finite()), "")));
            lines.push(key("размер", "<сумма>"));
            lines.push(strategy(order));
            match state {
                Some(OrderState::Entry { phase, percent }) => {
                    lines.push(key("фаза", *phase));
                    lines.push(format!("  {}", entry_fill(phase, *percent)));
                }
                Some(OrderState::Unfilled) => lines.push(key("состояние", "открыт, не исполнен")),
                Some(OrderState::PartlyFilled) => {
                    lines.push(key("состояние", "исполнен частично, остаток ещё стоит"))
                }
                Some(OrderState::PositionOpen) => lines.push(key("состояние", "позиция открыта")),
                None => lines.push(key("состояние", UNKNOWN)),
            }
        }
        Origin::TradeRow(trade) | Origin::Deal { trade, .. } => {
            let uid = trade.order.uid;
            let coin = quote(cleaner, trade.order.coin.as_deref());
            lines.push(if matches!(input.origin, Origin::TradeRow(_)) {
                format!("  строка Отчёта, Ядро {uid}, {coin}")
            } else {
                format!("  окно сделки {coin}, Ядро {uid}")
            });
            order_fields(&mut lines, &trade.order);
            lines.push(key(
                "newrecid",
                number(trade.newrecid.filter(|n| *n > 0), ""),
            ));
            lines.push(key(
                "report_uid",
                number(trade.report_uid.filter(|n| *n != 0), ""),
            ));
            let trade_time = |time: Option<i64>| match (time, trade.offset_secs) {
                (Some(at), None) => {
                    format!("{} по часам ядра, часы ядра не сверены", stamp(at, false))
                }
                (Some(at), Some(_)) => moment(at, input.pressed_at),
                (None, _) => UNKNOWN.into(),
            };
            lines.push(key("открыта", trade_time(trade.opened)));
            let mut closed = trade_time(trade.closed);
            if let Some(offset) = trade.offset_secs {
                closed.push_str(&format!(", часы ядра {offset:+} с к UTC"));
            }
            lines.push(key("закрыта", closed));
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
        Origin::Crash { .. } | Origin::AttachedCrash { .. } => {
            lines.push("  запуск после падения".into());
            let run = attached.and_then(|c| c.facts.own_run());
            lines.push(key("сборка", build(input, run, cleaner)));
            if let Some(selected) = attached {
                crash(&mut lines, selected, cleaner);
            } else {
                lines.push(key("место", UNKNOWN));
            }
        }
        Origin::Frozen { since, run } => {
            lines.push("  запуск после зависания".into());
            lines.push(key("сборка", build(input, Some(run), cleaner)));
            lines.push(key(
                "началось",
                format!(
                    "{}, через {} после запуска",
                    moment(*since, input.pressed_at),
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
                    "последний признак жизни {}, нет отметки штатного выхода",
                    moment(run.last_alive, input.pressed_at)
                ),
            ));
            lines.push(key("чем кончил", UNKNOWN));
        }
    }
    lines.join("\n")
}

/// These diagnostic keys are public and have a fixed Russian spelling in the file.
pub(super) fn fault_reason(reason: Option<&str>) -> &'static str {
    match reason.unwrap_or_default() {
        "core_status.restart.status" => "перезапуск",
        "core_run.status_offline" => "нет связи с ядром",
        "status.connecting" => "подключение",
        "core_status.fault.short.no_response" => "нет ответа",
        "core_status.fault.short.unparsed" => "UDP принят",
        "core_status.fault.short.access" => "ключ / доступ",
        "core_status.fault.short.unidentified" => "ядро не представилось",
        "core_status.fault.short.syncing" => "синхронизация",
        "core_status.fault.short.stalled" => "застряло на шаге",
        "core_status.fault.short.aborted" => "остановлено",
        "core_status.fault.short.key_empty" => "ключ не вставлен",
        "core_status.fault.short.key_unparsable" => "не ключ ядра",
        "core_status.fault.short.endpoint_invalid" => "неверный адрес",
        "core_status.fault.short.endpoint_unresolved" => "имя не найдено",
        "core_status.fault.short.local_port" => "локальный порт",
        _ => UNKNOWN,
    }
}
