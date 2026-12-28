//! Compose a single bounded UTF-8 file. Section links address the exported bytes directly.

mod cores;
mod coverage;
mod format;
mod header;
mod history;
mod notes;
mod orders;
mod origin;
mod system;

use super::{
    DAY_MS, UNKNOWN,
    clean::{self, Cleaner},
    crash_text::{self, Field},
    input::*,
    logs::{self, LogBlock},
    runs, stamp, time,
};
use format::*;
use std::ops::Range;

const LIMIT: usize = 3_000_000;
const CUT: &str = "\n  … файл урезан";

/// A preview entry excludes the whitespace separating adjacent sections.
pub struct Section {
    pub title: String,
    pub range: Range<usize>,
}

/// Both the preview and the clipboard use this exact string.
#[derive(Default)]
pub struct Report {
    pub text: String,
    pub sections: Vec<Section>,
}

impl Report {
    /// Reserve room for a visible marker even if the head alone exceeds the limit.
    fn append(&mut self, title: &str, body: &str) -> bool {
        let separator = if self.text.is_empty() { "" } else { "\n\n\n" };
        let start = self.text.len() + separator.len();
        if start + CUT.len() > LIMIT {
            if let Some(last) = self.sections.last_mut() {
                self.text
                    .truncate(self.text.floor_char_boundary(LIMIT - CUT.len()));
                self.text.push_str(CUT);
                last.range.end = self.text.len();
            }
            return false;
        }
        self.text.push_str(separator);
        let fits = start + body.len() <= LIMIT;
        if fits {
            self.text.push_str(body);
        } else {
            self.text
                .push_str(&body[..body.floor_char_boundary(LIMIT - start - CUT.len())]);
            self.text.push_str(CUT);
        }
        self.sections.push(Section {
            title: title.into(),
            range: start..self.text.len(),
        });
        fits
    }
}

/// Adapt the collector's complete TSV record (without LF) to the cleaner's framed input.
pub fn clean_record(cleaner: &mut Cleaner, source: logs::Source, line: &str) -> Option<String> {
    let source = match source {
        logs::Source::Terminal => clean::Source::Own,
        logs::Source::Core(_) => clean::Source::Core,
    };
    let mut result = cleaner.log(&format!("{line}\n"), source);
    if result.dropped != 0 {
        return None;
    }
    result.text.pop();
    Some(result.text)
}

/// Reserve coverage, headings and two omission markers per requested source after the draft.
pub fn budget(input: &ReportInput, cleaner: &mut Cleaner) -> usize {
    let draft = assemble(input, cleaner, &[], "");
    let sources = input.logs.cores.len() + usize::from(input.logs.terminal);
    LIMIT
        .saturating_sub(draft.text.len())
        .saturating_sub(header::WORD_BYTES)
        .saturating_sub(sources.saturating_mul(2048))
}

/// The verdict selects both the incident and its interpretation.
struct Crash<'a> {
    facts: &'a CrashFacts,
    event: runs::Incident,
    kind: runs::Kind,
}

/// An automatic entry keeps its own incident even if the click comes a day later.
fn recent(input: &ReportInput) -> Option<Crash<'_>> {
    let facts = input.last_crash.as_ref()?;
    let assessment = runs::verdict(facts.own_run(), Some(&facts.crash));
    let event = assessment.fatal?;
    let attached = matches!(input.origin, Origin::Crash { at } if at == event.at);
    (attached || (0..DAY_MS).contains(&input.pressed_at.saturating_sub(event.at))).then_some(
        Crash {
            facts,
            event,
            kind: assessment.kind?,
        },
    )
}

/// Only incidents from the selected run can explain an automatic report.
fn failure(input: &ReportInput) -> Option<i64> {
    match input.origin {
        Origin::Crash { at } => Some(at),
        Origin::Frozen { since, .. } => Some(since),
        _ => None,
    }
}

/// Keep locally rendered numbers outside the vocabulary replacement pass.
fn field(cleaner: &mut Cleaner, field: Field) -> String {
    match field {
        Field::Literal(text) => text,
        Field::ForCleaner(text) => quote(cleaner, Some(&text)),
    }
}

/// Produce the draft with no blocks or the final file with the collector's cleaned blocks.
pub fn compose(input: &ReportInput, cleaner: &mut Cleaner, blocks: &[LogBlock]) -> Report {
    let words = header::words(input, cleaner);
    assemble(input, cleaner, blocks, &words)
}

/// Budget the draft without the editable text, then reuse the collected records for every edit.
fn assemble(
    input: &ReportInput,
    cleaner: &mut Cleaner,
    blocks: &[LogBlock],
    words: &str,
) -> Report {
    let crash = recent(input);
    let attached = crash
        .as_ref()
        .filter(|c| matches!(input.origin, Origin::Crash { at } if at == c.event.at));
    let previous = match &input.origin {
        Origin::Frozen { run, .. } => Some(run.as_ref()),
        Origin::Crash { .. } => attached.and_then(|c| c.facts.own_run()),
        _ => None,
    };
    let previous_links = previous.is_some_and(|run| {
        run.facts
            .entries
            .iter()
            .any(|f| matches!(f, runs::Fact::LinkDrop { .. }))
    }) || blocks.iter().any(|b| !b.records.is_empty());
    let mut parts = vec![
        header::render(input, words),
        notes::render(input, attached, previous, cleaner),
    ];
    let object = !matches!(input.origin, Origin::StatusBar | Origin::Hotkey { .. });
    if object {
        parts.push(origin::render(input, attached, cleaner));
    }
    parts.push(cores::render(input, cleaner, previous_links));
    if !input.cores.is_empty() {
        parts.push(orders::render(input, cleaner));
        if failure(input).is_none() {
            parts.extend(history::render(input, cleaner));
        }
    }
    if !object {
        parts.push(origin::render(input, attached, cleaner));
    }
    parts.push(system::render(
        &input.system,
        crash
            .as_ref()
            .map(|c| c.event.at)
            .filter(|at| (0..DAY_MS).contains(&input.pressed_at.saturating_sub(*at))),
        cleaner,
    ));
    parts.push(coverage::summary(input, blocks));
    let mut report = Report::default();
    if !report.append("Отчёт", &parts.join("\n\n")) {
        return report;
    }
    if let Some(lines) = crash.and_then(|c| crash_text::section(c.facts, &input.system)) {
        let body = lines
            .into_iter()
            .map(|line| {
                line.into_iter()
                    .map(|f| field(cleaner, f))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        if !report.append("Запись о падении", &body) {
            return report;
        }
    }
    coverage::append(&mut report, input, cleaner, blocks);
    report
}

#[cfg(test)]
mod tests;
