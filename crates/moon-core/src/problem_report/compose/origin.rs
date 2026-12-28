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

/// Task and side precede both the order and the trade details.
fn order_fields(lines: &mut Vec<String>, order: &Order) {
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

/// Only a verified executable name and a numeric offset can replace the raw address.
fn own_offset(frame: &str) -> Option<String> {
    let (module, offset) = frame.rsplit_once("+0x")?;
    let module = module.trim_end().rsplit(['/', '\\']).next()?;
    if !module.eq_ignore_ascii_case("moonterminal")
        && !module.eq_ignore_ascii_case("moonterminal.exe")
    {
        return None;
    }
    let offset = u64::from_str_radix(offset, 16).ok()?;
    Some(format!("moonterminal+0x{offset:X}"))
}

/// Report only native fields the writer reached.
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
    let place = event
        .location
        .as_deref()
        .or_else(|| event.frames.first().map(String::as_str))
        .and_then(own_offset)
        .unwrap_or_else(|| {
            event
                .address
                .as_ref()
                .and_then(|v| v.parse::<u64>().ok())
                .map_or_else(|| UNKNOWN.into(), |v| format!("0x{v:016X}"))
        });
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
) -> String {
    let mut lines = vec!["ОТКРЫТО ИЗ".into()];
    match &input.origin {
        Origin::StatusBar => lines.push("  главное окно, без объекта".into()),
        Origin::Hotkey { window } => lines.push(format!(
            "  {}, горячая клавиша",
            match window {
                Some(Window::Main { .. }) => "главное окно".into(),
                Some(w) => ["отдельное окно «", &system::window(w, cleaner), "»"].concat(),
                None => UNKNOWN.into(),
            }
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
                    |at| format!("{}, строка лога ядра", moment(at, input.pressed_at)),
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
            order_fields(&mut lines, order);
            lines.push(key("цена", number(price.filter(|v| v.is_finite()), "")));
            lines.push(key("размер", "<сумма>"));
            lines.push(strategy(order));
            lines.push(key(
                "состояние",
                match state {
                    Some(OrderState::Unfilled) => "открыт, не исполнен",
                    Some(OrderState::PositionOpen) => "позиция открыта",
                    None => UNKNOWN,
                },
            ));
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
                "открыта",
                trade
                    .opened
                    .map_or_else(|| UNKNOWN.into(), |at| moment(at, input.pressed_at)),
            ));
            let clock = trade.offset_secs.map_or_else(
                || "часы ядра не сверены".into(),
                |s| format!("часы ядра {s:+} с к UTC"),
            );
            lines.push(key(
                "закрыта",
                format!(
                    "{}, {clock}",
                    trade
                        .closed
                        .map_or_else(|| UNKNOWN.into(), |at| moment(at, input.pressed_at))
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
            let run = attached.and_then(|c| c.facts.own_run());
            lines.push(key("сборка", build(input, run, cleaner)));
            if let Some(selected) = attached {
                crash(&mut lines, selected, cleaner);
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
                    "последний признак жизни {}, штатного выхода не было",
                    moment(run.last_alive, input.pressed_at)
                ),
            ));
            lines.push(key("чем кончил", UNKNOWN));
        }
    }
    lines.join("\n")
}
