//! Splitting the markets of a group served only by Compact cores between those cores.
//!
//! Provider election (`election::elect`) gives each exchange-and-currency group one provider, and
//! a Compact core wins only when no other core of the group is Ready. One Compact provider cannot
//! serve its group, though: it holds at most 400 whitelisted markets, and the other Compact cores
//! hold others. So when the elected provider is a Ready Compact core and the group has two or more
//! Ready Compact cores, each of them becomes the provider of its OWN catalog — its markets, prices
//! and order rules — and every market's tape is taken from exactly one of them
//! ([`election::assign_markets`]): a market two cores hold is stored and derived once. The owner
//! subscribes for its markets only (`CoreCmd::SetMarket::retain`); the core still sends its whole
//! trade stream over the wire, which only a per-market subscription in the core could avoid.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::election::{self, ElectionCore, ProviderKey};
use crate::market::MarketDataSource;
use crate::session::CoreId;

/// The split of every Compact-only group, kept between passes: the previous owners break ties in
/// the next assignment, so an unchanged pass moves nothing.
#[derive(Debug, Default)]
pub(crate) struct CompactSplit {
    /// Per group: market → owning core, the last assignment.
    owners: HashMap<ProviderKey, HashMap<Box<str>, CoreId>>,
    /// Per owning core: the markets it owns, sorted — what its role retains.
    owned: HashMap<CoreId, Vec<String>>,
    /// Cores that are their own catalog provider because of a split.
    providers: HashSet<CoreId>,
}

impl CompactSplit {
    /// The markets `core` owns in a split, or `None` when it is not a split provider — then its
    /// role retains every market, as any provider's does.
    pub(crate) fn retain_of(&self, core: CoreId) -> Option<&[String]> {
        self.providers
            .contains(&core)
            .then(|| self.owned.get(&core).map(Vec::as_slice).unwrap_or_default())
    }

    /// Whether `core` is its own catalog provider because of a split.
    pub(crate) fn is_provider(&self, core: CoreId) -> bool {
        self.providers.contains(&core)
    }
}

/// What one pass of the split decided.
pub(crate) struct SplitPass {
    /// Per split group: market → owning core. The coordinator hands each group's table to every
    /// core on the group's exchange — a core of another currency reads the group's markets from
    /// their owners too, as it reads an unsplit group's from its provider.
    pub(crate) groups: Vec<(ProviderKey, Arc<HashMap<Box<str>, CoreId>>)>,
    /// Cores that were split providers before this pass and are not any more.
    pub(crate) retired: HashSet<CoreId>,
}

impl CompactSplit {
    /// Split every Compact-only group's markets between its Ready Compact cores, mapping each of
    /// them to itself in `core_provider`, and keep the result for the next pass.
    ///
    /// Args:
    ///     source: Where each core's own catalog is read.
    ///     infos: The election input, in session order.
    ///     elected: The provider elected per group this pass.
    ///     core_provider: The election's core → provider mapping, rewritten for split members.
    pub(super) fn split(
        &mut self,
        source: &MarketDataSource,
        infos: &[ElectionCore<'_>],
        elected: &HashMap<ProviderKey, CoreId>,
        core_provider: &mut HashMap<CoreId, CoreId>,
    ) -> SplitPass {
        let mut groups = Vec::new();
        let mut owners = HashMap::new();
        let mut owned: HashMap<CoreId, Vec<String>> = HashMap::new();
        let mut providers = HashSet::new();
        for (key, &provider) in elected {
            let elected_compact = infos
                .iter()
                .any(|core| core.id == provider && core.ready && core.compact == Some(true));
            if !elected_compact {
                continue;
            }
            // Every core the election put in this group, and among them the Ready Compact ones
            // with a listed catalog — the cores that can own a market.
            let members: Vec<CoreId> = infos
                .iter()
                .filter(|core| core_provider.get(&core.id) == Some(&provider))
                .map(|core| core.id)
                .collect();
            let cores: Vec<(CoreId, HashSet<Box<str>>)> = infos
                .iter()
                .filter(|core| members.contains(&core.id))
                .filter(|core| core.ready && core.compact == Some(true))
                .filter_map(|core| {
                    let names = source.catalog_names(core.id)?;
                    Some((core.id, names))
                })
                .collect();
            if cores.len() < 2 {
                continue;
            }
            let previous = self.owners.get(key).cloned().unwrap_or_default();
            let assignment = election::assign_markets(&cores, &previous);
            for (market, owner) in &assignment {
                owned.entry(*owner).or_default().push(market.to_string());
            }
            for (core, _) in &cores {
                core_provider.insert(*core, *core);
                providers.insert(*core);
            }
            groups.push((key.clone(), Arc::new(assignment.clone())));
            owners.insert(key.clone(), assignment);
        }
        for markets in owned.values_mut() {
            markets.sort();
        }
        let retired = self.providers.difference(&providers).copied().collect();
        *self = CompactSplit {
            owners,
            owned,
            providers,
        };
        SplitPass { groups, retired }
    }
}
