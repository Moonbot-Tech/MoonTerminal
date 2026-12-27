//! Caller-supplied vocabulary and its report-local lookup tables.

use std::collections::{HashMap, HashSet};
use std::fmt;

use regex::Regex;

use super::record::Record;
use super::word;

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

/// Compile literal alternatives without reflecting a private pattern into an error.
pub(super) fn literals<'a>(
    values: impl Iterator<Item = &'a str>,
) -> Result<Option<Regex>, &'static str> {
    let mut keys: Vec<_> = values.filter(|s| !s.is_empty()).collect();
    if keys.is_empty() {
        return Ok(None);
    }
    keys.sort_unstable_by_key(|s| std::cmp::Reverse(s.len()));
    let pattern = keys
        .into_iter()
        .map(regex::escape)
        .collect::<Vec<_>>()
        .join("|");
    Regex::new(&pattern)
        .map(Some)
        .map_err(|_| "report vocabulary exceeds regex limits")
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
            .map(|s| s.to_lowercase())
            .collect();
        ordinary.insert("default".into());
        known.coins.extend(input.coins);
        known.shipped.extend(input.shipped_presets);
        let mut add = |value: String, alias: String| {
            let weak = value.chars().count() < 3
                || value.chars().all(char::is_numeric)
                || ordinary.contains(&value.to_lowercase());
            known.names.entry(value).or_insert(Name { alias, weak });
        };
        for (uid, name) in input.cores {
            known.cores.insert(uid);
            known.core_names.insert(name.clone(), uid);
            add(name, format!("Ядро {uid}"));
        }
        for (uid, id, name) in input.strategies {
            let identity = Some((uid, id));
            let entry = known.strategies.entry(name).or_insert(identity);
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
                add(name, alias.into());
            }
        }
        known.pattern = literals(known.names.keys().map(String::as_str))?;
        Ok(known)
    }

    /// Resolve even weak names when the field identifies the class.
    pub fn core(&self, value: &str) -> String {
        self.core_names
            .get(value)
            .map_or_else(|| "Ядро ?".into(), |uid| format!("Ядро {uid}"))
    }

    /// Unknown and ambiguous names must not implicate a specific strategy.
    pub fn strategy(&self, value: &str) -> String {
        strategy(self.strategies.get(value).copied().flatten())
    }

    /// Protect whole names while leaving ordinary words in free text alone.
    pub fn hide(&self, record: &mut Record) {
        let Some(pattern) = &self.pattern else { return };
        record.edit(|text, out| {
            for m in pattern.find_iter(text) {
                let Some(name) = self.names.get(m.as_str()) else {
                    continue;
                };
                let before = text[..m.start()].chars().next_back();
                let after = text[m.end()..].chars().next();
                if before.is_some_and(word) || after.is_some_and(word) {
                    continue;
                }
                // A coincidentally named field must still consume its private value.
                let tail = text[m.end()..].trim_start_matches(['"', '\'', ' ', '\t']);
                if tail.starts_with(['=', ':']) && super::fields::classify(m.as_str()).is_some() {
                    continue;
                }
                if !name.weak || (before == Some('«') && after == Some('»')) {
                    out.hide(m.range(), &name.alias);
                }
            }
        });
    }
}

/// Standalone names use the report's capitalized form, labels have their own grammar.
fn strategy(identity: Option<(u64, u64)>) -> String {
    identity.map_or_else(|| "стратегия ?".into(), |(_, id)| format!("Стратегия {id}"))
}
