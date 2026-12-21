//! Trigger-key map of one core: which strategy sets key N and by which field, which strategies
//! start on it, are blacklisted by it or clear it, which numbers are free, and what will not work.
//!
//! The terminal's one source for everything the Strategies window shows about trigger keys: the
//! tree's key chips, the key × core matrix and its key popup all read a [`CoreKeys`], never a copy
//! of their own.
//!
//! Keys live inside one core and never cross to another (key 5 on two cores are two things), so the
//! map is built per core, from that core's strategy rows and its schema. A caller rebuilds a core's
//! map only when that core's strategies or schema revision moves.
//!
//! The rules follow the core, as MoonDoc documents it (`reference/params/07-triggers-and-sessions.md`,
//! `reference/silent-killers-and-traps.md` #50), not a guess:
//! - keys are `1..=202`; `0` turns a setter field off; `201` and `202` are Moon News keys;
//! - a list is space-separated `key` or `key=time`; the time takes integer `k` / `m` suffixes; a zero,
//!   decimal or non-numeric time falls back to the common time (`TriggerSeconds` /
//!   `TriggerSecondsBL`), so `90=0` does NOT turn key 90 off;
//! - a non-numeric key in `TriggerByKey`, `TriggerKeysBL` or `SellByTriggerBL` (and any `=time` in
//!   `SellByTriggerBL`) forbids the strategy every new entry; in `ClearTriggerKeys` it is only logged;
//! - `SellByTriggerBL` and `CancelByTriggerBL` act only on keys that are also in `TriggerKeysBL`
//!   with a non-zero lifetime; a blacklist key with zero lifetime does nothing at all;
//! - `ActiveTrigger` holds `TriggerKey` (`TriggerKeyBuy` for a kind without `TriggerKey`, i.e.
//!   MoonShot); a Manual strategy lights `TriggerKey` only with `ActiveTrigger`;
//! - `ClearTriggersBelow` / `ClearTriggersAbove` wipe every key below / above the strategy's own.
//!
//! Which keys are lit on which coin right now is not on the wire: this is a map of configuration,
//! not of live stamps.
//!
//! Everything here returns enums and numbers; `moon-core` does not localize.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::types::{SchemaField, StrategyRow, StrategySchemaModel};

/// Lowest key number a strategy can set or listen to.
pub const KEY_MIN: u16 = 1;
/// Highest key number a strategy can set or listen to; the core validates `TriggerKey` against it.
pub const KEY_MAX: u16 = 202;
/// The Moon News keys: set by the core's news feed, never free for a strategy pair.
pub const NEWS_KEYS: [u16; 2] = [201, 202];

/// Whether `key` is one of the Moon News keys.
pub fn is_news_key(key: u16) -> bool {
    NEWS_KEYS.contains(&key)
}

/// The fields this map reads, in the order the core's «Triggers Master / Slave» section lists
/// them: what a strategy sets, then how it listens.
pub const TRIGGER_FIELDS: [&str; 16] = [
    "TriggerKey",
    "TriggerKeyBuy",
    "TriggerKeyProfit",
    "TriggerKeyLoss",
    "ActiveTrigger",
    "TriggerAllMarkets",
    "ClearTriggersBelow",
    "ClearTriggersAbove",
    "ClearTriggerKeys",
    "TriggerByKey",
    "TriggerByAllKeys",
    "TriggerSeconds",
    "TriggerKeysBL",
    "TriggerSecondsBL",
    "SellByTriggerBL",
    "CancelByTriggerBL",
];

/// `TriggerSeconds` when neither the strategy nor the schema says otherwise.
const DEFAULT_TRIGGER_SECONDS: u32 = 60;

/// The event that makes a strategy light a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SetVia {
    /// `TriggerKey`: the strategy's detect fires.
    Signal,
    /// `TriggerKeyBuy`: the buy order fills.
    Buy,
    /// `TriggerKeyProfit`: a trade closes in profit.
    Profit,
    /// `TriggerKeyLoss`: a trade closes at a loss or at zero.
    Loss,
}

impl SetVia {
    /// The strategy field that carries this setter.
    pub fn field(self) -> &'static str {
        match self {
            SetVia::Signal => "TriggerKey",
            SetVia::Buy => "TriggerKeyBuy",
            SetVia::Profit => "TriggerKeyProfit",
            SetVia::Loss => "TriggerKeyLoss",
        }
    }
}

/// A list field whose syntax error stops the strategy (or, for `ClearTriggerKeys`, is only logged).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListField {
    TriggerByKey,
    TriggerKeysBL,
    SellByTriggerBL,
    ClearTriggerKeys,
}

