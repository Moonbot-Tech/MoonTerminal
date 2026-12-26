//! Where one coin is blacklisted: the core list, a temporary ban, or a strategy field.
//!
//! Chart menus and the places dialog both ask this module. Matching is the core's own literal
//! token compare, split per list: the core-wide list on commas only, a strategy field on every
//! separator a strategy list takes ([`coin_list::strategy_contains`]). A `*` entry is a literal
//! token, not a mask.

use std::collections::BTreeSet;

use moon_core::feed::{FIELD_COINS_BLACK_LIST, StrategyRow};
use moon_core::session::CoreId;
use moon_core::session::store::CoreData;
use moon_core::symbol::coin_list;

use super::names::CoinNames;
use crate::Backend;

/// One place a coin is listed on one core.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CoinPlace {
    /// The core-wide blacklist text contains the coin.
    ///
    /// `list_enabled` is the core's checkbox. A coin still listed while the checkbox is off is a
    /// row, because the text is where the user has to look.
    Core { core: CoreId, list_enabled: bool },
    /// A temporary ban whose market resolves to this coin.
    Temp {
        core: CoreId,
        market: String,
        until_ms: i64,
    },
    /// A strategy `CoinsBlackList` field contains the coin.
    Strategy {
        core: CoreId,
        sid: u64,
        /// Strategy folder path, or an empty string when the row has none.
        folder: String,
        strategy: String,
    },
}

impl CoinPlace {
    /// Core this place belongs to.
    pub(super) fn core(&self) -> CoreId {
        match self {
            Self::Core { core, .. } | Self::Temp { core, .. } | Self::Strategy { core, .. } => {
                *core
            }
        }
    }
}

/// Every blacklist place for one coin across `cores`.
///
/// Cores are emitted in `CoreId` order, whatever order they were passed in. Inside one core the
/// order is the core list, then temporary bans in the order the core listed them, then strategies
/// in stored order. A missing core-settings snapshot, a missing strategy field, an unresolvable
/// temporary market, and a token that only shares a prefix with the coin produce no row.
///
/// The coin is asked for PER CORE: exchanges spell one coin differently, and each core's lists hold
/// its own spelling. Looking for one token everywhere misses the coin on every other exchange.
///
/// Args:
///     cores: Connected cores. Each id is paired with that core's account snapshot.
///     coin_of: The token one core's lists hold for the coin, never a pair.
///     base_of: Resolves a temporary-ban market to its coin, or `None` when the catalogue cannot
///         name that market.
///
/// Returns:
///     One entry per matching place. Empty when nothing lists the coin.
pub(crate) fn find_coin_places<'a>(
    cores: impl IntoIterator<Item = (CoreId, &'a CoreData)>,
    coin_of: impl Fn(CoreId) -> String,
    base_of: impl Fn(CoreId, &str) -> Option<String>,
    pending_for: impl Fn(CoreId) -> std::collections::HashMap<Option<u64>, (bool, String)>,
) -> Vec<CoinPlace> {
    let mut cores: Vec<(CoreId, &CoreData)> = cores.into_iter().collect();
    cores.sort_by_key(|(id, _)| *id);
    let mut out = Vec::new();
    for (core, data) in cores {
        let coin = coin_of(core);
        let coin = coin.as_str();
        let pending = pending_for(core);
        let held = pending
            .get(&None)
            .map(|(on, text)| (*on, text.as_str()))
            .or_else(|| {
                data.client_settings
                    .as_ref()
                    .map(|cs| (cs.use_blacklist, cs.blacklist_text.as_str()))
            });
        if let Some((list_enabled, text)) = held
            && coin_list::contains(text, coin)
        {
            out.push(CoinPlace::Core { core, list_enabled });
        }
        for (market, until_ms) in data.temp_bans() {
            if base_of(core, market).is_some_and(|base| base.eq_ignore_ascii_case(coin)) {
                out.push(CoinPlace::Temp {
                    core,
                    market: market.to_string(),
                    until_ms,
                });
            }
        }
        for row in &data.strategies {
            let text = pending
                .get(&Some(row.id))
                .map_or_else(|| coins_black_list(row), |(_, text)| text.as_str());
            if coin_list::strategy_contains(text, coin) {
                out.push(CoinPlace::Strategy {
                    core,
                    sid: row.id,
                    folder: row.folder_path.clone(),
                    strategy: row.name.clone(),
                });
            }
        }
    }
    out
}

/// `CoinsBlackList` text on one strategy row.
///
/// The server omits a field that still has its default, so a missing field is the empty list.
///
/// Args:
///     row: One stored strategy.
///
/// Returns:
///     The field text, or `""` when the row has no `CoinsBlackList` entry.
pub(super) fn coins_black_list(row: &StrategyRow) -> &str {
    row.fields
        .iter()
        .find(|(key, _)| key == FIELD_COINS_BLACK_LIST)
        .map(|(_, value)| value.as_str())
        .unwrap_or("")
}

/// Blacklist places for one coin on cores that currently have a session.
///
/// The market catalogue is cloned before the store is borrowed. Resolving a temporary-ban market
/// takes that catalogue's lock, and the place scan holds the store at the same time.
///
/// Args:
///     backend: Live session, store, and market catalogue.
///     names: The coin as every connected core spells it.
///
/// Returns:
///     Places from [`find_coin_places`], core id order.
pub(super) fn listed_places(backend: &Backend, names: &CoinNames) -> Vec<CoinPlace> {
    let source = backend.session.market_source();
    let ids: Vec<CoreId> = backend
        .session
        .sessions()
        .iter()
        .map(|session| session.id)
        .collect();
    let store = backend.session.store();
    let cores = ids
        .iter()
        .filter_map(|id| store.core(*id).map(|data| (*id, data)));
    let coin_of = |core| names.coin_or_clicked(core).to_string();
    let mut places = find_coin_places(
        cores,
        coin_of,
        |core, market| {
            let label = source.market_label(core, market).coin;
            if label.is_empty() { None } else { Some(label) }
        },
        |core| backend.session.pending_blacklists(core),
    );
    // A pending lift hides a published ban. A new ban is a place only after the
    // core has actually reported a row.
    places.retain_mut(|place| {
        if let CoinPlace::Temp {
            core,
            market,
            until_ms,
        } = place
        {
            let Some(deadline) = backend.session.effective_temp_ban_until_ms(*core, market) else {
                return false;
            };
            *until_ms = deadline;
        }
        true
    });
    places
}

/// How many places were found, and on how many distinct cores.
///
/// Args:
///     places: Rows from [`find_coin_places`], in any order.
///
/// Returns:
///     `(places, cores)`. Both are zero for an empty slice.
pub(crate) fn places_summary<'a>(
    places: impl IntoIterator<Item = &'a CoinPlace>,
) -> (usize, usize) {
    let mut count = 0usize;
    let mut cores = BTreeSet::new();
    for place in places {
        count += 1;
        cores.insert(place.core());
    }
    (count, cores.len())
}

#[cfg(test)]
mod tests;
