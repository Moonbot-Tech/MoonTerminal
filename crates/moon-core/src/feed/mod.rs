//! Feed: the boundary between a core and the UI. One backend thread per core sends `FeedMsg`
//! to the UI. The UI never calls moonproto directly. Live mode is the only mode.

pub mod ai_access;
pub(crate) mod assets;
mod conn_verdict;
mod core_label;
pub mod core_order_lines;
mod exit_fills;
pub mod fault_keys;
pub mod live;
mod log_label;
mod mode_advice;
pub mod news;
pub mod news_marks;
mod order_edit;
mod order_gate;
pub mod order_math;
pub mod report_traces;
mod retry;
pub mod station;
mod strategies;
pub mod strategy_deps;
pub mod synth;
pub(crate) mod trade;
pub mod trade_sound;
pub mod trigger_keys;
pub mod types;

pub use conn_verdict::{Diagnosis, FailureClass, diagnose};
pub use core_label::{clear_core_name, core_label, core_snapshot_label, set_core_name};
pub use core_order_lines::{CoreLineFigure, CoreLineSegment, CoreOrderLines};
pub use live::{percentage_stop_price, percentage_take_price};
pub use log_label::{group_label, preset_label, strat_label};
pub use mode_advice::{SiblingOutcome, suggest_alternate_mode};
pub use moon_core_settings::FieldMask;
pub(crate) use moon_strategy_ops::fields::strat_display_name;
pub use moon_strategy_ops::fields::{
    field_text_is_valid, strat_kind_name, strategy_kind_is_hidden,
};
pub use moon_strategy_ops::plan::NewStrategySpec;
pub use moon_strategy_ops::{folders as folder_tree, path as strategy_path};
pub use news::{NewsItem, NewsSnapshot};
pub use order_gate::FeedRx;
pub use report_traces::{ArchivedLineKind, ArchivedOrderTrace, ReportTracesOutcome};
pub(crate) use strategies::fmt_field;
pub use types::*;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SendError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant};

use moonproto::MoonClient;

use crate::config::ServerConfig;
use crate::db::ReportTx;
use crate::market::SharedMarketStore;
use crate::problem_report::feed_record;

/// Feed messages sent and not yet drained, across every core.
///
/// The channel is unbounded. Order batches, the one kind heavy and frequent enough to exhaust
/// memory, are held to one per core by the feed thread itself (`order_gate`); every other kind
/// still grows while the coordination loop stalls, and this count is what shows it (#1081). A
/// core respawned or removed with messages still queued takes them off the count as its handle
/// drops (`impl Drop for FeedHandle`); only what its thread sends between that and the
/// receiver's drop stays counted.
static QUEUED: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// How many feed messages wait for the session drain, across every core.
pub fn queued_messages() -> i64 {
    QUEUED.load(Ordering::Relaxed)
}

/// One message left a core's channel; called by [`FeedRx`] alone.
fn note_drained() {
    QUEUED.fetch_sub(1, Ordering::Relaxed);
}

/// Coalesced wake from feed threads to their coordination owner.
///
/// Clones share one latch. [`FeedWakeTx::notify`] sends a token only when the owner
/// has cleared the previous wake, so a burst from every core admits one wake.
#[derive(Clone)]
pub struct FeedWakeTx {
    tx: Sender<()>,
    pending: Arc<AtomicBool>,
    owner: Option<std::thread::Thread>,
}

impl FeedWakeTx {
    /// Wake the owner unless a wake is already waiting for [`FeedWakeRx::clear`].
    ///
    /// Returns:
    ///     Nothing. A disconnected owner drops the token.
    pub fn notify(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            let sent = self.tx.send(());
            if let (Ok(()), Some(owner)) = (sent, &self.owner) {
                owner.unpark();
            }
        }
    }
}

/// Owner side of [`FeedWakeTx`], used by both the UI and the headless station.
///
/// [`FeedWakeRx::clear`] runs after duplicate tokens are discarded and before the
/// session drain. Clearing later loses a message that arrives during the drain:
/// its notify sees the latch still set and sends no token.
pub struct FeedWakeRx {
    rx: Receiver<()>,
    pending: Arc<AtomicBool>,
}

impl FeedWakeRx {
    /// Block until the next wake, or until every sender is dropped.
    ///
    /// Returns:
    ///     `Ok(())` for a wake. `Err` when the channel is disconnected.
    pub fn recv(&self) -> Result<(), std::sync::mpsc::RecvError> {
        self.rx.recv()
    }

    /// Take a wake token that is already queued.
    ///
    /// Returns:
    ///     `Ok(())` when a token was waiting. `Err` when the queue is empty or
    ///     the channel is disconnected.
    pub fn try_recv(&self) -> Result<(), std::sync::mpsc::TryRecvError> {
        self.rx.try_recv()
    }

    /// Allow the next [`FeedWakeTx::notify`] to send. A token already queued stays.
    pub fn clear(&self) {
        self.pending.store(false, Ordering::Release);
    }
}

/// Build one wake pair. Every [`FeedWakeTx`] clone shares this latch.
///
/// Returns:
///     The sender feed threads clone, and the receiver the UI loop owns.
pub fn feed_wake_pair() -> (FeedWakeTx, FeedWakeRx) {
    let (tx, rx) = std::sync::mpsc::channel();
    let pending = Arc::new(AtomicBool::new(false));
    (
        FeedWakeTx {
            tx,
            pending: Arc::clone(&pending),
            owner: None,
        },
        FeedWakeRx { rx, pending },
    )
}

/// Build the same coalesced protocol for a parked owner, without a relay thread.
/// The owner clears the receiver before draining, exactly as the UI does.
pub fn feed_wake_pair_for_thread(owner: std::thread::Thread) -> (FeedWakeTx, FeedWakeRx) {
    let (mut sender, receiver) = feed_wake_pair();
    sender.owner = Some(owner);
    (sender, receiver)
}

/// Timestamp indicating that any Assets view rendered recently, in Unix milliseconds.
/// The UI stamps it from every `AssetsView::render`; feed threads use it to choose the cadence for
/// a full `build_assets`: 1 Hz while at least one view is active, every 5 seconds otherwise. A
/// snapshot is still always needed because the header balance and leverage metric read
/// `assets.global`/`assets.leverage`. The marker is self-healing: when all views are closed or
/// hidden, renders stop, the timestamp ages, and the cadence slows without separate close signals.
/// It is shared across group, tool, and detached Assets views because any recent render requests
/// the fast cadence for all feed threads.
static ASSETS_VIEW_RENDER_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

fn unix_ms_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Record a render from any Assets view, as called by the UI.
///
/// A visible view renders at least once per second through the panel's `RenderGate`, so the shared
/// marker remains fresh while any Assets view is on screen.
pub fn note_assets_view_render() {
    ASSETS_VIEW_RENDER_MS.store(unix_ms_now(), std::sync::atomic::Ordering::Relaxed);
}

/// Return whether any Assets view rendered within roughly the last three seconds.
pub(crate) fn assets_view_active() -> bool {
    unix_ms_now() - ASSETS_VIEW_RENDER_MS.load(std::sync::atomic::Ordering::Relaxed) < 3_000
}

/// The client slot's contents: the live client and how many have been installed here.
#[derive(Default)]
struct MoonClientSlot {
    client: Option<Arc<MoonClient>>,
    /// Counts INSTALLS into this slot, so a replaced client is distinguishable from the same one.
    ///
    /// Every reconnect builds a fresh `MoonClient` in `live::run` and drops it into this slot, and
    /// a fresh client means fresh retained history: empty rings, no subscriptions yet. Nothing else
    /// in the terminal reports that — `MarketDataSource`'s provider generation is bumped only when
    /// a core is added or removed, not when its connection drops and comes back. A consumer that
    /// cached anything derived from the client's retained state compares this number to know it
    /// must start over.
    epoch: u64,
    /// Counts market-list applications the feed has seen on this slot's clients — moonproto's
    /// `MarketsListReplaced` / `NewMarketsAdded`, the only events after which a market can appear,
    /// disappear or change its trading status. Paired with `epoch`, it versions the catalog alone,
    /// where the client's snapshot revision moves on every price tick.
    catalog: u64,
    /// When the installed client FIRST applied a market list; `None` until it has.
    ///
    /// The moment this client began holding a catalog, and so the earliest moment anything the
    /// core streams per market — arbitrage prices — could start arriving. A consumer that must
    /// know how long a client has been receiving, without having watched it all that time, reads
    /// this instead of starting a clock of its own on first sight.
    ///
    /// On the monotonic clock, because the only question asked of it is "how long ago": a step
    /// of the system clock, or the application clock a capture build pins in the past
    /// with [`pin_clock`](moon_market_record::clock::pin_clock), must not make a connection look
    /// older or younger than it is.
    catalog_since: Option<std::time::Instant>,
    /// The automation proof for the installed client (`feed::live::automation_origin`), cleared
    /// with the client. Always `None` while AI access is off (`feed::ai_access`).
    automation_origin: Option<crate::automation::ConnectionOrigin>,
}

