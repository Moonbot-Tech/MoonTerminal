//! Panic-sell commands, reconciliation, and buy cancellation.

use super::selectors::{cancel_all_buys_markets, ready_cores};
use super::state::{ManualEdit, ManualView};
use super::types::{PANIC_TOGGLE_DEBOUNCE, panic_press_absorbed};
use moon_core::session::CoreId;
use moon_core::session::panic_override::{
    PanicLocal, effective_panic_armed, panic_local_settled, panic_snapshot_armed,
};
use std::time::Instant;

/// Only accepted requests change the local state. A rapid repeat needs no warning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanicPress {
    Accepted,
    Absorbed,
    Refused,
}

/// A custom face supplies a fixed direction and an identity independent of the market.
struct PanicButton {
    on: bool,
    placement: (String, String),
}

/// Request counts distinguish no unfinished market from partial or failed delivery.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BuyCancelReport {
    pub attempted: usize,
    pub accepted: usize,
}

impl ManualView<'_> {
    /// Return whether panic sell is armed for `(core, market)` to highlight the Panic Sell button.
    ///
    /// A fresh local override takes precedence over the retained snapshot in both directions. This
    /// stays on the read-only view and non-mutating because render calls it through a shared
    /// borrow. It scans `panic_local` instead of probing by an owned `String`: the map is usually
    /// empty, so avoiding that per-render allocation is cheaper.
    ///
    /// Args:
    ///     core: Core that owns the market.
    ///     market: Market whose Panic Sell state is requested.
    ///
    /// Returns:
    ///     Effective armed state, using the snapshot when no fresh override exists.
    pub fn is_panic_armed(self, core: CoreId, market: &str) -> bool {
        let local = self
            .state
            .panic_local
            .iter()
            .find(|((c, m), _)| *c == core && m.as_str() == market)
            .map(|(_, l)| (l.want, l.at.elapsed()));
        effective_panic_armed(local, || {
            panic_snapshot_armed(self.session.store(), core, market)
        })
    }
}

