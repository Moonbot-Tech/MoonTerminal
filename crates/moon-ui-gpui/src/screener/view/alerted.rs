//! Which coins of the table an alert stands on, for the bell after their names.
//!
//! A figure with its alert on, wherever it was placed, on any core of the coin's exchange: the cores the
//! preview takes its alerts from too. So a coin has the bell on every line of its exchange. An alert the
//! preview has no way to draw, as that of a channel, counts as well: it stands on the coin all the same.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use moon_core::feed::ExchangeId;
use moon_core::figures::FigureStore;
use moon_core::session::CoreId;

/// The markets with an alert, by exchange.
pub(super) type AlertedMarkets = HashMap<ExchangeId, HashSet<String>>;

/// The coins with an alert, as last read from the figure store; the default is a store not read yet.
#[derive(Default)]
pub(super) struct AlertedCoins {
    /// The store's revision they were read at.
    rev: Option<u64>,
    /// The cores that hold alerts and the exchange each was on: one that has not named it yet does so
    /// without the store changing.
    cores: Vec<(CoreId, Option<ExchangeId>)>,
    /// Shared with the rows, which are drawn after the table is built.
    markets: Rc<AlertedMarkets>,
}

impl AlertedCoins {
    /// Read the store again if it changed, or if a core with an alert is on another exchange.
    ///
    /// Args:
    ///     exchange: The exchange a core is on, once known.
    ///
    /// Returns:
    ///     Whether other coins have an alert now.
    pub(super) fn follow(
        &mut self,
        store: &FigureStore,
        exchange: impl Fn(CoreId) -> Option<ExchangeId>,
    ) -> bool {
        let rev = store.rev();
        if self.rev == Some(rev) && self.cores.iter().all(|&(core, was)| exchange(core) == was) {
            return false;
        }
        self.rev = Some(rev);
        self.cores.clear();
        let mut markets = AlertedMarkets::new();
        for (core, market, _) in store.all().filter(|(.., figure)| figure.alert) {
            let on = exchange(core);
            if !self.cores.contains(&(core, on)) {
                self.cores.push((core, on));
            }
            if let Some(on) = on {
                markets.entry(on).or_default().insert(market.to_string());
            }
        }
        let changed = markets != *self.markets;
        if changed {
            self.markets = Rc::new(markets);
        }
        changed
    }

    /// The markets with an alert, for the rows to look themselves up in ([`has_alert`]).
    pub(super) fn markets(&self) -> Rc<AlertedMarkets> {
        self.markets.clone()
    }
}

/// Whether an alert stands on `market` of an exchange.
pub(super) fn has_alert(
    markets: &AlertedMarkets,
    exchange: Option<ExchangeId>,
    market: &str,
) -> bool {
    exchange
        .and_then(|exchange| markets.get(&exchange))
        .is_some_and(|markets| markets.contains(market))
}

#[cfg(test)]
mod tests;