impl ListField {
    /// The strategy field name.
    pub fn field(self) -> &'static str {
        match self {
            ListField::TriggerByKey => "TriggerByKey",
            ListField::TriggerKeysBL => "TriggerKeysBL",
            ListField::SellByTriggerBL => "SellByTriggerBL",
            ListField::ClearTriggerKeys => "ClearTriggerKeys",
        }
    }

    /// Whether an error in this list forbids the strategy every new entry.
    pub fn blocks_entries(self) -> bool {
        !matches!(self, ListField::ClearTriggerKeys)
    }
}

/// A key this strategy lights.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetKey {
    pub key: u16,
    pub via: SetVia,
}

/// A key this strategy starts on (`TriggerByKey`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartKey {
    pub key: u16,
    /// Lifetime in seconds after the key lights: its own `=time`, else `TriggerSeconds`.
    pub secs: u32,
}

/// A key that blacklists this strategy (`TriggerKeysBL`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockKey {
    pub key: u16,
    /// Lifetime in seconds: its own `=time`, else `TriggerSecondsBL`. Zero does nothing at all.
    pub secs: u32,
    /// Listed in `SellByTriggerBL` too: the open position is sold when the key lights.
    pub sell: bool,
    /// `CancelByTriggerBL`: standing buys are cancelled when the key lights.
    pub cancel: bool,
}

/// What can be wrong with a strategy's trigger setup, or with a key on the core.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IssueKind {
    /// A list does not parse; [`ListField::blocks_entries`] says whether the strategy stops.
    WrongList(ListField),
    /// A number outside `1..=202` in a list or a setter field; the core ignores it.
    KeyOutOfRange { field: &'static str, key: u32 },
    /// `ActiveTrigger` without the key it would hold.
    ActiveWithoutKey,
    /// A Manual strategy with `TriggerKey` but without `ActiveTrigger`: the key never lights.
    ManualKeyNeedsActive,
    /// A key in `SellByTriggerBL` that is not in `TriggerKeysBL`: the sell never fires.
    SellNotInBlacklist { key: u16 },
    /// A start key with zero lifetime: the strategy never runs on it.
    ZeroStartWindow { key: u16 },
    /// A blacklist key with zero lifetime: it blocks, cancels and sells nothing.
    ZeroBlockWindow { key: u16 },
    /// Strategies listen to the key and nothing on this core sets it.
    NoSetter { key: u16 },
    /// The key is set and nothing on this core listens to it or clears it.
    NoListener { key: u16 },
}

/// One remark, tied to the strategy it is about and the key, where there is one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Issue {
    pub kind: IssueKind,
    /// The strategy the remark is about; `None` for a key-level remark ([`IssueKind::NoSetter`],
    /// [`IssueKind::NoListener`]), which belongs to every strategy touching the key.
    pub strategy: Option<u64>,
    pub key: Option<u16>,
}

/// Why a switched-on strategy will not start on one of its keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MissReason {
    /// The key's lifetime is zero.
    ZeroWindow,
    /// Nothing on this core sets the key.
    NoSetter,
    /// Only these strategies set it, and none of them runs (stopped, or waiting itself).
    SettersIdle(Vec<u64>),
}

/// Why a switched-on strategy will never run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdleReason {
    /// A list error forbids every entry.
    Blocked(ListField),
    /// The keys it needs are not fed: with `TriggerByAllKeys` every one of `misses`, otherwise
    /// all of them.
    Unfed {
        all_keys: bool,
        misses: Vec<(u16, MissReason)>,
    },
}

/// Everything this map knows about one strategy.
#[derive(Debug, Clone, PartialEq)]
pub struct StrategyKeys {
    pub id: u64,
    /// The strategy's checkbox: switched on.
    pub on: bool,
    pub sets: Vec<SetKey>,
    pub starts: Vec<StartKey>,
    pub blocks: Vec<BlockKey>,
    /// `ClearTriggerKeys`, in list order.
    pub clears: Vec<u16>,
    pub clear_below: bool,
    pub clear_above: bool,
    pub all_markets: bool,
    /// `TriggerByAllKeys`: every start key at once.
    pub all_keys: bool,
    /// Set when the strategy is switched on and still never runs.
    pub idle: Option<IdleReason>,
}

impl StrategyKeys {
    /// Whether the strategy touches any key at all.
    pub fn has_keys(&self) -> bool {
        !(self.sets.is_empty()
            && self.starts.is_empty()
            && self.blocks.is_empty()
            && self.clears.is_empty())
    }

