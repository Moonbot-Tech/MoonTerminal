//! Pure provider election by exchange identity and normalized account currency.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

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
    /// The core's own settings leave more than half of its markets out of its trade stream
    /// ([`leaves_most_out`]); `None` until both its settings and its market list arrived. A Compact
    /// core is not asked: its rank is the same either way.
    pub(crate) partial: Option<bool>,
    /// The core held its group's whole trade stream and delivered no trade for
    /// `silence::SILENCE_LIMIT` while Ready (`silence::SilentProviders`).
    pub(crate) silent: bool,
}

/// How strongly a core claims its group's tape; lower wins.
///
/// A Compact core holds at most 400 markets and a short history, so it serves a group only when
/// no other Ready core can: a full core serves every market the Compact one has and more. Only a
/// CONFIRMED Compact core ranks lower; a core whose mode is unknown ranks with the full ones,
/// because a build older than 7.73 N6 never reports the mode and is a full core. Splitting
/// confirmed-full from unknown would move a group with no Compact core at all at every first Ping
/// and in every mix of old and new builds — a provider switch costs the outgoing tape.
///
/// A full core that leaves most of its trades out ([`ElectionCore::partial`]) is a kind of its own
/// between the two: after every other full core, because the charts of the markets it leaves out
/// get no trade from it, and before a Compact core, whose catalog is smaller still and whose seat
/// would shrink every other core's market list, prices and order rules with it. For a Compact core
/// the list changes nothing: that rank and the split of its group stay as they are.
///
/// A core that has not said yet whether it is partial counts as a full one, except beside a partial
/// provider (`provider_partial`), whose kind it shares until it says: the answer comes seconds
/// after Ready, and a core that took the seat and then turned out partial would have cost the group
/// a live tape for nothing. A silent provider is not shielded this way — it has no live tape to
/// lose, and a build too old to ever answer must still be able to relieve it.
///
/// A silent core ranks after the cores of its own kind only: a silent full core after every Ready
/// full core, a silent partial core after every Ready partial one, a silent Compact core after
/// every Ready Compact core. Its mark lasts until its feed is rebuilt, because an account-only core
/// receives no trades to prove itself with; ranked within its kind, a core marked by a quiet spell
/// costs nothing — a sibling of the same coverage serves instead. Ranked against another kind it
/// would hand a full core's group to a partial or Compact core for the rest of the session and
/// empty every chart that core delivers no trade for. A silent core still ranks before a core that
/// is not Ready, so a group whose only Ready core is silent keeps it, and a group whose every Ready
/// core is silent keeps its current provider instead of rotating.
fn rank(core: &ElectionCore<'_>, provider_partial: bool) -> u8 {
    if !core.ready {
        return NOT_READY;
    }
    let partial = core.partial.unwrap_or(provider_partial);
    let kind = match (core.compact == Some(true), partial) {
        (false, false) => 0,
        (false, true) => 1,
        (true, _) => 2,
    };
    kind * 2 + u8::from(core.silent)
}

/// [`rank`] of a core that is not Ready, whatever its kind.
const NOT_READY: u8 = 6;

/// Whether a core's "No trades on markets" list leaves out more than half of its markets.
///
/// Half is where moving the seat starts to pay: a switch throws away the outgoing core's tape
/// (see [`FAILOVER_GRACE`]) and brings the trades it left out, so below half the group would lose
/// more than it gains. A list of a few coins is ordinary use and never moves anything. Judging by
/// the markets the open charts show instead would trade the seat back and forth between two cores
/// with different lists as the user opens charts.
///
/// Args:
///     list: The core's own text, separated as every coin list a core writes.
///     tickers: The upper-cased ticker of every market the core could receive trades for.
///
/// Returns:
///     Whether the listed markets outnumber the rest. An entry naming no market counts for nothing.
pub(crate) fn leaves_most_out(list: &str, tickers: &[String]) -> bool {
    let listed: HashSet<String> = moon_core_settings::split_coin_list(list)
        .map(str::to_ascii_uppercase)
        .collect();
    let left_out = tickers.iter().filter(|t| listed.contains(*t)).count();
    left_out * 2 > tickers.len()
}

