//! Which core records which pair of an exchange.
//!
//! A donor sees a pair's prints only through its own ring for that market, and a core holds a ring
//! only for a market it loads. A core that is not Compact loads every market of its exchange, so
//! one such core records them all. A Compact core loads at most 400 whitelisted markets; when an
//! exchange has nothing else, each pair goes to a Compact core that loads it.
//!
//! Every selected pair makes a core send the donor the exchange's WHOLE trade stream (the core
//! subscribes per client, not per market), so the pairs are spread over as few cores as cover
//! them — the very assignment the terminal's session makes for its own trade subscriptions
//! (`session::coordinator::election::assign_markets`), called here, not copied.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::prefer;
use crate::session::CoreId;
use crate::session::coordinator::election::assign_markets;

/// A core of the exchange the recorder may take as a donor: it named this exchange and is not
/// shunned.
pub(super) struct Candidate<'a> {
    pub id: CoreId,
    /// The Compact mode from the core's Ping; `None` before one and on builds that never report
    /// it, which are full cores.
    pub compact: Option<bool>,
    /// The markets a Compact core loads, once its feed read its list; `None` otherwise.
    pub catalog: Option<&'a HashSet<Box<str>>>,
    /// A donor of this core is connected already.
    pub running: bool,
}

/// Route the wanted `markets` of one exchange to the cores that record them.
///
/// - A running donor of a core that is not a confirmed Compact core records every market, so a
///   connected donor is not traded for another of the same kind.
/// - Else a confirmed full core does, the one [`prefer`] picks. A core whose mode is unknown counts
///   as full (builds older than 7.73 N6 never report it) only while no Compact donor runs: right
///   after a restart it is a Ping away from being known, and the working Compact donors are not
///   torn down and seeded again for it.
/// - Otherwise each market to one Compact core that loads it, through `assign_markets` over the
///   catalogs cut to the wanted markets — the fewest cores, `current` breaking ties so unchanged
///   lists move nothing. A Compact core whose list has not arrived loads nothing here. A market
///   none of them loads goes to a core whose mode is unknown, when there is one.
///
/// A market no candidate loads is absent from the result: it gets no donor, and its tape waits
/// for catch-up from the venue rather than subscribing a core that cannot see its prints.
///
/// Args:
///     candidates: The exchange's eligible cores, in any order.
///     markets: The pairs some recording wants selected.
///     current: The core each of those markets is routed to now.
///
/// Returns:
///     Market → the core that records it.
pub(super) fn route(
    candidates: &[Candidate<'_>],
    markets: &BTreeSet<String>,
    current: &HashMap<Box<str>, CoreId>,
) -> HashMap<String, CoreId> {
    let running_full = candidates
        .iter()
        .filter(|c| c.compact != Some(true) && c.running)
        .map(|c| c.id)
        .min();
    let compact_running = candidates
        .iter()
        .any(|c| c.compact == Some(true) && c.running);
    let takers = candidates
        .iter()
        .filter(|c| c.compact == Some(false) || (c.compact.is_none() && !compact_running))
        .map(|c| (c.id, c.compact));
    if let Some(core) = running_full.or_else(|| prefer(takers)) {
        return markets.iter().map(|m| (m.clone(), core)).collect();
    }
    let mut ordered: Vec<&Candidate<'_>> = candidates.iter().collect();
    ordered.sort_by_key(|c| c.id);
    let held: Vec<(CoreId, HashSet<Box<str>>)> = ordered
        .into_iter()
        .filter_map(|c| {
            let catalog = c.catalog?;
            let mine: HashSet<Box<str>> = markets
                .iter()
                .filter(|m| catalog.contains(m.as_str()))
                .map(|m| Box::from(m.as_str()))
                .collect();
            (!mine.is_empty()).then_some((c.id, mine))
        })
        .collect();
    let mut routed: HashMap<String, CoreId> = assign_markets(&held, current)
        .into_iter()
        .map(|(market, core)| (market.into_string(), core))
        .collect();
    // A market no Compact core loads goes to a core whose mode is unknown, if there is one: on a
    // build that never reports the mode it is a full core and loads it. One that turns out Compact
    // at its first Ping had no pair taken from a working donor, and the next pass routes again.
    if let Some(core) = prefer(
        candidates
            .iter()
            .filter(|c| c.compact.is_none())
            .map(|c| (c.id, c.compact)),
    ) {
        for market in markets {
            routed.entry(market.clone()).or_insert(core);
        }
    }
    routed
}

#[cfg(test)]
mod tests;