    /// Every key the strategy sets, listens to or clears, ascending and unique.
    pub fn keys(&self) -> BTreeSet<u16> {
        self.sets
            .iter()
            .map(|s| s.key)
            .chain(self.starts.iter().map(|s| s.key))
            .chain(self.blocks.iter().map(|b| b.key))
            .chain(self.clears.iter().copied())
            .collect()
    }

    /// Whether the strategy ever starts by itself or through its keys.
    pub fn runs(&self) -> bool {
        self.on && self.idle.is_none()
    }
}

/// Who uses one key number on the core.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeyUse {
    pub key: u16,
    pub setters: Vec<(u64, SetVia)>,
    /// `(strategy, lifetime)`.
    pub starters: Vec<(u64, u32)>,
    /// `(strategy, lifetime, sell, cancel)`.
    pub blockers: Vec<(u64, u32, bool, bool)>,
    pub clearers: Vec<u64>,
    /// Strategies whose `ClearTriggersBelow` / `ClearTriggersAbove` wipe this key.
    pub wipers: Vec<u64>,
}

impl KeyUse {
    /// Whether anything listens to the key: a start or a blacklist.
    pub fn has_listener(&self) -> bool {
        !(self.starters.is_empty() && self.blockers.is_empty())
    }
}

/// What a link from a setter to a listener does to the listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EdgeRole {
    /// The listener starts.
    Start,
    /// The listener is blacklisted.
    Block,
    /// The listener is blacklisted and sells its position.
    Sell,
}

/// One link of the scheme: `from` sets `key`, `to` listens to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    pub from: u64,
    pub to: u64,
    pub key: u16,
    pub role: EdgeRole,
    /// Both ends run and the listener's lifetime for the key is not zero.
    pub live: bool,
}

/// Strategies joined by links into one bundle (a link from a strategy to itself joins nothing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    /// Strategy ids in the core's row order.
    pub ids: Vec<u64>,
    /// Keys of the links inside the bundle, ascending.
    pub keys: Vec<u16>,
}

/// The trigger-key map of one core.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CoreKeys {
    /// Every strategy of the core, keyed by id, including those with no keys.
    pub strategies: HashMap<u64, StrategyKeys>,
    /// Strategy ids in the core's row order.
    pub order: Vec<u64>,
    /// Every key number some strategy uses, ascending.
    pub keys: BTreeMap<u16, KeyUse>,
    /// Every setter → listener link, ordered by setter row, key, listener row.
    pub edges: Vec<Edge>,
    /// Bundles of two or more strategies, largest first.
    pub bundles: Vec<Bundle>,
    /// Keys whose every setter → listener link will not work (see [`CoreKeys::key_dead`]).
    pub dead: BTreeSet<u16>,
    /// Numbers no strategy uses, ascending, without the news keys.
    pub free: Vec<u16>,
    pub issues: Vec<Issue>,
}

