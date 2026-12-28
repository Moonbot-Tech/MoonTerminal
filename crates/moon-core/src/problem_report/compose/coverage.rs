//! One status per source and an in-place marker for each omitted interval.

use super::*;
use logs::{CoverageState, Notes, Omission, Reason, Source};

/// Collector evidence for writer and clock changes within the window.
struct Changes {
    outside_writer: usize,
    clock_ran_back: bool,
    disk_off_from: Option<i64>,
    disk_on_from: Option<i64>,
}

/// Only evidence the collector kept apart names a writer gap or a changed setting.
fn changes(n: &Notes) -> Changes {
    Changes {
        outside_writer: n.outside_writer,
        clock_ran_back: n.clock_ran_back,
        disk_off_from: n.disk_off_from,
        disk_on_from: n.disk_on_from,
    }
}

/// Name each refusal without disclosing a file name or an operating-system error.
fn reason(value: Reason) -> &'static str {
    match value {
        Reason::Shared => "один файл у нескольких ядер",
        Reason::TerminalCollision => "общий файл с терминалом",
        Reason::UnknownWriter => "неизвестно, кто писал файл",
        Reason::Unlabelled => "нет меток запуска",
        Reason::Missing => "файла нет",
        Reason::Permission => "нет доступа",
        Reason::ReadError => "ошибка чтения",
        Reason::NoRunLog => "лога того запуска нет",
    }
}

/// Decimal groups keep large omissions legible.
fn count(n: usize) -> String {
    let digits = n.to_string();
    let mut s = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i != 0 && (digits.len() - i).is_multiple_of(3) {
            s.push(' ');
        }
        s.push(c);
    }
    s
}

/// Keep the same interval and count in the summary and the inline marker.
fn gap(o: &Omission, protected: bool, inline: bool) -> String {
    let prefix = if protected {
        "защищённые строки со старого края, "
    } else {
        ""
    };
    let n = count(o.lines);
    let at = format!("{} .. {}", time(o.from_ms), time(o.to_ms));
    if inline {
        let noun = plural(o.lines as u64, ["строка", "строки", "строк"]);
        format!("        ... {prefix}выброшено {n} {noun}, {at} ...")
    } else {
        let noun = plural(o.lines as u64, ["строки", "строк", "строк"]);
        format!("{prefix}без {n} {noun} {at}")
    }
}

/// Show actual retained memory rows, never the ring capacity.
fn memory(n: usize) -> String {
    if n == 1 {
        "последняя строка этого запуска из памяти".into()
    } else {
        let noun = plural(n as u64, ["строка", "строки", "строк"]);
        format!("последние {n} {noun} этого запуска из памяти")
    }
}

/// Changes of setting and gaps without any writer are distinct from a disabled stream.
fn add_changes(details: &mut Vec<String>, c: Changes) {
    if let Some(at) = c.disk_on_from {
        details.push(format!("запись на диск включена с {}", time(at)));
    }
    if let Some(at) = c.disk_off_from {
        details.push(format!("запись на диск выключена с {}", time(at)));
    }
    if c.clock_ran_back {
        details.push("часы переведены назад".into());
    }
    if c.outside_writer != 0 {
        details.push(format!(
            "строк без известного источника: {}",
            count(c.outside_writer)
        ));
    }
}

/// A single leading status with the observed causes of incomplete coverage.
fn status(input: &ReportInput, block: &LogBlock) -> String {
    let n = &block.notes;
    let mut parts = vec![match block.state {
        CoverageState::Whole => "полный".into(),
        CoverageState::Cut => "урезан".into(),
        CoverageState::StreamOff => "поток выключен".into(),
        CoverageState::DiskOff => "запись на диск выключена".into(),
        CoverageState::Busy => "занят другой программой".into(),
        CoverageState::NoLines => "строк нет, причина неизвестна".into(),
        CoverageState::NotTaken(r) => format!("не взят: {}", reason(r)),
    }];
    if n.memory_lines != 0 {
        parts.push(memory(n.memory_lines));
    }
    if let Some(o) = &n.middle {
        parts.push(gap(o, false, false));
        if let Some(a) = input
            .logs
            .attached
            .filter(|a| block.source == Source::Core(a.uid))
        {
            let marker = crate::applog::task_marker(a.task);
            if n.protected.is_none() && block.records.iter().any(|r| r.text.contains(&marker)) {
                parts.push(format!("строки задачи {marker} оставлены"));
            }
        }
    }
    if let Some(o) = &n.protected {
        parts.push(gap(o, true, false));
    }
    if n.shortened != 0 {
        parts.push(format!("сообщений сокращено: {}", count(n.shortened)));
    }
    if n.unlabelled != 0 {
        if let Some(start) = n.labelled_from {
            let t = time(start);
            parts.push(format!(
                "с {t}, лог до обновления {} не взят",
                t.get(..5).unwrap_or(UNKNOWN)
            ));
        } else {
            parts.push(format!("строк без меток: {}", count(n.unlabelled)));
        }
    }
    if n.read_limit {
        parts.push("достигнут предел чтения".into());
    }
    if n.incomplete != 0 {
        parts.push(format!("незаконченных строк: {}", count(n.incomplete)));
    }
    if n.malformed != 0 {
        parts.push(format!(
            "не удалось разобрать строк: {}",
            count(n.malformed)
        ));
    }
    for &r in &n.skipped_days {
        if block.state != CoverageState::NotTaken(r) && !parts.iter().any(|s| s == reason(r)) {
            parts.push(reason(r).into());
        }
    }
    if n.cleaner_drops != 0 {
        let noun = plural(
            n.cleaner_drops as u64,
            ["строка, похожая", "строки, похожие", "строк, похожих"],
        );
        parts.push(format!(
            "убрано {} {noun} на секрет",
            count(n.cleaner_drops)
        ));
    }
    if let Source::Core(uid) = block.source {
        if n.offset_secs.is_none() && !block.records.is_empty() {
            parts.push("часы ядра не сверены".into());
        }
        if let Some(core) = input.cores.iter().find(|c| c.uid == uid) {
            for gap in &core.history.unwatched {
                if failure(input).is_none() {
                    parts.push(format!(
                        "без потока {} .. {}",
                        time(gap.from_ms),
                        time(gap.to_ms)
                    ));
                }
            }
            if let Some(last) = n
                .last_ms
                .filter(|_| matches!(core.link, Some(Link::Silent)))
            {
                parts.push(format!("последняя строка в {}", time(last)));
            }
        }
    }
    add_changes(&mut parts, changes(n));
    parts.join(", ")
}

