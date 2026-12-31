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

/// A recovered prefix is not the latest activity.
fn memory(n: usize, tail: bool) -> String {
    let noun = plural(n as u64, ["строка", "строки", "строк"]);
    if !tail {
        format!("{n} {noun} из памяти")
    } else if n == 1 {
        "последняя строка этого запуска из памяти".into()
    } else {
        let adjective = plural(n as u64, ["последняя", "последние", "последние"]);
        format!("{adjective} {n} {noun} этого запуска из памяти")
    }
}

/// A receipt replaces only its own row's otherwise unmeasured clock.
fn has_raw_stamps(block: &LogBlock) -> bool {
    matches!(block.source, Source::Core(_))
        && block.notes.offset_secs.is_none()
        && block.notes.receipt_rows < block.records.len()
}

/// Name the clock used for display and distinguish zone conversion from residual drift.
fn clock(block: &LogBlock) -> Vec<String> {
    let mut parts = Vec::new();
    if !matches!(block.source, Source::Core(_)) || block.records.is_empty() {
        return parts;
    }
    let n = &block.notes;
    match n.offset_secs {
        Some(0) if !n.clock_shifted => {}
        Some(secs) => {
            let correction = if n.clock_shifted {
                "поправлены и "
            } else {
                ""
            };
            parts.push(format!(
                "часы ядра {}, {correction}пересчитаны в UTC",
                offset(secs)
            ));
        }
        None if has_raw_stamps(block) => {
            parts.push("часы ядра не сверены, время в начале строк ядра, а не UTC".into())
        }
        None => parts.push("часы ядра не сверены".into()),
    }
    if let Some(ms) = n.ahead_ms {
        let gap = if ms < 1000 {
            "меньше чем на секунду".into()
        } else {
            format!("на {:.1} с", ms as f64 / 1000.0).replace('.', ",")
        };
        parts.push(format!(
            "последние строки {gap} позже последней отметки терминала"
        ));
    }
    if n.receipt_rows > 0 {
        let noun = plural(n.receipt_rows as u64, ["строки", "строк", "строк"]);
        parts.push(format!(
            "время получения терминалом у {} {noun}",
            n.receipt_rows
        ));
    }
    parts
}

/// Clip observed gaps to the requested log. Retirement ends observation, not the outage.
fn interruptions(input: &ReportInput, uid: u64, previous: Option<&runs::RunRecord>) -> Vec<String> {
    let mut gaps = Vec::new();
    let end = input.logs.until_utc_ms;
    let start = window_start(input);
    let mut interval = |label: &str, from: i64, to: Option<i64>, stopped: bool| {
        let observed_from = from.max(start);
        let until = to.unwrap_or(end).min(end);
        if observed_from > until {
            return;
        }
        if to.is_none() && previous.is_some() {
            gaps.push(format!(
                "обрыв связи в {}, до {} восстановление не записано",
                moment(from, input.pressed_at),
                moment(until, input.pressed_at)
            ));
            return;
        }
        if to.is_none() {
            gaps.push(format!(
                "без связи с {}, ещё не восстановлена",
                moment(from, input.pressed_at)
            ));
            return;
        }
        let suffix = if stopped && to.is_some_and(|at| at <= end) {
            ", наблюдение остановлено"
        } else {
            ""
        };
        gaps.push(format!(
            "{label} {} .. {}{suffix}",
            moment(observed_from, input.pressed_at),
            moment(until, input.pressed_at)
        ));
    };
    if let Some(run) = previous {
        for fact in &run.facts.entries {
            if let runs::Fact::LinkDrop {
                uid: id,
                from,
                to,
                observation_ended,
            } = fact
            {
                if uid == *id {
                    interval("без связи", *from, *to, *observation_ended == Some(true));
                }
            }
        }
    } else if let Some(core) = input
        .cores
        .iter()
        .find(|c| c.uid == uid && failure(input).is_none())
    {
        for drop in &core.drops.drops {
            interval(
                "без связи",
                drop.lost_ms,
                drop.back_ms.or(drop.ended_ms),
                drop.ended_ms.is_some(),
            );
        }
        let unwatched = if core.history.unwatched.is_empty() {
            &core.drops.unwatched
        } else {
            &core.history.unwatched
        };
        for gap in unwatched {
            interval("без потока", gap.from_ms, Some(gap.to_ms), false);
        }
        if core.drops.count > core.drops.drops.len() as u64 {
            gaps.push("время части обрывов неизвестно".into());
        }
    }
    gaps
}

