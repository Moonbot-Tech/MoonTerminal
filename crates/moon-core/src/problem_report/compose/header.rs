//! Distinguish the incident from the later click. Clean before clipping text.

use super::*;

const WORDS: usize = 8000;

/// The local clock appears exactly once, next to the UTC time of collection.
pub(super) fn render(input: &ReportInput, cleaner: &mut Cleaner) -> String {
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
    let mut words = cleaner.words(input.words.trim());
    if let Some((end, _)) = words
        .char_indices()
        .nth(WORDS - 1)
        .filter(|_| words.chars().nth(WORDS).is_some())
    {
        words.truncate(end);
        words.push('…');
    }
    if words.is_empty() {
        words.push_str("трейдер ничего не написал");
    }
    format!(
        "{header}\n\nЧТО СЛУЧИЛОСЬ\n  {}",
        words
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\n', "\n  ")
    )
}
