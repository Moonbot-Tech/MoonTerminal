//! `SessionManager` runs one backend thread, or core, for each active configured server whose
//! group is active.
//!
//! Core data is split across two planes:
//! - the account plane (status, orders, detects, and strategies) is specific to each core and
//!   stored in `CoreStore` by `CoreId`;
//! - the market plane (price ticks and order books) is stored in `MarketStore` (see
//!   `crate::market`). In `Dedup` mode, cores on one exchange and account currency share a provider; in `PerCore`
//!   mode, every core is its own provider.
//!
//! The coordinator (see `coordinator.rs`) learns each core's exchange from `Identity`, selects
//! providers according to the active mode, and assigns market roles with the `SetMarket` command.

pub mod balances;
pub mod clock_skew;
pub mod coordinator;
pub mod core_order;
pub mod core_time_offset;
pub mod core_update;
pub mod order_lines;
pub mod panic_override;
pub mod run_dispatch;
pub mod run_state;
pub mod store;

mod commands;
mod identity_respawn;
mod key_dial;
mod lifecycle;
mod moon_streamer;
mod rec_ranges;

/// Re-exported from `feed` (its producer): `CoreData::sys` is this type, so the
/// session facade keeps `session::CoreSysStatus` valid for the "Core status" panel.
pub use crate::feed::{
    ApiKeyExpiry, ConnFault, ConnFaultKind, CoreIdentityFacts, CoreInitStep, CoreStartupState,
    CoreStartupStatus, CoreSysStatus, INIT_STEPS_TOTAL, ReportSyncProgress,
};
pub use commands::ReportEpochMissing;
pub(crate) use lifecycle::tape_listings;
pub use moon_streamer::VIEW_REFRESH_MS as MOON_STREAMER_REFRESH_MS;
pub use run_dispatch::{RunDispatch, RunSwitch, RunTarget};
pub use run_state::{AutoAction, CoreRunState, RunSummary, TradingAction};
pub use store::{BalanceState, CoreId, CoreStore, TgEventRow};

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use moonproto::state::OrderBookKind;

use crate::config::ServerConfig;
use crate::feed::{ConnStatus, ExchangeId, FeedHandle, FeedWakeTx};
use crate::market::{MarketDataMode, MarketDataSource, SharedMarketStore};
use crate::venue::CoreVenue;

pub struct CoreSession {
    pub id: CoreId,
    pub name: String,
    pub group: String,
    /// Signature of the connection-relevant key, transport, feed, and synthetic fields used to
    /// start this feed thread. `reconcile` restarts the core only when this changes; changes to its name,
    /// group, market, or color do not require a restart.
    conn_sig: u64,
    handle: FeedHandle,
}

impl CoreSession {
    /// Whether the user lets this core's log into the process (`FeedHandle::log_kept`).
    pub(crate) fn keeps_log(&self) -> bool {
        self.handle.log_kept
    }
}

/// Return a process-stable hash of the server fields that require a feed-thread restart.
///
/// The name, group, market, color, link, and size fields are excluded because they can be updated
/// in place without reconnecting.
fn conn_sig(server: &ServerConfig) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    server.key.expose().hash(&mut h);
    let f = server.feed;
    [
        f.orders,
        f.detects,
        f.reports,
        f.balance,
        f.strategies,
        f.log,
        f.alerts,
        f.arb,
        // A request MoonProto sends at connect (`InitConfig::subscribe_logs`): a fresh feed
        // applies it, exactly like every other flag here.
        f.log_delivery,
    ]
    .hash(&mut h);
    server.synthetic.hash(&mut h);
    // The transport mode is chosen at ClientConfig time, so switching it needs a fresh feed
    // thread exactly as a new key does -- without this the dropdown would change nothing until
    // the next restart.
    server.transport.hash(&mut h);
    // The endpoint override is dialed at ClientConfig time too: a typed address that did not
    // restart the feed would keep the core on the old one until the next launch. Hashed as PARSED,
    // so an edit that changes only spacing or the case of a host name keeps the connection.
    crate::config::parse_endpoint_override(&server.endpoint_override).hash(&mut h);
    h.finish()
}

/// One non-ready core, with everything a status bar needs to say WHY.
///
/// A named struct rather than the tuple this used to be: the tooltip no longer prints the raw
/// status payload but a verdict derived from the status, the retained fault and the startup
/// snapshot together, and a five-field tuple at the call site is unreadable.
pub struct ConnDown {
    /// Stable core identity, used to rank the list canonically.
    pub id: CoreId,
    /// Configured core display name.
    pub name: String,
    /// Latest connection lifecycle state.
    pub status: ConnStatus,
    /// Why the last attempt ended, when one has.
    pub fault: Option<ConnFault>,
    /// Latest retained startup snapshot, for the still-syncing verdict.
    pub startup: CoreStartupStatus,
}

