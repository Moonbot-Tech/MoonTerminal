//! Current connection facts, separate from evidence saved by a previous launch.

use super::*;

/// Only saved drops reach the notes. A terminal log alone says nothing about a core.
fn evidence(previous: Option<&runs::RunRecord>, blocks: &[LogBlock], until: i64) -> &'static str {
    let Some(run) = previous else {
        return "связь и ордера неизвестны";
    };
    if run
        .facts
        .entries
        .iter()
        .any(|f| matches!(f, runs::Fact::LinkDrop { .. }))
    {
        "обрывы связи выше; ордера неизвестны"
    } else if !run.facts.omitted
        && blocks.iter().any(|b| {
            matches!(b.source, logs::Source::Core(_))
                && b.notes.offset_secs.is_some()
                && b.records
                    .iter()
                    .any(|r| (run.start..=until).contains(&r.at_ms))
        })
    {
        "обрывов не записано, смотри лог ниже; ордера неизвестны"
    } else {
        "связь и ордера неизвестны"
    }
}

/// A link's age is measured at the click, not at the last market tick.
pub(super) fn render(
    input: &ReportInput,
    cleaner: &mut Cleaner,
    previous: Option<&runs::RunRecord>,
    blocks: &[LogBlock],
) -> String {
    if input.cores.is_empty() {
        return "ЯДРА\n  не настроены".into();
    }
    let mut rows = vec![
        [
            "№",
            "биржа",
            "связь",
            "пинг",
            "потери",
            "возраст рынка",
            "рынки",
            "сборка",
        ]
        .map(String::from),
    ];
    for c in &input.cores {
        let link = match c.link {
            Some(Link::Ready) => c.since_ms.filter(|at| *at <= input.pressed_at).map_or_else(
                || "на связи".into(),
                |at| {
                    let elapsed = input.pressed_at.saturating_sub(at);
                    if elapsed >= 60_000 {
                        format!("на связи {} м", elapsed / 60_000)
                    } else {
                        format!("на связи {}", duration(elapsed))
                    }
                },
            ),
            Some(Link::Silent) => "нет ответа".into(),
            Some(Link::Connecting) => "подключение".into(),
            Some(Link::Offline) => "нет связи".into(),
            Some(Link::Disabled) => "выключено".into(),
            None => UNKNOWN.into(),
        };
        rows.push([
            c.uid.to_string(),
            cell(cleaner, c.exchange.as_deref()),
            link,
            number(c.ping_ms, " мс"),
            number(c.loss_percent, " %"),
            age(&c.market_age),
            flag(c.compact, "Compact", "полный"),
            cell(cleaner, c.build.as_deref()),
        ]);
    }
    let table = grid([2, 9, 12, 6, 6, 14, 10, 6], &[3, 4, 5], rows);
    if failure(input).is_some() {
        let evidence = evidence(previous, blocks, input.logs.until_utc_ms);
        format!("ЯДРА, новый запуск, сейчас\n{table}\n  Перед концом запуска со сбоем: {evidence}")
    } else {
        format!("ЯДРА\n{table}")
    }
}
