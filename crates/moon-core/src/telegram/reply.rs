//! Split a composed reply into Telegram-safe pages.
//!
//! Pages are counted in UTF-16 code units as the Bot API does. The UI adapter owns localized
//! string composition; this module never chooses user-facing prose.

/// Telegram `sendMessage` text limit, counted in UTF-16 code units as the Bot API does.
pub const TELEGRAM_MESSAGE_UTF16_LIMIT: usize = 4096;

/// Split already-composed text into pages of at most [`TELEGRAM_MESSAGE_UTF16_LIMIT`] UTF-16
/// units, on Unicode scalar (codepoint) boundaries, preferring newlines then spaces.
///
/// Args:
///     text: Localized payload produced by the UI adapter. Must not be chosen here.
///
/// Returns:
///     Ordered pages. An empty input yields one empty page so a send still happens.
pub fn segment_pages(text: &str) -> Vec<String> {
    // A UTF-8 byte count bounds the number of UTF-16 units.
    if text.len() <= TELEGRAM_MESSAGE_UTF16_LIMIT {
        return vec![text.to_string()];
    }
    let mut pages = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let (page, tail) = split_one_page(rest);
        pages.push(page.to_string());
        rest = tail;
    }
    pages
}

/// UTF-16 code unit count, matching Telegram's 4096-character budget.
pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Split one Telegram-sized page, preferring a newline or whitespace boundary.
fn split_one_page(text: &str) -> (&str, &str) {
    let mut units = 0usize;
    let mut last_space = None;
    let mut last_newline = None;
    for (idx, ch) in text.char_indices() {
        let ch_units = ch.len_utf16();
        if units + ch_units > TELEGRAM_MESSAGE_UTF16_LIMIT {
            // idx is past at least one complete scalar: even a surrogate pair fits.
            let (head, tail) = text.split_at(last_newline.or(last_space).unwrap_or(idx));
            return (head.trim_end_matches(['\n', '\r']), tail.trim_start());
        }
        units += ch_units;
        let end = idx + ch.len_utf8();
        if ch == '\n' {
            last_newline = Some(end);
        } else if ch.is_whitespace() {
            last_space = Some(end);
        }
    }
    (text, "")
}
