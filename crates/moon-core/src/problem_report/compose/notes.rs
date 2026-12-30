//! Highest-impact observations first. Never attribute a current table to a previous run.

mod outage;

use super::*;
use crate::problem_report::history::EventKind;
use group::{Filters, Place, Values, bucket};
use std::collections::HashMap;

const HISTORY_PER_CORE: usize = 5;
const WAITING_CORES: usize = 5;
const GROWTH_MB: u32 = 512;
const GROWTH_PERCENT: u64 = 25;
const LOSS_PERCENT: u32 = 3;
const PING_MS: u64 = 500;

/// Only repeated history observations compete for space, independently for each core.
#[derive(Default)]
struct Notes {
    lines: Vec<(u8, String)>,
}

impl Notes {
    /// Keep a multi-line observation together.
    fn push(&mut self, mark: &str, subject: &str, message: impl FnOnce() -> String) {
        let rank = match mark {
            "!!" => 0,
            "!" => 1,
            "…" => self.lines.last().map_or(2, |line| line.0),
            _ => 2,
        };
        let width = if subject.is_empty() || subject.ends_with(": ") {
            0
        } else {
            13
        };
        self.lines
            .push((rank, format!("  {mark:<4}{subject:<width$}{}", message())));
    }

    /// Keep a table qualifier even when its rows share one finding.
    fn values(&mut self, mark: &str, values: &Values, table: Option<&TableFacts>) {
        let (subject, detail) = values.subject();
        self.push(mark, &table_subject(table, &subject), || detail);
    }
}

/// Keep native numbers separate from arbitrary text supplied by an exception handler.
fn cause(at: i64, click: i64, attached: Option<&Crash<'_>>) -> String {
    let Some(Crash { facts, event, kind }) = attached else {
        return format!("{}, причина неизвестна", moment(at, click));
    };
    if *kind == runs::Kind::Panic {
        return format!(
            "{}, паника, {}",
            moment(at, click),
            crash_text::panic_evidence(facts.own_run(), event).0
        );
    }
    let code = event.code.as_ref().and_then(|v| v.parse::<u64>().ok());
    let reason = match (facts.platform, code) {
        (crash_text::Platform::Posix, Some(n)) => crash_text::signal(n)
            .map_or_else(|| format!("сигнал {n}"), |name| format!("сигнал {name}")),
        (crash_text::Platform::Windows, Some(0xC0000005)) => "access violation".into(),
        (_, Some(n)) => format!("код 0x{n:08X}"),
        (_, None) => UNKNOWN.into(),
    };
    let thread = flag(facts.main_thread, "главный поток", "фоновый поток");
    let elapsed = facts
        .own_run()
        .map_or_else(|| UNKNOWN.into(), |r| uptime(at.saturating_sub(r.start)));
    format!(
        "{}, {reason}, {thread}, через {elapsed} после запуска",
        moment(at, click)
    )
}

/// A core may never have connected, so a drop record is not a prerequisite.
fn connections(out: &mut Notes, input: &ReportInput) {
    let mut groups: Vec<(_, Values)> = Vec::new();
    let mut feeds = Values::default();
    let mut silent = Vec::new();
    for c in &input.cores {
        if c.feed_on == Some(false) {
            feeds.add(c.uid, "поток ордеров выключен".into());
        }
        let Some(link) = &c.link else { continue };
        let message = match link {
            Link::Silent => {
                if let Some(at) = c.since_ms {
                    silent.push((c.uid, at));
                    continue;
                }
                "нет ответа".into()
            }
            Link::Connecting => "идёт подключение".into(),
            Link::Offline => "нет связи".into(),
            Link::Disabled => "подключение выключено".into(),
            Link::Ready => continue,
        };
        bucket(&mut groups, std::mem::discriminant(link)).add(c.uid, message);
    }
    for (_, values) in groups {
        out.values("!!", &values, None);
    }
    outage::silent(out, input, silent);
    if input.cores.iter().any(|c| c.feed_on == Some(false)) {
        out.values("!!", &feeds, None);
    }
    outage::drops(out, input);
}

