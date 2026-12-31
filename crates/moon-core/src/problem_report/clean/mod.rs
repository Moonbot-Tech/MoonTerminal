//! One cleaner per problem report, shared by words, quoted errors and complete log records.
//! Build and run it off the UI thread. Only cut or truncate its output.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use regex::Regex;

use known::Known;
pub use known::KnownValues;
use record::Record;
use vocabulary::CORE_WORD;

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
    CoreUid(u64),
}

impl From<super::logs::Source> for Source {
    /// Keep the origin of a collector row identical on its first and later inspections.
    fn from(source: super::logs::Source) -> Self {
        match source {
            super::logs::Source::Terminal => Self::Own,
            super::logs::Source::Core(uid) => Self::CoreUid(uid),
        }
    }
}

/// Complete surviving records, including their line endings, and count of omitted records.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Cleaned {
    pub text: String,
    pub dropped: usize,
}

/// A raw id can occur on several cores. Keep unqualified references only while unambiguous.
#[derive(Default)]
struct StrategyNumbers {
    count: usize,
    by_id: HashMap<u64, HashMap<Option<u64>, usize>>,
}

/// Keep historical identities and the strongest classification reached by each name.
/// The private spellings must never appear in debug output.
#[derive(Clone, Default)]
pub struct MaskHistory {
    removed: Arc<Mutex<HashMap<u64, usize>>>,
    strong: Arc<Mutex<HashSet<String>>>,
    strategies: Arc<Mutex<StrategyNumbers>>,
    orders: Arc<Mutex<HashMap<String, usize>>>,
}

impl MaskHistory {
    /// Carry session privacy decisions forward, restarting both numbering sequences per report.
    pub fn for_report(&self) -> Self {
        Self {
            strategies: Default::default(),
            orders: Default::default(),
            ..self.clone()
        }
    }

    /// The client id crosses cores and writers. Its spelling never leaves this report.
    fn order_alias(&self, id: &str) -> String {
        let mut orders = self.orders.lock().unwrap_or_else(|e| e.into_inner());
        let next = orders.len() + 1;
        format!("<ордер {}>", orders.entry(id.to_owned()).or_insert(next))
    }

    /// Assign numbers on first use. Zero denotes a manual order. An unscoped log
    /// can borrow the sole known number, but must never choose between two cores.
    pub fn strategy_number(&self, core: Option<u64>, id: u64) -> Option<usize> {
        if id == 0 {
            return None;
        }
        let mut numbers = self.strategies.lock().unwrap_or_else(|e| e.into_inner());
        let StrategyNumbers { count, by_id } = &mut *numbers;
        let scopes = by_id.entry(id).or_default();
        if core.is_none() && !scopes.is_empty() {
            return if scopes.len() == 1 {
                scopes.values().next().copied()
            } else {
                None
            };
        }
        if let Some(number) = scopes.remove(&None) {
            scopes.insert(core, number);
            return Some(number);
        }
        Some(*scopes.entry(core).or_insert_with(|| {
            *count += 1;
            *count
        }))
    }

    /// Number a removed core only when a record actually refers to it.
    fn removed_alias(&self, uid: u64) -> String {
        let mut gone = self.removed.lock().unwrap_or_else(|e| e.into_inner());
        let next = gone.len() + 1;
        format!("{CORE_WORD} ?{}", gone.entry(uid).or_insert(next))
    }
}