impl MoonClientSlot {
    /// Swap the client, starting the next one's epoch and forgetting the previous one's catalog
    /// clock: a fresh client has applied no market list yet.
    fn install(&mut self, client: Option<Arc<MoonClient>>) -> u64 {
        if client.is_some() {
            self.epoch = self.epoch.wrapping_add(1);
        }
        self.client = client;
        self.catalog_since = None;
        self.automation_origin = None;
        self.epoch
    }

    /// Count one market-list application; the first one under a client also stamps its clock.
    ///
    /// Later lists leave the stamp alone: markets added an hour into a connection do not make
    /// the connection an hour younger.
    fn note_catalog_change(&mut self, now: std::time::Instant) {
        self.catalog = self.catalog.wrapping_add(1);
        self.catalog_since.get_or_insert(now);
    }
}

/// The live client slot and optional terminal recorder shared by a feed and its session.
#[derive(Clone, Default)]
pub struct SharedMoonClient {
    inner: Arc<RwLock<MoonClientSlot>>,
    history: Option<Arc<feed_record::HistoryHandle>>,
}

impl SharedMoonClient {
    /// Install `client` (or clear the slot) and return the slot's epoch after it — the epoch a
    /// just-installed client lives under, which the feed stamps on what it reports about it.
    pub(crate) fn set(&self, client: Option<Arc<MoonClient>>) -> u64 {
        self.inner
            .write()
            .expect("moon client slot poisoned")
            .install(client)
    }

    pub fn get(&self) -> Option<Arc<MoonClient>> {
        self.get_with_epoch().map(|(client, _)| client)
    }

    /// Publish the feed's current automation proof for the installed client.
    pub(crate) fn set_automation_origin(
        &self,
        origin: Option<crate::automation::ConnectionOrigin>,
    ) {
        self.inner
            .write()
            .expect("moon client slot poisoned")
            .automation_origin = origin;
    }

    /// The automation proof the feed last published for the installed client.
    pub(crate) fn automation_origin(&self) -> Option<crate::automation::ConnectionOrigin> {
        self.inner
            .read()
            .expect("moon client slot poisoned")
            .automation_origin
            .clone()
    }

    /// Record that the installed client applied a market list.
    pub(crate) fn note_catalog_change(&self) {
        self.inner
            .write()
            .expect("moon client slot poisoned")
            .note_catalog_change(std::time::Instant::now());
    }

    /// Version of the installed client's market catalog: `(epoch, catalog)`, which moves when the
    /// client is replaced or applies a market list, and NOT on price updates.
    ///
    /// Returns:
    ///     The version, or `None` while the slot holds no client.
    pub fn catalog_revision(&self) -> Option<(u64, u64)> {
        let slot = self.inner.read().expect("moon client slot poisoned");
        slot.client.as_ref().map(|_| (slot.epoch, slot.catalog))
    }

    /// The live client together with the epoch it was installed under.
    ///
    /// Read as a pair under ONE guard on purpose: taken separately, a reconnect landing between
    /// the two reads would pair a fresh client with a stale epoch, and whatever the caller keyed
    /// on that epoch would never be redone for the client that actually needs it.
    pub fn get_with_epoch(&self) -> Option<(Arc<MoonClient>, u64)> {
        let slot = self.inner.read().expect("moon client slot poisoned");
        slot.client.clone().map(|client| (client, slot.epoch))
    }

    /// The live client, its epoch, and how long ago it first applied a market list.
    ///
    /// One guard for all three, for the reason [`Self::get_with_epoch`] gives: an age read apart
    /// from its client could be the previous connection's, and would make a client that has just
    /// reconnected look as old as the one it replaced.
    ///
    /// Returns:
    ///     The client, its epoch, and the time since its first market list on the monotonic
    ///     clock — `None` for the age while it has applied none; `None` altogether for an empty
    ///     slot.
    pub fn get_with_epoch_and_catalog_age(
        &self,
    ) -> Option<(Arc<MoonClient>, u64, Option<std::time::Duration>)> {
        let slot = self.inner.read().expect("moon client slot poisoned");
        let age = slot.catalog_since.map(|since| since.elapsed());
        slot.client.clone().map(|client| (client, slot.epoch, age))
    }
}

#[derive(Clone)]
pub struct FeedTx {
    data: Sender<FeedMsg>,
    wake: Option<FeedWakeTx>,
    /// Shared with the [`FeedRx`] built from this sender, and with every clone of it.
    orders: Arc<order_gate::OrderGate>,
}

impl FeedTx {
    fn new(data: Sender<FeedMsg>, wake: Option<FeedWakeTx>) -> Self {
        Self {
            data,
            wake,
            orders: Arc::default(),
        }
    }

    /// The gate the receiving half releases as it takes this sender's order batches.
    fn order_gate(&self) -> Arc<order_gate::OrderGate> {
        Arc::clone(&self.orders)
    }

    /// Whether the consumer has taken every order batch this core sent.
    ///
    /// The feed thread asks before it builds a table or a line copy. On `false` it publishes
    /// nothing and keeps the debt; taking the queued batch wakes it.
    pub(crate) fn order_batch_admitted(&self) -> bool {
        self.orders.admit()
    }

    // The error returns the unsent message. Boxing it would change this public `Result`.
    #[allow(clippy::result_large_err)]
    pub fn send(&self, msg: FeedMsg) -> Result<(), SendError<FeedMsg>> {
        let order_batch = order_gate::is_order_batch(&msg);
        // Counted before the send, so the drain can never see a message the count does not hold.
        QUEUED.fetch_add(1, Ordering::Relaxed);
        if order_batch {
            self.orders.sent();
        }
        if let Err(unsent) = self.data.send(msg) {
            QUEUED.fetch_sub(1, Ordering::Relaxed);
            if order_batch {
                self.orders.taken();
            }
            return Err(unsent);
        }
        if let Some(wake) = &self.wake {
            wake.notify();
        }
        Ok(())
    }
}

/// Whether an order holds a position, which is also when the core owns its stops.
///
/// Moonbot materializes a stop INTO the order at the fill (`StopLoss applied` from
/// `BOrderWorker.CheckBuyOrder`), taking the level from the strategy or the general settings. Up to
/// that moment the order has no stop of its own and the strategy still decides; afterwards the
/// order's own flags are the whole truth, and a stop switched off by hand must not be revived from
/// the strategy — neither on screen nor inside a packet.
///
/// The two readings mirror `build_order_row`'s `in_position`, which is the same question asked for
/// PnL and the chart lines: a partially filled entry already holds part of the position, and a sale
/// of an already-held asset (listing-sell/MoonHook) has no buy leg at all but is in the Sell phase.
///
/// Args:
///     order: Retained order from the live snapshot.
///
/// Returns:
///     `true` once any part of the position is held.
pub fn order_holds_position(order: &moonproto::state::Order) -> bool {
    order_entry_filled(order) || order.status == moonproto::OrderWorkerStatus::SellSet
}

/// Whether any part of the order's ENTRY leg has filled — the event that hands its stops to the
/// core.
///
/// Narrower than [`order_holds_position`] on purpose. The core applies a stop from
/// `BOrderWorker.CheckBuyOrder`, so it is the entry fill, not the mere existence of a position, that
/// moves ownership of the stops. A sale of an already-held asset (listing-sell/MoonHook) has no buy
/// leg at all and reaches the Sell phase without one: it holds a position, yet nothing ever
/// materialized a stop into it, so its strategy still decides.
///
/// Args:
///     order: Retained order from the live snapshot.
///
/// Returns:
///     `true` once the entry leg has any fill.
pub fn order_entry_filled(order: &moonproto::state::Order) -> bool {
    let leg = &order.buy_order;
    leg.quantity > 0.0 && leg.quantity_remaining < leg.quantity
}

