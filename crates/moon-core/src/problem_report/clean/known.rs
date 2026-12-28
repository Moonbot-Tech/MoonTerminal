//! Caller-supplied vocabulary and its report-local lookup tables.

use std::collections::{HashMap, HashSet};
use std::fmt;

use regex::{Regex, RegexBuilder};

use super::record::Record;
use super::vocabulary::{CRATES, Kind, diagnostic_word, kind};

/// Plain data collected for one report. Never serialize or log the contents.
#[derive(Default)]
pub struct KnownValues {
    pub cores: Vec<(u64, String)>,
    /// Strategy ids are scoped to their core uid.
    pub strategies: Vec<(u64, u64, String)>,
    pub groups: Vec<String>,
    pub own_presets: Vec<String>,
    pub shipped_presets: Vec<String>,
    pub workspaces: Vec<String>,
    pub servers: Vec<String>,
    pub logins: Vec<String>,
    pub hosts: Vec<String>,
    pub secrets: Vec<String>,
    pub coins: Vec<String>,
    pub exchanges: Vec<String>,
    pub strategy_kinds: Vec<String>,
}

impl fmt::Debug for KnownValues {
    /// Keep diagnostic dumps of report inputs free of credentials and names.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KnownValues").finish_non_exhaustive()
    }
}

/// A name's alias in prose and its eligibility outside a field or guillemets.
struct Name {
    alias: String,
    weak: bool,
    strategy_alias: Option<String>,
}

/// Retain the field class and any alternative strategy identity across name replacement.
#[derive(Default)]
pub(super) struct Slots {
    pub headers: HashMap<usize, Kind>,
    pub strategies: HashMap<usize, String>,
}

/// Lookups for typed fields and a single longest-first search for names in prose.
#[derive(Default)]
pub(super) struct Known {
    pub cores: HashSet<u64>,
    pub shipped: HashSet<String>,
    pub coins: HashSet<String>,
    pub exchanges: HashSet<String>,
    core_names: HashMap<String, u64>,
    strategies: HashMap<String, Option<(u64, u64)>>,
    strategy_prefix: Option<Regex>,
    names: HashMap<String, Name>,
    exact_words: HashSet<String>,
    pattern: Option<Regex>,
}

/// Bound the expanded Unicode and escape alternatives without rejecting large inventories.
pub(super) fn compile(pattern: String) -> Result<Option<Regex>, &'static str> {
    if pattern.is_empty() {
        return Ok(None);
    }
    RegexBuilder::new(&pattern)
        .size_limit(64 * 1024 * 1024)
        .build()
        .map(Some)
        .map_err(|_| "report vocabulary exceeds regex limits")
}

/// A custom heading followed by a colon introduces prose unless it names credentials.
fn header_kind(name: &str, key: &str, tail: &str) -> Option<Kind> {
    let class = super::fields::classify(name);
    if tail.starts_with(['=', '＝']) {
        return class.or(Some(Kind::Name));
    }
    class.filter(|&class| class == Kind::Key || kind(key).is_some())
}