/// A single leading status with the observed causes of incomplete coverage.
fn status(input: &ReportInput, block: &LogBlock, previous: Option<&runs::RunRecord>) -> String {
    let click = input.pressed_at;
    let Notes {
        memory_lines,
        memory_is_tail,
        join_unproven,
        incomplete,
        malformed,
        unlabelled,
        labelled_from,
        ref between_launches,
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
        ..
    } = block.notes;
    let gaps = match block.source {
        Source::Core(uid) => interruptions(input, uid, previous),
        Source::Terminal => Vec::new(),
    };
    let mut parts = vec![match block.state {
        CoverageState::Whole if !gaps.is_empty() => "есть пропуски".into(),
        CoverageState::Whole if matches!(block.source, Source::Core(_)) => {
            "всё, что дошло до терминала".into()
        }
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
    parts.extend(gaps);
    if memory_lines != 0 {
        parts.push(memory(memory_lines, memory_is_tail));
    }
    if join_unproven {
        parts.push("между файлом и памятью могут быть пропуски".into());
    }
    if let Some(o) = between_launches {
        let noun = plural(
            o.lines as u64,
            [
                "строка между запусками не взята",
                "строки между запусками не взяты",
                "строк между запусками не взяты",
            ],
        );
        parts.push(format!(
            "{} {noun}, {} .. {}",
            group_thousands(&o.lines.to_string()),
            moment(o.from_ms, click),
            moment(o.to_ms, click)
        ));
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
        parts.extend(clock(block));
        if let Some(last) = last_ms.filter(|_| {
            failure(input).is_none()
                && input
                    .cores
                    .iter()
                    .any(|c| c.uid == uid && matches!(c.link, Some(Link::Silent)))
        }) {
            parts.push(format!("последняя строка в {}", moment(last, click)));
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

/// Share the collector's bounded lookback with the interval labels.
pub(super) fn window_start(input: &ReportInput) -> i64 {
    let req = &input.logs;
    req.until_utc_ms
        .saturating_sub(req.window_ms.clamp(0, logs::WINDOW_MS))
}

/// The period is the requested window even when a particular file covers less.
fn span(input: &ReportInput) -> String {
    format!(
        "{} .. {} UTC",
        moment(window_start(input), input.pressed_at),
        moment(input.logs.until_utc_ms, input.pressed_at)
    )
}

/// The empty draft makes no claim about logs not yet collected.
pub(super) fn summary(
    input: &ReportInput,
    blocks: &[LogBlock],
    previous: Option<&runs::RunRecord>,
) -> String {
    if blocks.is_empty() {
        return "ЛОГИ\n  неизвестно".into();
    }
    let disk_off = blocks.iter().all(|b| b.state == CoverageState::DiskOff);
    if disk_off
        && failure(input).is_some()
        && blocks.iter().all(|b| {
            b.records.is_empty()
                && b.notes.middle.is_none()
                && b.notes.protected.is_none()
                && b.notes.between_launches.is_none()
        })
    {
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
        lines.push(key(&label, status(input, b, previous)));
    }
    if blocks
        .iter()
        .any(|b| matches!(b.source, Source::Core(_)) && !b.records.is_empty())
    {
        let note = if !blocks.iter().any(has_raw_stamps) {
            "  Время в начале строки UTC, время внутри сообщения по часам ядра."
        } else if blocks
            .iter()
            .any(|b| !b.records.is_empty() && !has_raw_stamps(b))
        {
            "  В остальных логах время в начале строки UTC, время внутри сообщения ядра по часам ядра."
        } else {
            "  Время внутри сообщения по часам ядра."
        };
        lines.push(note.into());
    }
    lines.join("\n")
}

/// Size the draft with both possible cuts, all bounded counters and a cross-day timestamp.
/// The single placeholder row charges the longer memory heading and the marker separators.
pub(super) fn draft(input: &ReportInput) -> Vec<LogBlock> {
    let request = &input.logs;
    let at = input.pressed_at.wrapping_sub(DAY_MS);
    let omission = || {
        Some(Omission {
            lines: usize::MAX,
            from_ms: at,
            to_ms: at,
        })
    };
    request
        .terminal
        .then_some(Source::Terminal)
        .into_iter()
        .chain(request.cores.iter().map(|c| Source::Core(c.uid)))
        .map(|source| LogBlock {
            source,
            state: CoverageState::NoLines,
            notes: Notes {
                offset_secs: Some(i32::MAX),
                memory_lines: 1,
                memory_is_tail: true,
                join_unproven: true,
                receipt_rows: usize::MAX,
                clock_shifted: true,
                ahead_ms: Some(i64::MAX),
                incomplete: usize::MAX,
                malformed: usize::MAX,
                unlabelled: usize::MAX,
                labelled_from: Some(at),
                between_launches: omission(),
                commands: usize::MAX,
                outside_writer: usize::MAX,
                unresolved_near_window: usize::MAX,
                ownership_unproven: true,
                clock_ran_back: true,
                disk_off_from: Some(at),
                disk_on_from: Some(at),
                cleaner_drops: usize::MAX,
                skipped_days: vec![
                    Reason::Shared,
                    Reason::TerminalCollision,
                    Reason::UnknownWriter,
                    Reason::Unlabelled,
                    Reason::Missing,
                    Reason::Permission,
                    Reason::ReadError,
                    Reason::NoRunLog,
                ],
                read_limit: true,
                size_only: false,
                middle: omission(),
                protected: omission(),
                shortened: usize::MAX,
                last_ms: Some(at),
            },
            records: vec![logs::CleanRecord {
                at_ms: request.until_utc_ms,
                text: String::new(),
                dropped_bytes: 0,
                memory: false,
                receipt: false,
            }],
        })
        .collect()
}

/// Place each omission at its timestamp, including an interval after the last retained row.
fn body(
    input: &ReportInput,
    block: &LogBlock,
    cleaner: &mut Cleaner,
    expand: bool,
    first: bool,
) -> (String, String) {
    let n = &block.notes;
    let mut period = span(input);
    if n.memory_lines > 0 && n.memory_lines == block.records.len() {
        period = memory(n.memory_lines, n.memory_is_tail).replace(" из памяти", ", из памяти");
    }
    for note in clock(block) {
        period.push_str(", ");
        period.push_str(&note);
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
    if first {
        text.push_str("\nСтроки без уровня — INFO.");
    }
    let mut gaps = [(n.middle.as_ref(), false), (n.protected.as_ref(), true)]
        .into_iter()
        .filter_map(|(o, p)| Some((o?, p)))
        .collect::<Vec<_>>();
    gaps.sort_by_key(|(o, _)| o.from_ms);
    let mut gaps = gaps.into_iter().peekable();
    let mut start = 0;
    for (index, row) in block.records.iter().enumerate() {
        if gaps.peek().is_none() {
            break;
        }
        while let Some((o, p)) = gaps.next_if(|(o, _)| o.from_ms <= row.at_ms) {
            lines::write(&mut text, &block.records[start..index], expand);
            start = index;
            text.push_str(&format!("\n\n{}\n", gap(o, p, true, input.pressed_at)));
        }
    }
    lines::write(&mut text, &block.records[start..], expand);
    for (o, p) in gaps {
        text.push_str(&format!("\n\n{}", gap(o, p, true, input.pressed_at)));
    }
    (title, text)
}

/// Both spacing modes explain the omitted INFO level at the first retained row block.
pub(super) fn append(
    report: &mut Report,
    input: &ReportInput,
    cleaner: &mut Cleaner,
    blocks: &[LogBlock],
) {
    let first_rows = blocks.iter().position(|b| !b.records.is_empty());
    let bodies: Vec<_> = blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| {
            !b.records.is_empty() || b.notes.middle.is_some() || b.notes.protected.is_some()
        })
        .map(|(i, b)| {
            let first = Some(i) == first_rows;
            (b, first, body(input, b, cleaner, true, first))
        })
        .collect();
    let expanded = bodies
        .iter()
        .map(|(_, _, (_, text))| text.len() + "\n\n\n".len())
        .sum::<usize>();
    let expand = expanded <= LIMIT.saturating_sub(report.text.len());
    for (block, first, expanded) in bodies {
        let (title, text) = if expand {
            expanded
        } else {
            body(input, block, cleaner, false, first)
        };
        if !report.append(&title, &text) {
            break;
        }
    }
}