/// A warning can be separated from its table by the severity sort.
fn table_subject(table: Option<&TableFacts>, subject: &str) -> String {
    let place = orders::location(table.and_then(|t| t.in_press_window));
    let label = table
        .and_then(|t| t.copy)
        .map(|n| orders::caption(PanelCopy::Orders(n)));
    match (subject.is_empty(), label) {
        (true, Some(label)) => format!("{label}{place}: "),
        (true, None) if !place.is_empty() => format!("Таблица{place}: "),
        (_, None) if place.is_empty() => subject.to_owned(),
        (_, None) => format!("{}{place}: ", subject.trim_end_matches(": ")),
        (_, Some(label)) => format!("{}, {label}{place}: ", subject.trim_end_matches(": ")),
    }
}

/// Only orders attached to markets are in the store and eligible for the table.
fn missing_rows(out: &mut Notes, input: &ReportInput) {
    let mut groups: Vec<(_, Values)> = Vec::new();
    for c in &input.cores {
        let Some(row) = orders::row(input, c.uid) else {
            continue;
        };
        let (Some(open), Some(shown), Some(hidden)) = (c.open, row.shown, row.hidden) else {
            continue;
        };
        if !row.only_store.is_empty() || !row.only_panel.is_empty() {
            bucket(&mut groups, true).add(c.uid, format!("у терминала {open}, в таблице {shown}, скрыто {hidden}, состав задач различается"));
            continue;
        }
        let missing = open.saturating_sub(shown).saturating_sub(hidden);
        if missing > 0 {
            bucket(&mut groups, false).add(c.uid, {
                let rest = if missing == 1 {
                    "про оставшийся ордер".into()
                } else {
                    format!("про остальные {missing}")
                };
                format!("у терминала {open}, в таблице {shown}, скрыто {hidden}, {rest} неизвестно")
            });
        }
    }
    for (_, values) in groups {
        out.values("!!", &values, input.table.as_ref());
    }
}

/// Report measured network conditions independently of the order counts.
fn network(out: &mut Notes, input: &ReportInput) {
    let mut groups: Vec<(_, Values)> = Vec::new();
    for c in &input.cores {
        if let Some(loss) = c.loss_percent.filter(|&n| n >= LOSS_PERCENT) {
            bucket(&mut groups, "loss").add(c.uid, format!("потери {loss} %"));
        }
        if let Some(ping) = c.ping_ms.filter(|&n| n >= PING_MS) {
            bucket(&mut groups, "ping").add(c.uid, format!("пинг {ping} мс"));
        }
    }
    for (_, values) in groups {
        out.values("!", &values, None);
    }
}

/// Queue membership and filter decisions are independent observations.
fn orders(out: &mut Notes, input: &ReportInput, cleaner: &mut Cleaner) {
    let mut filters = Filters::default();
    let mut shown = 0;
    let mut further = Vec::new();
    for c in &input.cores {
        let row = orders::row(input, c.uid);
        if let Some(n) = row.and_then(|r| r.hidden).filter(|&n| n > 0) {
            filters.add(c.uid, row.and_then(|r| r.hidden_by), n);
        }
        if let Some(waiting) = c.history.waiting.as_ref().filter(|w| w.count > 0) {
            if shown == WAITING_CORES {
                further.push(c.uid);
                continue;
            }
            shown += 1;
            let subject = table_subject(input.table.as_ref(), &format!("Ядро {}", c.uid));
            out.push("!!", &subject, || {
                let mut facts = Vec::new();
                if let Some(n) = c.open {
                    facts.push(format!(
                        "у терминала {n} {}",
                        plural(n as u64, ["ордер", "ордера", "ордеров"])
                    ));
                }
                if let Some(n) = row.and_then(|r| r.shown) {
                    facts.push(format!("в таблице {n}"));
                }
                let names = history::waiting_names(waiting, cleaner);
                let n = waiting.count;
                let count = match n {
                    1 => "один".into(),
                    2 => "два".into(),
                    _ => n.to_string(),
                };
                let verb = if n % 10 == 1 && n % 100 != 11 {
                    "ждёт"
                } else {
                    "ждут"
                };
                let extra = if c.open.is_some() { "ещё " } else { "" };
                facts.push(format!("{extra}{count} {verb} рынок: {names}"));
                facts.join(", ")
            });
        }
    }
    if !further.is_empty() {
        let n = further.len();
        let noun = plural(n as u64, ["ядре", "ядрах", "ядрах"]);
        out.push("…", "", || {
            format!("ждут рынок ещё на {n} {noun}: {}", group::ids(&further))
        });
    }
    for (subject, text) in filters.lines(Place::Main) {
        out.push("!!", &table_subject(input.table.as_ref(), &subject), || {
            text
        });
    }
}

