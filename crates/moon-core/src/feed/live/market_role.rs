//! Retains and reconciles one core's complete market-data assignment across MoonClient instances.

use moonproto::{MoonClient, TradesStreamMode};

/// One complete desired or applied market-data assignment.
///
/// Account-only assignments carry empty market lists so a provider-to-account transition removes
/// every order-book subscription together with the all-trades stream.
#[derive(Clone, Debug, PartialEq, Eq)]
struct MarketPlan {
    provider: bool,
    markets: Vec<String>,
    orderbook_markets: Vec<String>,
    /// The markets a provider retains history for: `None` for every market (the exchange's tape),
    /// a list for a Compact core that owns only part of a Compact-only group
    /// (`session::coordinator::election::assign_markets`). Never an empty list — moonproto reads
    /// that as every market.
    retain: Option<Vec<String>>,
}

impl MarketPlan {
    /// Normalizes one coordinator assignment into the effective plan.
    fn new(
        provider: bool,
        markets: Vec<String>,
        orderbook_markets: Vec<String>,
        retain: Option<Vec<String>>,
    ) -> Self {
        if provider {
            Self {
                provider,
                markets,
                orderbook_markets,
                retain: retain.filter(|list| !list.is_empty()),
            }
        } else {
            Self {
                provider,
                markets: Vec::new(),
                orderbook_markets: Vec::new(),
                retain: None,
            }
        }
    }
}

/// Desired market assignment retained across application-level client replacements.
///
/// `desired=None` preserves the unassigned startup state, making the first account-only assignment
/// actionable. `applied` belongs to the current MoonClient and resets only when `live::run` creates
/// a replacement client. MoonProto retains the applied intent across its own reconnects and runtime
/// restarts.
#[derive(Default)]
pub(in crate::feed) struct MarketRoleState {
    desired: Option<MarketPlan>,
    applied: Option<MarketPlan>,
    agent_books: Vec<String>,
    desired_books: Vec<String>,
    applied_books: Vec<String>,
}

impl MarketRoleState {
    /// Starts a replacement MoonClient while retaining the coordinator's desired plan.
    pub(super) fn begin_client(&mut self) {
        self.applied = None;
        self.agent_books.clear();
        self.applied_books.clear();
        self.rebuild_books();
    }

    /// Whether this assignment is already the retained plan.
    ///
    /// A non-provider assignment matches only an empty account-only plan, the same normalization
    /// as [`MarketPlan::new`], so the caller can skip cloning lists that `update` would drop.
    pub(super) fn is_desired(
        &self,
        provider: bool,
        markets: &[String],
        orderbook: &[String],
        retain: Option<&[String]>,
    ) -> bool {
        let Some(plan) = self.desired.as_ref() else {
            return false;
        };
        if provider {
            let retain = retain.filter(|list| !list.is_empty());
            plan.provider
                && plan.markets.as_slice() == markets
                && plan.orderbook_markets.as_slice() == orderbook
                && plan.retain.as_deref() == retain
        } else {
            !plan.provider && plan.markets.is_empty() && plan.orderbook_markets.is_empty()
        }
    }

    /// Records a complete desired plan and returns whether it changed.
    pub(super) fn update(
        &mut self,
        provider: bool,
        markets: Vec<String>,
        orderbook_markets: Vec<String>,
        retain: Option<Vec<String>>,
    ) -> bool {
        let plan = MarketPlan::new(provider, markets, orderbook_markets, retain);
        if self.desired.as_ref() == Some(&plan) {
            return false;
        }
        self.desired = Some(plan);
        self.rebuild_books();
        true
    }

    /// Returns whether this core currently owns exchange market data.
    pub(super) fn is_provider(&self) -> bool {
        self.desired.as_ref().is_some_and(|plan| plan.provider)
    }

    /// Returns the markets served by the desired provider plan.
    pub(super) fn wanted(&self) -> &[String] {
        self.desired
            .as_ref()
            .map(|plan| plan.markets.as_slice())
            .unwrap_or_default()
    }

