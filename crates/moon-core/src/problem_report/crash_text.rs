//! Reconstruct a crash section from named fields. No raw diagnostics file is consulted.

use super::{
    UNKNOWN,
    input::{CrashFacts, SystemFacts},
    runs::{self, Incident, RunRecord},
    stamp,
};

/// The record contains native numbers without a platform tag. Supply the writer's platform.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Posix,
}

/// The composer must clean external fields before joining the parts of each line.
#[derive(Debug, PartialEq, Eq)]
pub enum Field {
    Literal(String),
    ForCleaner(String),
}

/// Line order is the order of the final section, including its heading.
pub type Section = Vec<Vec<Field>>;

/// Literal text and numbers formatted locally are safe to lay out directly.
fn lit(value: impl Into<String>) -> Field {
    Field::Literal(value.into())
}

/// Never interpolate a free-form field into the report's own labels.
fn external(value: Option<&str>) -> Field {
    match value.filter(|s| !s.is_empty() && *s != "?") {
        Some(text) => Field::ForCleaner(text.replace(['\r', '\n'], " ")),
        None => lit(UNKNOWN),
    }
}

/// Decimal fields from the two native writers are untrusted until parsed.
fn number(value: &Option<String>, format: impl FnOnce(u64) -> String) -> String {
    value
        .as_ref()
        .and_then(|s| s.parse().ok())
        .map_or_else(|| UNKNOWN.into(), format)
}

/// Use only the relative source name or a final file component for an external location.
pub(super) fn location(event: &Incident) -> Field {
    let Some(value) = event.location.as_deref() else {
        return lit(UNKNOWN);
    };
    let normalized = value.replace('\\', "/");
    let relative = normalized.split_once("/src/").is_some_and(|(root, tail)| {
        !root.contains(['/', ':'])
            && !normalized.split('/').any(|p| matches!(p, "" | "." | ".."))
            && tail.rsplit_once(':').is_some_and(|(file, col)| {
                col.parse::<u32>().is_ok()
                    && file.rsplit_once(':').is_some_and(|(path, line)| {
                        !path.contains(':') && line.parse::<u32>().is_ok()
                    })
            })
    });
    external(if relative {
        Some(&normalized)
    } else {
        normalized.rsplit('/').next()
    })
}

/// Only the recorded instruction identifies a fault. Keep its module separate for cleaning.
pub(super) fn native_location(event: &Incident) -> Option<[Field; 2]> {
    let (path, hex) = event.location.as_deref()?.rsplit_once("+0x")?;
    let module = path.trim_end().rsplit(['/', '\\']).next()?;
    if matches!(module, "" | "?" | "." | "..") || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let offset = u64::from_str_radix(hex, 16).ok()?;
    let image = if module.eq_ignore_ascii_case("moonterminal")
        || module.eq_ignore_ascii_case("moonterminal.exe")
    {
        lit("moonterminal")
    } else {
        external(Some(module))
    };
    Some([image, lit(format!("+0x{offset:X}"))])
}

/// Match the implementing crate, including qualified trait and borrowed receiver frames.
fn own(module: &str) -> bool {
    matches!(
        module,
        "moonterminal"
            | "moon_core"
            | "moon_app"
            | "moon_chart"
            | "moon_ai"
            | "moon_backtest"
            | "moon_core_settings"
            | "moon_market_record"
            | "moon_remote"
            | "moon_report_model"
            | "moon_strategy_ops"
            | "moon_tape_model"
            | "moon_tg"
    )
}

/// The cleaner preserves names beside double colons. Accept only complete demangled
/// paths there, including type arguments and qualified receivers, never trailing prose.
fn rust_symbol(symbol: &str) -> bool {
    /// Return the unconsumed suffix so callers can check delimiters at their own depth.
    fn path(mut s: &str, depth: usize) -> Option<&str> {
        // A crash file can contain arbitrarily nested, untrusted type arguments.
        if depth > 32 {
            return None;
        }
        s = s.trim_start_matches('&');
        s = s.strip_prefix("mut ").unwrap_or(s);
        s = s.strip_prefix("dyn ").unwrap_or(s);
        loop {
            if let Some(rest) = s.strip_prefix('<') {
                let implementation = rest.strip_prefix("impl ");
                s = path(implementation.unwrap_or(rest), depth + 1)?;
                if implementation.is_some() {
                    s = path(s.strip_prefix(" for ")?, depth + 1)?;
                } else if let Some(rest) = s.strip_prefix(" as ") {
                    s = path(rest, depth + 1)?;
                } else {
                    while let Some(rest) = s.strip_prefix(',') {
                        s = path(rest.trim_start_matches(' '), depth + 1)?;
                    }
                }
                s = s.strip_prefix('>')?;
            } else if let Some(rest) = s.strip_prefix("{{closure}}") {
                s = rest;
            } else {
                let first = s.chars().next()?;
                if first != '_' && !first.is_alphabetic() {
                    return None;
                }
                s = s.trim_start_matches(|c: char| c == '_' || c.is_alphanumeric());
                if s.starts_with('<') {
                    continue;
                }
            }
            let Some(rest) = s.strip_prefix("::") else {
                return Some(s);
            };
            s = rest;
        }
    }
    path(symbol, 0) == Some("")
}