impl CoreKeys {
    /// Build the map from a core's strategy rows and, when known, its schema.
    ///
    /// Args:
    ///     rows: The core's confirmed strategy rows, in the core's order.
    ///     schema: The core's schema; supplies each kind's field set and defaults. Without it
    ///         every field is taken as present with the core's documented defaults.
    pub fn build(rows: &[StrategyRow], schema: Option<&StrategySchemaModel>) -> Self {
        let kinds = KindFields::new(schema);
        let mut issues = Vec::new();
        let mut strategies = HashMap::with_capacity(rows.len());
        let mut order = Vec::with_capacity(rows.len());
        let mut blocked: HashMap<u64, ListField> = HashMap::new();
        for row in rows {
            let (keys, stop) = parse_strategy(row, &kinds, &mut issues);
            if let Some(field) = stop {
                blocked.insert(row.id, field);
            }
            order.push(row.id);
            strategies.insert(row.id, keys);
        }

        let mut keys: BTreeMap<u16, KeyUse> = BTreeMap::new();
        for id in &order {
            let s = &strategies[id];
            for set in &s.sets {
                entry(&mut keys, set.key).setters.push((*id, set.via));
            }
            for st in &s.starts {
                entry(&mut keys, st.key).starters.push((*id, st.secs));
            }
            for bl in &s.blocks {
                entry(&mut keys, bl.key)
                    .blockers
                    .push((*id, bl.secs, bl.sell, bl.cancel));
            }
            for key in &s.clears {
                entry(&mut keys, *key).clearers.push(*id);
            }
        }

        // `ClearTriggersBelow` / `ClearTriggersAbove` are relative to the strategy's OWN keys:
        // resolve them against the numbers actually used on this core.
        let used: Vec<u16> = keys.keys().copied().collect();
        for id in &order {
            let s = &strategies[id];
            if !(s.clear_below || s.clear_above) || s.sets.is_empty() {
                continue;
            }
            for key in &used {
                let wiped = s
                    .sets
                    .iter()
                    .any(|o| (s.clear_below && *key < o.key) || (s.clear_above && *key > o.key));
                if !wiped {
                    continue;
                }
                if let Some(use_) = keys.get_mut(key) {
                    use_.wipers.push(*id);
                }
            }
        }

        for use_ in keys.values() {
            if use_.setters.is_empty() && use_.has_listener() && !is_news_key(use_.key) {
                issues.push(Issue {
                    kind: IssueKind::NoSetter { key: use_.key },
                    strategy: None,
                    key: Some(use_.key),
                });
            }
            if !use_.setters.is_empty() && !use_.has_listener() && use_.clearers.is_empty() {
                issues.push(Issue {
                    kind: IssueKind::NoListener { key: use_.key },
                    strategy: None,
                    key: Some(use_.key),
                });
            }
        }

        let run = running(&order, &strategies, &keys, &blocked);
        for id in &order {
            let s = &strategies[id];
            if !s.on || run.contains(id) {
                continue;
            }
            let idle = match blocked.get(id) {
                Some(field) => IdleReason::Blocked(*field),
                None => IdleReason::Unfed {
                    all_keys: s.all_keys,
                    misses: s
                        .starts
                        .iter()
                        .filter(|st| !fed(st, &keys, &run))
                        .map(|st| (st.key, miss_reason(st, &keys)))
                        .collect(),
                },
            };
            strategies.get_mut(id).expect("present").idle = Some(idle);
        }

        let edges = edges(&order, &strategies, &keys);
        let dead = keys
            .keys()
            .copied()
            .filter(|k| {
                let mut links = edges.iter().filter(|e| e.key == *k).peekable();
                links.peek().is_some() && links.all(|e| !e.live)
            })
            .collect();
        let bundles = bundles(&order, &strategies, &edges);
        let free = (KEY_MIN..=KEY_MAX)
            .filter(|k| !keys.contains_key(k) && !is_news_key(*k))
            .collect();
        Self {
            strategies,
            order,
            keys,
            edges,
            bundles,
            dead,
            free,
            issues,
        }
    }

    /// The remarks that concern strategy `id`: its own, plus the key-level ones of every key it
    /// sets or listens to.
    pub fn issues_of(&self, id: u64) -> impl Iterator<Item = &Issue> {
        let touched = self.strategies.get(&id).map(StrategyKeys::keys);
        self.issues
            .iter()
            .filter(move |issue| match issue.strategy {
                Some(owner) => owner == id,
                None => issue
                    .key
                    .is_some_and(|k| touched.as_ref().is_some_and(|t| t.contains(&k))),
            })
    }

    /// The remarks about key `key`.
    pub fn issues_of_key(&self, key: u16) -> impl Iterator<Item = &Issue> {
        self.issues.iter().filter(move |i| i.key == Some(key))
    }

    /// Strategies the trigger views report on: those touching a key, plus those whose trigger
    /// fields are broken or that never run — a key-less strategy blocked by a list error still has
    /// to be found.
    pub fn tracked(&self) -> impl Iterator<Item = &StrategyKeys> {
        self.order
            .iter()
            .filter_map(|id| self.strategies.get(id))
            .filter(|s| s.has_keys() || s.idle.is_some() || self.issues_of(s.id).next().is_some())
    }

    /// Free numbers as inclusive runs, ascending.
    pub fn free_runs(&self) -> Vec<(u16, u16)> {
        runs(&self.free)
    }

    /// Whether every link of `key` — a setter to a listener — will not work: an end is switched
    /// off or never runs, or the listener's lifetime is zero. A key with no link at all is not
    /// dead: nobody sets it, or nobody listens, and that is a remark of its own.
    pub fn key_dead(&self, key: u16) -> bool {
        self.dead.contains(&key)
    }

    /// The bundle strategy `id` belongs to, if it is linked to another strategy.
    pub fn bundle_of(&self, id: u64) -> Option<&Bundle> {
        self.bundles.iter().find(|b| b.ids.contains(&id))
    }