/// Whether one stop group is inherited from the order's strategy rather than held by the order.
///
/// An order whose entry has not filled has no stops of its own — the core gives it one at the fill,
/// from the strategy or the general settings — so until then the strategy's flag IS the answer, and
/// both the table and an outgoing StopSettings say so. From the fill on, the order's own flag is
/// the state: keeping the strategy in the answer past that point is what made a stop-loss switched
/// off by hand read ON again after a restart, and what let a click on the neighbouring stop re-arm
/// it inside the packet.
///
/// Args:
///     entry_filled: Whether the entry leg has filled, from [`order_entry_filled`] — the moment the
///         core materializes the stop into the order.
///     strat_on: Whether the effective strategy (or the ClientSettings default for a manual order)
///         enables this stop.
///
/// Returns:
///     `true` while the strategy still supplies this stop.
pub fn stop_inherited_from_strategy(entry_filled: bool, strat_on: bool) -> bool {
    !entry_filled && strat_on
}

#[cfg(test)]
pub(crate) mod tests;

/// Per-click receipt for a follow-up stop. Only a successful submission to the trading
/// client releases the stop. Dropping an unsent command closes just its own receiver.
pub type StopArm = std::sync::mpsc::SyncSender<(Instant, Vec<u64>)>;

/// Order stop flag toggled by clicking a cell in the Orders table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderStopKind {
    /// Stop loss (`SL`).
    StopLoss,
    /// Trailing stop (`TS`).
    Trailing,
    /// VStop.
    VStop,
}

/// Price set by dragging an order's stop or take-profit line on the chart.
///
/// Volume-based VStop and the pending condition are excluded because they have no price level
/// that can be dragged with the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderLinePriceKind {
    /// Stop loss (`SL`) at a fixed price.
    StopLoss,
    /// Take profit at an absolute price.
    TakeProfit,
}

/// Edit to one stop group, either SL or TS, from the order editor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StopGroupEdit {
    /// Target state: whether the stop is enabled.
    pub on: bool,
    /// Use a per-order level instead of the general setting.
    pub fixed: bool,
    /// Fixed SL is an absolute price, fixed TS a signed drop in percent.
    pub level: f64,
}

/// Take-profit edit from the order editor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TakeProfitEdit {
    pub on: bool,
    /// Absolute take-profit price, used when `on` is set.
    pub price: f64,
}

/// VStop edit from the order editor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VStopEdit {
    pub on: bool,
    /// `true` treats `level` as a fixed price; `false` treats it as a percentage level.
    pub fixed: bool,
    pub level: f64,
    /// Trigger volume threshold (`Vol <`).
    pub vol: f64,
}

/// Order-stop edits from the Active Order editor.
///
/// `None` for a group means the user did not change it, so the feed preserves its effective
/// state. See `feed::order_edit`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct OrderStopsForm {
    pub sl: Option<StopGroupEdit>,
    pub ts: Option<StopGroupEdit>,
    pub tp: Option<TakeProfitEdit>,
    pub vstop: Option<VStopEdit>,
}

impl OrderStopsForm {
    /// Return whether the form contains no edits and therefore need not be sent.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Which orders a [`CoreCmd::SetClickImmunity`] marks or clears.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImmunityTarget {
    /// One order by `uid`.
    Order(u64),
    /// Every placed order of this market: both sides, entries and exits (`BuySet` / `SellSet`) —
    /// the orders a bulk move by a click addresses. A waiting trigger is not one of them.
    Market(String),
}

/// Which coins a [`CoreCmd::ManageTriggers`] acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerCoins {
    /// Every coin of the core — only ever by an explicit choice, never by an empty list.
    All,
    /// These markets, as the core's catalog names them.
    Named(Vec<String>),
}

