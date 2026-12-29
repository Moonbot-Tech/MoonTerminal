//! Distinguish the incident from the later click. Clean before clipping text.

use super::*;

/// Maximum scalar count shared with the report window.
pub const WORDS: usize = 8000;
/// A four-byte scalar costs more than even an indented newline.
pub(super) const WORD_BYTES: usize = WORDS * 4;

/// Clean the entire entry before applying the character limit and line indentation.
pub(super) fn words(input: &ReportInput, cleaner: &mut Cleaner) -> String {
    let mut words = cleaner.words(input.words.trim());
    clip(&mut words, WORDS);
    if words.is_empty() {
        return "трейдер ничего не написал".into();
    }
    words
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\n  ")
}

/// The local clock appears exactly once, next to the UTC time of collection.
pub(super) fn render(input: &ReportInput, words: &str) -> String {
    let when = failure(input);
    let action = if when.is_some() {
        "Собрано"
    } else {
        "Нажато"
    };
    let local = input.offset_secs.map_or_else(
        || UNKNOWN.into(),
        |secs| {
            let wall = time(input.pressed_at.saturating_add(i64::from(secs) * 1000));
            format!("{} ({})", wall.get(..5).unwrap_or(UNKNOWN), offset(secs))
        },
    );
    let mut header = format!(
        "MoonTerminal, отчёт о проблеме\n{action} {} UTC, у трейдера {local}",
        stamp(input.pressed_at, true)
    );
    if let Some(at) = when {
        header.push_str(&format!("\nСбой    {} UTC", stamp(at, true)));
    }
    format!("{header}\n\nЧТО СЛУЧИЛОСЬ\n  {words}")
}