/// The writer repeats the root before the symbol, including any trait qualifiers.
fn frame(raw: &str, panic: bool) -> Option<String> {
    /// A trait implementation can start with several receiver qualifiers.
    fn bare(name: &str) -> &str {
        let name = name.trim_start_matches(['<', '&']);
        let name = name.strip_prefix("mut ").unwrap_or(name);
        name.strip_prefix("dyn ").unwrap_or(name)
    }
    let (module, symbol) = raw.rsplit_once(" +0x").map_or_else(
        || {
            let (prefix, _) = raw.split_once("::")?;
            prefix.match_indices(' ').find_map(|(i, _)| {
                let module = raw.get(..i)?.rsplit(['/', '\\']).next()?;
                let root = prefix.get(i + 1..)?;
                let symbol = raw.get(i + 1..)?;
                let generic = root.starts_with('<') && root.ends_with('>') && root.contains(" as ");
                let qualified = generic || root.starts_with("<impl ");
                (bare(module) == bare(root) || (own(module) && qualified))
                    .then_some((module, symbol))
            })
        },
        |(m, _)| Some((m, raw.get(m.len() + 1..)?)),
    )?;
    let module = module.rsplit(['/', '\\']).next()?;
    if module.is_empty() || symbol.contains(['/', '\\', '\r', '\n']) {
        return None;
    }
    if !panic
        && symbol
            .strip_prefix("+0x")
            .is_some_and(|s| u64::from_str_radix(s, 16).is_ok())
    {
        return Some(format!("{module}{symbol}"));
    }
    symbol.split_once("::")?;
    let receiver = symbol
        .strip_prefix("<impl ")
        .and_then(|s| s.split_once(" for "))
        .and_then(|(_, ty)| ty.split_once("::"))
        .map_or(bare(module), |(name, _)| bare(name));
    if panic && !own(receiver) {
        return None;
    }
    if rust_symbol(symbol) {
        Some(symbol.into())
    } else {
        own(receiver).then(|| receiver.into())
    }
}

/// Only numeric values from the writer's named counters are exportable.
pub(super) fn counter(raw: Option<&str>, key: &str) -> Option<u64> {
    raw?.split_whitespace().find_map(|s| {
        let (field, value) = s.split_once('=')?;
        let n = value.strip_suffix("MiB").unwrap_or(value);
        (field == key).then(|| n.parse().ok()).flatten()
    })
}

/// Select only numeric process counters. Never copy a foreign diagnostic line wholesale.
fn process(raw: Option<&str>, platform: Platform) -> String {
    let keys: &[&str] = match platform {
        Platform::Windows => &[
            "working_set",
            "commit",
            "handles",
            "user_objects",
            "gdi_objects",
        ],
        Platform::Posix => &["rss_mb"],
    };
    let mut line = String::from("  process:");
    for key in keys {
        let unit = if matches!(*key, "working_set" | "commit") {
            "MiB"
        } else {
            ""
        };
        let value = counter(raw, key).map_or_else(|| UNKNOWN.into(), |n| format!("{n}{unit}"));
        line.push_str(&format!(" {key}={value}"));
        if *key == "working_set" {
            let peak = raw
                .unwrap_or_default()
                .split_once("(peak ")
                .and_then(|(_, s)| s.split_once("MiB)"))
                .and_then(|(n, _)| n.parse::<u64>().ok());
            if let Some(peak) = peak {
                line.push_str(&format!(" (peak {peak}MiB)"));
            }
        }
    }
    line
}

/// Build and uptime belong to the matching launch only.
fn build(run: Option<&RunRecord>, event: &Incident, system: &SystemFacts) -> Vec<Field> {
    let same = run.filter(|r| system.same_build(r)).map(|_| system);
    let uptime = run
        .and_then(|r| event.at.checked_sub(r.start))
        .filter(|n| *n >= 0)
        .map(|ms| ms / 1000)
        .map_or_else(
            || UNKNOWN.into(),
            |s| format!("{}h{:02}m{:02}s", s / 3600, s / 60 % 60, s % 60),
        );
    vec![
        lit("  build: moonterminal="),
        external(run.map(|r| r.build.as_str())),
        lit(" release_base="),
        external(same.and_then(|s| s.release_base.as_deref())),
        lit(" moonui="),
        external(same.and_then(|s| s.moon_ui.as_deref())),
        lit(format!(", uptime {uptime}")),
    ]
}