/// Commands from the coordinator to a core backend that define the core's market role.
// `EditCoreConfig` carries the whole config. Boxing it allocates on the command path.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum CoreCmd {
    /// Owner-authorized automation, checked again by the feed before submission.
    Automation(Box<crate::automation::Submission>),
    MarketProbe(crate::automation::markets::MarketProbe),
    /// A finite order-book observation for an AI client.
    ObserveBook(Box<crate::automation::markets::BookRequest>),
    /// Desired market role of the core as full state, not a delta.
    ///
    /// With `provider=true`, the core retains every exchange trade through
    /// `subscribe_all_trades` (or only `retain`'s, through `subscribe_trades_for`), reads trades and history for each entry in `markets`, and subscribes
    /// to order books only for `orderbook_markets`. With `provider=false`, it has no market
    /// subscriptions and emits only account-plane data such as orders, detects, and strategies.
    SetMarket {
        provider: bool,
        markets: Vec<String>,
        /// Subset of `markets` that need an order book because at least one window enables it.
        /// Order-book subscriptions are retained only for these markets.
        orderbook_markets: Vec<String>,
        /// A provider that retains history only for these markets (`subscribe_trades_for`): a
        /// Compact core owning part of a Compact-only group. `None` retains every market, as
        /// every other provider does.
        retain: Option<Vec<String>>,
    },
    /// Action on the core's strategies. It first synchronizes changed checkboxes by calling
    /// `set_checked` for each pair and `send_checked_delta`, then optionally sends start checked
    /// with `start_stop=Some(true)` or stop checked with `Some(false)`.
    /// `checks` contains only changed checkboxes; `start_stop=None` only synchronizes them.
    StrategiesAction {
        checks: Vec<(u64, bool)>,
        start_stop: Option<bool>,
    },
    /// Apply the checked set without one active strategy only if every other strategy
    /// would keep its execution state. The reply reports submission, never execution.
    DisableRunningStrategy {
        id: u64,
        expected_active: Arc<[u64]>,
        reply: Sender<StrategyDisable>,
    },
    /// Field edits for strategies belonging to one core, with one `(id, changes)` map from field
    /// name to string per strategy. All edits for the core must travel in one command: the feed
    /// clones the full snapshot, patches every listed strategy, and sends one
    /// `sync_local_strategies`. Separate commands are unsafe because each sync replaces the full
    /// set, so the second sync would overwrite the first edit. A name the core's schema does not
    /// show for the strategy's kind is not sent (`moon_strategy_ops::fields::storable_edits`, #1160): the core
    /// could not store it, and its absence from the echo would resolve the edit `Adjusted`.
    EditStrategyFields {
        edits: Vec<(u64, Vec<(String, String)>)>,
        /// Request a standing MoonShot BUY refresh with this submission only.
        apply_to_orders: bool,
    },
    /// Delete one unchanged, stopped strategy. The core removes the optional folder only if empty.
    DeleteStrategy {
        target: moon_strategy_ops::ops::delete::DeleteTarget,
        folder_path: String,
        report_failure: bool,
    },
    /// Ask the core to remove a single empty folder by path.
    DeleteFolder {
        path: String,
    },
    /// Create new strategies, including clipboard pastes within or between cores. The feed adds
    /// each strategy to the full set with a fresh nonzero ID, avoiding live and known historical IDs
    /// on the destination core. It converts string fields through the schema, sets `last_date=now`,
    /// and sends one `sync_local_strategies` per core.
    CreateStrategies {
        specs: Vec<NewStrategySpec>,
        reply: std::sync::mpsc::Sender<moon_strategy_ops::ops::create::CreateOutcome>,
    },
    /// Restore a deleted strategy under its previous ID, preserving version history and
    /// order-profit joins through `strategyid`. The feed inserts a snapshot carrying that ID into
    /// the full set. `sync_local_strategies` sends the historical ID unchanged. Fields come from the
    /// latest `strat_db` version.
    RestoreStrategy {
        id: u64,
        kind_ordinal: u8,
        folder_path: String,
        fields: Vec<(String, String)>,
    },
    /// Move existing strategies or rename their folder. Each `moves` entry contains
    /// `(strategy_id, new_folder_path)`. The feed patches `path` for the listed strategies in the
    /// full set, advances `last_date`, and sends one `sync_local_strategies`.
    MoveStrategies {
        moves: Vec<(u64, String)>,
        /// The folder subtree this move renames or reparents, as `(old path, new path)`.
        ///
        /// An INTENT, not a tree. The core now keeps folders that hold no strategy, so rewriting
        /// the rows' paths leaves the OLD path behind as an empty folder of its own, and only a
        /// folder tree omitting it removes it — but which tree to omit it FROM is a question only
        /// the feed can answer, because the newest one it knows includes edits the core has not
        /// echoed yet. The protocol wants both halves in one snapshot, so the feed builds the tree
        /// and sends it with these moves.
        ///
        /// `None` for a move that changes no folder's identity — dragging strategies between
        /// folders, which must NOT delete the folder they came from.
        rebase: Option<(String, String)>,
    },
    /// Create one folder on the core, holding nothing.
    ///
    /// Carries the path alone, deliberately. The wire form is the complete desired tree — the core
    /// deletes every empty folder the list omits — and a tree assembled by a window is assembled
    /// from a snapshot that may already be stale, which turns a create into a silent delete of
    /// whatever arrived meanwhile. The feed owns the list; this says only what to add to it.
    AddFolder {
        path: String,
    },
    /// Rearrange the core's strategy list. `order` is the complete desired id sequence.
    ///
    /// The sequence itself is the payload: moonproto synchronizes strategy order as the row order
    /// of a Full snapshot, so the feed sorts the full set into `order` and sends one
    /// `sync_local_strategies`. Nothing else about a strategy changes — no field is patched and no
    /// `last_date` is advanced, because the order carries its own version on the wire (moonproto
    /// `docs/strats.md`, "Strategy Order").
    ///
    /// Ids the core does not have are ignored, and ids the core has but `order` omits keep their
    /// relative places at the end, so a list that raced with a create or a delete still reorders
    /// what it does name instead of dropping anything.
    ReorderStrategies {
        order: Vec<u64>,
    },
    /// Transfer an asset between wallets of one core through drag and drop in the Assets tree.
    /// `from` and `to` are Spot, Futures, or Quarterly wallets; `qty` is in the base coin.
    TransferAsset {
        asset: String,
        qty: f64,
        from: WalletKind,
        to: WalletKind,
    },
    /// Request a fresh list of the core's transferable assets across all wallets.
    RefreshTransferAssets,
    /// Permanently convert one core's small balances, or dust, to BNB.
    ConvertDust,
    /// Place a manual order from the main screen on the core's `market`. `short` is the position
    /// side, mirroring `is_short`; `size` is in the base coin. `strategy_id=None` maps to a zero
    /// `StratID`, which lets the CORE substitute its own manual strategy when that mode is on; it
    /// is not a way to demand an order without one — with `sync_exit` the exit barrier switches
    /// that mode off ahead of the order instead (`live::client_settings`). This becomes moonproto
    /// `new_order`; see `feed::trade`.
    PlaceOrder {
        arm: Option<StopArm>,
        market: String,
        short: bool,
        price: f64,
        size: f64,
        strategy_id: Option<u64>,
        /// Group-local exit settings that must be confirmed before this order is released.
        exit: crate::config::GroupExitSettings,
        /// Sell target to store with the order; `0.0` for none.
        planned_sell: f64,
        /// Whether the order waits for the core to confirm `exit` before it is sent.
        sync_exit: bool,
    },
    /// Place a PENDING order on the core's `market`: one that waits inside the core until the price
    /// reaches `trigger_price`, then becomes an ordinary order.
    ///
    /// `trigger_price` is the watched CONDITION, not the entry price — when it fires the core prices
    /// the order itself, applying its own configured pending spread (`SharedConfig`'s
    /// `pending_orders_spread`, which ships at 0.5%, plus its high-delta adjustment). The entry is
    /// therefore unknown here, which is why this command carries no `planned_sell`: an absolute sell
    /// target derived from the trigger would be off by that spread. The exits come from the core
    /// side instead — the `exit` generation this order waits behind, or the strategy named by
    /// `strategy_id` — both of which compute from the real entry.
    ///
    /// `strategy_id=None` creates a BARE pending: unlike [`Self::PlaceOrder`], the core does not
    /// substitute its own manual strategy into it (moonproto `docs/trade_actions.md`). A named
    /// strategy is retained as a candidate while the pending waits and attaches only when the
    /// trigger fires, so the waiting order may still report `strat_id = 0`.
    ///
    /// This becomes moonproto `new_pending_order`; see `feed::trade`.
    PlacePendingOrder {
        market: String,
        short: bool,
        trigger_price: f64,
        size: f64,
        strategy_id: Option<u64>,
        /// Group-local exit settings that must be confirmed before this pending is created.
        exit: crate::config::GroupExitSettings,
        /// Whether the pending waits for the core to confirm `exit` before it is sent.
        sync_exit: bool,
    },
    /// Move or replace an existing core order at a new price, as when dragging its line.
    /// This becomes moonproto `orders().move_order`, which skips an order that has left the phase
    /// it was selected in; see [`OrderRow::target`].
    MoveOrder {
        order: OrderTarget,
        new_price: f64,
    },
    /// Cancel a core order through moonproto `orders().cancel`, in the selected phase only.
    CancelOrder {
        order: OrderTarget,
    },
    /// Force the cancellation of a stuck order through moonproto `orders().force_cancel`
    /// (MoonBot 7.73 N2+). A sibling of [`Self::CancelOrder`], never a flag on it: the core stops
    /// tracking the order after three unconfirmed checks and keeps cancelling in the background,
    /// so the order may stay open on the exchange — a different promise from an ordinary cancel.
    /// The runtime forces the selected BUY or SELL leg and sends nothing once the order has left it;
    /// an older core ignores the request. Offer it only where `CoreFeatures::force_cancel_gate` does.
    ForceCancelOrder {
        order: OrderTarget,
    },
    /// Toggle the SL, TS, or VStop flag of one core order by `uid`, as triggered by a cell click in
    /// the Orders table. The feed reads the retained order snapshot and flips the requested flag
    /// while preserving its level, spread, and percentage or fixed mode. It sends
    /// `orders().update_stops` for SL/TS or `orders().update_vstop` for VStop. The runtime itself
    /// sends only when the result differs from its live order model.
    SetOrderStop {
        uid: u64,
        kind: OrderStopKind,
        on: bool,
    },
    /// Move an order's stop or take-profit line by dragging it on the chart. A stop-loss of an open
    /// position goes out alone and is confirmed (`orders().set_stop_loss`, MoonBot 7.73 N11+); see
    /// `feed::trade::stop_move`. Other SL and take-profit moves set an absolute price in the
    /// retained stop set and go through `orders().update_stops`. Trailing has no price handle.
    MoveOrderStopPrice {
        uid: u64,
        kind: OrderLinePriceKind,
        price: f64,
    },
    /// Apply all SL, TS, TP, and VStop edits from the Active Order editor at once, including
    /// enabling, disabling, using a fixed price, or returning to the global level. SL, TS, and TP
    /// are combined into one `update_stops`, with untouched groups preserved effectively as in
    /// `SetOrderStop`; VStop uses a separate `update_vstop`. See `feed::order_edit`.
    UpdateOrderStopsForm {
        uid: u64,
        form: OrderStopsForm,
    },
    /// Soft-delete (`deleted=true`) or restore (`false`) report rows on this core, addressed by
    /// `newrecid` ranges and singles from the Report selection commands. The core commits it to
    /// its report database and echoes `ReportEvent::RowsDeleted` to all subscribers, which flips
    /// the local replica's `deleted` flag; nothing is applied locally until that echo. Soft, not
    /// physical: a `deleted=false` batch restores the rows.
    SetReportRowsDeleted {
        /// Report database epoch the rows were selected under (MoonBot 7.74 F6+): the core
        /// rejects the batch if its report database has changed since. Never zero.
        epoch: i32,
        /// Monotonic request ID shared by all batches.
        ticket: u64,
        /// A waiter owns the outcome. Otherwise only a rejection toast is needed.
        awaited: bool,
        deleted: bool,
        ranges: Vec<moonproto::ReportRecIdRange>,
        singles: Vec<i64>,
    },
    /// Ask the core for the archived order traces of one CLOSED report row, by its `ReportUID`.
    ///
    /// Fire-and-forget: the answer arrives as [`FeedMsg::ReportTraces`] keyed by the same uid, or
    /// not at all on a core too old to know the command — MoonProto turns that silence into a
    /// failed outcome after its own timeout. The feed does not send it at once: it goes to the
    /// head of the connection's paced trace queue (`live::trace_backfill`), ahead of the startup
    /// backfill, and the answer is filed in the local archive before it is reported.
    RequestReportTraces {
        report_uid: i64,
    },
    /// Ask the core for the order lines its chart still keeps on one market (MoonBot 7.73 N5+,
    /// `orders().request_lines`). The answer arrives as [`FeedMsg::CoreOrderLines`]; a failure is
    /// only logged. Asked once per chart opening, never on a timer: the core's lines change only
    /// as orders close, and those the terminal sees for itself.
    RequestOrderLines {
        market: String,
    },
    /// Targeted `ClientSettings` edit from the toolbar, such as TP, SL, or sell-preset selection.
    /// The feed patches the retained settings snapshot through its helper and sends it in full
    /// with `settings().send`.
    EditClientSettings(ClientSettingsEdit),
    /// Complete settings write against the core's full safe-share configuration, serialized behind
    /// the core's echo like [`CoreCmd::EditClientSettings`].
    ///
    /// Carries the whole projection rather than one tab: the gear popup commits every tab under one
    /// OK, and the transport sends a complete snapshot per write regardless. `touched` names which
    /// of `config`'s fields this edit actually asked to change — set by the caller, never derived —
    /// so `apply_core_config` writes only those; see [`FieldMask`].
    EditCoreConfig {
        config: CoreConfig,
        touched: FieldMask,
    },
    /// Request the core's current safe-share configuration and return immediately; the answer
    /// arrives as the usual `FeedMsg::CoreConfig` full-snapshot echo. Fire-and-forget, for a
    /// one-shot refresh such as a hotkey pull that must observe the core's OWN value rather than
    /// wait for the runtime's own background poll.
    RefreshSharedConfig,
    /// Mark one market in the core's favourites, or take it out.
    ///
    /// A DELTA rather than an edited `CoreConfig`, unlike every other safe-share write: the core
    /// writes this list too, so the state is carried and the list is rebuilt at SEND time — see
    /// the live shared-config writer.
    SetFavMarket {
        market: String,
        on: bool,
    },
    /// Synchronize complete visible group exit settings through the per-core serializer.
    SyncGroupExit(crate::config::GroupExitSettings),
    /// Toggle account hedge mode for dual-side positions. This performs a live exchange action
    /// through the Engine API's `account().set_hedge_mode`.
    SetHedgeMode(bool),
    /// Set leverage for one market from the toolbar's Lev Apply button. This performs a live
    /// exchange action through the Engine API's `account().set_leverage`; the new value returns in
    /// the market's balance push as `leverage_x` and updates the leverage map in assets.
    SetLeverage {
        market: String,
        leverage: i32,
    },
    /// Toggle market-level panic sell from the chart button. This is a live action translated to
    /// moonproto `orders().switch_panic_sell_by_market(market, on)`, which toggles panic sell on
    /// the market's orders.
    PanicSellMarket {
        market: String,
        on: bool,
    },
    /// Toggle panic sell for one order by `uid` through `TTurnPanicSellCommand`. A sell-line drag
    /// clears this order's panic flag before `move_order`; otherwise the core's panic worker would
    /// restore the previous price. See `AllowedDrop`. This is a live action.
    TurnOrderPanicSell {
        uid: u64,
        on: bool,
    },
    /// Set or clear the click-immunity mark through moonproto `orders().set_immune_for_orders`.
    /// The runtime skips finished orders and those already holding the value. This is a live
    /// action: it decides which orders the next bulk move by a click takes.
    SetClickImmunity {
        target: ImmunityTarget,
        on: bool,
    },
    /// Close a market position at market from the Market Sell button on an Assets position row.
    /// moonproto `trade().close_position(ClosePositionParams{market, market_sell:true})`
    /// (`TDoClosePositionCommand`). This performs a live exchange action.
    MarketSellPosition {
        market: String,
    },
    /// Re-place the closing order of a market position from the Order button on an Assets
    /// position row: moonproto `trade().close_position(ClosePositionParams{market,
    /// market_sell:false})` (`TDoClosePositionCommand`). The core cancels its own sell orders on
    /// the market and places a LIMIT close for the WHOLE current position — the same command as
    /// [`Self::MarketSellPosition`] with the market flag off, and what Moonbot's `Order` button
    /// sends. This performs a live exchange action.
    LimitClosePosition {
        arms: Vec<StopArm>,
        market: String,
    },
    /// Sell a market's spot token at market from the Market Sell button on an Assets holding row.
    /// This uses moonproto `trade().sell_order(SellOrderParams)` (`TDoSellOrderCommand`), whose
    /// size field carries the account's balance currency rather than the coin — the feed converts
    /// `qty` with `price`, so both must describe the same market. This is a live exchange action.
    MarketSellToken {
        market: String,
        qty: f64,
        price: f64,
    },
    /// Sell a market's spot token with a LIMIT order at exactly `price`, from the Assets holding
    /// row's `Order` dialog (Moonbot's Pending Order window in SELL mode). Same
    /// `TDoSellOrderCommand` as [`Self::MarketSellToken`], but the price is the trader's own and
    /// rides unchanged — no through-the-book factor. `qty` is the coin quantity. This is a live
    /// exchange action.
    LimitSellToken {
        market: String,
        qty: f64,
        price: f64,
    },
    /// Cancel pending buy orders for a market from the Cancel Buy button. The feed reads the
    /// retained snapshot, selects the market's pre-fill buy-phase orders in `OS_None` or `BuySet`,
    /// and sends `orders().cancel` for each, aimed at that phase. This is a live action.
    CancelMarketBuys {
        market: String,
    },
    /// Join all sell orders for a market and position side from a sell-line context menu.
    /// This is a live action translated to moonproto `trade().join_orders(market, side)`.
    JoinSells {
        market: String,
        short: bool,
    },
    /// Split the specific sell order selected from a line or row into `parts`.
    /// Protocol v4 addresses this live trading action by the server order `uid`.
    SplitOrder {
        uid: u64,
        parts: i32,
    },
    /// Split by market for a hotkey with no selected order.
    /// The feed sends this live trading action only when exactly one active sell
    /// order can be resolved; zero or multiple candidates are a no-op.
    SplitOrderForMarket {
        market: String,
        parts: i32,
    },
    /// Shift every live order of one market side by a percent of its price — Moonbot's
    /// "Shift buys/sells ±1%". The core selects the orders (buy phase or sell phase) and does the
    /// arithmetic; this live action carries the market, the side and a WHOLE percent.
    ShiftOrdersPercent {
        market: String,
        sell: bool,
        percent: f64,
    },
    /// Move a market's orders onto a clicked price — Moonbot's Move Open / Move TP mouse gestures.
    ///
    /// `moves` is every row the press claimed, in the order the rows answer: each names which half
    /// of the book to take, the arrangement (Moonbot's "Move kind") and the position side. The feed
    /// sends the FIRST of them whose leg holds an order and nothing when none does, which is how
    /// Moonbot treats one gesture bound to several rows. A row bound to both position sides is
    /// narrowed there too, to the side that holds its leg; `hedge_short` — whether the chart reads
    /// the market's position as short — decides only when both sides do. The core then selects the
    /// orders and lays them out; nothing about the layout is computed here.
    MoveOrdersToPrice {
        market: String,
        price: f64,
        moves: Vec<crate::config::MoveGestureCommand>,
        hedge_short: bool,
    },
    /// Spread a market's sell orders across a price zone — Moonbot's "sells to rectangle".
    /// The core chooses the side from the market and the band's ordered prices.
    SellsToZone {
        market: String,
        min_price: f64,
        max_price: f64,
    },
    /// Start or restart the core runtime from the core-settings popup through moonproto
    /// `settings().restart_now()`. It starts the market runtime, leaves passive mode, and starts
    /// checked strategies. The protocol has no stop operation.
    RestartNow,
    /// Ask the core to install a release or a named beta/test build through moonproto
    /// `settings().request_release_update()` / `request_version_update(name)`.
    ///
    /// The coordinated command is FIRE-AND-FORGET: both calls resolve to MoonProto's `send_no_reply`, so there is no
    /// acknowledgement and completion can only ever be observed as a version change. MoonProto
    /// also EXPECTS THE LINK TO DROP after this command — `TUpdateVersionCommand`'s own doc in the
    /// pinned checkout says the server broadcasts the command back and marks the session so the
    /// next init takes the update-aware `BaseCheck` retry path.
    ///
    /// `addressed` sends `settings().request_core_update` instead (MoonBot 7.73 N6+, see
    /// [`addressed_update_supported`]): it updates only this core, and its request UID comes back
    /// as [`FeedMsg::CoreUpdateSent`] so the answer and the reported stages can be matched to it.
    UpdateVersion {
        target: UpdateTarget,
        addressed: bool,
    },
    /// Ask the core to look for the latest test build now, instead of at its next hourly check,
    /// through moonproto `settings().check_test_update()` (MoonBot 7.73 N8+). A metadata check: it
    /// downloads and installs nothing. The answer is the discovery state itself —
    /// [`FeedMsg::CoreTestBuild`], first `Checking`, then what the check found.
    CheckTestBuild,
    /// Restart only the core's PROCESS through moonproto `settings().request_core_restart()`
    /// (MoonBot 7.73 N10+, see [`core_restart_supported`]): the installed version and the saved
    /// configuration stay, the core leaves through its normal shutdown path — entries are cancelled
    /// on exit when that setting is on — and starts again. A Compact core rebuilds its market list
    /// from the current whitelists on that start.
    ///
    /// Not to be confused with [`Self::RestartNow`], which starts the TRADING runtime inside the
    /// running process. The request UID comes back as [`FeedMsg::CoreRestartSent`]; the feed never
    /// resends it, as moonproto asks — a second restart of a process that is already leaving is
    /// the operator's call, not a retry policy's.
    RestartProcess,
    /// Switch the core's extreme RAM savings (Compact) mode through moonproto
    /// `settings().set_extreme_memory_mode()` (MoonBot 7.73 N7+, see
    /// [`core_extreme_memory_supported`]). Only a Linux core running as a systemd service acts on
    /// it: it saves the mode and restarts, and the new mode shows in its Ping after the restart.
    /// Any other core refuses. Either answer arrives as an Engine action result, which the
    /// terminal toasts; the ticket itself is not kept.
    SetExtremeMemoryMode(bool),
    /// Replace the core's connection key through moonproto `settings().request_key_change()`. The
    /// core changes it only while `current` is still its active key, restarts its listener and
    /// says nothing back: whoever sends this decides the outcome by connecting. Both keys are
    /// masked in `Debug`.
    ChangeConnectionKey {
        current: crate::config::Secret,
        replacement: crate::config::Secret,
    },
    /// One Moon Streamer request (moonproto `client.moon_streamer()`, MoonBot 7.73 N2+; on an N1
    /// core only [`MoonStreamerCmd::SetReceive`], through `settings().set_moon_stream_enabled`).
    /// The N2 answers arrive as Engine action results; a refresh among them is not toasted.
    MoonStreamer(MoonStreamerCmd),
    /// Switch a core to another quote currency through moonproto `settings().set_spot_currency()`
    /// (MoonBot 7.73 N11), by the currency's wire name: a spot core, or a Binance futures core
    /// offering USDT and USDC. The feed resolves the name against the client's current BaseCheck
    /// list and refuses one the core no longer offers. The core's answer arrives as an Engine
    /// action result, which the terminal toasts; on success every connected client re-initialises
    /// (`LifecycleEvent::MarketChanged`).
    SetSpotCurrency(String),
    /// Move a Hyperliquid futures core to another deployer through moonproto
    /// `settings().switch_dex(name)`, by the deployer's wire name (empty for the main book).
    ///
    /// Fire-and-forget: the core sends no receipt. MoonBot 7.73 N13 and later refuse while orders
    /// or a position remain on the current deployer and say so only in their log, which the feed
    /// turns into [`FeedMsg::DexSwitchRejected`]; an accepted switch closes every client's
    /// session (`LifecycleEvent::MarketChanged`). The feed reports a send as
    /// [`FeedMsg::DexSwitchSent`] so the store can wait for one of the two.
    SwitchDex(String),
    /// Turn the core's AutoDetect on or off through moonproto
    /// `settings().set_auto_detect_active()` — Moonbot's passive mode, the inverse of this flag.
    ///
    /// Unlike [`Self::RestartNow`] this one IS reversible, and it changes nothing else: it neither
    /// starts the market runtime nor touches the strategy engine. The core answers with a fresh
    /// `RuntimeStateUpdated`, which is where `auto_detect_active` comes back from.
    SetAutoDetect(bool),
    /// Reset the core's session or all-time profit counter through moonproto
    /// `settings().reset_profit`.
    ResetProfit(ResetProfitKind),
    /// Reset ONE market's session on the core through moonproto
    /// `settings().reset_sessions(Some(market), false)` — MoonBot's "Reset session on market".
    ///
    /// The core zeroes that market's session profit (the Screener's `Session` column, which the
    /// strategy filters `SessionProfitMin`/`SessionProfitMax` read) and the strategy session on the
    /// same coin. The hourly screenshot counter is deliberately left alone, as MoonBot's own menu
    /// item does. Nothing local is zeroed: the new value arrives in the core's own session-profit
    /// broadcast.
    ///
    /// `market` is never empty: MoonProto sends an empty name as "every market", so
    /// `SessionManager::reset_market_session` refuses one and the feed drops one too.
    ResetMarketSession {
        market: String,
    },
    /// Arm (`arm: true`) or clear trigger keys on the core's coins — MoonBot's Manage Triggers
    /// Set / Clear, UI command 10. Arming writes the coin's stamp for each key now; a strategy that
    /// starts on one of them may open orders at once. Clearing zeroes the stamp and cancels no
    /// order already resting. The core sends no reply and no list of lit keys back.
    ///
    /// `keys` are in `1..=202` and never empty; `coins` never names an empty list:
    /// `SessionManager::manage_triggers` refuses both, and the feed drops both too.
    ManageTriggers {
        arm: bool,
        keys: Vec<u16>,
        coins: TriggerCoins,
    },
    /// Cancel every order for the core from the confirmed core-settings action. This performs a
    /// live exchange action through moonproto `account().cancel_all_orders()`.
    CancelAllOrders,
    /// Run the core's exchange-wide entry-order cancellation (MoonBot 7.73 N1+, MoonProto UI/63)
    /// through moonproto `trade().cancel_all_exchange_buys()` — the Markets Table action.
    ///
    /// Not [`Self::CancelMarketBuys`] nor moonproto `trade().cancel_all_buys()`: the core itself
    /// fetches the open orders from the exchange and applies its exchange-specific entry/exit
    /// filter, so orders placed outside MoonBot and orders this terminal never saw are covered, and
    /// on futures that filter may take orders on either side. Core-only pending orders are outside
    /// it. Nothing local is enumerated or cleared; the core's own order updates report the result.
    /// Older cores ignore it silently, so callers gate it on `CoreFeatures::exchange_buys_cancel`.
    /// This is a live exchange action.
    CancelAllExchangeBuys,
    /// Set the coin blacklist state and text. The feed patches
    /// `use_coins_black_list`/`coins_black_list_text` in the retained settings snapshot and sends
    /// it in full.
    SetBlacklist {
        on: bool,
        text: String,
    },
    /// Edit the core's TEMPORARY blacklist (`TempBL`) as a DELTA, not as a list.
    ///
    /// The wire has no add-one command — the whole settings snapshot is replaced — but the list is
    /// not this terminal's alone: the core adds rows itself, for a cloud signal or an exchange rate
    /// limit. Sending a list assembled in the UI would therefore drop whatever the core wrote in
    /// between; the feed merges these entries into the snapshot it is about to send instead.
    ///
    /// `adds` sets each symbol's remaining time to exactly the given duration, replacing whatever
    /// it had; `removes` drops the symbol. Symbols are matched case-insensitively.
    SetTempBlacklist {
        adds: Vec<(String, std::time::Duration)>,
        removes: Vec<String>,
    },
    /// Locally exclude blacklisted coins from the Active Lib market-delta calculation. This is
    /// not a wire settings field; it uses moonproto
    /// `settings().set_exclude_blacklisted_markets_from_exchange_delta`.
    SetExcludeBlacklistedDelta(bool),
    /// Locally derive the short retained deltas from raw trade extrema rather than from candles.
    ///
    /// The CLIENT half of the wire's `trading.deltas_by_trades`: moonproto keeps its own copy for
    /// the analytics this terminal retains, so setting the core's alone would leave the two in
    /// different modes until a restart. Uses moonproto `streams().set_deltas_by_trades`.
    SetDeltasByTrades(bool),
    /// Arm or update a chart alert, represented by a drawn object with its Alert option enabled,
    /// on a core market. `blob` is a serialized `TChartObject`; see `alert_blob`. This calls
    /// moonproto `chart_alerts().upsert(market, obj_uid, blob)`. The server is authoritative and
    /// returns `Event::ChartAlert::Upserted`.
    ChartAlertUpsert {
        market: String,
        obj_uid: u64,
        blob: Vec<u8>,
    },
    /// Disarm and delete a chart alert by `obj_uid` through moonproto `chart_alerts().delete`.
    ChartAlertDelete {
        market: String,
        obj_uid: u64,
    },
    /// Tell the core which market this client wants strategy-filter chart text for.
    ///
    /// The protocol tracks ONE market per client: `need_filters` asks the core to build the
    /// skip-reason rows MoonBot paints on its own chart; an empty `market` or `need_filters=false`
    /// clears the relay. Ready strings arrive as [`FeedMsg::ChartText`].
    SetChartText {
        market: String,
        need_filters: bool,
    },
    /// Publish a TEST diagnostic through the core's own detector worker, to prove the channel.
    ///
    /// The only way to see the confirmed-diagnostics path work without waiting for a real fault:
    /// it travels the normal detector route rather than short-circuiting it, so a row appearing in
    /// the panel proves detector, wire, projection, store and view together. Usually about two
    /// seconds.
    ///
    /// `text` must be SHORT ASCII — the core's signal buffer keeps at most 200 characters in a
    /// legacy encoding — and the caller owns that limit.
    ///
    /// It LEAVES A ROW behind: the first test raises a notification, later ones silently update the
    /// same row, and nothing removes it but [`CoreCmd::ClearProblems`]. That is why the two ship
    /// together; a test button on its own only litters the core.
    TestProblem {
        text: String,
    },
    /// Clear every confirmed diagnostic and pending hypothesis on one core.
    ///
    /// IRREVERSIBLE, and not scoped to this terminal: the core drops the facts for everyone
    /// watching it, and cleared real diagnostics cannot be restored. It does not fix any cause —
    /// a cause that persists simply produces a new fact later. MoonProto's own FireTest hides this
    /// behind a separate opt-in and warns to use it only on an isolated test core.
    ///
    /// The UI must therefore confirm before sending, and must NOT clear its local rows
    /// optimistically: the answer is the core's next full list.
    ClearProblems,
    /// Re-publish one core's diagnostics from the library's retained snapshot, without an event.
    ///
    /// NOT a wire request, because there is no such thing. The protocol has no way to ask a core
    /// for its diagnostics list: the core pushes one on connection and again whenever its own
    /// detectors change it, moonproto's `docs/problems.md` states outright that "there is no
    /// periodic diagnostic-list refresh", and the only client command that produces a fresh list is
    /// the destructive [`CoreCmd::ClearProblems`].
    ///
    /// moonproto mutates its retained problems through three paths, and since moonproto
    /// `5a50fe07` all three raise an event this feed follows: `ProblemsUpdated`,
    /// `ProblemConfirmed`, and `SessionReset` on a ServerToken or peer-app-token CHANGE — a hard
    /// reconnect, or the MoonBot process restarting behind the same endpoint — where the state is
    /// emptied. The feed re-reads the retained state on each, so the store no longer keeps a
    /// departed instance's findings and this command is not needed to repair them.
    ///
    /// What it still does is re-read what moonproto holds NOW and publish it. Usually that equals
    /// what the store already has and the store drops it. The replacement rule is the one
    /// `CoreData::begin_connection_attempt` applies when the terminal itself reconnects a core:
    /// "this core has not told this connection anything" is an honest answer, not a hazard.
    RefreshProblems,
    /// One intent for the core's built-in Telegram reader. See [`TelegramCmd`].
    ///
    /// Nested rather than twelve flat arms: this enum's live handler sits in a file two sibling
    /// goals are editing right now, and one arm delegating to `feed/live/telegram.rs` keeps the
    /// textual footprint there to a few lines.
    Telegram(TelegramCmd),
    /// One action on the core's observers ("Защита от зависаний"). See [`WatchdogCmd`]; nested
    /// for the reason [`Self::Telegram`] is, with the handler in `feed/live/watchdog.rs`.
    Watchdog(WatchdogCmd),
    /// Start or cancel the Ubuntu maintenance of the core's VPS, against the state revision the
    /// user saw. HOST-WIDE: every core on that VPS holds entries while it runs.
    LinuxUpdate {
        action: LinuxUpdateAction,
        revision: i64,
    },
}

