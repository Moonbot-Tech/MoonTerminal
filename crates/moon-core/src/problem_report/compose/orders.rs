//! Orders after filtering. Never infer the queue length from the difference between counts.

use super::*;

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

/// Show filter names and presence only, never masks or private group names.
pub(super) fn render(input: &ReportInput, cleaner: &mut Cleaner) -> String {
    let mut rows = vec![
        [
            "№",
            "поток",
            "обновлены",
            "открыто",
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
        let mut open = number(c.open, "");
        if c.emulator != Some(0) && (c.open.is_some() || c.emulator.is_some()) {
            open.push_str(&format!(", из них эмулятор {}", number(c.emulator, "")));
        }
        let updated = match (&c.order_age, c.history.last_order_set_ms) {
            (Age::Unknown, Some(at)) => duration(input.pressed_at.saturating_sub(at)),
            (value, _) => age(value),
        };
        rows.push([
            c.uid.to_string(),
            flag(c.feed_on, "вкл", "выкл"),
            updated,
            open,
            number(c.waiting.as_ref().map(Vec::len), ""),
            count(r.and_then(|r| r.shown)),
            count(r.and_then(|r| r.hidden)),
        ]);
    }
    let mut lines = vec![
        "ОРДЕРА".into(),
        grid([2, 7, 9, 20, 10, 9, 14], &[2, 3, 4, 5, 6], rows),
    ];
    if let Some(t) = &input.table {
        let place = flag(t.detached, "в отдельном окне", "в главном окне");
        lines.push(format!(
            "  Таблица «Ордера» {place}, с учётом фильтров, а не то, что влезло на экран"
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
    } else {
        lines.push("  Таблица «Ордера» не открыта, считать нечего".into());
    }
    for chart in &input.charts {
        lines.push(format!(
            "  График {} на картинке: линии ордеров обновлены в {}",
            quote(cleaner, chart.coin.as_deref()),
            chart
                .updated_ms
                .map_or_else(|| UNKNOWN.into(), |at| moment(at, input.pressed_at))
        ));
    }
    lines.join("\n")
}
