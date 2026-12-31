//! Keep generated aliases out of the input of every later pass.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

/// Single-character slots have no printable index for a later rule to mistake for data.
pub(super) const MASK: char = '\0';
pub(super) const LABEL: char = '\x01';
pub(super) const UNIT: char = '\x02';
pub(super) const PERCENT: char = '\x03';
const SLOTS: [char; 4] = [MASK, LABEL, UNIT, PERCENT];

/// The slots in the working text and the aliases in reading order always correspond.
#[derive(Default)]
pub(super) struct Record {
    text: String,
    saved: Vec<String>,
}

impl Record {
    /// Reuse the log sink's IP and port parser, which never consumes a control character.
    pub fn addresses(&mut self) {
        if let std::borrow::Cow::Owned(masked) = crate::applog::redact::addresses(&self.text) {
            self.text = masked;
        }
    }

    /// Strip terminal control sequences before matching even a single field or literal.
    pub fn new(input: &str) -> Self {
        static ANSI: LazyLock<Regex> = LazyLock::new(|| {
            super::fixed(
                r"(?:\x1b\[|\u009b)[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b\r\n]*(?:\x07|\x1b\\)|\x1b[ -/]*[0-~]",
            )
        });
        // Most wire replies are plain ASCII. They cannot contain invisible Unicode
        // formatting, and only the four reserved slots and ESC need normalization.
        if input.is_ascii() && !input.bytes().any(|b| b <= PERCENT as u8 || b == 0x1b) {
            return Self {
                text: input.to_owned(),
                saved: Vec::new(),
            };
        }
        let mut text = input.replace(SLOTS, "�");
        text.retain(|c| !crate::venue::is_invisible_format(c));
        if text.contains(['\x1b', '\u{9b}']) {
            text = ANSI.replace_all(&text, "").into_owned();
        }
        Self {
            text,
            saved: Vec::new(),
        }
    }

    /// Apply ordered, non-overlapping edits in one scan. Allocate only on the first change.
    pub fn edit(&mut self, pass: impl FnOnce(&str, &mut Edits<'_>)) {
        let mut edits = Edits {
            text: &self.text,
            saved: self.saved.iter(),
            next: Record::default(),
            at: 0,
        };
        pass(&self.text, &mut edits);
        if edits.at > 0 {
            edits.copy_to(self.text.len());
            *self = edits.next;
        }
    }

    /// Expand only slots emitted by the cleaner, once, after the last inspection.
    pub fn finish(self) -> String {
        if self.saved.is_empty() {
            return self.text;
        }
        let mut result = String::with_capacity(self.text.len());
        let mut parts = self.text.split(SLOTS);
        result.push_str(parts.next().unwrap_or_default());
        for (alias, part) in self.saved.into_iter().zip(parts) {
            result.push_str(&alias);
            result.push_str(part);
        }
        result
    }
}

/// A forward-only cursor, retaining aliases outside the replacement span.
pub(super) struct Edits<'a> {
    text: &'a str,
    saved: std::slice::Iter<'a, String>,
    next: Record,
    pub at: usize,
}

impl Edits<'_> {
    /// Locate the most recent slot for field classification in the next pass.
    pub fn last_slot(&self) -> usize {
        self.next.text.len() - 1
    }

    /// Copy the gap before the next change, including any earlier slots.
    fn copy_to(&mut self, end: usize) {
        let gap = &self.text[self.at..end];
        self.next.text.push_str(gap);
        self.next.saved.extend(
            self.saved
                .by_ref()
                .take(gap.matches(SLOTS).count())
                .cloned(),
        );
        self.at = end;
    }

    /// Replace a private span, consuming any enclosed aliases as part of the same value.
    pub fn hide(&mut self, span: Range<usize>, alias: &str) {
        self.put(span, alias, MASK);
    }

    /// Keep a private currency recognizable until the amount pass consumes both parts.
    pub fn unit(&mut self, span: Range<usize>, alias: &str) {
        self.put(span, alias, UNIT);
    }

    /// Keep a structured label distinct from a name matched in free text.
    pub fn label(&mut self, span: Range<usize>, alias: &str) {
        self.put(span, alias, LABEL);
    }

    /// A result percentage can precede a second, monetary reading in the same field.
    pub fn percent(&mut self, span: Range<usize>) {
        self.put(span, "<процент>", PERCENT);
    }

    /// Skip matches swallowed by a preceding variable-width replacement.
    fn put(&mut self, span: Range<usize>, alias: &str, slot: char) {
        if span.start < self.at || span.is_empty() {
            return;
        }
        self.copy_to(span.start);
        for _ in self.text[span.clone()].matches(SLOTS) {
            self.saved.next();
        }
        self.next.text.push(slot);
        self.next.saved.push(alias.to_owned());
        self.at = span.end;
    }
}