/// Complete market-role assignment published independently of the bounded command backlog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::feed) struct MarketRoleAssignment {
    pub(in crate::feed) provider: bool,
    pub(in crate::feed) markets: Vec<String>,
    pub(in crate::feed) orderbook_markets: Vec<String>,
    /// See [`CoreCmd::SetMarket::retain`].
    pub(in crate::feed) retain: Option<Vec<String>>,
}

/// Latest successfully queued market-role assignment shared by every command sender clone.
///
/// The mutex serializes the command-channel send with snapshot publication. The consumer holds the
/// same mutex while adopting and applying the snapshot, so it cannot apply an older provider role
/// after a newer account-only assignment has already been accepted.
#[derive(Clone, Default)]
pub(in crate::feed) struct LatestMarketRole {
    inner: Arc<Mutex<Option<MarketRoleAssignment>>>,
}

impl LatestMarketRole {
    /// Locks the latest assignment, recovering its data if an unrelated panic poisoned the mutex.
    pub(in crate::feed) fn lock(&self) -> MutexGuard<'_, Option<MarketRoleAssignment>> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// One command in a core's queue, stamped when it was queued.
///
/// The stamp is what lets the live loop refuse a trading action that waited out a lost connection
/// (`live::stale`): the queue outlives a disconnect, so without it a Stop or an order queued during
/// an outage would fire whenever the core came back.
pub(crate) struct QueuedCmd {
    /// When the command entered the queue.
    pub(crate) at: Instant,
    /// The command itself.
    pub(crate) cmd: CoreCmd,
}

/// Command sender that wakes the live loop and publishes market roles outside the bounded backlog.
#[derive(Clone)]
pub struct CoreCmdTx {
    data: Sender<QueuedCmd>,
    wake: Sender<()>,
    latest_market_role: LatestMarketRole,
}

impl CoreCmdTx {
    /// Creates a sender backed by one command queue, wake channel, and market-role snapshot.
    fn new(
        data: Sender<QueuedCmd>,
        wake: Sender<()>,
        latest_market_role: LatestMarketRole,
    ) -> Self {
        Self {
            data,
            wake,
            latest_market_role,
        }
    }