/// A client restart can interrupt thousands of orders together. Name the remaining
/// cores once and leave the detailed timelines in their bounded history sections.
fn interrupted_waits(out: &mut Notes, input: &ReportInput, cleaner: &mut Cleaner) {
    let mut shown = 0;
    let mut skipped = 0;
    let mut cores = Vec::new();
    for core in &input.cores {
        // Order ids are scoped to a core. Count its retained interruptions first, then consume
        // it once at the newest interruption, preserving the original order of findings.
        let mut counts = HashMap::<u64, u64>::new();
        for event in &core.history.events {
            if let EventKind::WaitInterrupted { uid, .. } = event.kind {
                *counts.entry(uid).or_default() += 1;
            }
        }
        for event in core.history.events.iter().rev() {
            let EventKind::WaitInterrupted { uid, .. } = event.kind else {
                continue;
            };
            let Some(times) = counts.remove(&uid) else {
                continue;
            };
            if shown == HISTORY_PER_CORE {
                skipped += 1;
                if cores.last() != Some(&core.uid) {
                    cores.push(core.uid);
                }
            } else if let Some(text) = history::interruption(
                event,
                input.pressed_at,
                cleaner,
                times,
                core.history.waiting.as_ref(),
            ) {
                shown += 1;
                out.push("!", &format!("Ядро {}", core.uid), || text);
            }
        }
    }
    if skipped != 0 {
        let noun = plural(skipped, ["ордером", "ордерами", "ордерами"]);
        out.push("…", "", || {
            format!(
                "прервано наблюдение ещё за {skipped} {noun}, номера ядер: {}",
                group::ids(&cores)
            )
        });
    }
}

/// A later release remains useful even when there is no queue at the click.
fn history_notes(out: &mut Notes, core: &CoreFacts, click: i64, cleaner: &mut Cleaner) {
    let mut waiting = HashMap::new();
    let subject = format!("Ядро {}", core.uid);
    let mut recent = std::collections::VecDeque::new();
    let mut omitted = 0;
    for e in &core.history.events {
        let released = match &e.kind {
            EventKind::Waiting { uid, coin, .. } => {
                waiting.insert(*uid, (e.at_ms, coin));
                continue;
            }
            EventKind::WaitInterrupted { uid, .. } => {
                waiting.remove(uid);
                continue;
            }
            EventKind::Released { uid, .. } => {
                let Some((start, coin)) = waiting.remove(uid) else {
                    continue;
                };
                Some((start, coin, uid))
            }
            EventKind::FirstSeen { .. } => None,
            _ => continue,
        };
        if recent.len() == HISTORY_PER_CORE {
            recent.pop_front();
            omitted += 1;
        }
        recent.push_back((e, released));
    }
    for (e, released) in recent {
        out.push("!", &subject, || match released {
            Some((start, coin, uid)) => format!(
                "ордер ждал рынок {} .. {}, больше не ждёт рынок: {} ({uid})",
                moment(start, click),
                moment(e.at_ms, click),
                quote(cleaner, Some(coin))
            ),
            None => history::receipt(e, click, cleaner).unwrap_or_else(|| UNKNOWN.into()),
        });
    }
    if omitted != 0 {
        out.push("…", &subject, || format!("ещё {omitted}"));
    }
}