/// How long a provider that stopped being Ready keeps its role before its group fails over.
///
/// A provider switch costs the outgoing tape: only the provider subscribes to its group's trades,
/// so the core that takes over starts with empty rings, and every open chart of the group re-reads
/// from them — a link blip of a second or two wiped the history off every chart. Inside this
/// window the group waits for its provider to come back; past it, failover runs as before.
/// Three seconds is the developer's choice (2026-12-04).
pub(crate) const FAILOVER_GRACE: Duration = Duration::from_secs(3);

/// Each core's readiness as the election sees it: [`FAILOVER_GRACE`] applied to the store's status.
///
/// Kept between passes, because the grace runs from the first pass that saw a Ready core lapse.
#[derive(Debug, Default)]
pub(crate) struct ReadyLapses {
    /// Every core seen Ready at least once, with the pass that first saw it lapse since, if any.
    /// A core never seen Ready is absent: it has no tape to protect, and a starting core must not
    /// hold a group it never served.
    lapsed: HashMap<CoreId, Option<Instant>>,
}

impl ReadyLapses {
    /// Whether the election treats `core` as Ready on this pass.
    ///
    /// Only a lapse inside one connection reaches the grace: a feed respawn clears the core's
    /// venue and provider seat (`SessionManager::clear_core_coordination`), so the core leaves
    /// every group at once — its new client's rings are empty, there is no tape left to keep.
    ///
    /// Args:
    ///     core: The core being classified.
    ///     ready: Whether its status is Ready now.
    ///     serving: Whether it currently provides for a group — elected, or a split Compact owner.
    ///         Only a serving core is held: a lapsed core that serves nothing must never win an
    ///         election it would then fail to serve.
    ///     now: This pass's time.
    ///
    /// Returns:
    ///     `ready`, or `true` for a serving core whose Ready lapsed less than
    ///     [`FAILOVER_GRACE`] ago.
    pub(crate) fn election_ready(
        &mut self,
        core: CoreId,
        ready: bool,
        serving: bool,
        now: Instant,
    ) -> bool {
        if ready {
            self.lapsed.insert(core, None);
            return true;
        }
        let Some(since) = self.lapsed.get_mut(&core) else {
            return false;
        };
        let first_lapse = since.is_none();
        let since = *since.get_or_insert(now);
        let held = serving && now.saturating_duration_since(since) < FAILOVER_GRACE;
        if held && first_lapse {
            log::info!(
                "market provider core {core} is not Ready; holding its role for {} s",
                FAILOVER_GRACE.as_secs()
            );
        }
        held
    }

    /// Forget cores that left the session, so a re-added id starts as never Ready.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(CoreId) -> bool) {
        self.lapsed.retain(|core, _| keep(*core));
    }

    /// Move every lapse back by `by`, as if that much time had passed — tests only, so a test of
    /// the whole session can step past [`FAILOVER_GRACE`] without sleeping.
    #[cfg(test)]
    pub(crate) fn backdate(&mut self, by: Duration) {
        for since in self.lapsed.values_mut().flatten() {
            *since = since.checked_sub(by).unwrap_or(*since);
        }
    }
}

/// Elect one provider per currency group and map each identified core to its provider.
/// Unknown currencies join USDT when present, otherwise the first known currency alphabetically.
/// The best [`rank`] wins first, so a Ready non-Compact core takes the group from a Compact provider
/// as soon as it is Ready, and gives it back when it leaves — the price of that rule is two
/// provider switches per outage of the full core longer than [`FAILOVER_GRACE`]; readiness comes
/// through [`ReadyLapses`], so a shorter one moves nothing. A full core takes the group from a
/// partial one on the same terms. A provider marked silent loses the group the same way to a Ready
/// core of its own kind. Within that rank the exact key's provider wins before providers moving
/// from another key; remaining ties follow the supplied core order, preserving a healthy tape when
/// a currency first arrives. A group of full cores only elects exactly as before ranks existed.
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
        let provider_partial = members
            .iter()
            .any(|core| current.get(&key) == Some(&core.id) && core.partial == Some(true));
        let rank = |core: &ElectionCore<'_>| rank(core, provider_partial);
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