    pub(crate) fn wake_sender(&self) -> Sender<()> {
        self.wake.clone()
    }

    /// Queues a command and wakes the live loop.
    ///
    /// A market-role snapshot is published only after the matching queue send succeeds. Holding the
    /// snapshot lock across both operations gives cloned senders and the consumer one order.
    // The error returns the unsent command. Boxing it would change this public `Result`.
    #[allow(clippy::result_large_err)]
    pub fn send(&self, cmd: CoreCmd) -> Result<(), SendError<CoreCmd>> {
        let assignment = match &cmd {
            CoreCmd::SetMarket {
                provider,
                markets,
                orderbook_markets,
                retain,
            } => Some(MarketRoleAssignment {
                provider: *provider,
                markets: markets.clone(),
                orderbook_markets: orderbook_markets.clone(),
                retain: retain.clone(),
            }),
            _ => None,
        };
        let queued = QueuedCmd {
            at: Instant::now(),
            cmd,
        };
        // The caller gets its own command back, as before the stamp existed.
        let unsent = |error: SendError<QueuedCmd>| SendError(error.0.cmd);
        if let Some(assignment) = assignment {
            let mut latest = self.latest_market_role.lock();
            self.data.send(queued).map_err(unsent)?;
            *latest = Some(assignment);
        } else {
            self.data.send(queued).map_err(unsent)?;
        }
        let _ = self.wake.send(());
        Ok(())
    }
}

impl Drop for CoreCmdTx {
    fn drop(&mut self) {
        let _ = self.wake.send(());
    }
}

/// Backend-thread handle whose drop closes the channels and terminates the thread.
pub struct FeedHandle {
    pub rx: FeedRx,
    pub cmd_tx: CoreCmdTx,
    pub client: SharedMoonClient,
    /// Whether the user lets this core's log into the process: `FeedFlags::log_delivery` asks the
    /// core for it and `FeedFlags::log` keeps it. An AI's log capture reads the same lines, so in a
    /// terminal it may not turn on what the user turned off (`SessionManager::automation_logs`).
    pub(crate) log_kept: bool,
    /// Sole owner of the backoff lifetime signal. Reconnect replaces this handle;
    /// shutdown drops it. Neither operation depends on command-sender clones.
    _stop: Sender<()>,
    _join: std::thread::JoinHandle<()>,
}

/// Feed messages destroyed by background retirement, used to isolate parallel tests.
#[cfg(test)]
static RETIRED_FOR_TEST: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// Total messages destroyed by retired handles, independent of other tests' live queues.
#[cfg(test)]
pub(crate) fn retired_for_test() -> i64 {
    RETIRED_FOR_TEST.load(Ordering::Relaxed)
}

/// Owned feed receiver destroyed away from the session/UI thread.
struct FeedBacklog {
    rx: FeedRx,
}

impl Drop for FeedBacklog {
    /// Account for every queued message discarded with a replaced or removed core.
    fn drop(&mut self) {
        while self.rx.try_recv().is_ok() {
            #[cfg(test)]
            RETIRED_FOR_TEST.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl Drop for FeedHandle {
    /// Hand the old core's FIFO to a named background thread instead of draining it on the caller.
    fn drop(&mut self) {
        if let Some(history) = &self.client.history {
            history.retire();
        }
        let backlog = FeedBacklog {
            rx: std::mem::replace(&mut self.rx, FeedRx::closed()),
        };
        // If thread creation fails, dropping the closure destroys `backlog` here with the same
        // accounting, so a resource failure cannot leave `queued_messages` permanently inflated.
        let _ = std::thread::Builder::new()
            .name("feed-retirement".into())
            .spawn(move || drop(backlog));
    }
}

/// Clear manual state when session management stops a core.
pub(crate) fn forget_stop_core(server_id: u64) {
    trade::forget_stop_core(server_id);
}

/// Initial backoff step and its cap between initial connection attempts.
const BACKOFF_MIN: Duration = Duration::from_secs(2);
const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// Minimum `live::run` lifetime that marks a connection as stable and resets backoff.
///
/// A rare disconnect after a long run should not classify the host as repeatedly failing.
const STABLE_AFTER: Duration = Duration::from_secs(60);

/// Apply a random multiplier in the 0.75..1.25 range for 25% jitter.
///
/// This spreads synchronized reconnects across many cores so a failed host does not make hundreds
/// of cores retry in lockstep.
fn jittered(d: Duration) -> Duration {
    let mut b = [0u8; 8];
    let _ = getrandom::getrandom(&mut b);
    let frac = (u64::from_le_bytes(b) % 1000) as f64 / 1000.0; // 0.0..1.0
    d.mul_f64(0.75 + frac * 0.5)
}

/// Whether another `live::run` attempt can change the outcome of this failure.
///
/// Args:
///     e: The error the finished attempt returned.
///
/// Returns:
///     `false` only for a failure that cannot resolve without a settings edit.
fn retry_can_help(e: &anyhow::Error) -> bool {
    e.downcast_ref::<live::KeyUnreadable>().is_none()
        && !matches!(
            e.downcast_ref::<live::EndpointUnusable>(),
            Some(live::EndpointUnusable { unresolved: false })
        )
}

thread_local! {
    /// Delay consumed by the next feed spawned on the session-startup thread.
    static NEXT_STARTUP_DELAY: std::cell::Cell<Duration> = const {
        std::cell::Cell::new(Duration::ZERO)
    };
}

/// Arm one startup-only feed delay without changing later reconnect spawns.
pub(crate) fn arm_startup_delay(index: usize, total: usize) {
    NEXT_STARTUP_DELAY.with(|delay| delay.set(retry::startup_delay(index, total)));
}

/// A panic leaves the handle alive until the session notices the dead feed.
pub(crate) struct FeedObservation<'a>(pub(crate) Option<&'a feed_record::HistoryHandle>);

impl Drop for FeedObservation<'_> {
    /// A normal respawn transfers the live epoch through the handle instead.
    fn drop(&mut self) {
        if let Some(history) = self.0.filter(|_| std::thread::panicking()) {
            history.retire();
        }
    }
}

/// Start the live backend for one core, keeping a connection at all times and subscribing on
/// command. `reports` is the channel to the SQLite writer; `None` means the database is unavailable
/// and reports are not written.
pub fn spawn(
    server: ServerConfig,
    chart_memory_percent: u16,
    reports: Option<ReportTx>,
    wake: Option<FeedWakeTx>,
    market: Option<SharedMarketStore>,
) -> FeedHandle {
    let startup_delay = NEXT_STARTUP_DELAY.with(std::cell::Cell::take);
    let (data_tx, rx) = std::sync::mpsc::channel();
    let tx = FeedTx::new(data_tx, wake);
    let (cmd_data_tx, cmd_rx) = std::sync::mpsc::channel::<QueuedCmd>();
    let (run_wake_tx, run_wake_rx) = std::sync::mpsc::channel::<()>();
    let rx = FeedRx::new(rx, &tx, run_wake_tx.clone());
    let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
    let latest_market_role = LatestMarketRole::default();
    let cmd_tx = CoreCmdTx::new(cmd_data_tx, run_wake_tx.clone(), latest_market_role.clone());
    let client = SharedMoonClient {
        history: feed_record::attach(server.id, (&server.endpoint_override, server.key.expose())),
        ..SharedMoonClient::default()
    };
    let thread_client = client.clone();
    let log_kept = server.feed.log_delivery && server.feed.log;
    let join = std::thread::Builder::new()
        .name(format!("feed-{}", server.id))
        .spawn(move || {
            let _observation = FeedObservation(thread_client.history.as_deref());
            // Reconnect at the application layer when `live::run` fails, including an initial
            // connection failure. Moonproto can reconnect only after a successful connection.
            // Retry with exponential backoff and jitter; exit normally when `Ok` reports that the
            // coordinator/UI has gone away. A synthetic benchmark core runs `synth::run` without
            // networking or reconnects.
            if server.synthetic {
                let _ = synth::run(&server, &tx, &cmd_rx, market.as_ref());
                return;
            }
            let mut client_settings_sequence = live::ClientSettingsSequence::new();
            let mut shared_config_sequence = live::LiveSharedConfig::new();
            let mut market_role = live::MarketRoleState::default();
            let mut chart_text = live::ChartTextWanted::default();
            retry::run_with_delay(&server, &tx, &stop_rx, startup_delay, || {
                // A new connection ends every confirmation path from the previous one. The run
                // also clears the sequence the moment an established connection stops being ready.
                client_settings_sequence.drop_lost_connection(server.id, &tx);
                shared_config_sequence.prepare_reconnect();
                let result = live::run(
                    &server,
                    chart_memory_percent,
                    &tx,
                    &cmd_rx,
                    &run_wake_tx,
                    &run_wake_rx,
                    reports.as_ref(),
                    thread_client.clone(),
                    &mut client_settings_sequence,
                    &mut shared_config_sequence,
                    &mut market_role,
                    &latest_market_role,
                    &mut chart_text,
                );
                if let (Err(error), Some(history)) = (&result, &thread_client.history) {
                    if error.downcast_ref::<live::RequalifyStrategies>().is_some() {
                        history.rebuilding();
                    } else if retry_can_help(error) {
                        history.failed(unix_ms_now());
                    }
                }
                result
            });
        })
        .expect("spawn feed thread");
    FeedHandle {
        rx,
        cmd_tx,
        client,
        log_kept,
        _stop: stop_tx,
        _join: join,
    }
}

/// Inert channel-backed feed for session-drain regressions; never constructs a live client.
#[cfg(test)]
pub(crate) fn trade_sound_test_feed() -> (FeedTx, FeedHandle) {
    let (tx, handle, _producer_wakes) = order_gate_test_feed();
    (tx, handle)
}

/// The same inert feed, with the wake its feed thread would sleep on.
///
/// Returns:
///     The sender, the handle a session drains, and the receiver that gets one token each time
///     the handle wakes the producer.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn order_gate_test_feed() -> (FeedTx, FeedHandle, Receiver<()>) {
    let (data, rx) = std::sync::mpsc::channel();
    let (commands, _commands_rx) = std::sync::mpsc::channel();
    let (wake, wake_rx) = std::sync::mpsc::channel();
    let (stop, _stop_rx) = std::sync::mpsc::channel();
    let tx = FeedTx::new(data, None);
    let handle = FeedHandle {
        rx: FeedRx::new(rx, &tx, wake.clone()),
        cmd_tx: CoreCmdTx::new(commands, wake, LatestMarketRole::default()),
        client: SharedMoonClient::default(),
        log_kept: true,
        _stop: stop,
        _join: std::thread::spawn(|| {}),
    };
    (tx, handle, wake_rx)
}
