//! Orders after filtering. Never infer the queue length from the difference between counts.

use super::*;

/// Never derive an exported panel title from display strings or persistence ids.
pub(super) fn caption(copy: PanelCopy) -> String {
    let (panel, n) = match copy {
        PanelCopy::Orders(n) => ("Ордера", n),
        PanelCopy::Report(n) => ("Отчёт", n),
        PanelCopy::Chart(n) => ("График", n),
    };
    format!("{panel}, {n}-я копия")
}

/// Preserve the original wording for a window with a single chart host.
fn chart_label(copy: Option<usize>) -> String {
    copy.map_or_else(|| "График".into(), |n| caption(PanelCopy::Chart(n)))
}

/// Two groups can both have a second copy, so an ordinal alone is ambiguous.
pub(super) fn location(pressed: Option<bool>) -> &'static str {
    match pressed {
        Some(true) => " в окне нажатия",
        Some(false) => " в другом окне",
        None => "",
    }
}

/// Missing per-core counts differ from a closed table.
pub(super) fn row(input: &ReportInput, uid: u64) -> Option<&TableRow> {
    input.table.as_ref()?.rows.iter().find(|r| r.uid == uid)
}

/// Names are part of the report, never vocabulary matches.
fn kind(value: OrderKind) -> &'static str {
    match value {
        OrderKind::All => "все",
        OrderKind::Real => "реальные",
        OrderKind::Emulated => "эмуляторные",
    }
}

/// Source and execution mode are independent filters.
fn source(value: OrderSource) -> &'static str {
    match value {
        OrderSource::All => "все",
        OrderSource::Auto => "авто",
        OrderSource::Manual => "ручные",
    }
}

/// Describe the active predicate without its private operand.
pub(super) fn hidden_by(filter: Filter) -> String {
    match filter {
        Filter::Cores => "ядра: выбраны".into(),
        Filter::Group => "группа: своя".into(),
        Filter::Kind(k) => format!("вид: {}", kind(k)),
        Filter::Coin => "монета: есть".into(),
        Filter::Strategy => "стратегия: есть".into(),
        Filter::Source(s) => format!("происхождение: {}", source(s)),
        Filter::CurrentMarket => "только текущий рынок".into(),
    }
}

/// Each population has its own emulator count, including orders still waiting for a market.
fn order_count(total: Option<usize>, emulator: Option<usize>) -> String {
    let mut count = number(total, "");
    if emulator != Some(0) && (total.is_some() || emulator.is_some()) {
        count.push_str(&format!(", из них эмулятор {}", number(emulator, "")));
    }
    count
}

/// Show filter names and presence only, never masks or private group names.
pub(super) fn render(input: &ReportInput, cleaner: &mut Cleaner) -> String {
    let mut rows = vec![
        [
            "№",
            "поток",
            "обновлены",
            "у терминала",
            "ждут рынок",
            "в таблице",
            "скрыли фильтры",
        ]
        .map(String::from),
    ];
    for c in &input.cores {
        let r = row(input, c.uid);
        let count = |n| {
            if input.table.is_some() {
                number(n, "")
            } else {
                "–".into()
            }
        };
        let waiting = c.history.waiting.as_ref();
        let updated = c.history.last_order_set_ms.map_or_else(
            || UNKNOWN.to_owned(),
            |at| duration(input.pressed_at.saturating_sub(at)),
        );
        rows.push([
            c.uid.to_string(),
            flag(c.feed_on, "вкл", "выкл"),
            updated,
            order_count(c.open, c.emulator),
            order_count(waiting.map(|w| w.count), waiting.map(|w| w.emulator)),
            count(r.and_then(|r| r.shown)),
            count(r.and_then(|r| r.hidden)),
        ]);
    }
    let mut lines = vec![
        input
            .table
            .as_ref()
            .filter(|t| t.in_press_window != Some(false))
            .and_then(|t| t.copy)
            .map_or_else(
                || "ОРДЕРА".into(),
                |n| {
                    format!(
                        "ОРДЕРА\n  Таблица при нажатии: {}",
                        caption(PanelCopy::Orders(n))
                    )
                },
            ),
        grid([2, 7, 9, 20, 10, 9, 14], &[2, 3, 4, 5, 6], rows),
    ];
    if let Some(t) = &input.table {
        describe(&mut lines, t);
        differences(&mut lines, t);
    } else {
        lines.push("  Таблица «Ордера» не открыта, считать нечего".into());
    }
    for chart in &input.charts {
        let label = format!(
            "{}{}",
            chart_label(chart.copy),
            location(chart.in_press_window)
        );
        let when = chart.retaken_ms.map_or_else(
            || "при нажатии".into(),
            |at| format!("повторный снимок {}", moment(at, input.pressed_at)),
        );
        lines.push(format!(
            "  {label} {}, Ядро {}, {when}: линии ордеров обновлены в {}",
            quote(cleaner, chart.coin.as_deref()),
            chart.core,
            chart
                .updated_ms
                .map_or_else(|| UNKNOWN.into(), |at| moment(at, input.pressed_at))
        ));
        for task in &chart.absent {
            let prefix = if chart.copy.is_some() || chart.in_press_window.is_some() {
                format!("{label}, ")
            } else {
                String::new()
            };
            lines.push(format!("  {prefix}Ядро {}, {when}: линия ({task}) есть, в списке ордеров терминала такого ордера нет", chart.core));
        }
    }
    lines.join("\n")
}

