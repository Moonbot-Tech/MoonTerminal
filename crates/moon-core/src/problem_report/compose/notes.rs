//! Highest-impact observations first. Never attribute a current table to a previous run.

use super::*;
use crate::problem_report::history::EventKind;
use std::collections::HashMap;

const HISTORY_PER_CORE: usize = 5;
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
        self.lines
            .push((rank, format!("  {mark:<4}{subject:<13}{}", message())));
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
    for c in &input.cores {
        let message = match c.link {
            Some(Link::Silent) => c.since_ms.map_or_else(
                || "нет ответа".into(),
                |at| {
                    format!(
                        "нет ответа {}",
                        duration(input.pressed_at.saturating_sub(at))
                    )
                },
            ),
            Some(Link::Connecting) => "идёт подключение".into(),
            Some(Link::Offline) => "нет связи".into(),
            Some(Link::Disabled) => "подключение выключено".into(),
            Some(Link::Ready) | None => continue,
        };
        out.push("!!", &format!("Ядро {}", c.uid), || message);
    }
    for c in &input.cores {
        if c.feed_on == Some(false) {
            out.push("!!", &format!("Ядро {}", c.uid), || {
                "поток ордеров выключен".into()
            });
        }
    }
    drops(out, input);
}

/// A warning can be separated from its table by the severity sort.
fn table_subject(input: &ReportInput, uid: u64) -> String {
    let place = orders::location(input.table.as_ref().and_then(|t| t.in_press_window));
    match input.table.as_ref().and_then(|t| t.copy) {
        Some(n) => format!(
            "Ядро {uid}, {}{place}: ",
            orders::caption(PanelCopy::Orders(n))
        ),
        None => format!("Ядро {uid}{place}"),
    }
}

/// A closed table or an unknown count cannot establish how many rows are missing.
fn missing_rows(out: &mut Notes, input: &ReportInput) {
    for c in &input.cores {
        let Some(row) = orders::row(input, c.uid) else {
            continue;
        };
        let (Some(open), Some(shown), Some(hidden)) = (c.open, row.shown, row.hidden) else {
            continue;
        };
        if !row.only_store.is_empty() || !row.only_panel.is_empty() {
            out.push("!!", &table_subject(input, c.uid), || {
                format!("у терминала {open}, в таблице {shown}, скрыто {hidden}, состав задач различается")
            });
            continue;
        }
        let waiting = c.waiting.as_ref().map_or(0, Vec::len);
        let missing = open
            .saturating_sub(shown)
            .saturating_sub(hidden)
            .saturating_sub(waiting);
        if missing > 0 {
            out.push("!!", &table_subject(input, c.uid), || {
                let rest = if missing == 1 {
                    "про оставшийся ордер".into()
                } else {
                    format!("про остальные {missing}")
                };
                let queue = if waiting == 0 {
                    String::new()
                } else {
                    format!(", ждут рынок: {waiting}")
                };
                format!(
                    "у терминала {open}, в таблице {shown}, скрыто {hidden}{queue}, {rest} неизвестно"
                )
            });
        }
    }
}

/// Report measured network conditions independently of the order counts.
fn network(out: &mut Notes, input: &ReportInput) {
    for c in &input.cores {
        if let Some(loss) = c.loss_percent.filter(|&n| n >= LOSS_PERCENT) {
            out.push("!", &format!("Ядро {}", c.uid), || {
                format!("потери {loss} %")
            });
        }
        if let Some(ping) = c.ping_ms.filter(|&n| n >= PING_MS) {
            out.push("!", &format!("Ядро {}", c.uid), || {
                format!("пинг {ping} мс")
            });
        }
    }
}

