//! Caller-supplied vocabulary and its report-local lookup tables.

use std::collections::{HashMap, HashSet};
use std::fmt;

use regex::{Regex, RegexBuilder};

use super::record::Record;
use super::vocabulary::{
    CORE_WORD, CRATES, GROUP_ALIAS, Kind, PRESET_ALIAS, STRATEGY_LABEL, STRATEGY_WORD,
    diagnostic_word, kind,
};

/// Plain data collected for one report. Never serialize or log the contents.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct KnownValues {
    /// Only servers configured at the press may identify themselves by uid.
    pub cores: Vec<(u64, String)>,
    pub historical_cores: Vec<(u64, String)>,
    /// Strategy ids are scoped to their core uid.
    pub strategies: Vec<(u64, u64, String)>,
    pub groups: Vec<String>,
    pub own_presets: Vec<String>,
    pub shipped_presets: Vec<String>,
    pub workspaces: Vec<String>,
    /// Free-form dock and chart captions have no portable identity.
    pub panel_labels: Vec<String>,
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

/// Keep identities unresolved until the spelling actually occurs in a report.
enum Alias {
    Text(String),
    Core(Option<u64>),
    Strategy,
}

/// A name's alias in prose and its eligibility outside a field or guillemets.
struct Name {
    alias: Alias,
    weak: bool,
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
    pub history: super::MaskHistory,
    cores: HashSet<u64>,
    glued_units: Option<Regex>,
    pub shipped: HashSet<String>,
    /// Listed spellings for amounts and uppercase keys for market lookup.
    pub coins: HashSet<String>,
    pub exchanges: HashSet<String>,
    core_names: HashMap<String, Option<u64>>,
    strategies: HashMap<String, HashMap<u64, Option<u64>>>,
    strategy_cores: HashMap<u64, Option<u64>>,
    strategy_prefix: Option<Regex>,
    names: HashMap<String, Name>,
    exact_words: HashSet<String>,
    pattern: Option<Regex>,
    compound_paths: bool,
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

/// A custom heading cannot turn a credential or a trade amount into public prose.
fn header_kind(name: &str, key: &str, tail: &str) -> Option<Kind> {
    let class = super::fields::classify(name);
    if tail.starts_with(['=', '＝']) {
        return class.or(Some(Kind::Name));
    }
    class.filter(|&class| {
        matches!(
            class,
            Kind::Key
                | Kind::Sum
                | Kind::OrderSize
                | Kind::Remainder
                | Kind::ClientOrder
                | Kind::Volume
                | Kind::MarketVolume
        ) || kind(key).is_some()
    })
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
    /// Resolve duplicates by folded name without allocating numbers in hash iteration order.
    pub fn new(input: KnownValues, history: super::MaskHistory) -> Result<Self, &'static str> {
        let mut known = Self {
            history,
            ..Self::default()
        };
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
                .chain(&input.historical_cores)
                .map(|(_, name)| name)
                .chain(input.strategies.iter().map(|(_, _, name)| name))
                .chain(&input.groups)
                .chain(&input.own_presets)
                .chain(&input.workspaces)
                .chain(&input.panel_labels)
                .chain(&input.servers)
                .chain(&input.hosts)
                .chain(&input.logins)
                .filter(|name| diagnostic_word(&normalized(name)))
                .cloned(),
        );
        known
            .coins
            .extend(input.coins.iter().map(|s| s.to_uppercase()));
        known.coins.extend(input.coins);
        known
            .exchanges
            .extend(input.exchanges.iter().map(|s| normalized(s)));
        known
            .shipped
            .extend(input.shipped_presets.iter().map(|s| normalized(s)));
        let mut add = |value: String, alias: Alias| {
            let weak = value.chars().count() < 3
                || value.chars().all(char::is_numeric)
                || !value.chars().any(char::is_alphanumeric)
                || ordinary.contains(&value);
            known.names.entry(value).or_insert(Name { alias, weak });
        };
        known.cores.extend(input.cores.iter().map(|(uid, _)| *uid));
        for (uid, name) in input.cores.into_iter().chain(input.historical_cores) {
            let name = normalized(&name);
            // A retained spelling can outlive a rename and then belong to another core.
            let identity = known.core_names.entry(name).or_insert(Some(uid));
            if *identity != Some(uid) {
                *identity = None;
            }
        }
        for (name, identity) in &known.core_names {
            add(name.clone(), Alias::Core(*identity));
        }
        for (uid, id, name) in input.strategies {
            // A configured slot alone has no numeric identity. Prefer a live or manual
            // match even if it is seen later, preserving ambiguity between real ids.
            let owners = known.strategies.entry(normalized(&name)).or_default();
            if id == 0 {
                continue;
            }
            let core = known.strategy_cores.entry(id).or_insert(Some(uid));
            if *core != Some(uid) {
                *core = None;
            }
            let entry = owners.entry(uid).or_insert(Some(id));
            if *entry != Some(id) {
                *entry = None;
            }
        }
        for name in known.strategies.keys() {
            add(name.clone(), Alias::Strategy);
        }
        for (names, alias) in [
            (input.groups, GROUP_ALIAS),
            (input.own_presets, PRESET_ALIAS),
            (input.workspaces, GROUP_ALIAS),
            (input.panel_labels, "<имя>"),
            (input.servers, "<адрес>"),
            (input.hosts, "<адрес>"),
            (input.logins, "<имя>"),
        ] {
            for name in names {
                add(normalized(&name), Alias::Text(alias.into()));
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
        known.compound_paths = keys.iter().any(|key| key.contains("::"));
        if !keys.is_empty() {
            let alternatives = alternatives(&keys, 0, 32);
            known.pattern = compile(format!(
                r"(?i)\b{{start-half}}(?:{alternatives})\b{{end-half}}"
            ))?;
        }
        // A unit slot inside an unrelated token would split it before password
        // inspection. Match a complete amount but capture only the private name.
        let units: Vec<_> = keys.iter().copied().filter(|key| unit_name(key)).collect();
        if !units.is_empty() {
            let unit = alternatives(&units, 0, 32);
            let number = super::shapes::NUMBER;
            known.glued_units = compile(format!(
                r"(?i)\b{{start-half}}(?:({unit}){number}[kкmм]?|{number}[kкmм]?({unit}))\b{{end-half}}"
            ))?;
        }
        keys.retain(|key| known.strategies.contains_key(*key));
        if !keys.is_empty() {
            known.strategy_prefix = compile(format!(r"(?i)^(?:{})>", alternatives(&keys, 0, 32)))?;
        }
        {
            let mut strong = known
                .history
                .strong
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for (key, name) in &mut known.names {
                if name.weak {
                    name.weak = !strong.contains(key);
                } else {
                    strong.insert(key.clone());
                }
            }
        }
        Ok(known)
    }

    /// Resolve even weak names when the field identifies the class.
    pub fn core(&self, value: &str) -> String {
        self.core_alias(self.core_names.get(&normalized(value)).copied().flatten())
    }

    /// A removed spelling and its numeric log label share one report-local number.
    pub fn core_alias(&self, identity: Option<u64>) -> String {
        match identity {
            Some(uid) if self.cores.contains(&uid) => format!("{CORE_WORD} {uid}"),
            Some(uid) => self.history.removed_alias(uid),
            None => format!("{CORE_WORD} ?"),
        }
    }

    /// Only referenced identities need a position in the report.
    fn alias<'a>(&self, key: &str, name: &'a Name, core: Option<u64>) -> std::borrow::Cow<'a, str> {
        match &name.alias {
            Alias::Text(text) => text.as_str().into(),
            Alias::Core(uid) => self.core_alias(*uid).into(),
            Alias::Strategy => self.strategy_alias(self.identity(key, core)).into(),
        }
    }

    /// A core log supplies its owner. Without one the name must be unique
    /// across all cores, and two ids on the same core remain ambiguous.
    fn identity(&self, key: &str, core: Option<u64>) -> Option<(u64, u64)> {
        let owners = self.strategies.get(key)?;
        let uid = match core {
            Some(uid) => uid,
            None if owners.len() == 1 => *owners.keys().next()?,
            None => return None,
        };
        Some((uid, owners.get(&uid).copied().flatten()?))
    }

    /// Resolve whole names in typed fields and bracketed log entries.
    pub fn strategy(&self, value: &str, core: Option<u64>) -> String {
        self.strategy_alias(self.identity(&normalized(value), core))
    }

    /// A named typed label can disambiguate a reused id even without a core prefix.
    pub(super) fn strategy_core(&self, name: &str, digits: &str) -> Option<u64> {
        let (uid, id) = self.identity(&normalized(name), None)?;
        (digits.parse::<u64>().ok()? == id).then_some(uid)
    }

    /// A numeric field without context must not guess when the catalogue knows two owners.
    pub(super) fn label_number(&self, core: Option<u64>, id: u64) -> Option<usize> {
        let core = match (core, self.strategy_cores.get(&id)) {
            (None, Some(owner)) => Some((*owner)?),
            _ => core,
        };
        self.history.strategy_number(core, id)
    }

    /// Standalone names and order facts use the capitalized form.
    pub(super) fn strategy_alias(&self, identity: Option<(u64, u64)>) -> String {
        identity
            .and_then(|(uid, id)| self.history.strategy_number(Some(uid), id))
            .map_or_else(
                || format!("{STRATEGY_LABEL} ?"),
                |number| format!("{STRATEGY_WORD} {number}"),
            )
    }

    /// An internal '>' can belong to a strategy, while a later '>' can be a comparison.
    pub fn strategy_end(&self, segment: &str) -> Option<usize> {
        self.strategy_prefix
            .as_ref()?
            .find(segment)
            .filter(|m| {
                let tail = &segment[m.end()..];
                tail.is_empty()
                    || tail.starts_with(|c: char| c.is_whitespace() || ")],.;:!?".contains(c))
            })
            .map(|m| m.end() - 1)
    }

    /// Do not split a configured name at an embedded comparison in a core log.
    pub fn embedded_angles<'a>(
        &'a self,
        text: &'a str,
    ) -> impl Iterator<Item = std::ops::Range<usize>> + 'a {
        self.pattern
            .iter()
            .flat_map(move |re| re.find_iter(text))
            .filter(|m| m.as_str().contains('<'))
            .map(|m| m.range())
    }

    /// A path made entirely of unambiguous private identifiers can share a single alias slot.
    /// Fall back to the full grammar for mixed paths and names spanning multiple segments.
    fn private_path(&self, text: &str, core: Option<u64>) -> Option<String> {
        if self.compound_paths {
            return None;
        }
        let mut path = String::new();
        let mut key = String::new();
        for segment in text.split_terminator("::") {
            if segment.is_empty()
                || !segment
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_')
                || path.is_empty() && CRATES.contains(&segment)
            {
                return None;
            }
            key.clear();
            key.push_str(segment);
            key.make_ascii_lowercase();
            let name = self.names.get(&key)?;
            if name.weak || diagnostic_word(&key) && !self.exact_words.contains(segment) {
                return None;
            }
            if !path.is_empty() {
                path.push_str("::");
            }
            path.push_str(&self.alias(&key, name, core));
        }
        if text.ends_with("::") {
            path.push_str("::");
        }
        Some(path)
    }

    /// Keep module paths and case-distinct log words while retaining private header classes.
    pub fn hide(&self, record: &mut Record, code: bool, core: Option<u64>) -> Slots {
        let mut slots = Slots::default();
        let Some(pattern) = &self.pattern else {
            return slots;
        };
        if let Some(units) = &self.glued_units {
            record.edit(|text, out| {
                let mut names = pattern.find_iter(text).peekable();
                for parts in units.captures_iter(text) {
                    // A sign can only be part of the parsed number. Do not restart
                    // inside a signed token or accept a shorter decimal prefix.
                    let whole = parts.get(0).expect("complete amount match");
                    let left = &text[..whole.start()];
                    let right = &text[whole.end()..];
                    if left.ends_with(['+', '-', '−', '/', '.'])
                        || right.starts_with(['+', '-', '−', '/'])
                        || right
                            .strip_prefix('.')
                            .is_some_and(|tail| tail.starts_with(super::word))
                    {
                        continue;
                    }
                    let Some(unit) = parts.get(1).or_else(|| parts.get(2)) else {
                        continue;
                    };
                    // A newly learned unit must not split an existing longer private name.
                    while names.next_if(|m| m.end() <= unit.start()).is_some() {}
                    if names.peek().is_some_and(|m| {
                        m.start() <= unit.start() && m.end() >= unit.end() && m.len() > unit.len()
                    }) {
                        continue;
                    }
                    let key = normalized(unit.as_str());
                    if let Some(name) = self.names.get(&key).filter(|name| !name.weak) {
                        out.unit(unit.range(), &self.alias(&key, name, core));
                    }
                }
            });
        }
        record.edit(|text, out| {
            let mut previous = None;
            for m in pattern.find_iter(text) {
                if text[m.end()..].starts_with("::")
                    && (m.start() == 0 || text[..m.start()].ends_with(char::is_whitespace))
                {
                    if let Some(path) = self.private_path(&text[m.start()..], core) {
                        out.hide(m.start()..text.len(), &path);
                        break;
                    }
                }
                if !code {
                    let workspace = match previous {
                        Some((end, root))
                            if text.get(end..m.start()) == Some("::")
                                && m.as_str().chars().all(super::word) =>
                        {
                            root
                        }
                        _ => workspace_segment(&text[..m.start()], m.as_str(), &text[m.end()..]),
                    };
                    previous = Some((m.end(), workspace));
                    if workspace {
                        continue;
                    }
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
                let resolved = name.map(|n| self.alias(&key, n, core));
                let alias = resolved.as_deref().unwrap_or("<скрыто>");
                let class = header
                    .then(|| header_kind(m.as_str(), &key, tail))
                    .flatten();
                // A free heading must not become a Russian field on the next export.
                let heading =
                    (header && class.is_none() && matches!(alias, GROUP_ALIAS | PRESET_ALIAS))
                        .then(|| format!("<{alias}>"));
                let alias = heading.as_deref().unwrap_or(alias);
                // BTC can also be a private strategy name before any markets have arrived.
                // Keep the normal market-price rule for public catalogue tickers.
                if unit_name(&key) {
                    out.unit(m.range(), alias);
                } else {
                    out.hide(m.range(), alias);
                }
                if let Some(class) = class {
                    slots.headers.insert(out.last_slot(), class);
                }
                if matches!(name.map(|n| &n.alias), Some(Alias::Core(_)))
                    && self.strategies.contains_key(&key)
                {
                    let alias = self.strategy_alias(self.identity(&key, core));
                    slots.strategies.insert(out.last_slot(), alias);
                }
            }
        });
        slots
    }
}

/// Bound the lookbehind even for a record consisting entirely of repeated path segments.
fn workspace_segment(mut before: &str, name: &str, after: &str) -> bool {
    if !(before.ends_with("::") || after.starts_with("::")) || !name.chars().all(super::word) {
        return false;
    }
    let mut root = name;
    for _ in 0..16 {
        let Some(head) = before.strip_suffix("::") else {
            return CRATES.contains(&root);
        };
        before = head.trim_end_matches(super::word);
        root = &head[before.len()..];
        if root.is_empty() {
            return false;
        }
    }
    false
}

/// A private label may consume the currency on either edge of a longer name.
fn unit_name(key: &str) -> bool {
    let currency = |word: &str| word == "btc" || super::shapes::currency(word);
    let mut parts = key.split_whitespace();
    parts.next().is_some_and(currency) || parts.next_back().is_some_and(currency)
}