/// Holds sensitive literal patterns and stable core, order and strategy numbers.
pub struct Cleaner {
    known: Known,
    secrets: secrets::Patterns,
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
        Self::with_history(values, MaskHistory::default())
    }

    /// Keep report numbers, historical core numbers and private names across dictionary refreshes.
    pub fn with_history(
        mut values: KnownValues,
        history: MaskHistory,
    ) -> Result<Self, &'static str> {
        let secrets = secrets::compile(std::mem::take(&mut values.secrets))?;
        Ok(Self {
            known: Known::new(values, history)?,
            secrets,
        })
    }

    /// Renew private spellings without renumbering historical log aliases.
    pub fn refresh(&mut self, values: KnownValues) -> Result<(), &'static str> {
        *self = Self::with_history(values, self.known.history.clone())?;
        Ok(())
    }

    /// Keep the trader's text readable, visibly marking suspicious fragments.
    pub fn words(&mut self, text: &str) -> String {
        self.clean(Record::new(text), None, false, true)
            .unwrap_or_else(|| "<скрыто>".into())
    }

    /// Quoted diagnostics use the same currency and ticker rules as logs.
    pub fn quote(&mut self, text: &str) -> String {
        self.clean(Record::new(text), None, false, false)
            .unwrap_or_else(|| "<скрыто>".into())
    }

    /// Clean a code place or a stack frame that `crash_text` has already validated.
    pub fn code(&mut self, text: &str) -> String {
        self.clean(Record::new(text), None, true, false)
            .unwrap_or_else(|| "<скрыто>".into())
    }

    /// The collector has already framed a complete row. Avoid adding a newline, searching
    /// for the same boundary again and copying the cleaned row into another buffer.
    pub(super) fn log_row(&mut self, line: &str, source: Source) -> Option<String> {
        self.clean(Record::new(line), Some(source), false, false)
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
            if let Some(clean) = self.log_row(body, source) {
                result.text.push_str(&clean);
                result.text.push_str(&record[body.len()..]);
            } else {
                result.dropped += 1;
            }
        }
        result
    }

    /// Only cached records contain trusted aliases. Restore them to slots before
    /// the new vocabulary can confuse a recorded identity with a later name.
    pub(super) fn recheck_record(&mut self, text: &str, source: Source) -> Option<String> {
        static ALIASES: LazyLock<Regex> = LazyLock::new(|| {
            fixed(&format!(
                r"{}|\b{{start-half}}{}\b{{end-half}}",
                vocabulary::PLACEHOLDER,
                vocabulary::bare_aliases()
            ))
        });
        let mut record = Record::new(text);
        record.edit(|text, out| {
            for alias in ALIASES.find_iter(text) {
                if matches!(alias.as_str(), "<сумма>" | "<процент>") {
                    // This is a complete scalar, even before a price or another field.
                    out.label(alias.range(), alias.as_str());
                } else {
                    out.hide(alias.range(), alias.as_str());
                }
            }
        });
        self.clean(record, Some(source), false, false)
    }

    /// Work on the whole record so a newline or nested label cannot expose half a key.
    fn clean(
        &mut self,
        mut record: Record,
        source: Option<Source>,
        code: bool,
        prose: bool,
    ) -> Option<String> {
        secrets::hide(&mut record, &self.secrets);
        let source_core = match source {
            Some(Source::CoreUid(uid)) => Some(uid),
            _ => None,
        };
        let core = self.labels(&mut record, source_core, prose);
        if !code {
            shapes::percentages(&mut record, &self.known.coins);
            angles::hide(
                &mut record,
                source.unwrap_or(Source::Own),
                &self.known,
                core,
            );
        }
        let slots = self.known.hide(&mut record, code, core);
        self.fields(&mut record, &slots, core, prose);
        if source.is_some() {
            self.command_strategies(&mut record, core);
        }
        shapes::hide(&mut record, &self.known, code, prose);
        let suspect = !code && leftovers::hide(&mut record);
        (!suspect || source.is_none()).then(|| record.finish())
    }

    /// Removed cores receive a stable local ordinal, never an invented configured uid.
    fn core_number(&self, digits: &str) -> String {
        let Ok(uid) = digits.parse::<u64>() else {
            return format!("{CORE_WORD} ?");
        };
        self.known.core_alias(Some(uid))
    }

    /// Render attached order and trade identities through the same map as log names.
    pub(super) fn strategy(&self, uid: u64, id: u64) -> String {
        self.known.strategy_alias(Some((uid, id)))
    }

    /// A number copied from a plate into prose is already an alias. Numeric
    /// log fields and complete typed labels always identify a wire strategy.
    fn strategy_label(&self, core: Option<u64>, digits: &str, prose: bool) -> String {
        let number = digits
            .parse::<u64>()
            .ok()
            .and_then(|id| {
                if prose && id != 0 {
                    let number = usize::try_from(id).ok()?;
                    let assigned = self
                        .known
                        .history
                        .strategies
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .count;
                    if number <= assigned {
                        return Some(number);
                    }
                }
                self.known.label_number(core, id)
            })
            .map_or_else(|| "?".to_owned(), |n| n.to_string());
        format!("{} {number}", vocabulary::STRATEGY_LABEL)
    }
}