/// The period is the requested window even when a particular file covers less.
fn span(req: &logs::LogRequest) -> String {
    let start = req
        .until_utc_ms
        .saturating_sub(req.window_ms.clamp(0, logs::WINDOW_MS));
    format!("{} .. {} UTC", time(start), time(req.until_utc_ms))
}

/// The empty draft makes no claim about logs not yet collected.
pub(super) fn summary(input: &ReportInput, blocks: &[LogBlock]) -> String {
    if blocks.is_empty() {
        return "ЛОГИ\n  неизвестно".into();
    }
    let disk_off = blocks.iter().all(|b| b.state == CoverageState::DiskOff);
    if disk_off && failure(input).is_some() && blocks.iter().all(|b| b.records.is_empty()) {
        return "ЛОГИ\n  Лога того запуска нет: запись на диск была выключена. Выше только то, что записал сам сторож.".into();
    }
    let period = if disk_off {
        String::new()
    } else {
        format!("{}, ", span(&input.logs))
    };
    let mut lines = vec![if blocks
        .iter()
        .any(|b| !b.records.is_empty() || b.notes.middle.is_some() || b.notes.protected.is_some())
    {
        format!("ЛОГИ {period}ниже в этом же файле")
    } else {
        format!("ЛОГИ {}", span(&input.logs))
    }];
    for b in blocks {
        let label = match b.source {
            Source::Terminal => "терминал".into(),
            Source::Core(uid) => format!("ядро {uid}"),
        };
        lines.push(key(&label, status(input, b)));
    }
    lines.join("\n")
}

/// Place each omission at its timestamp, including an interval after the last retained row.
fn body(
    input: &ReportInput,
    block: &LogBlock,
    cleaner: &mut Cleaner,
    expand: bool,
) -> (String, String) {
    let n = &block.notes;
    let mut period = span(&input.logs);
    if n.memory_lines > 0 && n.memory_lines == block.records.len() {
        period = memory(n.memory_lines).replace(" из памяти", ", из памяти");
    } else if let Source::Core(_) = block.source {
        match n.offset_secs {
            Some(0) => {}
            Some(secs) => period.push_str(&format!(", часы ядра {} пересчитаны", offset(secs))),
            None => period = "часы ядра не сверены".into(),
        }
    }
    let (title, source) = match block.source {
        Source::Terminal => ("Лог терминала".into(), "терминал".into()),
        Source::Core(uid) => {
            let ex = input
                .cores
                .iter()
                .find(|c| c.uid == uid)
                .and_then(|c| c.exchange.as_deref());
            (
                format!("Лог ядра {uid}"),
                format!("ядро {uid}, {}", quote(cleaner, ex)),
            )
        }
    };
    let mut text = format!("==== ЛОГ {source}, {period} ====");
    let mut gaps = [(n.middle.as_ref(), false), (n.protected.as_ref(), true)]
        .into_iter()
        .filter_map(|(o, p)| Some((o?, p)))
        .collect::<Vec<_>>();
    gaps.sort_by_key(|(o, _)| o.from_ms);
    let mut gaps = gaps.into_iter().peekable();
    for row in &block.records {
        while let Some((o, p)) = gaps.next_if(|(o, _)| o.from_ms <= row.at_ms) {
            text.push_str(&format!("\n\n{}\n", gap(o, p, true)));
        }
        text.push('\n');
        if expand {
            text.push_str(&row.text.replacen('\t', "  ", 3));
        } else {
            text.push_str(&row.text);
        }
    }
    for (o, p) in gaps {
        text.push_str(&format!("\n\n{}", gap(o, p, true)));
    }
    (title, text)
}

/// Keep tabs when expanding them would consume bytes reserved for protected log records.
pub(super) fn append(
    report: &mut Report,
    input: &ReportInput,
    cleaner: &mut Cleaner,
    blocks: &[LogBlock],
) {
    let expanded = blocks
        .iter()
        .map(|b| b.bytes() + 3 * b.records.len() + 1024)
        .sum::<usize>();
    let expand = expanded <= LIMIT.saturating_sub(report.text.len());
    for block in blocks {
        if block.records.is_empty()
            && block.notes.middle.is_none()
            && block.notes.protected.is_none()
        {
            continue;
        }
        let (title, text) = body(input, block, cleaner, expand);
        if !report.append(&title, &text) {
            break;
        }
    }
}
