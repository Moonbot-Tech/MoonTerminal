//! Compose a single bounded UTF-8 file. Section links address the exported bytes directly.

mod cores;
mod coverage;
mod format;
mod group;
mod header;
mod history;
mod lines;
mod notes;
mod orders;
mod origin;
mod reply;
mod system;

use super::{
    DAY_MS, MAX_REPORT_BYTES as LIMIT, UNKNOWN,
    clean::{self, Cleaner},
    crash_text::{self, Field},
    input::*,
    logs::{self, LogBlock},
    runs, stamp, time,
};
use format::*;
pub use header::WORDS;
use std::ops::Range;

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

/// The collector normally supplies one complete TSV row. Preserve record boundaries
/// and all-or-nothing refusal for a multiline input.
pub fn clean_record(cleaner: &mut Cleaner, source: logs::Source, line: &str) -> Option<String> {
    if !line.contains(['\n', '\r']) {
        return cleaner.log_row(line, source.into());
    }
    let mut result = cleaner.log(&format!("{line}\n"), clean::Source::from(source));
    if result.dropped != 0 {
        return None;
    }
    result.text.pop();
    Some(result.text)
}

/// Measure real gaps and the widest collector annotations before admitting any log bytes.
#[cfg(test)]
pub(crate) fn budget(input: &ReportInput, cleaner: &mut Cleaner) -> usize {
    budget_with_display(input, cleaner, &DisplayFacts::default())
}

/// Include all panel counts and chart omissions in the reservation before selecting logs.
pub fn budget_with_display(
    input: &ReportInput,
    cleaner: &mut Cleaner,
    display: &DisplayFacts,
) -> usize {
    let blocks = coverage::draft(input);
    let draft = assemble(input, cleaner, &blocks, "", display);
    LIMIT
        .saturating_sub(draft.text.len())
        .saturating_sub(header::WORD_BYTES)
}

/// The verdict selects both the incident and its interpretation.
struct Crash<'a> {
    facts: &'a CrashFacts,
    event: runs::Incident,
    kind: runs::Kind,
}

/// Never substitute a recovered incident for the fatal one.
fn assess(facts: &CrashFacts) -> Option<Crash<'_>> {
    let assessment = runs::verdict(facts.own_run(), Some(&facts.crash));
    Some(Crash {
        facts,
        event: assessment.fatal?,
        kind: assessment.kind?,
    })
}

/// An automatic entry keeps its own incident even if the click comes a day later.
fn attached(input: &ReportInput) -> Option<Crash<'_>> {
    let (at, facts) = match &input.origin {
        Origin::Crash { at } => (*at, input.last_crash.as_ref()?),
        Origin::AttachedCrash { at, facts } => (*at, facts.as_ref()),
        _ => return None,
    };
    assess(facts).filter(|c| c.event.at == at)
}

/// The current run's links cannot describe the incident that prompted a restart.
fn failed_run<'a>(
    input: &'a ReportInput,
    crash: Option<&Crash<'a>>,
) -> Option<&'a runs::RunRecord> {
    match &input.origin {
        Origin::Frozen { run, .. } => Some(run),
        _ => crash.and_then(|c| c.facts.own_run()),
    }
}

/// Only incidents from the selected run can explain an automatic report.
fn failure(input: &ReportInput) -> Option<i64> {
    match input.origin {
        Origin::Crash { at } | Origin::AttachedCrash { at, .. } => Some(at),
        Origin::Frozen { since, .. } => Some(since),
        _ => None,
    }
}

/// Keep locally rendered numbers outside the vocabulary replacement pass.
fn field(cleaner: &mut Cleaner, field: Field) -> String {
    match field {
        Field::Literal(text) => text,
        Field::ForCleaner(text) => quote(cleaner, Some(&text)),
        Field::Code(text) => cleaner.code(&text).replace(['\r', '\n', '\t'], " "),
    }
}

/// Produce the draft with no blocks or the final file with the collector's cleaned blocks.
pub fn compose(input: &ReportInput, cleaner: &mut Cleaner, blocks: &[LogBlock]) -> Report {
    let words = clean_words(input, cleaner);
    with_display(input, cleaner, blocks, &words, &DisplayFacts::default())
}

/// Keep the same cleaned, bounded words for both picture captions and file revisions.
pub fn clean_words(input: &ReportInput, cleaner: &mut Cleaner) -> CleanWords {
    CleanWords(header::words(input, cleaner))
}

/// Only this module can construct trusted caption text.
pub struct CleanWords(String);

impl CleanWords {
    /// Text already cleaned for this report, including paragraph indentation.
    pub fn text(&self) -> &str {
        &self.0
    }
}

/// Compose from a retained edit and the panels actually observed at the press.
pub fn with_display(
    input: &ReportInput,
    cleaner: &mut Cleaner,
    blocks: &[LogBlock],
    words: &CleanWords,
    display: &DisplayFacts,
) -> Report {
    assemble(input, cleaner, blocks, words.text(), display)
}

/// Budget the draft without the editable text, then reuse the collected records for every edit.
fn assemble(
    input: &ReportInput,
    cleaner: &mut Cleaner,
    blocks: &[LogBlock],
    words: &str,
    display: &DisplayFacts,
) -> Report {
    let selected = attached(input);
    let attached = selected.as_ref();
    let latest = input
        .last_crash
        .as_ref()
        .and_then(assess)
        .filter(|c| (0..DAY_MS).contains(&input.pressed_at.saturating_sub(c.event.at)));
    let last_at = attached
        .into_iter()
        .chain(latest.as_ref())
        .map(|c| c.event.at)
        .filter(|&at| (0..DAY_MS).contains(&input.pressed_at.saturating_sub(at)))
        .max();
    let previous = failed_run(input, attached);
    let mut parts = vec![
        header::render(input, words),
        notes::render(
            input,
            attached,
            previous,
            last_at,
            cleaner,
            &display.other_panels,
        ),
    ];
    let object = !matches!(input.origin, Origin::StatusBar | Origin::Hotkey { .. });
    if object {
        parts.push(origin::render(
            input,
            attached,
            cleaner,
            display.status_window.as_ref(),
        ));
    }
    parts.push(cores::render(input, cleaner, previous, blocks));
    if !input.cores.is_empty() {
        parts.push(orders::render(input, cleaner));
        if let Some(details) = orders::display(display, input.table.as_ref()) {
            parts.push(details);
        }
        if failure(input).is_none() {
            parts.extend(history::render(input, cleaner));
        }
    }
    if !object {
        parts.push(origin::render(
            input,
            attached,
            cleaner,
            display.status_window.as_ref(),
        ));
    }
    parts.push(system::render(&input.system, last_at, cleaner));
    parts.push(coverage::summary(input, blocks, previous));
    let mut report = Report::default();
    if !report.append("Отчёт", &parts.join("\n\n")) {
        return report;
    }
    let other = latest.as_ref().filter(|c| {
        attached.is_none_or(|a| a.facts.crash.id != c.facts.crash.id || a.event.at != c.event.at)
    });
    for crash in attached.into_iter().chain(other) {
        let Some(lines) = crash_text::section(crash.facts, &input.system) else {
            continue;
        };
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