/// One ready core whose report history is still being downloaded.
pub struct ReportSyncRow {
    /// Stable core identity, used to rank the list canonically.
    pub id: CoreId,
    /// Configured core display name.
    pub name: String,
    pub progress: ReportSyncProgress,
}

/// Connection summary for a status bar: ready and total counts plus non-ready core details for the
/// tooltip.
pub struct ConnSummary {
    pub ready: usize,
    pub total: usize,
    /// Non-ready cores, for canonically ordered status tooltips.
    pub down: Vec<ConnDown>,
    /// Ready cores with a report catch-up running (#665: the only sign that history is still
    /// arriving).
    pub report_sync: Vec<ReportSyncRow>,
}

/// License summary for the cores in one window group.
#[derive(Clone, Debug, Default)]
pub struct LicenseSummary {
    pub total: usize,
    pub known: usize,
    pub paid: usize,
    pub free: usize,
    pub moon_credits: i64,
    pub moon_credits_hold: i64,
    pub moon_credits_auction: i64,
}

/// Owns core feeds, account/market routing, and pending notifications for the UI drain.
pub struct SessionManager {
    /// Last accepted list edits by core and strategy, including intermediate echoes and the
    /// generation that owns each recently inserted token.
    blacklists_sent: std::sync::Mutex<HashMap<(CoreId, Option<u64>), commands::SentBlacklist>>,
    /// Replaced at every connection/identity boundary; queued playback must retain this token.
    trade_sound_epochs: HashMap<CoreId, std::sync::Arc<()>>,
    /// Trade edges awaiting one UI drain; bounded independently from retained order history.
    trade_sounds: Vec<(CoreId, ExchangeId, crate::feed::trade_sound::TradeSound)>,
    /// Last triggered catch-up enumeration per core; reconnects trigger a fresh pass.
    catchup_last: HashMap<CoreId, Instant>,
    /// Distinct unknown coins per core; an old listing keeps only its detached set on reconnect.
    catchup_unknown: HashMap<CoreId, std::sync::Arc<std::sync::Mutex<HashSet<String>>>>,
    /// One background replica enumeration at a time for each core, including reconnects.
    catchup_running: HashMap<CoreId, std::sync::Arc<std::sync::atomic::AtomicBool>>,
    sessions: Vec<CoreSession>,
    /// Config ranks for active and inactive cores, keeping reactivated sessions in place.
    /// Refreshed by every path that can insert a session.
    config_order: Vec<CoreId>,
    feed_wake: Option<FeedWakeTx>,
    /// At most one consumed order batch waiting for nonblocking disposal admission.
    order_retirement: store::order_retirement::DeferredRetirement,
    /// Account plane: per-core status, orders, detects, and strategies. External callers have
    /// read-only access through [`SessionManager::store`]; only the manager mutates it.
    store: CoreStore,
    /// Market plane: a shared buffer outside the GPUI entity. The live feed only wakes consumers;
    /// `MarketDataSource` pulls MoonProto snapshots into the buffer.
    market: SharedMarketStore,
    /// Pull/read-model bridge shared by UI listener and native chart frames.
    market_source: MarketDataSource,
    /// Market-data source mode; its current default is `Dedup`.
    mode: MarketDataMode,
    /// Core-to-venue mapping from `Identity`. A core cannot become a provider without it.
    ///
    /// One map, not an identity map beside a caption map: both halves arrive in the same message
    /// and are cleared together, and a second map keyed by the same id is a stale-caption hazard
    /// with nothing to prevent it. Consumers borrow this through
    /// [`SessionManager::core_venues`] rather than rebuilding it per render.
    core_venue: HashMap<CoreId, CoreVenue>,
    /// Core-to-account-base mapping from `CoreBase`, such as "USDT" or "BTC". The UI uses it for
    /// group-USD-to-base order-size conversion. It remains empty until the core is identified.
    core_base: HashMap<CoreId, String>,
    /// Core-to-book mapping from `CoreMarket` (#855): a Hyperliquid core's deployer or spot book.
    /// Absent for every other venue and until the core's handshake names one; cleared with the
    /// venue, so a respawned client starts from its own handshake.
    core_market: HashMap<CoreId, crate::venue::market::CoreMarket>,
    /// Core-to-offered-spot-currencies mapping from `SpotCurrencies` (MoonBot 7.73 N11): what the
    /// header's market badge lists. Absent for an older core; cleared with the venue, so a
    /// respawned client starts from its own handshake.
    core_spot_currencies: HashMap<CoreId, Vec<String>>,
    /// Cores that reported a market change (`IdentityStaleCause::MarketChanged`) since the UI last
    /// drained them; see [`SessionManager::take_market_switches`].
    market_switches: Vec<CoreId>,
    /// Core-to-market-provider mapping: one provider per exchange and account currency, the core
    /// itself for each Ready Compact core with a listed catalog in a split group
    /// (`coordinator::compact_split`), or the core itself in per-core mode.
    core_provider: HashMap<CoreId, CoreId>,
    /// Selected provider per exchange and account currency for shared-mode retention and failover.
    providers: HashMap<coordinator::election::ProviderKey, CoreId>,
    /// When each provider lapsed from Ready, so failover waits out its grace; see
    /// `coordinator::election::FAILOVER_GRACE`.
    ready_lapses: coordinator::election::ReadyLapses,
    /// Providers that stay Ready yet deliver no trades, which the election ranks after the other
    /// Ready cores of their group and kind; see `coordinator::silence`.
    silent_providers: coordinator::silence::SilentProviders,
    /// Provider-to-served-markets mapping: the union of open charts and lingering markets.
    wanted: HashMap<CoreId, HashSet<String>>,
    /// Deadline for releasing each `(provider, market)` after its last chart closes.
    pending_drop: HashMap<(CoreId, String), Instant>,
    /// Provider-to-order-book markets, including a linger after the last chart drops the book.
    wanted_orderbook: HashMap<CoreId, HashSet<String>>,
    /// Deadline for dropping each `(provider, market)` order-book subscription.
    pending_ob_drop: HashMap<(CoreId, String), Instant>,
    /// Last `(provider, markets, orderbook_markets, retain)` role sent to each core, used to
    /// suppress duplicate commands. `orderbook_markets` is the subset of `markets` that needs an
    /// order book; `retain` the markets a split Compact provider keeps history for.
    last_cmd: HashMap<CoreId, (bool, Vec<String>, Vec<String>, Option<Vec<String>>)>,
    /// The market split of every group served only by Compact cores; see `compact_split`.
    compact_split: coordinator::compact_split::CompactSplit,
    /// Per-IP core-update queue and its retained history; see `core_update`.
    core_updates: core_update::CoreUpdateQueue,
    /// Cores whose published exchange identity went stale, awaiting a debounced respawn; see
    /// `identity_respawn`.
    identity_respawns: identity_respawn::IdentityRespawnGate,
    /// Cores that dial their confirmed key although a replacement is stored; see [`key_dial`].
    dial_confirmed: HashSet<CoreId>,
}