    /// The per-core counts the tree's core row shows.
    pub fn summary(&self) -> CoreSummary {
        let reported: Vec<&StrategyKeys> = self.tracked().collect();
        CoreSummary {
            keys: self.keys.len(),
            free: self.free.len(),
            strategies: reported.len(),
            off: reported.iter().filter(|s| !s.on).count(),
            idle: reported.iter().filter(|s| s.idle.is_some()).count(),
            issues: self.issues.len(),
        }
    }
}

/// Counts for a core row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CoreSummary {
    /// Key numbers in use.
    pub keys: usize,
    /// Free numbers, news keys excluded.
    pub free: usize,
    /// Strategies reported on (see [`CoreKeys::tracked`]).
    pub strategies: usize,
    /// Of those, switched off.
    pub off: usize,
    /// Of those, switched on and never running.
    pub idle: usize,
    pub issues: usize,
}

/// Group ascending numbers into inclusive runs.
pub fn runs(sorted: &[u16]) -> Vec<(u16, u16)> {
    let mut out: Vec<(u16, u16)> = Vec::new();
    for &n in sorted {
        match out.last_mut() {
            Some((_, end)) if n == end.saturating_add(1) => *end = n,
            _ => out.push((n, n)),
        }
    }
    out
}

/// One parsed list token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListToken {
    /// The key number as written; may be out of `1..=202`.
    pub key: u32,
    /// A valid, non-zero own time in seconds.
    pub secs: Option<u32>,
    /// Whether the token carried `=` at all.
    pub has_time: bool,
}

/// Parse a space-separated key list the way the core does.
///
/// Returns:
///     The tokens, or `None` when a key is not a number — the core's `Wrong <field>`.
pub fn parse_list(text: &str) -> Option<Vec<ListToken>> {
    text.split_whitespace()
        .map(|token| {
            let (key, time) = match token.split_once('=') {
                Some((k, t)) => (k, Some(t)),
                None => (token, None),
            };
            let key: u32 = key.parse().ok()?;
            Some(ListToken {
                key,
                secs: time.and_then(parse_time),
                has_time: time.is_some(),
            })
        })
        .collect()
}

/// A list time: an integer with an optional `k` (thousand) or `m` (million) suffix. A decimal,
/// non-numeric or zero time is `None`, which the core reads as "use the common time".
fn parse_time(text: &str) -> Option<u32> {
    let (digits, mult) = match text.as_bytes().last() {
        Some(b'k' | b'K') => (&text[..text.len() - 1], 1_000u64),
        Some(b'm' | b'M') => (&text[..text.len() - 1], 1_000_000u64),
        _ => (text, 1),
    };
    let n: u64 = digits.parse().ok()?;
    let secs = n.checked_mul(mult)?;
    (secs > 0).then(|| u32::try_from(secs).unwrap_or(u32::MAX))
}

/// Each kind's trigger fields and their defaults, as the schema states them.
struct KindFields<'a> {
    by_ordinal: Option<HashMap<u8, HashMap<&'a str, &'a SchemaField>>>,
}

impl<'a> KindFields<'a> {
    fn new(schema: Option<&'a StrategySchemaModel>) -> Self {
        let by_ordinal = schema.map(|schema| {
            schema
                .kinds
                .iter()
                .map(|kind| {
                    let fields = kind
                        .sections
                        .iter()
                        .flat_map(|s| s.fields.iter())
                        .filter(|f| TRIGGER_FIELDS.contains(&f.name.as_str()))
                        .map(|f| (f.name.as_str(), f))
                        .collect();
                    (kind.ordinal, fields)
                })
                .collect()
        });
        Self { by_ordinal }
    }

    /// Whether the kind has the field. Without a schema, or for a kind the schema does not
    /// describe, every field counts as present.
    fn has(&self, ordinal: u8, name: &str) -> bool {
        match self.by_ordinal.as_ref().and_then(|m| m.get(&ordinal)) {
            Some(fields) => fields.contains_key(name),
            None => true,
        }
    }

    /// The field's value: the row's own, else the schema default, else `None`.
    fn value<'r>(&'r self, row: &'r StrategyRow, name: &str) -> Option<&'r str> {
        if !self.has(row.kind_ordinal, name) {
            return None;
        }
        row.fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
            .or_else(|| {
                self.by_ordinal
                    .as_ref()
                    .and_then(|m| m.get(&row.kind_ordinal))
                    .and_then(|f| f.get(name))
                    .and_then(|f| f.default.as_deref())
            })
    }
}

fn as_bool(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        let v = v.trim();
        v.eq_ignore_ascii_case("yes") || v.eq_ignore_ascii_case("true") || v == "1"
    })
}

