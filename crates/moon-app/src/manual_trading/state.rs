//! The manual-trading state and the two borrowed views its logic runs on.
//!
//! Manual trading reads three things that are not its own — the core sessions, the saved config,
//! and an open Settings draft — and owns everything else here. Its logic runs on a VIEW that
//! borrows exactly those pieces, never on the application's backend, so the same code can price
//! and route a manual order wherever a [`SessionManager`] and an [`AppConfig`] exist: the desktop
//! terminal today, a GUI-free host later. Two views because the readers run from render paths
//! holding only a shared borrow, while the writers also need the config, the draft and the
//! "config changed" flag mutably.

use moon_core::config::AppConfig;
use moon_core::session::panic_override::PanicLocal;
use moon_core::session::{CoreId, SessionManager};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

use super::types::{IgnoreSellLocal, MsExitOverlay, PendingStop, SettleKey};

#[cfg(test)]
mod tests;

/// Everything manual trading keeps between calls: optimistic overrides, queued per-order stops,
/// and the bookkeeping that keeps the coordination-tick passes from redoing settled work.
///
/// Process-lifetime and never persisted: every field starts empty, which is what a fresh launch
/// has always started from.
#[derive(Default)]
pub struct ManualTrading {
    /// Reusable sorted live-core roster for pruning manual sync bookkeeping.
    pub(super) live_core_scratch: Vec<CoreId>,
    /// Snapshot revisions `(strategies, client_settings)` the manual-strategy settle pass has
    /// already examined per core, so it re-runs only when one of them actually moves.
    pub(super) manual_strat_checked: HashMap<CoreId, SettleKey>,
    /// Snapshot revisions `(strategies, schema)` the manual-EXIT seed has already examined per core.
    ///
    /// Separate from [`Self::manual_strat_checked`] because it answers a different question against
    /// different inputs: which strategy this core fires versus what that strategy's exits are.
    pub(super) manual_exit_checked: HashMap<CoreId, (u64, u64)>,
    /// In-flight `ignore_strat_sell_price` requests per core, so the checkbox that queued one shows
    /// it immediately instead of waiting out the slow channel's echo.
    pub(super) ignore_sell_local: HashMap<CoreId, IgnoreSellLocal>,
    /// Visible stops waiting for the manual order they belong to, one queue per `(core, market)`
    /// with one entry per click.
    ///
    /// A manual order placed with a strategy takes its stop from that strategy, so the terminal's
    /// own stop has to be applied to the ORDER once the core publishes it; a bare order's stop is
    /// pinned at its fill so it is its own rather than the core's shared general level.
    pub(super) pending_stops: HashMap<(CoreId, String), VecDeque<PendingStop>>,
    /// Bare manual orders whose stop is pinned once they fill, keyed by `(core, uid)`, with the
    /// visible stop percent they were placed under (see [`ManualEdit::tick_pending_stops`]).
    pub(super) stops_at_fill: HashMap<(CoreId, u64), f32>,
    /// Orders a queued stop has already been bound to, so a later click's intent never binds to
    /// them again; forgotten once the order leaves the snapshot.
    pub(super) stop_bound_uids: HashSet<(CoreId, u64)>,
    /// Take profit and stop shown while a manual strategy owns them, keyed by `(core, strategy)`.
    ///
    /// An overlay, deliberately: the group's and the core's own saved exits stay untouched while MS
    /// is on, so switching charts or turning MS off shows what the trader saved rather than what a
    /// strategy left behind. Seeded from the strategy on selection, and on the coordination tick
    /// for a mode that was already on at startup.
    ///
    /// Public, unlike its siblings, because the terminal's private UI-scene overlay (`cfg(uidoc)`)
    /// snapshots and restores it around its scenes.
    pub ms_exit_local: HashMap<(CoreId, u64), MsExitOverlay>,
    /// Optimistic Panic Sell override by `(core, market)`: SYMMETRIC (records both arm and
    /// disarm), TTL-bounded, and takes precedence over the core snapshot while fresh. Reconciled
    /// by the coordination tick, which drops an entry the moment the core agrees or the TTL
    /// elapses so a stale override can never outlive the core's truth.
    pub(super) panic_local: HashMap<(CoreId, String), PanicLocal>,
    /// Bumped by every accepted panic state change from the hotkey or the button, and by the
    /// reconciliation tick. Compared by the chart panel ahead of its render throttle so the
    /// Panic Sell / Stop Panic control repaints at once.
    pub(super) panic_rev: u64,
    /// Hotkey-only debounce clock for Panic Sell, keyed per `(core, market)` and shared by every
    /// window because the hotkey dispatcher has no state of its own. Pruned by the coordination
    /// tick.
    pub(super) last_panic_press: HashMap<(CoreId, String), Instant>,
}

impl ManualTrading {
    /// The Panic Sell revision; see the field. A getter rather than a public field so nothing
    /// outside manual trading can bump it and repaint a control whose state did not change.
    pub fn panic_rev(&self) -> u64 {
        self.panic_rev
    }
}

/// Read-only manual-trading view: the state plus the session and config it reads.
///
/// `Copy`, and its methods take it by value, so a reference a method hands back borrows the
/// session or config itself rather than this short-lived view.
#[derive(Clone, Copy)]
pub struct ManualView<'a> {
    /// Manual-trading state.
    pub state: &'a ManualTrading,
    /// Core sessions: the retained snapshots read here and the command channels sent through.
    pub session: &'a SessionManager,
    /// Saved configuration: servers, groups and their manual-trading generations.
    pub config: &'a AppConfig,
}

/// Mutable manual-trading view: what [`ManualView`] reads, plus the open Settings draft and the
/// flag that schedules a config save.
///
/// The draft and the flag travel with the config because every config write here mirrors into an
/// open draft and raises the flag in the same step; a writer handed the config alone could do
/// neither, and a Save from the open Settings window would then discard the edit.
pub struct ManualEdit<'a> {
    /// Manual-trading state.
    pub state: &'a mut ManualTrading,
    /// Core sessions; every command they send takes a shared borrow.
    pub session: &'a SessionManager,
    /// Saved configuration, written in place.
    pub config: &'a mut AppConfig,
    /// The open Settings window's draft, `None` while that window is closed.
    pub preview: &'a mut Option<AppConfig>,
    /// Raised by every config write so the owner saves the config.
    pub config_dirty: &'a mut bool,
}

impl ManualEdit<'_> {
    /// Reborrow this view read-only, for the readers a writer consults before it writes.
    pub fn view(&self) -> ManualView<'_> {
        ManualView {
            state: &*self.state,
            session: self.session,
            config: &*self.config,
        }
    }
}