/// Normalize the caller's spelling in the same way as the record being searched.
fn normalized(value: &str) -> String {
    let mut value = value.to_lowercase();
    value.retain(|c| !crate::venue::is_invisible_format(c));
    if value.contains(char::is_whitespace) {
        return value.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    value
}

/// A wrapped or tab-separated display name occupies one continuous private span.
fn literal(key: &str) -> String {
    regex::escape(key).replace(' ', r"\s+")
}

/// Share prefixes so the Unicode boundary search does not retry thousands of similar names.
/// Reverse lexical order puts every extension before its prefix, including at the nesting cap.
fn alternatives(keys: &[&str], offset: usize, depth: usize) -> String {
    let next = |key: &&str| key[offset..].chars().next();
    keys.chunk_by(|a, b| depth > 0 && next(a) == next(b))
        .map(|group| {
            if let [key] = group {
                return literal(&key[offset..]);
            }
            // Distinct keys sharing a prefix cannot both end here.
            let Some(c) = group.first().and_then(next) else {
                return String::new();
            };
            let prefix = literal(&c.to_string());
            let rest = alternatives(group, offset + c.len_utf8(), depth - 1);
            format!("{prefix}(?:{rest})")
        })
        .collect::<Vec<_>>()
        .join("|")
}

impl Known {
    /// Keep original spellings of common words while resolving duplicates by folded name.
    pub fn new(input: KnownValues) -> Result<Self, &'static str> {
        let mut known = Self::default();
        let mut ordinary: HashSet<_> = input
            .coins
            .iter()
            .chain(&input.exchanges)
            .chain(&input.strategy_kinds)
            .map(|s| normalized(s))
            .collect();
        ordinary.insert("default".into());
        known.exact_words.extend(
            input
                .cores
                .iter()
                .map(|(_, name)| name)
                .chain(input.strategies.iter().map(|(_, _, name)| name))
                .chain(&input.groups)
                .chain(&input.own_presets)
                .chain(&input.workspaces)
                .chain(&input.servers)
                .chain(&input.hosts)
                .chain(&input.logins)
                .filter(|name| diagnostic_word(&normalized(name)))
                .cloned(),
        );
        known
            .coins
            .extend(input.coins.iter().map(|s| s.to_uppercase()));
        known
            .exchanges
            .extend(input.exchanges.iter().map(|s| normalized(s)));
        known
            .shipped
            .extend(input.shipped_presets.iter().map(|s| normalized(s)));
        let mut add = |value: String, alias: String| {
            let weak = value.chars().count() < 3
                || value.chars().all(char::is_numeric)
                || !value.chars().any(char::is_alphanumeric)
                || ordinary.contains(&value);
            known.names.entry(value).or_insert(Name {
                alias,
                weak,
                strategy_alias: None,
            });
        };
        for (uid, name) in input.cores {
            let name = normalized(&name);
            known.cores.insert(uid);
            known.core_names.insert(name.clone(), uid);
            add(name, format!("Ядро {uid}"));
        }
        for (uid, id, name) in input.strategies {
            let identity = Some((uid, id));
            let entry = known
                .strategies
                .entry(normalized(&name))
                .or_insert(identity);
            if *entry != identity {
                *entry = None;
            }
        }
        for (name, identity) in &known.strategies {
            add(name.clone(), strategy(*identity));
        }
        for (names, alias) in [
            (input.groups, "группа"),
            (input.own_presets, "свой пресет"),
            (input.workspaces, "группа"),
            (input.servers, "<адрес>"),
            (input.hosts, "<адрес>"),
            (input.logins, "<имя>"),
        ] {
            for name in names {
                add(normalized(&name), alias.into());
            }
        }
        for (key, name) in &mut known.names {
            if let Some(identity) = known.strategies.get(key) {
                let alias = strategy(*identity);
                if name.alias != alias {
                    name.strategy_alias = Some(alias);
                }
            }
        }
        // Boundaries belong inside the search so rejected names cannot shadow shorter matches.
        let mut keys: Vec<_> = known
            .names
            .keys()
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .collect();
        keys.sort_unstable_by(|a, b| b.cmp(a));
        if !keys.is_empty() {
            let alternatives = alternatives(&keys, 0, 32);
            known.pattern = compile(format!(
                r"(?i)\b{{start-half}}(?:{alternatives})\b{{end-half}}"
            ))?;
        }
        keys.retain(|key| known.strategies.contains_key(*key));
        if !keys.is_empty() {
            known.strategy_prefix = compile(format!(r"(?i)^(?:{})>", alternatives(&keys, 0, 32)))?;
        }
        Ok(known)
    }

    /// Resolve even weak names when the field identifies the class.
    pub fn core(&self, value: &str) -> String {
        self.core_names
            .get(&normalized(value))
            .map_or_else(|| "Ядро ?".into(), |uid| format!("Ядро {uid}"))
    }

    /// Unknown and ambiguous names must not implicate a specific strategy.
    pub fn strategy(&self, value: &str) -> String {
        strategy(self.strategies.get(&normalized(value)).copied().flatten())
    }

    /// An internal '>' can belong to a strategy, while a later '>' can be a comparison.
    pub fn strategy_end(&self, segment: &str) -> Option<usize> {
        let last = segment.rfind('>')?;
        if !segment[..last].contains('>') {
            return Some(last);
        }
        self.strategy_prefix
            .as_ref()?
            .find(segment)
            .map(|m| m.end() - 1)
    }

    /// Keep module paths and case-distinct log words while retaining private header classes.
    pub fn hide(&self, record: &mut Record, code: bool) -> Slots {
        let mut slots = Slots::default();
        let Some(pattern) = &self.pattern else {
            return slots;
        };
        record.edit(|text, out| {
            for m in pattern.find_iter(text) {
                if !code && workspace_segment(&text[..m.start()], m.as_str(), &text[m.end()..]) {
                    continue;
                }
                let key = normalized(m.as_str());
                let name = self.names.get(&key);
                let before = text[..m.start()].chars().next_back();
                let after = text[m.end()..].chars().next();
                let tail = text[m.end()..].trim_start_matches(['\\', '"', '\'', ']', ' ', '\t']);
                let header = tail.starts_with(['=', ':', '＝', '：']) && !tail.starts_with("::");
                let quoted = before == Some('«') && after == Some('»');
                if !quoted && diagnostic_word(&key) && !self.exact_words.contains(m.as_str()) {
                    continue;
                }
                if name.is_some_and(|n| n.weak)
                    && !(quoted || (header && key.chars().any(char::is_alphabetic)))
                {
                    continue;
                }
                // Unicode simple folding can match a spelling outside the lowercase map.
                let alias = name.map_or("<скрыто>", |n| n.alias.as_str());
                let class = header
                    .then(|| header_kind(m.as_str(), &key, tail))
                    .flatten();
                // A free heading must not become a Russian field on the next export.
                if header && class.is_none() && matches!(alias, "группа" | "свой пресет")
                {
                    out.hide(m.range(), &format!("<{alias}>"));
                } else {
                    out.hide(m.range(), alias);
                }
                if let Some(class) = class {
                    slots.headers.insert(out.last_slot(), class);
                }
                if let Some(alias) = name.and_then(|n| n.strategy_alias.as_ref()) {
                    slots.strategies.insert(out.last_slot(), alias.clone());
                }
            }
        });
        slots
    }
}

/// Walk back through adjacent Rust identifiers only, stopping at prose or a foreign root.
fn workspace_segment(mut before: &str, name: &str, after: &str) -> bool {
    if !(before.ends_with("::") || after.starts_with("::")) || !name.chars().all(super::word) {
        return false;
    }
    let mut root = name;
    while let Some(head) = before.strip_suffix("::") {
        before = head.trim_end_matches(super::word);
        root = &head[before.len()..];
        if root.is_empty() {
            return false;
        }
    }
    CRATES.contains(&root)
}

/// Standalone names use the report's capitalized form, labels have their own grammar.
fn strategy(identity: Option<(u64, u64)>) -> String {
    identity.map_or_else(|| "стратегия ?".into(), |(_, id)| format!("Стратегия {id}"))
}
