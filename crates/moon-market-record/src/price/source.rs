//! Which core's list feeds the recorder, one per exchange and account currency.
//!
//! Cores with different account currencies carry different market lists. The first core whose
//! list arrives owns its currency group for as long as its lists keep coming; one silent for
//! [`TAKEOVER_MS`] — disconnected, stuck, removed — is replaced by the next core of the group
//! whose list arrives. Nothing is elected ahead of time: the owner is whoever is actually
//! delivering, so no core is relied upon that is not. The one exception is a Compact owner: it
//! lists only its whitelisted markets, so a core of the group that is not Compact takes the group
//! from it at its first list, and a Compact core never takes it from a live owner that is not.
//!
//! The other cores' check costs one lock per list, about every two seconds each.
//! The primary currency keeps the legacy exchange key; other groups have independent keys.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::ids::CoreId;
use crate::symbol::Exchange;
use crate::symbol::parse::market_quote;

/// An owner whose lists stopped this long ago is replaced. Under [`super::ring::GAP_MS`], so a
/// takeover does not break the run of lists.
pub(super) const TAKEOVER_MS: i64 = 5_000;

/// One list group; its currency is normalized by the session's election helper.
#[derive(Clone, PartialEq, Eq, Hash)]
struct SourceKey {
    exchange: Arc<str>,
    currency: Option<Box<str>>,
}

/// Known list groups and the cores currently delivering them.
#[derive(Default)]
struct Registry {
    /// Each running core's group, once it named its exchange.
    exchange_of: HashMap<CoreId, SourceKey>,
    /// Per group: the owning core and the stamp of its last list.
    owner: HashMap<SourceKey, (CoreId, i64)>,
    /// Cores that reported Compact mode in their Ping; an unknown mode counts as full.
    compact: std::collections::HashSet<CoreId>,
    /// Catalog quotes retained for opaque names used by trade events.
    quotes: HashMap<(Arc<str>, String), Box<str>>,
}

impl Registry {
    /// Known currencies in deterministic primary-first order, as in provider election.
    fn currencies(&self, exchange: &str) -> Vec<Box<str>> {
        let mut currencies: Vec<_> = self
            .exchange_of
            .values()
            .filter(|key| &*key.exchange == exchange)
            .filter_map(|key| key.currency.clone())
            .collect();
        currencies.sort_by(|a, b| {
            (a.as_ref() != "USDT", a.as_ref()).cmp(&(b.as_ref() != "USDT", b.as_ref()))
        });
        currencies.dedup();
        currencies
    }

    /// Resolve an unknown currency as election does: USDT, then alphabetical, else unknown.
    fn key(&self, core: CoreId) -> Option<SourceKey> {
        let mut key = self.exchange_of.get(&core)?.clone();
        if key.currency.is_none() {
            key.currency = self.currencies(&key.exchange).into_iter().next();
        }
        Some(key)
    }
}

/// A source's immutable routing snapshot, so extraction and queueing use the same group.
#[derive(Debug, PartialEq, Eq)]
pub struct Claim {
    storage: Arc<str>,
    exchange: Arc<str>,
    currency: Option<Box<str>>,
    currencies: Vec<Box<str>>,
}

impl std::ops::Deref for Claim {
    type Target = str;

    /// Let ownership checks inspect the key without exposing the routing snapshot.
    fn deref(&self) -> &str {
        &self.storage
    }
}

impl Claim {
    /// A primary change must never transfer one currency's validity to another currency.
    pub fn ring_key(&self) -> Arc<str> {
        Arc::from(storage_key(&self.exchange, self.currency.as_deref(), None))
    }

    /// Resolve the quote and whether this group owns it. The primary keeps unmatched quotes.
    pub fn route_market<'a>(
        &self,
        market: &'a str,
        catalog_quote: Option<&'a str>,
    ) -> (&'a str, bool) {
        let quote = market_quote(exchange_kind(&self.exchange), market, catalog_quote);
        let group = self
            .currencies
            .iter()
            .find(|currency| currency.eq_ignore_ascii_case(quote))
            .or_else(|| self.currencies.first());
        (
            quote,
            group.map(|currency| &**currency) == self.currency.as_deref(),
        )
    }

    /// Keep catalog quotes for later trade events, including rows this group did not record.
    pub fn remember_quotes(&self, quotes: Vec<(String, Box<str>)>) {
        with(|r| {
            for (market, quote) in quotes {
                r.quotes.insert((self.exchange.clone(), market), quote);
            }
        });
    }
}