/// Queue membership and filter decisions are independent observations.
fn orders(out: &mut Notes, input: &ReportInput, cleaner: &mut Cleaner) {
    for c in &input.cores {
        let subject = table_subject(input, c.uid);
        let row = orders::row(input, c.uid);
        if let Some(waiting) = c.waiting.as_ref().filter(|w| !w.is_empty()) {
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
                let mut names = waiting
                    .iter()
                    .take(12)
                    .map(|w| format!("{} ({})", quote(cleaner, Some(&w.coin)), w.uid))
                    .collect::<Vec<_>>();
                let n = waiting.len();
                if n > names.len() {
                    names.push(format!("ещё {}", n - names.len()));
                }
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
                facts.push(format!("{count} {verb} рынок: {}", names.join(", ")));
                facts.join(", ")
            });
        }
        if let Some(n) = row.and_then(|r| r.hidden).filter(|&n| n > 0) {
            out.push("!!", &subject, || {
                let noun = plural(n as u64, ["ордер скрыт", "ордера скрыты", "ордеров скрыты"]);
                if let Some(by) = row.and_then(|r| r.hidden_by) {
                    [
                        format!("{n} {noun} фильтром «"),
                        orders::hidden_by(by),
                        "»".into(),
                    ]
                    .concat()
                } else {
                    format!("{n} {noun} фильтрами")
                }
            });
        }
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
            EventKind::Released { uid } => {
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

/// A drop still in progress has no measured recovery time.
fn drops(out: &mut Notes, input: &ReportInput) {
    for c in &input.cores {
        let d = &c.drops;
        if d.count == 0 && d.unwatched.is_empty() {
            continue;
        }
        out.push("!", &format!("Ядро {}", c.uid), || {
            let span = history::coverage(
                d.covered_ms(input.pressed_at),
                &d.unwatched,
                input.pressed_at,
            );
            if d.count == 0 {
                return format!("наблюдение {span}");
            }
            let mut s = format!(
                "связь рвалась {} {} {span}",
                d.count,
                plural(d.count, ["раз", "раза", "раз"])
            );
            if let Some(last) = d.drops.last() {
                let elapsed = match (last.back_ms, last.ended_ms) {
                    (Some(at), _) => format!(" на {}", duration(at.saturating_sub(last.lost_ms))),
                    (None, Some(at)) => format!(
                        ", наблюдение остановлено в {}",
                        moment(at, input.pressed_at)
                    ),
                    (None, None) => ", ещё не восстановлена".into(),
                };
                s.push_str(&format!(
                    ", последний раз в {}{elapsed}",
                    moment(last.lost_ms, input.pressed_at)
                ));
            }
            s
        });
    }
}

/// The saved page records individual outages, without continuous coverage or a total.
fn previous_links(out: &mut Notes, run: &runs::RunRecord, click: i64) {
    for fact in &run.facts.entries {
        if let runs::Fact::LinkDrop {
            uid,
            from,
            to,
            observation_ended,
        } = fact
        {
            let subject = format!("Ядро {uid}");
            if *observation_ended == Some(true) {
                out.push("!", &subject, || {
                    format!(
                        "связь прервалась в {}, наблюдение остановлено в {}",
                        moment(*from, click),
                        to.map_or_else(|| UNKNOWN.into(), |at| moment(at, click))
                    )
                });
                continue;
            }
            match to {
                None => out.push("!!", &subject, || {
                    format!(
                        "связь прервалась в {}, восстановление не записано",
                        moment(*from, click)
                    )
                }),
                Some(end) => out.push("!", &subject, || {
                    format!(
                        "связь прервалась в {} на {}",
                        moment(*from, click),
                        duration(end.saturating_sub(*from))
                    )
                }),
            }
        }
    }
    if run.facts.omitted {
        out.push("!", "Терминал", || {
            "часть наблюдений запуска со сбоем утрачена".into()
        });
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
            for row in &panel.table.rows {
                if let Some(n) = row.hidden.filter(|n| *n > 0) {
                    out.push("!!", &format!("Ядро {}", row.uid), || {
                        let by = row
                            .hidden_by
                            .map(orders::hidden_by)
                            .unwrap_or_else(|| "несколько фильтров".into());
                        let label = panel.table.copy.map_or_else(
                            || format!("таблица {}", index + 2),
                            |n| orders::caption(PanelCopy::Orders(n)),
                        );
                        format!(
                            "{label}{}: скрыто {n} ({by})",
                            orders::location(panel.table.in_press_window)
                        )
                    });
                }
            }
        }
        for c in &input.cores {
            history_notes(&mut out, c, click, cleaner);
        }
    } else if let Some(run) = previous {
        previous_links(&mut out, run, click);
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
