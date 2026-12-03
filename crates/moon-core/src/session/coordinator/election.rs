//! Pure provider election by exchange identity and normalized account currency.

use std::collections::{HashMap, HashSet};

use crate::feed::ExchangeId;
use crate::session::CoreId;
use crate::venue::market::{CoreMarket, SpotBook};

/// The identity a core is grouped under when providers are elected.
///
/// The venue identity, except on a Hyperliquid spot core on the Predict book. MoonBot names a
/// deployer only on futures (`DexName` in BaseCheck), so a spot core on Predict and one on Crypto
/// publish the same identity although they list disjoint markets; grouped by it, the Predict core
/// would read the Crypto core's catalogue and prices. The split lives here, not in the published
/// identity, because that identity also keys records filed on disk — price, tape and candle
/// records, trade sounds — and the two books never share a market name there.
///
/// Args:
///     venue: The core's published venue identity.
///     market: The core's Hyperliquid book, when it reported one.
///
/// Returns:
///     The election identity: `venue`, or the same code with the Predict book as its discriminator.
pub(crate) fn provider_identity(venue: ExchangeId, market: Option<&CoreMarket>) -> ExchangeId {
    match market {
        Some(CoreMarket::Spot(SpotBook::Predict)) => ExchangeId::with_dex(venue.code, PREDICT_BOOK),
        _ => venue,
    }
}

/// Election discriminator of the Hyperliquid spot Predict book — MoonBot's own name for it
/// (`HL_SpotMarkets` in `HLSettings.pas`).
const PREDICT_BOOK: &str = "Predict";

/// A shared tape's identity without changing coarse exchange identities used by caches.
///
/// `exchange` is the election identity ([`provider_identity`]), which splits the spot books.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ProviderKey {
    pub(crate) exchange: ExchangeId,
    pub(crate) currency: Option<Box<str>>,
}

/// Normalize an account currency, treating whitespace-only values as unknown.
pub(crate) fn normalize_currency(raw: &str) -> Option<Box<str>> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_ascii_uppercase().into_boxed_str())
}

/// The session facts needed for election, supplied in deterministic session order.
pub(crate) struct ElectionCore<'a> {
    pub(crate) id: CoreId,
    pub(crate) exchange: Option<ExchangeId>,
    pub(crate) currency: Option<&'a str>,
    pub(crate) ready: bool,
    /// The core's extreme RAM savings ("Compact") mode from its Ping: `Some(true)` for a core that
    /// loads only its checked strategies' whitelisted markets, `None` until the first Ping and
    /// for every build older than MoonBot 7.73 N6, which never reports it.
    pub(crate) compact: Option<bool>,
}

/// How strongly a core claims its group's tape; lower wins.
///
/// A Compact core holds at most 400 markets and a short history, so it serves a group only when
/// no other Ready core can: a full core serves every market the Compact one has and more. Only a
/// CONFIRMED Compact core ranks lower; a core whose mode is unknown ranks with the full ones,
/// because a build older than 7.73 N6 never reports the mode and is a full core. Splitting
/// confirmed-full from unknown would move a group with no Compact core at all at every first Ping
/// and in every mix of old and new builds — a provider switch costs the outgoing tape.
fn rank(core: &ElectionCore<'_>) -> u8 {
    match (core.ready, core.compact) {
        (true, Some(true)) => 1,
        (true, _) => 0,
        (false, _) => NOT_READY,
    }
}

/// [`rank`] of a core that is not Ready, whatever its mode.
const NOT_READY: u8 = 2;