/// All panels use identical public names for their filters.
fn describe(lines: &mut Vec<String>, t: &TableFacts) {
    let place = if t.in_press_window.is_some() {
        location(t.in_press_window).trim_start().to_owned()
    } else {
        flag(t.detached, "в отдельном окне", "в главном окне")
    };
    let label = t
        .copy
        .map_or_else(|| "Ордера".into(), |n| caption(PanelCopy::Orders(n)));
    lines.push(format!(
        "  Таблица «{label}» {place}, с учётом фильтров, а не то, что влезло на экран"
    ));
    lines.push(format!(
        "  Фильтры: ядра {}, группа {}, вид {}, монета {}, стратегия {},",
        flag(t.all_cores, "все", "выбраны"),
        flag(t.own_group, "своя", "все"),
        t.kind.map_or(UNKNOWN, kind),
        flag(t.coin_mask, "есть", "нет"),
        flag(t.strategy_mask, "есть", "нет")
    ));
    lines.push(format!(
        "           происхождение {}, только текущий рынок {}",
        t.source.map_or(UNKNOWN, source),
        flag(t.current_market, "да", "нет")
    ));
}

/// Keep the union count separate from overlapping reasons and from every other panel.
pub(super) fn display(facts: &DisplayFacts, primary: Option<&TableFacts>) -> Option<String> {
    let mut lines = Vec::new();
    if let Some(uid) = facts.target {
        lines.push(format!("  Объект отчёта: Ядро {uid}"));
        if let Some(picked) = facts.picked.filter(|p| *p != uid) {
            lines.push(format!("  Выбрано: Ядро {picked}"));
        }
    }
    if let Some(uid) = facts.chart_core {
        lines.push(format!(
            "  {} показывает Ядро {uid}",
            chart_label(facts.chart_copy)
        ));
    }
    if let Some(current) = &facts.current_order {
        let state = match current {
            CurrentOrder::Completed => "задача завершена".into(),
            CurrentOrder::Missing => "в терминале такого ордера сейчас нет".into(),
            CurrentOrder::Present(OrderState::Entry { phase, percent }) => {
                format!("{phase}, {}", entry_fill(phase, *percent))
            }
            CurrentOrder::Present(OrderState::PositionOpen) => "позиция открыта".into(),
        };
        lines.push(format!("  Сейчас по номеру задачи: {state}"));
    }
    let explain = |lines: &mut Vec<String>, counts: &[(u64, Filter, usize)]| {
        let mut filters = group::Filters::default();
        for &(uid, filter, count) in counts {
            filters.add(uid, Some(filter), count);
        }
        for (subject, detail) in filters.lines(group::Place::Detail) {
            let separator = if subject.ends_with(": ") { "" } else { ", " };
            lines.push(format!("  {subject}{separator}{detail}"));
        }
    };
    if let Some((table, n)) = primary
        .filter(|_| !facts.filters.is_empty())
        .and_then(|table| table.copy.map(|n| (table, n)))
    {
        lines.push(format!(
            "  {}{}:",
            caption(PanelCopy::Orders(n)),
            location(table.in_press_window)
        ));
    }
    explain(&mut lines, &facts.filters);
    for panel in &facts.other_panels {
        describe(&mut lines, &panel.table);
        differences(&mut lines, &panel.table);
        for row in &panel.table.rows {
            lines.push(format!(
                "  Ядро {}, в таблице {}, скрыто {}",
                row.uid,
                number(row.shown, ""),
                number(row.hidden, "")
            ));
        }
        explain(&mut lines, &panel.filters);
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Equal totals may conceal a replacement between publication and the press.
fn differences(lines: &mut Vec<String>, table: &TableFacts) {
    for row in &table.rows {
        for (place, ids) in [
            ("только в данных панели", &row.only_panel),
            ("только у терминала", &row.only_store),
        ] {
            for id in ids {
                lines.push(format!("  Ядро {}, задача ({id}) {place}", row.uid));
            }
        }
    }
}
