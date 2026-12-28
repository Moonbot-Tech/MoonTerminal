//! One status per source and an in-place marker for each omitted interval.

use super::*;
use logs::{CoverageState, Notes, Omission, Reason, Source};

use crate::util::fmt::group_thousands;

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

/// Keep the same interval and count in the summary and the inline marker.
fn gap(o: &Omission, protected: bool, inline: bool, click: i64) -> String {
    let prefix = if protected {
        "защищённые строки со старого края, "
    } else {
        ""
    };
    let n = group_thousands(&o.lines.to_string());
    let at = format!("{} .. {}", moment(o.from_ms, click), moment(o.to_ms, click));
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

/// A single leading status with the observed causes of incomplete coverage.
fn status(input: &ReportInput, block: &LogBlock) -> String {
    let click = input.pressed_at;
    let Notes {
        offset_secs,
        memory_lines,
        memory_is_tail: _,
        join_unproven: _,
        receipt_rows: _,
        clock_shifted: _,
        incomplete,
        malformed,
        unlabelled,
        labelled_from,
        between_launches: _,
        commands,
        outside_writer,
        unresolved_near_window,
        ownership_unproven,
        clock_ran_back,
        disk_off_from,
        disk_on_from,
        cleaner_drops,
        ref skipped_days,
        read_limit,
        ref middle,
        ref protected,
        shortened,
        last_ms,
    } = block.notes;
    let mut parts = vec![match block.state {
        CoverageState::Whole => "полный".into(),
        CoverageState::Cut => "урезан".into(),
        CoverageState::StreamOff => "поток выключен".into(),
        CoverageState::DiskOff => disk_off_from.map_or_else(
            || "запись на диск выключена".into(),
            |at| format!("запись на диск выключена с {}", moment(at, click)),
        ),
        CoverageState::Busy => "занят другой программой".into(),
        CoverageState::NoLines => "строк нет, причина неизвестна".into(),
        CoverageState::NotTaken(r) => format!("не взят: {}", reason(r)),
    }];
    if memory_lines != 0 {
        parts.push(memory(memory_lines));
    }
    if let Some(o) = middle {
        parts.push(gap(o, false, false, click));
        if let Some(a) = input
            .logs
            .attached
            .filter(|a| block.source == Source::Core(a.uid))
        {
            let marker = crate::applog::task_marker(a.task);
            if protected.is_none() && block.records.iter().any(|r| r.text.contains(&marker)) {
                parts.push(format!("строки задачи {marker} оставлены"));
            }
        }
    }
    if let Some(o) = protected {
        parts.push(gap(o, true, false, click));
    }
    if shortened != 0 {
        parts.push(format!(
            "сообщений сокращено: {}",
            group_thousands(&shortened.to_string())
        ));
    }
    if unlabelled != 0 {
        if let Some(start) = labelled_from {
            let t = moment(start, click);
            parts.push(format!(
                "с {t}, лог до обновления {} не взят",
                t.rsplit_once(':').map_or(UNKNOWN, |(minute, _)| minute)
            ));
        } else {
            parts.push(format!(
                "строк без меток: {}",
                group_thousands(&unlabelled.to_string())
            ));
        }
    }
    if read_limit {
        parts.push("достигнут предел чтения".into());
    }
    if incomplete != 0 {
        parts.push(format!(
            "незаконченных строк: {}",
            group_thousands(&incomplete.to_string())
        ));
    }
    if malformed != 0 {
        parts.push(format!(
            "не удалось разобрать строк: {}",
            group_thousands(&malformed.to_string())
        ));
    }
    for &r in skipped_days {
        if block.state == CoverageState::DiskOff && r == Reason::Missing {
            continue;
        }
        if block.state != CoverageState::NotTaken(r) && !parts.iter().any(|s| s == reason(r)) {
            parts.push(reason(r).into());
        }
    }
    if cleaner_drops != 0 {
        let noun = plural(
            cleaner_drops as u64,
            ["строка, похожая", "строки, похожие", "строк, похожих"],
        );
        parts.push(format!(
            "убрано {} {noun} на секрет",
            group_thousands(&cleaner_drops.to_string())
        ));
    }
    if let Source::Core(uid) = block.source {
        if offset_secs.is_none() && memory_lines < block.records.len() {
            parts.push("часы ядра не сверены".into());
        }
        if let Some(core) = input.cores.iter().find(|c| c.uid == uid) {
            for gap in &core.history.unwatched {
                if failure(input).is_none() {
                    parts.push(format!(
                        "без потока {} .. {}",
                        moment(gap.from_ms, click),
                        moment(gap.to_ms, click)
                    ));
                }
            }
            if let Some(last) = last_ms.filter(|_| matches!(core.link, Some(Link::Silent))) {
                parts.push(format!("последняя строка в {}", moment(last, click)));
            }
        }
    }
    if let Some(at) = disk_on_from {
        parts.push(format!("запись на диск включена с {}", moment(at, click)));
    }
    if let Some(at) = disk_off_from.filter(|_| block.state != CoverageState::DiskOff) {
        parts.push(format!("запись на диск выключена с {}", moment(at, click)));
    }
    if clock_ran_back {
        parts.push("часы переведены назад".into());
    }
    if outside_writer != 0 {
        parts.push(format!(
            "строк без известного источника: {}",
            group_thousands(&outside_writer.to_string())
        ));
    }
    if unresolved_near_window != 0 {
        parts.push(format!(
            "строк у границы периода без подтверждённого времени: {}",
            group_thousands(&unresolved_near_window.to_string())
        ));
    }
    if ownership_unproven {
        parts.push("чей это лог, не доказано".into());
    }
    if commands != 0 {
        parts.push(format!(
            "пропущено команд и записей ввода: {}",
            group_thousands(&commands.to_string())
        ));
    }
    parts.join(", ")
}

/// The period is the requested window even when a particular file covers less.
fn span(input: &ReportInput) -> String {
    let req = &input.logs;
    let start = req
        .until_utc_ms
        .saturating_sub(req.window_ms.clamp(0, logs::WINDOW_MS));
    format!(
        "{} .. {} UTC",
        moment(start, input.pressed_at),
        moment(req.until_utc_ms, input.pressed_at)
    )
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
        format!("{}, ", span(input))
    };
    let mut lines = vec![if blocks
        .iter()
        .any(|b| !b.records.is_empty() || b.notes.middle.is_some() || b.notes.protected.is_some())
    {
        format!("ЛОГИ {period}ниже в этом же файле")
    } else {
        format!("ЛОГИ {}", span(input))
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
    let mut period = span(input);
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
                format!("ядро {uid}, {}", cell(cleaner, ex)),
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
            text.push_str(&format!("\n\n{}\n", gap(o, p, true, input.pressed_at)));
        }
        text.push('\n');
        if expand {
            text.push_str(&row.text.replacen('\t', "  ", 3));
        } else {
            text.push_str(&row.text);
        }
    }
    for (o, p) in gaps {
        text.push_str(&format!("\n\n{}", gap(o, p, true, input.pressed_at)));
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