fn as_u32(value: Option<&str>) -> Option<u32> {
    let v = value?.trim();
    v.parse::<u32>()
        .ok()
        .or_else(|| v.parse::<f64>().ok().map(|f| f.max(0.0) as u32))
}

fn in_range(key: u32) -> Option<u16> {
    u16::try_from(key)
        .ok()
        .filter(|k| (KEY_MIN..=KEY_MAX).contains(k))
}

/// Parse one strategy; returns its keys and the list field that stops it, if any.
fn parse_strategy(
    row: &StrategyRow,
    kinds: &KindFields<'_>,
    issues: &mut Vec<Issue>,
) -> (StrategyKeys, Option<ListField>) {
    let id = row.id;
    let get = |name: &str| kinds.value(row, name);
    let mut issue = |kind: IssueKind, key: Option<u16>| {
        issues.push(Issue {
            kind,
            strategy: Some(id),
            key,
        })
    };
    let sets = set_keys(row, kinds, &mut issue);

    let mut stop: Option<ListField> = None;
    let start_list = key_list(row, kinds, ListField::TriggerByKey, &mut stop, &mut issue);
    let block_list = key_list(row, kinds, ListField::TriggerKeysBL, &mut stop, &mut issue);
    let sell_list = key_list(
        row,
        kinds,
        ListField::SellByTriggerBL,
        &mut stop,
        &mut issue,
    );
    let clear_list = key_list(
        row,
        kinds,
        ListField::ClearTriggerKeys,
        &mut stop,
        &mut issue,
    );

    let start_secs = as_u32(get("TriggerSeconds")).unwrap_or(DEFAULT_TRIGGER_SECONDS);
    let block_secs = as_u32(get("TriggerSecondsBL")).unwrap_or(0);
    let cancel = as_bool(get("CancelByTriggerBL"));
    let sells: HashSet<u16> = sell_list.iter().map(|(k, _)| *k).collect();

    let starts = start_keys(start_list, start_secs);
    let blocks = block_keys(block_list, block_secs, &sells, cancel);
    window_issues(&starts, &blocks, sells, &mut issue);
    let clears: Vec<u16> = dedup_by_key(clear_list)
        .into_iter()
        .map(|(key, _)| key)
        .collect();

    (
        StrategyKeys {
            id,
            on: row.checked,
            sets,
            starts,
            blocks,
            clears,
            clear_below: as_bool(get("ClearTriggersBelow")),
            clear_above: as_bool(get("ClearTriggersAbove")),
            all_markets: as_bool(get("TriggerAllMarkets")),
            all_keys: as_bool(get("TriggerByAllKeys")),
            idle: None,
        },
        stop,
    )
}

/// The keys a strategy lights, in `SetVia` order.
///
/// Flags an out-of-range key, a manual strategy's signal key without `ActiveTrigger`, and an
/// `ActiveTrigger` without the key it holds.
fn set_keys(
    row: &StrategyRow,
    kinds: &KindFields<'_>,
    issue: &mut dyn FnMut(IssueKind, Option<u16>),
) -> Vec<SetKey> {
    let get = |name: &str| kinds.value(row, name);
    let active_trigger = as_bool(get("ActiveTrigger"));
    // `ActiveTrigger` holds TriggerKey; a kind without that field (MoonShot) holds TriggerKeyBuy.
    let held_via = if kinds.has(row.kind_ordinal, "TriggerKey") {
        SetVia::Signal
    } else {
        SetVia::Buy
    };
    let manual = row.kind.eq_ignore_ascii_case("manual");

    let mut sets = Vec::new();
    for via in [SetVia::Signal, SetVia::Buy, SetVia::Profit, SetVia::Loss] {
        let raw = as_u32(get(via.field())).unwrap_or(0);
        if raw == 0 {
            continue;
        }
        let Some(key) = in_range(raw) else {
            issue(
                IssueKind::KeyOutOfRange {
                    field: via.field(),
                    key: raw,
                },
                None,
            );
            continue;
        };
        if via == SetVia::Signal && manual && !active_trigger {
            issue(IssueKind::ManualKeyNeedsActive, Some(key));
            continue;
        }
        sets.push(SetKey { key, via });
    }
    if active_trigger && !sets.iter().any(|s| s.via == held_via) {
        issue(IssueKind::ActiveWithoutKey, None);
    }
    sets
}

