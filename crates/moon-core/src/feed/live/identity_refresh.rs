//! When the exchange identity a live client published has gone stale (#734).
//!
//! The feed publishes a core's venue once per client, so on a change it can only tell the session
//! that the one it published may be wrong. Two signals reach the feed:
//!
//! - `LifecycleEvent::MarketChanged`: the core's exchange, quote currency, DEX or prediction book
//!   is no longer the one this client initialised on, and MoonProto says so outright. Either a
//!   MoonBot 7.73 N11 core switched it and closed every session, or the core process restarted on
//!   another market: after a restart MoonProto re-reads `BaseCheck` on the existing client and
//!   reports `MarketChanged` when the market differs (moonproto `docs/lifecycle.md`, "Fresh version
//!   and account after restart"). MoonProto also drops every subscription on that switch, so the
//!   respawn is what re-subscribes the charts.
//! - a hot exchange switch on an older core, where MoonBot changes venue without closing the
//!   session and MoonProto never re-reads `ServerInfo`. The feed never
//!   sees the switch itself. What it sees is the market-list refresh that follows: MoonProto
//!   MERGES a refreshed list into the retained one (old markets stay, so the list never shrinks)
//!   and reports only the names that were new, as `MarketsEvent::NewMarketsAdded`. A listing adds
//!   a handful of markets; a new venue adds most of its universe in one refresh. That turnover is
//!   the signal — the market count alone is not, since the merge keeps the old venue's markets.
//!
//! Not on a Compact core (extreme RAM savings mode). Such a core loads only its checked
//! strategies' whitelisted markets and grows its catalogue in large steps by design: a whitelist
//! expansion (`compact_expand`) can add hundreds of markets to a list of a few dozen, which the
//! turnover rule reads as a new venue and answers with a full respawn of the client. MoonProto
//! documents the same: catalogue growth is not evidence of an exchange change there.
//!
//! A restart on the SAME market is not a signal: the venue this run published is unchanged, and
//! MoonProto refreshes the core's version and account in place (`publish_gate::RestartIdentity`).
//! Replacing the client there would only discard its retained trade history — unless MoonProto
//! never confirms that refresh, which `publish_gate::RESTART_CONFIRM_BOUND` turns into a third
//! signal, `IdentityStaleCause::RestartUnconfirmed`, raised by the feed loop itself.

use moonproto::LifecycleEvent;
use moonproto::state::MarketsEvent;

use crate::feed::IdentityStaleCause;

/// Fewest markets one refresh must add before its turnover can count as an exchange switch.
///
/// Keeps a small core, whose every listing is a large fraction of its few markets, from reading a
/// routine listing as a new venue.
const TURNOVER_MIN_ADDED: usize = 20;

/// Share of the retained universe one refresh must add, as `1 / TURNOVER_SHARE_DIVISOR`.
///
/// A quarter: a switched core retains the old venue's markets beside the new ones, so even a
/// complete replacement by an equal-sized venue shows up as half the merged list.
const TURNOVER_SHARE_DIVISOR: usize = 4;

/// Whether this lifecycle event makes the published identity stale.
///
/// Args:
///     ev: The lifecycle event being drained.
///
/// Returns:
///     The cause for a reported market change, `None` for every other event, a server restart
///     included.
pub(super) fn stale_on_lifecycle(ev: &LifecycleEvent) -> Option<IdentityStaleCause> {
    match ev {
        LifecycleEvent::MarketChanged { .. } => Some(IdentityStaleCause::MarketChanged),
        _ => None,
    }
}

/// What the turnover rule needs to know about the client's catalogue after a refresh.
#[derive(Debug, Clone, Copy)]
pub(super) struct RetainedCatalog {
    /// Markets the client retains after the refresh.
    pub total: usize,
    /// Whether the core runs in extreme RAM savings mode, where growth is not a venue signal.
    pub compact: bool,
}

/// Whether a market-list refresh replaced enough of the universe to mean a new exchange.
///
/// Args:
///     ev: The markets event being drained.
///     catalog: The retained catalogue after the refresh; asked only for an adding refresh past
///         the floor, so the snapshot read behind it is skipped for every other event.
///
/// Returns:
///     The turnover cause when the refresh added at least [`TURNOVER_MIN_ADDED`] markets and at
///     least a [`TURNOVER_SHARE_DIVISOR`]th of the total on a core that is not Compact; `None`
///     otherwise.
pub(super) fn stale_on_markets(
    ev: &MarketsEvent,
    catalog: impl FnOnce() -> RetainedCatalog,
) -> Option<IdentityStaleCause> {
    let MarketsEvent::NewMarketsAdded { names } = ev else {
        return None;
    };
    let added = names.len();
    if added < TURNOVER_MIN_ADDED {
        return None;
    }
    let RetainedCatalog { total, compact } = catalog();
    (!compact && added * TURNOVER_SHARE_DIVISOR >= total)
        .then_some(IdentityStaleCause::MarketTurnover { added, total })
}

#[cfg(test)]
mod tests;
