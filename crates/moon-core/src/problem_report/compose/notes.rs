//! Highest-impact observations first. Never attribute a current table to a previous run.

use super::*;
use crate::problem_report::{history::EventKind, runs::Incident};
use std::collections::HashMap;

const MAX_NOTES: usize = 96;

/// Count omitted observations without formatting an unbounded history.
#[derive(Default)]
struct Notes {
    lines: Vec<String>,
    omitted: usize,
}

impl Notes {
    /// Keep a multi-line observation together.
    fn push(&mut self, mark: &str, subject: &str, message: impl FnOnce() -> String) {
        if self.lines.len() >= MAX_NOTES {
            self.omitted += 1;
        } else {
            self.lines
                .push(format!("  {mark:<4}{subject:<13}{}", message()));
        }
    }
}

/// Keep native numbers separate from arbitrary text supplied by an exception handler.
fn cause(at: i64, attached: Option<&(&CrashFacts, Incident)>) -> String {
    let Some((facts, event)) = attached else {
        return format!("{}, причина неизвестна", time(at));
    };
    if facts.crash.native.is_none() {
        return format!(
            "{}, паника, дальше ни штатного выхода, ни признака жизни окна",
            time(at)
        );
    }
    let code = event.code.as_ref().and_then(|v| v.parse::<u64>().ok());
    let reason = match (facts.platform, code) {
        (crash_text::Platform::Posix, Some(11)) => "сигнал SIGSEGV".into(),
        (crash_text::Platform::Posix, Some(n)) => format!("сигнал {n}"),
        (crash_text::Platform::Windows, Some(0xC0000005)) => "access violation".into(),
        (_, Some(n)) => format!("код 0x{n:08X}"),
        (_, None) => UNKNOWN.into(),
    };
    let thread = flag(facts.main_thread, "главный поток", "фоновый поток");
    let elapsed = facts
        .run
        .as_ref()
        .filter(|r| r.id == facts.crash.id)
        .map_or_else(|| UNKNOWN.into(), |r| uptime(at.saturating_sub(r.start)));
    format!(
        "{}, {reason}, {thread}, через {elapsed} после запуска",
        time(at)
    )
}