/// One key list's in-range keys with their own times, in list order.
///
/// An out-of-range key is flagged and skipped. A list that does not parse is flagged, yields no
/// keys and, when it is the first entry-blocking list to fail, becomes `stop`.
fn key_list(
    row: &StrategyRow,
    kinds: &KindFields<'_>,
    field: ListField,
    stop: &mut Option<ListField>,
    issue: &mut dyn FnMut(IssueKind, Option<u16>),
) -> Vec<(u16, Option<u32>)> {
    let text = kinds.value(row, field.field()).unwrap_or("");
    // `SellByTriggerBL` takes numbers only: any `=time` there is the core's syntax error.
    let parsed = parse_list(text)
        .filter(|tokens| field != ListField::SellByTriggerBL || !tokens.iter().any(|t| t.has_time));
    match parsed {
        Some(tokens) => tokens
            .into_iter()
            .filter_map(|t| match in_range(t.key) {
                Some(key) => Some((key, t.secs)),
                None => {
                    issue(
                        IssueKind::KeyOutOfRange {
                            field: field.field(),
                            key: t.key,
                        },
                        None,
                    );
                    None
                }
            })
            .collect::<Vec<_>>(),
        None => {
            issue(IssueKind::WrongList(field), None);
            if field.blocks_entries() && stop.is_none() {
                *stop = Some(field);
            }
            Vec::new()
        }
    }
}

/// The start keys, first occurrence of each, with its own time or else `TriggerSeconds`.
fn start_keys(list: Vec<(u16, Option<u32>)>, start_secs: u32) -> Vec<StartKey> {
    dedup_by_key(list)
        .into_iter()
        .map(|(key, own)| StartKey {
            key,
            secs: own.unwrap_or(start_secs),
        })
        .collect()
}

/// The blacklist keys, first occurrence of each, with its own time or else `TriggerSecondsBL`.
fn block_keys(
    list: Vec<(u16, Option<u32>)>,
    block_secs: u32,
    sells: &HashSet<u16>,
    cancel: bool,
) -> Vec<BlockKey> {
    dedup_by_key(list)
        .into_iter()
        .map(|(key, own)| BlockKey {
            key,
            secs: own.unwrap_or(block_secs),
            sell: sells.contains(&key),
            cancel,
        })
        .collect()
}

/// Flag zero start and blacklist windows, then sell keys missing from the blacklist by number.
fn window_issues(
    starts: &[StartKey],
    blocks: &[BlockKey],
    sells: HashSet<u16>,
    issue: &mut dyn FnMut(IssueKind, Option<u16>),
) {
    for st in starts {
        if st.secs == 0 {
            issue(IssueKind::ZeroStartWindow { key: st.key }, Some(st.key));
        }
    }
    for bl in blocks {
        if bl.secs == 0 {
            issue(IssueKind::ZeroBlockWindow { key: bl.key }, Some(bl.key));
        }
    }
    let mut sell_keys: Vec<u16> = sells.into_iter().collect();
    sell_keys.sort_unstable();
    for key in sell_keys {
        if !blocks.iter().any(|b| b.key == key) {
            issue(IssueKind::SellNotInBlacklist { key }, Some(key));
        }
    }
}

/// The key's use record, created on first touch.
fn entry(keys: &mut BTreeMap<u16, KeyUse>, key: u16) -> &mut KeyUse {
    keys.entry(key).or_insert_with(|| KeyUse {
        key,
        ..KeyUse::default()
    })
}

/// Keep the first occurrence of each key, in list order.
fn dedup_by_key(list: Vec<(u16, Option<u32>)>) -> Vec<(u16, Option<u32>)> {
    let mut seen = HashSet::new();
    list.into_iter().filter(|(k, _)| seen.insert(*k)).collect()
}

/// Whether start key `st` is lit by a running strategy (or by the news feed) with a non-zero
/// lifetime.
fn fed(st: &StartKey, keys: &BTreeMap<u16, KeyUse>, run: &HashSet<u64>) -> bool {
    st.secs > 0
        && (is_news_key(st.key)
            || keys
                .get(&st.key)
                .is_some_and(|u| u.setters.iter().any(|(id, _)| run.contains(id))))
}

fn miss_reason(st: &StartKey, keys: &BTreeMap<u16, KeyUse>) -> MissReason {
    if st.secs == 0 {
        return MissReason::ZeroWindow;
    }
    match keys.get(&st.key) {
        Some(u) if !u.setters.is_empty() => {
            let mut ids: Vec<u64> = u.setters.iter().map(|(id, _)| *id).collect();
            ids.dedup();
            MissReason::SettersIdle(ids)
        }
        _ => MissReason::NoSetter,
    }
}