/// An earlier unresolved panic in the same launch need not have caused the fatal incident.
pub fn section(facts: &CrashFacts, system: &SystemFacts) -> Option<Section> {
    let crash = &facts.crash;
    let platform = facts.platform;
    let run = facts.own_run();
    let assessment = runs::verdict(run, Some(crash));
    let event = assessment.fatal.as_ref()?;
    let when = stamp(event.at, false);
    let stamp = if event.at > 0 && when != UNKNOWN {
        format!("{when} UTC")
    } else {
        UNKNOWN.into()
    };
    let mut lines = vec![vec![lit(format!("==== ЗАПИСЬ О ПАДЕНИИ, {stamp} ===="))]];
    if let Some(first) = assessment
        .unresolved
        .first()
        .filter(|first| *first != event)
    {
        lines.push(vec![
            lit("  earlier unresolved panic at "),
            location(first),
            lit(": "),
            external(first.text.as_deref()),
        ]);
    }
    let mut version = build(run, event, system);
    let panic = assessment.kind == Some(runs::Kind::Panic);
    if panic {
        lines.push(vec![
            lit("PANIC at "),
            location(event),
            lit(": "),
            external(event.text.as_deref()),
        ]);
        lines.push(vec![
            lit(format!("  time: {stamp}, thread: ")),
            external(event.thread.as_deref()),
            lit(", no clean exit and no sign of life after it"),
        ]);
    } else {
        let address = number(&event.address, |n| format!("0x{n:016X}"));
        let headline = match platform {
            Platform::Windows => {
                let code = number(&event.code, |n| format!("0x{n:08X}"));
                let mut line = vec![lit(format!(
                    "NATIVE CRASH: code={code} at instruction {address}"
                ))];
                if let Some(place) = native_location(event) {
                    line.push(lit(" ("));
                    line.extend(place);
                    line.push(lit(")"));
                }
                line
            }
            Platform::Posix => {
                let signal = number(&event.code, |n| match n {
                    11 => "SIGSEGV (11)".into(),
                    4 => "SIGILL (4)".into(),
                    8 => "SIGFPE (8)".into(),
                    5 => "SIGTRAP (5)".into(),
                    _ => format!("signal ({n})"),
                });
                vec![lit(format!(
                    "NATIVE CRASH: {signal} code={UNKNOWN} at address {address} (si_addr)"
                ))]
            }
        };
        lines.push(headline);
        version.push(lit(format!(
            ", thread={}",
            number(&event.thread, |n| format!("0x{n:X}"))
        )));
    }
    lines.push(version);
    if !panic {
        lines.push(vec![lit(process(event.process.as_deref(), platform))]);
        if platform == Platform::Windows {
            lines.push(vec![lit(format!("  modules: {UNKNOWN}"))]);
            lines.push(vec![
                lit("  dump: "),
                external(
                    event
                        .dump
                        .as_deref()
                        .filter(|v| matches!(*v, "written" | "failed")),
                ),
            ]);
        }
    }
    lines.push(vec![lit(match (panic, platform) {
        (true, _) => "--- frames of our own code ---",
        (false, Platform::Windows) => "--- stack (module+rva, handler frames first) ---",
        (false, Platform::Posix) => "--- stack (image+offset, handler frames first) ---",
    })]);
    let before = lines.len();
    for (index, raw) in event.frames.iter().enumerate() {
        if let Some(name) = frame(raw, panic) {
            let mut line = vec![lit(format!("{index:4}: "))];
            // A module joined to a hex offset resembles a credential. Clean the name alone.
            if let Some((module, hex)) = name.rsplit_once("+0x").filter(|(_, hex)| {
                !panic
                    && !hex.is_empty()
                    && hex.len() <= 16
                    && hex.bytes().all(|b| b.is_ascii_hexdigit())
            }) {
                line.push(external(Some(module)));
                line.push(lit(format!("+0x{hex}")));
            } else {
                line.push(external(Some(&name)));
            }
            lines.push(line);
        }
    }
    if before == lines.len() {
        lines.push(vec![lit(format!("  {UNKNOWN}"))]);
    }
    lines.push(vec![lit("--- end ---")]);
    Some(lines)
}

#[cfg(test)]
mod tests;