/// The coarse key contains MoonProto's numeric exchange code before the first colon.
fn exchange_kind(exchange: &str) -> Exchange {
    exchange
        .split(':')
        .next()
        .and_then(|code| code.parse().ok())
        .map_or(Exchange::Unknown, Exchange::from_code)
}

/// Keep the existing key for the primary group, qualifying only secondary currencies.
fn storage_key(exchange: &str, currency: Option<&str>, primary: Option<&str>) -> String {
    match currency.filter(|currency| Some(*currency) != primary) {
        Some(currency) => format!("{exchange}|{currency}"),
        None => exchange.to_owned(),
    }
}

/// Resolve a public storage address using the same quote rule as row extraction.
pub(super) fn market_key(exchange: &str, market: &str) -> String {
    market_keys(exchange, market).0
}

/// Resolve a physical storage key to the stable group identity used for queue-loss and start stamps.
pub(super) fn recording_key(exchange: &str) -> String {
    if exchange.contains('|') {
        return exchange.to_owned();
    }
    with(|r| storage_key(exchange, r.currencies(exchange).first().map(|c| &**c), None))
}

/// Resolve storage and ring identities together: only storage assigns the primary a coarse key.
pub(super) fn market_keys(exchange: &str, market: &str) -> (String, String) {
    if exchange.contains('|') {
        return (exchange.to_owned(), exchange.to_owned());
    }
    with(|r| {
        let currencies = r.currencies(exchange);
        let catalog_quote = r.quotes.get(&(Arc::from(exchange), market.to_owned()));
        let quote = market_quote(exchange_kind(exchange), market, catalog_quote.map(|q| &**q));
        let group = currencies
            .iter()
            .find(|currency| currency.eq_ignore_ascii_case(quote))
            .or_else(|| currencies.first());
        let storage = storage_key(
            exchange,
            group.map(|c| &**c),
            currencies.first().map(|c| &**c),
        );
        let ring = storage_key(exchange, group.map(|c| &**c), None);
        (storage, ring)
    })
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

/// Serialize source updates and claims without holding a lock while reading market rows.
fn with<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    let mut guard = REGISTRY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f(guard.get_or_insert_with(Registry::default))
}

/// A core named its exchange (`"{code}:{dex:08x}"`) and normalized account currency.
pub fn set_exchange(core: CoreId, exchange_key: &str, currency: Option<Box<str>>) {
    with(|r| {
        let key = SourceKey {
            exchange: Arc::from(exchange_key),
            currency,
        };
        if r.exchange_of.get(&core) != Some(&key) {
            release(r, core);
            r.exchange_of.insert(core, key);
        }
    });
}

/// A core went away or restarts: it owns nothing until it names its exchange again.
pub fn forget(core: CoreId) {
    with(|r| {
        release(r, core);
        r.exchange_of.remove(&core);
        r.compact.remove(&core);
    });
}

/// A core's feed read its Compact mode from the Ping (`None` before one, and on builds that never
/// report it). Only a confirmed Compact core yields its group; see the module header.
pub fn set_compact(core: CoreId, compact: Option<bool>) {
    with(|r| {
        if compact == Some(true) {
            r.compact.insert(core);
        } else {
            r.compact.remove(&core);
        }
    });
}

/// Hand the groups `core` owns to whoever delivers next.
fn release(r: &mut Registry, core: CoreId) {
    r.owner.retain(|_, (owner, _)| *owner != core);
}

/// Return the group's storage key and routing snapshot when `core` owns its list.
/// A previous owner whose fallback group changed no longer blocks this group's next source.
pub fn claim(core: CoreId, now_ms: i64) -> Option<Claim> {
    with(|r| {
        let key = r.key(core)?;
        if r.owner
            .get(&key)
            .is_some_and(|&(owner, _)| r.key(owner).as_ref() != Some(&key))
        {
            r.owner.remove(&key);
        }
        // A live Compact owner yields to a claimant that is not Compact; see the module header.
        let yields = r
            .owner
            .get(&key)
            .is_some_and(|&(owner, _)| r.compact.contains(&owner) && !r.compact.contains(&core));
        match r.owner.get_mut(&key) {
            Some((owner, last)) if *owner == core => *last = now_ms,
            Some((_, last)) if now_ms.saturating_sub(*last) <= TAKEOVER_MS && !yields => {
                return None;
            }
            _ => {
                r.owner.insert(key.clone(), (core, now_ms));
            }
        }
        let currencies = r.currencies(&key.exchange);
        Some(Claim {
            storage: Arc::from(storage_key(
                &key.exchange,
                key.currency.as_deref(),
                currencies.first().map(|c| &**c),
            )),
            exchange: key.exchange,
            currency: key.currency,
            currencies,
        })
    })
}

#[cfg(test)]
mod tests;