/// Who actually runs: a switched-on strategy without start keys runs off its own signal; one with
/// start keys runs while a key it listens to (every one, with `TriggerByAllKeys`) is lit by a
/// strategy that runs itself. Grown to a fixed point from the free-running ones, so a ring of
/// listeners feeding each other with no running setter stays idle. Keys armed by hand are not on
/// the wire and are not counted.
fn running(
    order: &[u64],
    strategies: &HashMap<u64, StrategyKeys>,
    keys: &BTreeMap<u16, KeyUse>,
    blocked: &HashMap<u64, ListField>,
) -> HashSet<u64> {
    let mut run = HashSet::new();
    loop {
        let mut changed = false;
        for id in order {
            let s = &strategies[id];
            if !s.on || run.contains(id) || blocked.contains_key(id) {
                continue;
            }
            let ok = if s.starts.is_empty() {
                true
            } else if s.all_keys {
                s.starts.iter().all(|st| fed(st, keys, &run))
            } else {
                s.starts.iter().any(|st| fed(st, keys, &run))
            };
            if ok {
                run.insert(*id);
                changed = true;
            }
        }
        if !changed {
            return run;
        }
    }
}

/// Links from every setter of a key to every listener of it. One setter lighting a key by two
/// events (profit and loss on one number) is one link.
fn edges(
    order: &[u64],
    strategies: &HashMap<u64, StrategyKeys>,
    keys: &BTreeMap<u16, KeyUse>,
) -> Vec<Edge> {
    let runs = |id: &u64| strategies.get(id).is_some_and(StrategyKeys::runs);
    let rank: HashMap<u64, usize> = order.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let mut out = Vec::new();
    for use_ in keys.values() {
        let mut setters: Vec<u64> = use_.setters.iter().map(|(id, _)| *id).collect();
        setters.sort_by_key(|id| rank.get(id).copied().unwrap_or(usize::MAX));
        setters.dedup();
        let listeners = use_
            .starters
            .iter()
            .map(|(id, secs)| (*id, *secs, EdgeRole::Start))
            .chain(use_.blockers.iter().map(|(id, secs, sell, _)| {
                let role = if *sell {
                    EdgeRole::Sell
                } else {
                    EdgeRole::Block
                };
                (*id, *secs, role)
            }));
        let listeners: Vec<(u64, u32, EdgeRole)> = listeners.collect();
        for from in &setters {
            for (to, secs, role) in &listeners {
                out.push(Edge {
                    from: *from,
                    to: *to,
                    key: use_.key,
                    role: *role,
                    live: *secs > 0 && runs(from) && runs(to),
                });
            }
        }
    }
    let at = |id: &u64| rank.get(id).copied().unwrap_or(usize::MAX);
    out.sort_by_key(|e| (at(&e.from), e.key, at(&e.to)));
    out
}

/// Connected groups of two or more strategies over the links, largest first, then by first row.
fn bundles(order: &[u64], strategies: &HashMap<u64, StrategyKeys>, edges: &[Edge]) -> Vec<Bundle> {
    let index: HashMap<u64, usize> = order.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let mut parent: Vec<usize> = (0..order.len()).collect();
    fn find(parent: &mut [usize], mut a: usize) -> usize {
        while parent[a] != a {
            parent[a] = parent[parent[a]];
            a = parent[a];
        }
        a
    }
    for e in edges.iter().filter(|e| e.from != e.to) {
        let (Some(&a), Some(&b)) = (index.get(&e.from), index.get(&e.to)) else {
            continue;
        };
        let (a, b) = (find(&mut parent, a), find(&mut parent, b));
        if a != b {
            parent[a.max(b)] = a.min(b);
        }
    }
    let mut groups: BTreeMap<usize, Vec<u64>> = BTreeMap::new();
    for (i, id) in order.iter().enumerate() {
        if strategies.get(id).is_some_and(StrategyKeys::has_keys) {
            let root = find(&mut parent, i);
            groups.entry(root).or_default().push(*id);
        }
    }
    let mut out: Vec<Bundle> = groups
        .into_values()
        .filter(|ids| ids.len() > 1)
        .map(|ids| {
            let members: HashSet<u64> = ids.iter().copied().collect();
            let keys: BTreeSet<u16> = edges
                .iter()
                .filter(|e| e.from != e.to && members.contains(&e.from))
                .map(|e| e.key)
                .collect();
            Bundle {
                ids,
                keys: keys.into_iter().collect(),
            }
        })
        .collect();
    out.sort_by_key(|b| std::cmp::Reverse(b.ids.len()));
    out
}

#[cfg(test)]
mod tests;