/// Coalesced feed changes, separated by the consumers that need to wake.
#[derive(Clone, Debug, Default)]
pub struct DrainStats {
    /// At least one feed message was applied to session state.
    pub any: bool,
    /// Retained market data changed. Visible charts pull this from `gpu_canvas.frame()`;
    /// this flag must not trigger account/order overlay sync.
    pub market_data: bool,
    /// A market catalog or client lifetime changed, independently of prices and open charts.
    pub market_catalog: bool,
    /// Account/order overlays changed. These still live in `CoreStore` and need a narrow
    /// sync into visible chart userdata.
    pub order_lines_data: bool,
    /// Slow GPUI chrome/account state changed and the Backend entity should be notified.
    pub ui_state: bool,
    /// Ordered updates for the drawing store. An upsert and a removal can share one drain.
    pub chart_alerts: Vec<(CoreId, crate::feed::ChartAlertUpdate)>,
    /// Deliver every window outcome directly. A single queue failure can end
    /// more than a thousand requests before the UI wakes.
    pub report_traces: Vec<(CoreId, i64, crate::feed::ReportTracesOutcome)>,
    /// A core named its exchange (`FeedMsg::Identity`). A headless host re-maps its providers
    /// on this edge ([`SessionManager::map_cores_to_themselves`]).
    pub identity: bool,
    /// Sound scans should walk every core on this drain.
    ///
    /// Set for status, detects, orders, order lines, problems, core config, and trade-sound
    /// messages. Status counts because a scan seeds its cursor the first time it sees a core,
    /// and that seed has to land before the first live detect or the detect stays silent.
    pub sound_inputs: bool,
}

/// Which order book a core's provider pulls, from the venue its platform code names.
///
/// An ordinal this build does not know pulls the futures book, which is also moonproto's own
/// default: it is the book every derivative venue uses, and the terminal connects to far more
/// derivative cores than spot ones.
///
/// This DID change one answer when it moved onto the directory: the previous table listed spot as
/// `3|5|7|8|10|12` and let OKX spot (14) fall through to futures, which was a gap rather than a
/// decision — 14 is a spot venue. An OKX spot core therefore now asks for the spot book first.
/// `market::source::refresh` retries the opposite kind when the expected one misses, so a
/// misclassified core degrades to one extra lookup rather than to an empty panel.
///
/// Args:
///     ex: Core exchange identity from `Identity`.
///
/// Returns:
///     Spot book for a spot venue, futures book otherwise.
fn orderbook_kind_for_exchange(ex: ExchangeId) -> OrderBookKind {
    match crate::venue::venue(ex.code) {
        Some(venue) if venue.is_spot() => OrderBookKind::Spot,
        _ => OrderBookKind::Futures,
    }
}

#[cfg(test)]
mod tests;
