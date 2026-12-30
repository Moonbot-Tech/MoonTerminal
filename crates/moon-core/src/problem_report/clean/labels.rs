//! Parse the label grammar written by the feed without trusting the enclosed name.

use std::sync::LazyLock;

use regex::Regex;

use super::{
    Cleaner, fixed,
    record::{MASK, Record},
    vocabulary::{GROUP_ALIAS, PRESET_ALIAS},
    word,
};

/// Shared with the credential scan so both agree on the opening delimiter.
pub(super) static LABELS: LazyLock<Regex> = LazyLock::new(|| {
    fixed(r"core [0-9\x00]+ «|strat (?:[0-9\x00]+|\?)(?: «)?|(?:group|preset|[0-9\x00]+) «")
});

impl Cleaner {
    /// Resolve the writer's id even for old names, keeping strategy and core numbers distinct.
    pub(super) fn labels(
        &mut self,
        record: &mut Record,
        source_core: Option<u64>,
        prose: bool,
    ) -> Option<u64> {
        let mut core = source_core;
        record.edit(|text, out| {
            for m in LABELS.find_iter(text) {
                if m.start() < out.at {
                    continue;
                }
                let bare = m.as_str().starts_with(|c: char| c.is_ascii_digit());
                if text[..m.start()]
                    .chars()
                    .next_back()
                    .is_some_and(|c| word(c) || (bare && matches!(c, '.' | ':')))
                {
                    continue;
                }
                let mut end = m.end();
                let (head, name) = if let Some(head) = m.as_str().strip_suffix(" «") {
                    let Some((name, _)) = text[end..].split_once('»') else {
                        out.hide(m.start()..text.len(), "<скрыто>");
                        break;
                    };
                    end += name.len() + '»'.len_utf8();
                    (head, name)
                } else {
                    if text[end..].starts_with(word) {
                        continue;
                    }
                    (m.as_str(), "")
                };
                let alias = match head {
                    s if s.contains(MASK) => "<скрыто>".into(),
                    "group" => GROUP_ALIAS.into(),
                    "preset" if self.known.shipped.contains(&name.to_lowercase()) => {
                        format!("пресет «{name}»")
                    }
                    "preset" => PRESET_ALIAS.into(),
                    s if s.starts_with("strat ") => {
                        let digits = &s["strat ".len()..];
                        let owner = core.or_else(|| self.known.strategy_core(name, digits));
                        self.strategy_label(owner, digits, prose && name.is_empty())
                    }
                    s => {
                        let digits = s.strip_prefix("core ").unwrap_or(s);
                        core = source_core.or_else(|| digits.parse().ok());
                        self.core_number(digits)
                    }
                };
                out.label(m.start()..end, &alias);
            }
        });
        core
    }

    /// Resolve legacy command diagnostics only after whole private names have
    /// been hidden. A trader's prose may already refer to the displayed number.
    pub(super) fn command_strategies(&self, record: &mut Record, core: Option<u64>) {
        static COMMAND: LazyLock<Regex> = LazyLock::new(|| {
            fixed(r"\b(?:strategy |(?:DisableRunning|Delete|Restore)Strategy id=)([0-9]+)\b")
        });
        record.edit(|text, out| {
            for matched in COMMAND.captures_iter(text) {
                if let (Some(full), Some(id)) = (matched.get(0), matched.get(1)) {
                    let start = if full.as_str().starts_with("strategy ") {
                        full.start()
                    } else {
                        id.start()
                    };
                    out.label(
                        start..id.end(),
                        &self.strategy_label(core, id.as_str(), false),
                    );
                }
            }
        });
    }
}