/// Present only observations belonging to the selected run.
pub(super) fn render(
    input: &ReportInput,
    attached: Option<&Crash<'_>>,
    previous: Option<&runs::RunRecord>,
    last_at: Option<i64>,
    cleaner: &mut Cleaner,
    other_panels: &[PanelFacts],
) -> String {
    let mut out = Notes::default();
    let heading = if failure(input).is_some() {
        "ЧТО ЗАМЕТИЛ ТЕРМИНАЛ в запуске со сбоем, худшее сверху"
    } else if input.cores.is_empty() {
        "ЧТО ЗАМЕТИЛ ТЕРМИНАЛ, ядер в настройках нет"
    } else {
        "ЧТО ЗАМЕТИЛ ТЕРМИНАЛ, важное сверху"
    };
    let click = input.pressed_at;
    if failure(input).is_none() {
        if let Some(at) = last_at {
            let window = coverage::window_start(input)..=input.logs.until_utc_ms;
            out.push(
                if window.contains(&at) { "!!" } else { "!" },
                "Падение",
                || format!("{}, запись ниже", moment(at, click)),
            );
        }
        connections(&mut out, input);
        outage::order_gaps(&mut out, input);
        missing_rows(&mut out, input);
        network(&mut out, input);
    }
    match &input.origin {
        Origin::Deal { display, .. } if display.failure.is_some() => {
            out.push("!!", "Сделка", || {
                quote(cleaner, display.failure.as_deref())
            })
        }
        Origin::CoreFault { uid, reason, .. } => out.push("!!", &format!("Ядро {uid}"), || {
            origin::fault_reason(reason.as_deref()).into()
        }),
        Origin::Crash { at } | Origin::AttachedCrash { at, .. } => {
            out.push("!!", "Падение", || cause(*at, click, attached))
        }
        Origin::Frozen { since, .. } => out.push("!!", "Зависание", || {
            format!(
                "экран перестал отвечать в {} и до конца запуска не ответил",
                moment(*since, click)
            )
        }),
        _ => {}
    }
    if failure(input).is_none() {
        orders(&mut out, input, cleaner);
        for (index, panel) in other_panels.iter().enumerate() {
            let mut filters = Filters::default();
            for row in &panel.table.rows {
                if let Some(n) = row.hidden.filter(|n| *n > 0) {
                    filters.add(row.uid, row.hidden_by, n);
                }
            }
            for (subject, text) in filters.lines(Place::Other) {
                let label = panel.table.copy.map_or_else(
                    || format!("таблица {}", index + 2),
                    |n| orders::caption(PanelCopy::Orders(n)),
                );
                out.push("!!", &subject, || {
                    format!(
                        "{label}{}: {text}",
                        orders::location(panel.table.in_press_window)
                    )
                });
            }
        }
        interrupted_waits(&mut out, input, cleaner);
        for c in &input.cores {
            history_notes(&mut out, c, click, cleaner);
        }
    } else if let Some(run) = previous {
        outage::previous_links(&mut out, input, run);
    }
    if let Some((a, b)) = input
        .memory
        .first()
        .zip(input.memory.last())
        .filter(|(a, b)| {
            let growth = b.rss_mb.saturating_sub(a.rss_mb);
            b.at > a.at
                && growth >= GROWTH_MB
                && u64::from(growth) * 100 >= u64::from(a.rss_mb) * GROWTH_PERCENT
        })
    {
        out.push("!", "Память", || {
            let prefix = if matches!(
                input.origin,
                Origin::Crash { .. } | Origin::AttachedCrash { .. }
            ) {
                "перед падением "
            } else {
                ""
            };
            format!(
                "{prefix}выросла с {} до {} ГБ за {}",
                system::gb(a.rss_mb),
                system::gb(b.rss_mb),
                duration(b.at.saturating_sub(a.at))
            )
        });
    }
    let mut freezes: Vec<_> = input.freezes.iter().collect();
    freezes.sort_by_key(|f| std::cmp::Reverse(f.end.saturating_sub(f.since)));
    for f in freezes.iter().take(3) {
        out.push("!", "Интерфейс", || {
            format!(
                "замер на {} в {}, {}",
                duration(f.end.saturating_sub(f.since)),
                moment(f.since, click),
                quote(cleaner, f.operation.as_deref())
            )
        });
    }
    let omitted = freezes.len().saturating_sub(3) + input.system.omitted_freezes;
    if omitted != 0 {
        out.push("…", "Интерфейс", || format!("ещё {omitted}"));
    }
    for event in &input.unknown_panics {
        out.push("!", "Терминал", || {
            format!(
                "паника {}, исход неизвестен, {}",
                moment(event.at, click),
                quote(cleaner, event.text.as_deref())
            )
        });
    }
    for event in &input.survived_panics {
        out.push("!", "Терминал", || {
            format!(
                "терминал поймал сбой {}, {}\n                   {}",
                moment(event.at, click),
                field(cleaner, crash_text::location(event)),
                quote(cleaner, event.text.as_deref())
            )
        });
    }
    if out.lines.is_empty() {
        if input.cores.is_empty() {
            return heading.into();
        }
        return "ЧТО ЗАМЕТИЛ ТЕРМИНАЛ\n  явных отклонений не видно, таблицы ниже".into();
    }
    out.lines.sort_by_key(|(rank, _)| *rank);
    let mut text = heading.to_owned();
    for (_, line) in out.lines {
        text.push('\n');
        text.push_str(&line);
    }
    text
}