/// Elect one provider per currency group and map each identified core to its provider.
/// Unknown currencies join USDT when present, otherwise the first known currency alphabetically.
/// The best [`rank`] wins first, so a Ready non-Compact core takes the group from a Compact provider
/// as soon as it is Ready, and gives it back when it leaves — the price of that rule is two
/// provider switches per outage of the full core. Within that rank the exact key's provider wins
/// before providers moving from another key; remaining ties follow the supplied core order,
/// preserving a healthy tape when a currency first arrives. A group without a Compact core elects
/// exactly as before ranks existed.
pub(crate) fn elect(
    cores: &[ElectionCore<'_>],
    current: &HashMap<ProviderKey, CoreId>,
) -> (HashMap<ProviderKey, CoreId>, HashMap<CoreId, CoreId>) {
    let normalized: Vec<_> = cores
        .iter()
        .map(|core| (core, core.currency.and_then(normalize_currency)))
        .collect();
    let mut fallback: HashMap<ExchangeId, Box<str>> = HashMap::new();
    for (core, currency) in &normalized {
        if let (Some(exchange), Some(currency)) = (core.exchange, currency) {
            fallback
                .entry(exchange)
                .and_modify(|chosen| {
                    if currency.as_ref() == "USDT"
                        || (chosen.as_ref() != "USDT" && currency < chosen)
                    {
                        *chosen = currency.clone();
                    }
                })
                .or_insert_with(|| currency.clone());
        }
    }

    let mut groups: HashMap<ProviderKey, Vec<&ElectionCore<'_>>> = HashMap::new();
    for (core, currency) in normalized {
        if let Some(exchange) = core.exchange {
            let currency = currency.or_else(|| fallback.get(&exchange).cloned());
            groups
                .entry(ProviderKey { exchange, currency })
                .or_default()
                .push(core);
        }
    }

    let current_providers: HashSet<CoreId> = current.values().copied().collect();
    let mut elected = HashMap::new();
    let mut core_provider = HashMap::new();
    for (key, members) in groups {
        let best = members.iter().map(|core| rank(core)).min();
        let contenders = || members.iter().filter(move |core| Some(rank(core)) == best);
        // With no Ready member the first core stands in, as before ranks existed.
        let provider = if best.is_some_and(|rank| rank < NOT_READY) {
            contenders()
                .find(|core| current.get(&key) == Some(&core.id))
                .or_else(|| contenders().find(|core| current_providers.contains(&core.id)))
                .or_else(|| contenders().next())
        } else {
            members.first()
        };
        if let Some(provider) = provider {
            let provider = provider.id;
            elected.insert(key, provider);
            for core in members {
                core_provider.insert(core.id, provider);
            }
        }
    }
    (elected, core_provider)
}

/// Give every market of a group served only by Compact cores to exactly one of them.
///
/// A Compact core loads only its checked strategies' whitelisted markets, so with no full core in
/// the group each market is taken from a core that holds it, and a market two cores hold is taken
/// from one of them only — the other neither stores nor derives it. Every subscribed core sends its
/// whole trade stream over the wire whatever it is assigned (the core builds one packet for every
/// client), so the assignment aims at as FEW cores as possible: greedily, the core holding the most
/// still-unassigned markets takes all of them. A core that covers more therefore takes the group
/// over from several smaller owners — the minimum wins over keeping owners in place (decided
/// 2026-12-03). The current owners only break ties: between two cores holding as many unassigned
/// markets, the one already owning more of them keeps them, so a pass with unchanged lists moves
/// nothing; then the earlier core in `cores`.
///
/// The tape recorder calls it too (`market::tape_recorder::route`), over one exchange's Compact
/// cores in id order with their lists cut to the pairs it records: one rule for both.
///
/// Args:
///     cores: Each Ready Compact core of the group with the markets its own catalog lists, in
///         session order.
///     current: The previous assignment of this group.
///
/// Returns:
///     Market → owning core, for every market some core lists. A core absent from the values owns
///     nothing and must not subscribe to trades at all.
pub(crate) fn assign_markets(
    cores: &[(CoreId, HashSet<Box<str>>)],
    current: &HashMap<Box<str>, CoreId>,
) -> HashMap<Box<str>, CoreId> {
    let mut owners: HashMap<Box<str>, CoreId> = HashMap::new();
    loop {
        let best = cores
            .iter()
            .map(|(core, markets)| {
                let mut fresh = 0usize;
                let mut kept = 0usize;
                for market in markets.iter().filter(|m| !owners.contains_key(*m)) {
                    fresh += 1;
                    if current.get(market) == Some(core) {
                        kept += 1;
                    }
                }
                (*core, fresh, kept)
            })
            .filter(|&(_, fresh, _)| fresh > 0)
            // `max_by_key` keeps the LAST maximum; reversing keeps the earliest core on a tie.
            .rev()
            .max_by_key(|&(_, fresh, kept)| (fresh, kept));
        let Some((core, _, _)) = best else {
            break;
        };
        if let Some((_, markets)) = cores.iter().find(|(id, _)| *id == core) {
            for market in markets {
                owners.entry(market.clone()).or_insert(core);
            }
        }
    }
    owners
}

#[cfg(test)]
mod tests;