    /// Applies the desired subscriptions once per MoonClient or plan change.
    ///
    /// MoonProto accepts subscription intent before Ready and owns its restoration across internal
    /// reconnects and runtime restarts.
    pub(super) fn apply_if_needed(&mut self, client: &MoonClient, server_id: u64) {
        if !self.needs_apply() {
            return;
        }
        if let Some(desired) = self
            .desired
            .as_ref()
            .filter(|plan| Some(*plan) != self.applied.as_ref())
        {
            if self.applied.as_ref().is_none_or(|current| {
                current.provider != desired.provider || current.retain != desired.retain
            }) {
                apply_market_role(
                    client,
                    server_id,
                    desired.provider,
                    desired.retain.as_deref(),
                );
            }
            self.applied = Some(desired.clone());
        }
        if self.desired_books == self.applied_books {
            return;
        }
        let diag_on = crate::diagnostics::markets();
        self.applied_books = reconcile_orderbook_subs(
            &self.desired_books,
            &self.applied_books,
            |market| match client.streams().subscribe_orderbook(market.to_string()) {
                Ok(()) => {
                    if diag_on {
                        log::info!(
                            "[market_diag] core {} subscribe_orderbook({market})",
                            crate::feed::core_label(server_id)
                        );
                    }
                    true
                }
                Err(error) => {
                    log::warn!(
                        "core {} subscribe_orderbook({market}) failed: {error}",
                        crate::feed::core_label(server_id)
                    );
                    false
                }
            },
            |market| match client.streams().unsubscribe_orderbook(market.to_string()) {
                Ok(()) => {
                    if diag_on {
                        log::info!(
                            "[market_diag] core {} unsubscribe_orderbook({market})",
                            crate::feed::core_label(server_id)
                        );
                    }
                    true
                }
                Err(error) => {
                    log::warn!(
                        "core {} unsubscribe_orderbook({market}) failed: {error}",
                        crate::feed::core_label(server_id)
                    );
                    false
                }
            },
        );
    }

    pub(super) fn set_agent_books(&mut self, names: impl Iterator<Item = String>) {
        let mut next: Vec<_> = names.collect();
        next.sort_unstable();
        next.dedup();
        if next != self.agent_books {
            self.agent_books = next;
            self.rebuild_books();
        }
    }

    pub(super) fn has_agent_books(&self) -> bool {
        !self.agent_books.is_empty()
    }

    /// ActiveLib accepted intent into its local queue. A book packet is separate evidence.
    pub(super) fn book_queued(&self, market: &str) -> bool {
        self.applied_books.iter().any(|name| name == market)
    }

    fn rebuild_books(&mut self) {
        self.desired_books.clear();
        if let Some(plan) = &self.desired {
            self.desired_books
                .extend_from_slice(&plan.orderbook_markets);
        }
        self.desired_books.extend_from_slice(&self.agent_books);
        self.desired_books.sort_unstable();
        self.desired_books.dedup();
    }

    /// Returns whether the current MoonClient has unapplied desired state.
    fn needs_apply(&self) -> bool {
        self.desired != self.applied || self.desired_books != self.applied_books
    }
}

/// Next applied order-book set after one subscribe/unsubscribe pass.
///
/// A failed subscribe is omitted so the next apply retries it; a failed unsubscribe is kept so
/// the next apply retries the drop. The coordinator's desired list is not rewritten here.
///
/// Args:
///     desired: Markets that should have a book.
///     applied: Markets this client currently believes are subscribed.
///     subscribe: Returns whether the subscribe call succeeded.
///     unsubscribe: Returns whether the unsubscribe call succeeded.
///
/// Returns:
///     Markets to record as applied.
fn reconcile_orderbook_subs(
    desired: &[String],
    applied: &[String],
    mut subscribe: impl FnMut(&str) -> bool,
    mut unsubscribe: impl FnMut(&str) -> bool,
) -> Vec<String> {
    let mut live = applied.to_vec();
    for market in desired {
        if !live.iter().any(|current| current == market) && subscribe(market) {
            live.push(market.clone());
        }
    }
    live.retain(|market| desired.iter().any(|current| current == market) || !unsubscribe(market));
    live.sort();
    live
}

/// Applies one market-provider role to MoonProto.
///
/// MoonProto defers a pre-Ready command and retains the explicit provider or account-only intent
/// across reconnects, so an unchanged role is not resent on lifecycle events.
///
/// A provider with a `retain` list keeps history for those markets only
/// (`subscribe_trades_for`): the core still sends its whole stream, but this client stores and
/// derives nothing a sibling Compact core already does.
fn apply_market_role(
    client: &MoonClient,
    server_id: u64,
    provider: bool,
    retain: Option<&[String]>,
) {
    if let (true, Some(markets)) = (provider, retain) {
        let _ = client
            .streams()
            .subscribe_trades_for(TradesStreamMode::TradesOnly, markets.iter().cloned());
        log::info!(
            "core {} -> market provider ({} owned markets)",
            crate::feed::core_label(server_id),
            markets.len()
        );
    } else if provider {
        let _ = client
            .streams()
            .subscribe_all_trades(TradesStreamMode::TradesOnly);
        log::info!(
            "core {} -> market provider (all-trades)",
            crate::feed::core_label(server_id)
        );
    } else {
        let _ = client.streams().unsubscribe_all_trades();
        log::info!(
            "core {} -> account-only",
            crate::feed::core_label(server_id)
        );
    }
}

#[cfg(test)]
mod tests;
