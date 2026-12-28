//! Caller-supplied vocabulary and its report-local lookup tables.

use std::collections::{HashMap, HashSet};
use std::fmt;

use regex::Regex;

use super::record::Record;
use super::vocabulary::{Kind, kind};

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
}

/// Lookups for typed fields and a single longest-first search for names in prose.
#[derive(Default)]
pub(super) struct Known {
    pub cores: HashSet<u64>,
    pub shipped: HashSet<String>,
    pub coins: HashSet<String>,
    core_names: HashMap<String, u64>,
    strategies: HashMap<String, Option<(u64, u64)>>,
    names: HashMap<String, Name>,
    pattern: Option<Regex>,
}

/// Compile the alternatives without reflecting a private pattern into an error.
pub(super) fn compile(pattern: String) -> Result<Option<Regex>, &'static str> {
    if pattern.is_empty() {
        return Ok(None);
    }
    Regex::new(&pattern)
        .map(Some)
        .map_err(|_| "report vocabulary exceeds regex limits")
}

/// A custom heading followed by a colon introduces prose unless it names credentials.
fn header_kind(name: &str, key: &str, tail: &str) -> Option<Kind> {
    let class = super::fields::classify(name);
    if tail.starts_with('=') {
        return class.or(Some(Kind::Name));
    }
    class.filter(|&class| class == Kind::Key || kind(key).is_some())
}

/// Normalize the caller's spelling in the same way as the record being searched.
fn normalized(value: &str) -> String {
    let mut value = value.to_lowercase();
    value.retain(|c| !crate::venue::is_invisible_format(c));
    value
}

impl Known {
    /// Resolve duplicate strategy names before issuing aliases, including equal ids on different cores.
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
        known
            .coins
            .extend(input.coins.iter().map(|s| s.to_uppercase()));
        known
            .shipped
            .extend(input.shipped_presets.iter().map(|s| normalized(s)));
        let mut add = |value: String, alias: String| {
            let weak = value.chars().count() < 3
                || !value.chars().any(char::is_alphabetic)
                || ordinary.contains(&value);
            known.names.entry(value).or_insert(Name { alias, weak });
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
        // Boundaries belong inside the search so rejected names cannot shadow shorter matches.
        let mut keys: Vec<_> = known.names.keys().filter(|s| !s.is_empty()).collect();
        keys.sort_unstable_by_key(|s| std::cmp::Reverse(s.len()));
        if !keys.is_empty() {
            let alternatives = keys
                .into_iter()
                .map(|k| regex::escape(k))
                .collect::<Vec<_>>()
                .join("|");
            known.pattern = compile(format!(
                r"(?i)\b{{start-half}}(?:{alternatives})\b{{end-half}}"
            ))?;
        }
        Ok(known)
    }

    /// Resolve even weak names when the field identifies the class.
    pub fn core(&self, value: &str) -> String {
        self.core_names
            .get(&value.to_lowercase())
            .map_or_else(|| "Ядро ?".into(), |uid| format!("Ядро {uid}"))
    }

    /// Unknown and ambiguous names must not implicate a specific strategy.
    pub fn strategy(&self, value: &str) -> String {
        strategy(
            self.strategies
                .get(&value.to_lowercase())
                .copied()
                .flatten(),
        )
    }

    /// Keep a private header's class available without exposing its spelling to later rules.
    pub fn hide(&self, record: &mut Record) -> HashMap<usize, Kind> {
        let mut headers = HashMap::new();
        let Some(pattern) = &self.pattern else {
            return headers;
        };
        record.edit(|text, out| {
            for m in pattern.find_iter(text) {
                let key = m.as_str().to_lowercase();
                let name = self.names.get(&key);
                let before = text[..m.start()].chars().next_back();
                let after = text[m.end()..].chars().next();
                let tail = text[m.end()..].trim_start_matches(['"', '\'', ' ', '\t']);
                let header = tail.starts_with(['=', ':']) && !tail.starts_with("::");
                let quoted = before == Some('«') && after == Some('»');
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
                    headers.insert(out.last_slot(), class);
                }
            }
        });
        headers
    }
}

/// Standalone names use the report's capitalized form, labels have their own grammar.
fn strategy(identity: Option<(u64, u64)>) -> String {
    identity.map_or_else(|| "стратегия ?".into(), |(_, id)| format!("Стратегия {id}"))
}