/// Queue membership and filter decisions are independent observations.
fn orders(out: &mut Notes, input: &ReportInput, cleaner: &mut Cleaner) {
    for c in &input.cores {
        let subject = format!("Ядро {}", c.uid);
        let row = orders::row(input, c.uid);
        if let Some(waiting) = c.waiting.as_ref().filter(|w| !w.is_empty()) {
            out.push("!!", &subject, || {
                let mut facts = Vec::new();
                if let Some(n) = c.open {
                    facts.push(format!(
                        "на ядре открыто {n} {}",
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
                if let Some(by) = row.and_then(|r| r.hidden_by.as_deref()) {
                    [
                        format!("{n} {noun} фильтром «"),
                        quote(cleaner, Some(by)),
                        "»".into(),
                    ]
                    .concat()
                } else {
                    format!("{n} {noun} фильтрами")
                }
            });
        }
    }
    for c in &input.cores {
        if matches!(c.link, Some(Link::Silent)) {
            out.push("!!", &format!("Ядро {}", c.uid), || {
                c.since_ms.map_or_else(
                    || "нет ответа".into(),
                    |at| {
                        format!(
                            "нет ответа {}",
                            duration(input.pressed_at.saturating_sub(at))
                        )
                    },
                )
            });
        }
    }
}

/// A later release remains useful even when there is no queue at the click.
fn history_notes(out: &mut Notes, core: &CoreFacts, cleaner: &mut Cleaner) {
    let mut waiting = HashMap::new();
    let subject = format!("Ядро {}", core.uid);
    for e in &core.history.events {
        match &e.kind {
            EventKind::Waiting { uid, coin, .. } => {
                waiting.insert(*uid, (e.at_ms, coin));
            }
            EventKind::Released { uid } => {
                if let Some((start, coin)) = waiting.remove(uid) {
                    out.push("!", &subject, || {
                        format!(
                            "ордер ждал рынок {} .. {}, вернулся: {} ({uid})",
                            time(start),
                            time(e.at_ms),
                            quote(cleaner, Some(coin))
                        )
                    });
                }
            }
            EventKind::FirstSeen { .. } => out.push("!", &subject, || {
                history::receipt(e, cleaner).unwrap_or_else(|| UNKNOWN.into())
            }),
            _ => {}
        }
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
            let span = history::coverage(d.covered_ms(input.pressed_at), &d.unwatched);
            if d.count == 0 {
                return format!("наблюдение {span}");
            }
            let mut s = format!(
                "связь рвалась {} {} {span}",
                d.count,
                plural(d.count, ["раз", "раза", "раз"])
            );
            if let Some(last) = d.drops.last() {
                let elapsed = last.back_ms.map_or_else(
                    || ", ещё не восстановлена".into(),
                    |at| format!(" на {}", duration(at.saturating_sub(last.lost_ms))),
                );
                s.push_str(&format!(
                    ", последний раз в {}{elapsed}",
                    time(last.lost_ms)
                ));
            }
            s
        });
    }
}

/// The saved page records individual outages, without continuous coverage or a total.
fn previous_links(out: &mut Notes, run: &runs::RunRecord) {
    for fact in &run.facts.entries {
        if let runs::Fact::LinkDrop { uid, from, to, .. } = fact {
            let subject = format!("Ядро {uid}");
            match to {
                None => out.push("!!", &subject, || {
                    format!(
                        "связь прервалась в {}, восстановление не записано",
                        time(*from)
                    )
                }),
                Some(end) => out.push("!", &subject, || {
                    format!(
                        "связь прервалась в {} на {}",
                        time(*from),
                        duration(end.saturating_sub(*from))
                    )
                }),
            }
        }
    }
    if run.facts.omitted {
        out.push("!", "Терминал", || {
            "часть наблюдений прошлого запуска утрачена".into()
        });
    }
}

/// Present only observations belonging to the selected run.
pub(super) fn render(
    input: &ReportInput,
    attached: Option<&(&CrashFacts, Incident)>,
    cleaner: &mut Cleaner,
) -> String {
    let mut out = Notes::default();
    let heading = if failure(input).is_some() {
        "ЧТО ЗАМЕТИЛ ТЕРМИНАЛ в прошлом запуске, худшее сверху"
    } else if input.cores.is_empty() {
        "ЧТО ЗАМЕТИЛ ТЕРМИНАЛ, ядер в настройках нет"
    } else {
        "ЧТО ЗАМЕТИЛ ТЕРМИНАЛ, важное сверху"
    };
    out.lines.push(heading.into());
    match &input.origin {
        Origin::Deal { display, .. } if display.failure.is_some() => {
            out.push("!!", "Сделка", || {
                quote(cleaner, display.failure.as_deref())
            })
        }
        Origin::CoreFault { uid, reason, .. } => out.push("!!", &format!("Ядро {uid}"), || {
            quote(cleaner, reason.as_deref())
        }),
        Origin::Crash { at } => out.push("!!", "Падение", || cause(*at, attached)),
        Origin::Frozen { since, .. } => out.push("!!", "Зависание", || {
            format!(
                "экран перестал отвечать в {} и до конца запуска не ответил",
                time(*since)
            )
        }),
        _ => {}
    }
    if failure(input).is_none() {
        orders(&mut out, input, cleaner);
        for c in &input.cores {
            history_notes(&mut out, c, cleaner);
        }
        drops(&mut out, input);
    } else if let Origin::Frozen { run, .. } = &input.origin {
        previous_links(&mut out, run);
    } else if let Some(run) =
        attached.and_then(|(f, _)| f.run.as_ref().filter(|r| r.id == f.crash.id))
    {
        previous_links(&mut out, run);
    }
    let mut freezes: Vec<_> = input.freezes.iter().collect();
    freezes.sort_by_key(|f| std::cmp::Reverse(f.end.saturating_sub(f.since)));
    for f in freezes.iter().take(3) {
        out.push("!", "Интерфейс", || {
            format!(
                "замер на {} в {}, {}",
                duration(f.end.saturating_sub(f.since)),
                time(f.since),
                quote(cleaner, f.operation.as_deref())
            )
        });
    }
    out.omitted += freezes.len().saturating_sub(3);
    if let Some((a, b)) = input
        .memory
        .first()
        .zip(input.memory.last())
        .filter(|(a, b)| b.at > a.at && b.rss_mb > a.rss_mb)
    {
        out.push("!", "Память", || {
            let prefix = if matches!(input.origin, Origin::Crash { .. }) {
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
    for event in &input.survived_panics {
        out.push("!", "Терминал", || {
            format!(
                "терминал поймал сбой {}, {}\n                   {}",
                time(event.at),
                field(cleaner, crash_text::location(event)),
                quote(cleaner, event.text.as_deref())
            )
        });
    }
    if out.omitted != 0 {
        out.lines.push(format!("  … ещё {}", out.omitted));
    }
    out.lines.join("\n")
}