impl ManualEdit<'_> {
    /// Toggle panic sell for a market, recording a symmetric optimistic override on acceptance.
    ///
    /// Return whether the command was accepted. Keys and custom buttons share a market
    /// guard. A direct chart caption click always toggles.
    ///
    /// Args:
    ///     core: Core that receives the command.
    ///     market: Market to arm or disarm.
    pub fn toggle_panic_sell(&mut self, core: CoreId, market: String) -> bool {
        let on = !self.view().is_panic_armed(core, &market);
        self.set_panic_sell(core, market, on)
    }

    /// Send an already chosen direction. A local override can expire between validation and send.
    fn set_panic_sell(&mut self, core: CoreId, market: String, on: bool) -> bool {
        let key = (core, market.clone());
        if let Err(error) = self.session.panic_sell_market(core, market, on) {
            log::warn!("panic sell market failed: {error:#}");
            return false;
        }
        self.state.panic_local.insert(
            key,
            PanicLocal {
                want: on,
                at: Instant::now(),
            },
        );
        self.state.panic_rev = self.state.panic_rev.wrapping_add(1);
        true
    }

    /// Keys and custom buttons share a per-market guard. Accepted and absorbed presses
    /// restart it, while a refused send leaves the next press free to retry.
    ///
    /// Args:
    ///     core: Core that receives the command.
    ///     market: Market to arm or disarm.
    ///
    /// Returns:
    ///     The caller repaints on acceptance and can report a refused send.
    pub fn panic_sell_hotkey_result(&mut self, core: CoreId, market: String) -> PanicPress {
        self.guarded_panic_sell(core, market, None)
    }

    /// Apply the face's direction through the market guard and a second guard on the
    /// owner's placement. Only the button follows the mark between two rapid clicks.
    pub fn panic_sell_button_result(
        &mut self,
        core: CoreId,
        market: String,
        on: bool,
        placement: (&str, &str),
    ) -> PanicPress {
        let button = PanicButton {
            on,
            placement: (placement.0.to_owned(), placement.1.to_owned()),
        };
        self.guarded_panic_sell(core, market, Some(button))
    }

    /// A key toggles the current state. A button already knows the direction it showed.
    fn guarded_panic_sell(
        &mut self,
        core: CoreId,
        market: String,
        button: Option<PanicButton>,
    ) -> PanicPress {
        let key = (core, market.clone());
        let now = Instant::now();
        let result = if panic_press_absorbed(self.state.last_panic_press.get(&key).copied(), now) {
            // Every absorbed press on the same market restarts the shared burst.
            self.state.last_panic_press.insert(key, now);
            PanicPress::Absorbed
        } else if button.as_ref().is_some_and(|face| {
            let last = self.state.last_panic_button.get(&face.placement).copied();
            panic_press_absorbed(last, now)
        }) {
            // Following the mark must not mute a key on the new market.
            PanicPress::Absorbed
        } else {
            let accepted = match &button {
                Some(face) => self.set_panic_sell(core, market, face.on),
                None => self.toggle_panic_sell(core, market),
            };
            if !accepted {
                // A refused send must not consume either guard.
                return PanicPress::Refused;
            }
            self.state.last_panic_press.insert(key, now);
            PanicPress::Accepted
        };
        if let Some(face) = button {
            self.state.last_panic_button.insert(face.placement, now);
        }
        result
    }

    /// Reconcile every `PanicLocal` override against the core snapshot on the coordination tick.
    ///
    /// Buys four things: (1) an entry is dropped the moment the core AGREES, not merely when the
    /// user presses again -- stopping a transient agreement from being forgotten and turning the
    /// next intended re-arm into a disarm; (2) dropping an entry bumps `panic_rev`, so an EXPIRY
    /// repaints too -- without this a stale "Stop Panic" label could survive on a quiet market and a
    /// click on it would arm panic sell; (3) `last_panic_press` is pruned here, so the debounce map
    /// cannot grow for the process lifetime, and pruning only removes entries already outside the
    /// window so it can never change whether a press is absorbed; (4) this reuses the coordination
    /// loop that already runs at a fixed cadence whether or not anything happened, instead of
    /// `stop_overlay`'s per-press one-shot task, so it needs no task, no version stamp and no
    /// render-path work, and it covers the quiet-market case a render-side prune cannot reach.
    ///
    /// Returns whether any entry settled, so the caller knows whether to request a repaint.
    pub fn tick_panic_local(&mut self) -> bool {
        let settled: Vec<(CoreId, String)> = self
            .state
            .panic_local
            .iter()
            .filter(|((core, market), l)| {
                panic_local_settled(
                    l.want,
                    l.at.elapsed(),
                    panic_snapshot_armed(self.session.store(), *core, market),
                )
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in &settled {
            self.state.panic_local.remove(key);
        }
        self.state
            .last_panic_press
            .retain(|_, at| at.elapsed() < PANIC_TOGGLE_DEBOUNCE);
        self.state
            .last_panic_button
            .retain(|_, at| at.elapsed() < PANIC_TOGGLE_DEBOUNCE);
        if settled.is_empty() {
            return false;
        }
        self.state.panic_rev = self.state.panic_rev.wrapping_add(1);
        true
    }
}

impl ManualView<'_> {
    /// Send one cancellation per market in [`cancel_all_buys_markets`]. Count
    /// attempted and accepted requests separately so a channel failure is visible.
    pub fn cancel_all_buys_for_core_report(self, core: CoreId) -> BuyCancelReport {
        let markets = self
            .session
            .store()
            .core(core)
            .map(|cd| cancel_all_buys_markets(&cd.orders))
            .unwrap_or_default();
        BuyCancelReport {
            attempted: markets.len(),
            accepted: markets
                .iter()
                .map(|m| self.cancel_buy_orders(core, m))
                .sum(),
        }
    }

    /// Apply [`Self::cancel_all_buys_for_core_report`] to every ready core,
    /// independent of the window's group or active core. Continue after a
    /// failed channel and report attempts and acceptances for the whole fleet.
    pub fn cancel_all_buys_all_cores_report(self) -> BuyCancelReport {
        let (ready, offline) = ready_cores(self.session.store().statuses());
        let mut total = BuyCancelReport::default();
        for &core in &ready {
            let report = self.cancel_all_buys_for_core_report(core);
            total.attempted += report.attempted;
            total.accepted += report.accepted;
        }
        log::info!(
            "cancel buys on all cores: {} market request(s) to {} online core(s), {offline} offline skipped",
            total.accepted,
            ready.len()
        );
        total
    }

    /// Select one side with a visible pair for a market-level Join.
    pub fn join_side(self, core: CoreId, market: &str) -> Option<bool> {
        let data = self.session.store().core(core)?;
        super::selectors::join_side(&data.orders, market)
    }

    /// Keep the chart's existing tie-breaker for bulk price moves and entry gestures.
    /// The first matching order in the retained snapshot determines the side; absent a match, the
    /// position defaults to long.
    pub fn market_position_short(self, core: CoreId, market: &str) -> bool {
        self.session
            .store()
            .core(core)
            .and_then(|cd| {
                cd.orders
                    .iter()
                    .find(|o| o.market == market)
                    .map(|o| o.is_short)
            })
            .unwrap_or(false)
    }

    /// Send one request to cancel pending market buys and report whether it was accepted.
    pub fn cancel_buy_orders(self, core: CoreId, market: &str) -> usize {
        match self.session.cancel_market_buys(core, market.to_string()) {
            Ok(()) => {
                log::info!(
                    "cancel buy: requested market buys for {} market={market}",
                    moon_core::feed::core_label(core)
                );
                1
            }
            Err(err) => {
                log::warn!(
                    "cancel buy failed: {} market={market}: {err:#}",
                    moon_core::feed::core_label(core)
                );
                0
            }
        }
    }
}
