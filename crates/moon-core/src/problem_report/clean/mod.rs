//! One cleaner per problem report, shared by words, quoted errors and complete log records.
//! Build and run it off the UI thread. Only cut or truncate its output.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use regex::Regex;

use known::Known;
pub use known::KnownValues;
use record::Record;

mod angles;
mod fields;
mod known;
mod labels;
mod leftovers;
mod record;
mod secrets;
mod shapes;
mod vocabulary;

#[cfg(test)]
mod tests;

/// The origin of a record never vouches for free text inside it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Own,
    Core,
}

/// Complete surviving records, including their line endings, and count of omitted records.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Cleaned {
    pub text: String,
    pub dropped: usize,
}

/// One numbering for all picture captions, logs and text revisions of a report.
#[derive(Clone, Debug, Default)]
pub struct RemovedCores(Arc<Mutex<HashMap<u64, usize>>>);

/// Holds sensitive literal patterns and stable numbers for cores missing from the snapshot.
pub struct Cleaner {
    known: Known,
    secrets: secrets::Patterns,
    gone: RemovedCores,
}

/// Compile only fixed, source-controlled expressions here.
fn fixed(pattern: &str) -> Regex {
    Regex::new(pattern).expect("invalid static report pattern")
}

/// Match the Unicode word boundaries used in the name pattern, including combining marks.
fn word(c: char) -> bool {
    static WORD: LazyLock<Regex> = LazyLock::new(|| fixed(r"\w"));
    if c.is_ascii() {
        c.is_ascii_alphanumeric() || c == '_'
    } else {
        WORD.is_match(c.encode_utf8(&mut [0; 4]))
    }
}

impl Cleaner {
    /// Build the literal searches once. Refuse an oversized dictionary without echoing its contents.
    pub fn new(values: KnownValues) -> Result<Self, &'static str> {
        Self::with_removed(values, RemovedCores::default())
    }

    /// Share only historical core numbers across independently compiled dictionaries.
    pub fn with_removed(
        mut values: KnownValues,
        removed: RemovedCores,
    ) -> Result<Self, &'static str> {
        let secrets = secrets::compile(std::mem::take(&mut values.secrets))?;
        Ok(Self {
            known: Known::new(values)?,
            secrets,
            gone: removed,
        })
    }

    /// Renew private spellings without renumbering historical log aliases.
    pub fn refresh(&mut self, values: KnownValues) -> Result<(), &'static str> {
        *self = Self::with_removed(values, self.gone.clone())?;
        Ok(())
    }

    /// Keep the trader's text readable, visibly marking suspicious fragments.
    pub fn words(&mut self, text: &str) -> String {
        self.clean(text, None, false, true)
            .unwrap_or_else(|| "<скрыто>".into())
    }

    /// Quoted diagnostics use the same currency and ticker rules as logs.
    pub fn quote(&mut self, text: &str) -> String {
        self.clean(text, None, false, false)
            .unwrap_or_else(|| "<скрыто>".into())
    }

    /// Clean a code place or a stack frame that `crash_text` has already validated.
    pub fn code(&mut self, text: &str) -> String {
        self.clean(text, None, true, false)
            .unwrap_or_else(|| "<скрыто>".into())
    }

    /// Group continuations with their timestamp. Discard a torn last record before exporting it.
    pub fn log(&mut self, text: &str, source: Source) -> Cleaned {
        static HEADER: LazyLock<Regex> = LazyLock::new(|| {
            fixed(
                r"(?m)^(?:[0-9]{4}-[0-9]{2}-[0-9]{2} )?[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]{3})?[ \t]",
            )
        });
        let mut result = Cleaned::default();
        let mut start = 0;
        for end in HEADER
            .find_iter(text)
            .map(|m| m.start())
            .chain([text.len()])
        {
            if end == start {
                continue;
            }
            let record = &text[start..end];
            start = end;
            let Some(line) = record.strip_suffix('\n') else {
                result.dropped += 1;
                continue;
            };
            let body = line.strip_suffix('\r').unwrap_or(line);
            if let Some(clean) = self.clean(body, Some(source), false, false) {
                result.text.push_str(&clean);
                result.text.push_str(&record[body.len()..]);
            } else {
                result.dropped += 1;
            }
        }
        result
    }

    /// Work on the whole record so a newline or nested label cannot expose half a key.
    fn clean(
        &mut self,
        text: &str,
        source: Option<Source>,
        code: bool,
        prose: bool,
    ) -> Option<String> {
        let mut record = Record::new(text);
        secrets::hide(&mut record, &self.secrets);
        self.labels(&mut record);
        if !code {
            angles::hide(&mut record, source.unwrap_or(Source::Own), &self.known);
        }
        let slots = self.known.hide(&mut record, code);
        self.fields(&mut record, &slots);
        shapes::hide(&mut record, &self.known, code, prose);
        let suspect = !code && leftovers::hide(&mut record);
        (!suspect || source.is_none()).then(|| record.finish())
    }

    /// Removed cores receive a stable local ordinal, never an invented configured uid.
    fn core_number(&self, digits: &str) -> String {
        let Ok(uid) = digits.parse::<u64>() else {
            return "Ядро ?".into();
        };
        if self.known.cores.contains(&uid) {
            return format!("Ядро {uid}");
        }
        let number = {
            let mut gone = self.gone.0.lock().unwrap_or_else(|e| e.into_inner());
            let next = gone.len() + 1;
            *gone.entry(uid).or_insert(next)
        };
        format!("Ядро ?{number}")
    }
}
