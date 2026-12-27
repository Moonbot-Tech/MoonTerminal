//! Per-core account data: status, orders, detects, and strategies. Each core has its own state.
//! Market data such as price ticks and order books is shared per exchange and account currency,
//! and lives separately in
//! `crate::market::MarketStore`, deduplicated through a provider core; it never enters this store.
//!
//! Revision counters replace dirty flags: each panel decides when to reload its data, which matters
//! when one core is displayed in multiple panels.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use crate::applog::LogLine;
use crate::feed::StrategyEditCursor;
use crate::feed::{
    AssetsSnapshot, ChartAlertUpdate, ChartTextRows, ClientSettings, ConnStatus, CoreFeatures,
    CoreTelegramState, CoreTgEvent, DetectRow, EngineActionKind, EngineActionResult,
    EntryPriceNotice, FeedMsg, LicenseState, MoonStreamerReport, NewsSnapshot, OrderRow,
    RuntimeState, STRATEGY_EDIT_NOTE_CAP, STRATEGY_EDIT_NOTE_KEEP_MS, StrategyEditNote,
    StrategyEditOutcome, StrategyEditPhase, StrategyEditRow, StrategyRow, StrategySchemaModel,
    TempBlacklistRow, TransferAssetsSnapshot,
};
use crate::session::clock_skew::CoreClockSkew;
use crate::session::order_lines::OrderLineStore;
use crate::util::{now_unix_ms, now_unix_ms_i64};
use moon_core_settings::{
    CoreConfig, CoreConfigEditEvent, CoreConfigEditPhase, CoreConfigEditResult, CoreConfigEditRow,
    CoreConfigState, ProfitState,
};

/// Core collection and cross-core activity summaries.
mod core_store;
/// A Hyperliquid deployer switch this terminal sent, until the core answers.
mod dex_switch;
/// Snapshot trust accessors for retained core state.
mod freshness;
/// Per-core strategy and quote indexes derived from each order batch.
mod order_index;
/// Bounded disposal of consumed order batches outside the UI drain.
pub(super) mod order_retirement;
/// A process restart this terminal asked for, until the core is back.
mod restart;
/// Retained row models and per-core capacity limits.
mod rows;

pub use core_store::*;
pub use dex_switch::DexSwitchWait;
pub use order_index::*;
pub use restart::CoreRestart;
pub use rows::*;
use rows::{
    MAX_DETECTS, MAX_ENGINE_ACTIONS, MAX_LOG, MAX_REPORT_TRACES, MAX_SERVER_LOG_RAW, MAX_TG_EVENTS,
    MAX_TG_OPENED,
};

static NEXT_INCARNATION: AtomicU64 = AtomicU64::new(1);

/// The public exchange API key a core reported, or why there is none to show.
#[derive(Clone, Copy, Debug)]
pub enum ExchangeKey<'a> {
    /// The core is not connected, or has not identified itself on this connection yet.
    Unread,
    /// The core's build does not report its key (MoonBot before 7.73 N9).
    NotReported,
    /// The core has no exchange key.
    NotSet,
    /// The key in use, whole. Public, yet masked in `Debug` like the secret ones.
    Set(&'a crate::config::Secret),
}

/// Retained account-plane and operational state for one configured core.
pub struct CoreData {
    /// Process-local identity of this retained core row, distinct after remove/recreate.
    pub(crate) incarnation: u64,
    /// Identity of the process that operation receipts on this row describe.
    operation_incarnation: u64,
    pub status: ConnStatus,
    /// Latest combined core order rows across all markets.
    ///
    /// A live batch starts from the open-order snapshot and can briefly include captured terminal
    /// event rows that disappeared before the application drained the feed queue.
    pub orders: Vec<OrderRow>,
    /// Strategy membership and quote/market pairs derived from `orders` on every table revision.
    pub order_index: OrderIndex,
    /// Retained chart order-line store, including history and up to 5000 closed orders per core.
    pub order_lines: OrderLineStore,
    /// Per-core clock-skew estimate, applied to every order-row batch before it reaches
    /// `order_lines` and the table. See `session::clock_skew` for the design.
    pub clock_skew: CoreClockSkew,
    /// Recent core detects, trimmed as a ring buffer to `MAX_DETECTS`.
    /// The ring and [`Self::latest_detect`] share each row through `Arc`.
    pub detects: VecDeque<Arc<DetectRow>>,
    /// Newest detect per MARKET, for the chart caption that prints "what last fired here".
    ///
    /// An index rather than a search: the caption is resolved per pane on an order revision, and
    /// finding the newest detect for one market means walking the ring — two thousand string
    /// compares — for the common case of a market that never had one. One entry per market with
    /// a detect still retained in the ring, never larger than the ring itself. The `Arc` is the
    /// same allocation as that row in [`Self::detects`].
    pub latest_detect: HashMap<String, Arc<DetectRow>>,
    /// Last number handed to this core's detects, held for it by [`super::CoreStore`].
    ///
    /// Numbered here, not by the feed, because the UI cursors (detect cards, sound, AddToChart
    /// tabs) outlive both: a new `live::run` — a respawn, or the retry after a failed connection —
    /// and a removed-then-restored core that rebuilds this struct under the same id. Either one
    /// restarting the count would leave every new detect at or below a cursor, silently skipped.
    /// Per core rather than per fleet, so the numbers stay contiguous: the sound diagnostic counts
    /// new detects as the distance between two of them.
    detect_seq: Arc<AtomicU64>,
    /// What this core's strategies asked to report to Telegram, oldest first, trimmed to
    /// [`MAX_TG_EVENTS`]; see [`CoreData::push_tg_event`].
    pub tg_events: VecDeque<TgEventRow>,
    /// `seq` of the newest row ever pushed into [`Self::tg_events`].
    pub tg_events_seq: u64,
    /// Report rows whose entry was already filed as a Telegram event, newest last, trimmed to
    /// [`MAX_TG_OPENED`]; see [`CoreData::tg_opened_once`].
    pub tg_opened: VecDeque<i64>,
    /// Latest core strategy snapshot for the Strategies window.
    pub strategies: Vec<StrategyRow>,
    /// Retained rows stay visible during a client replacement, even if the new feed
    /// has strategy delivery disabled. A tuner write needs this client's own publications.
    pub strategy_rows_current: bool,
    pub strategy_schema_current: bool,
    /// Open (pending or timed-out) strategy edits, FULL REPLACE on every `FeedMsg::StrategyEdits`.
    pub strategy_edits: Vec<StrategyEditRow>,
    /// Advances on every `FeedMsg::StrategyEdits`, gating a surface that renders open edits.
    ///
    /// Separate from `strategy_edit_note_rev`: a surface rendering only open state must not
    /// repaint on every resolution note, and a surface draining only notes must not repaint on
    /// every pending re-publish.
    pub strategy_edit_rev: u64,
    /// Retained ring of resolved strategy edits this core reported, trimmed to
    /// [`STRATEGY_EDIT_NOTE_CAP`] in the steady state. A note pushed by the current apply is
    /// never evicted by that same apply -- the trim floor is `max(STRATEGY_EDIT_NOTE_CAP,
    /// notes pushed this apply)`, so a single bulk sync larger than the cap cannot self-evict
    /// its own earliest notes before any consumer has a chance to read them.
    ///
    /// A ring rather than a pure event: this codebase's binding invariant is that panels never
    /// subscribe, they poll revision counters, and a pure event is lost for any surface not
    /// rendering at that instant — exactly the case for Adjusted/Superseded/TimedOut, the three
    /// facts that must not be lost. Consumers keep a cursor and read
    /// [`CoreData::strategy_edit_notes_since`].
    strategy_edit_notes: VecDeque<StrategyEditNote>,
    /// Generator for [`StrategyEditNote::seq`], monotonic per `CoreData` and never reset. A
    /// consumer must not carry one scalar cursor across cores: `seq` is meaningful only within the
    /// core that produced it, and a cursor from another core would suppress this core's
    /// lower-sequence notes.
    strategy_edit_note_seq: u64,
    /// Advances only when at least one resolved note was pushed, gating a surface that drains
    /// [`CoreData::strategy_edit_notes_since`].
    pub strategy_edit_note_rev: u64,
    /// Core strategy schema with sections and per-kind fields, or `None` until it arrives.
    pub schema: Option<StrategySchemaModel>,
    /// Latest core assets and positions snapshot for the Assets window.
    pub assets: AssetsSnapshot,
    /// Whether a non-`Ready` status occurred after the latest assets message. The snapshot and
    /// `assets_rev` remain retained across reconnect, so returning to `Ready` cannot establish
    /// freshness by itself.
    ///
    /// KNOWN LIMIT: the marker is cleared by the next `FeedMsg::Assets`, and the live feed emits
    /// those on ANY domain event by REBUILDING the retained snapshot — so arrival proves the core
    /// is talking, not that the balances behind it are current. After a reconnect the figures can
    /// therefore read as `Live` while still being pre-outage. The feed requests a balance refresh
    /// on reconnect, but a failed request or missing response leaves the window unbounded. Closing
    /// it properly needs a connection generation / balance revision carried on the payload, so
    /// this flag can be cleared only by data proven to be current.
    pub assets_stale: bool,
    /// Core transfer assets by wallet for the transfer tree. Empty until requested.
    pub transfer_assets: TransferAssetsSnapshot,
    /// Core license, Free/PRO, and MoonCredits state, or `None` until the core responds.
    pub license: Option<LicenseState>,
    /// Core client-settings snapshot, including TP, SL, sell, and iceberg settings, or `None` until
    /// it arrives.
    pub client_settings: Option<ClientSettings>,
    /// Whether a non-`Ready` status occurred after the latest `client_settings` message, under the
    /// same asymmetric clear-on-arrival rule as [`Self::assets_stale`]: reaching `Ready` alone does
    /// not clear it, only the next `FeedMsg::ClientSettings` does.
    pub client_settings_stale: bool,
    /// The core's temporary-blacklist rows, as of the last snapshot that changed them. Empty both
    /// before the first snapshot arrives and when the core holds no temporary ban.
    ///
    /// Each row's remaining time is the value the core reported THEN: the feed does not republish
    /// a remainder merely for counting down, so a live countdown subtracts the time elapsed since
    /// [`Self::temp_blacklist_at_ms`].
    pub temp_blacklist: Vec<TempBlacklistRow>,
    /// Wall clock at which [`Self::temp_blacklist`] was received, Unix ms, or `None` while no
    /// snapshot has arrived.
    pub temp_blacklist_at_ms: Option<i64>,
    /// Bumped whenever either of the two above changes, so a view showing the bans can early-return
    /// on everything else. The rows carry no timestamp of their own and the feed publishes them
    /// only when something actually changed (`feed::live::temp_blacklist`), so this counter is the
    /// only signal that a ban was placed, lifted or re-anchored.
    pub temp_blacklist_rev: u64,
    /// Projection of the core's full safe-share configuration, or `None` until the background
    /// request answers. The gear popup's tabs read it; see `feed::live::shared_config`.
    pub core_config: Option<CoreConfig>,
    /// Whether a non-`Ready` status occurred after the latest `FeedMsg::CoreConfig`, under the same
    /// asymmetric clear-on-arrival rule as [`Self::assets_stale`]: reaching `Ready` alone does not
    /// clear it, only the next `FeedMsg::CoreConfig` does (full snapshot or compact-overlay
    /// republication alike — either proves the projection was freshly rebuilt).
    pub core_config_stale: bool,
    /// Most recently submitted core-config edit's retained state, for the toolbar and popup's
    /// per-cell notices, or `None` while none is in flight. See `core_config_edit_rev`'s doc and
    /// the retained-row rule on [`FeedMsg::CoreConfigEdit`]'s handling below.
    pub core_config_edit: Option<CoreConfigEditRow>,
    /// Core report profit counters, or `None` until the core publishes them.
    pub profit_state: Option<ProfitState>,
    /// Core runtime and passive-mode state, or `None` until it arrives.
    pub runtime_state: Option<RuntimeState>,
    /// Optional commands the connected build acts on; all `false` until its runtime report proves
    /// the build (see [`CoreFeatures`]).
    ///
    /// Cleared on any departure from Ready (beside [`Self::server_version`]) and on explicit
    /// run-state resets, because an older process must not inherit a newer one's controls.
    /// The feed re-sends it with every runtime report,
    /// including the one replayed after a reconnect.
    ///
    /// It has NO revision counter, for the reason `server_version` gives: its readers (the order
    /// menu) read it when they open, and a counter nothing reads is dead weight.
    pub features: CoreFeatures,
    /// What the core reports about Moon Streamer, by what its build can report. Cleared with
    /// [`Self::features`] on any departure from Ready and on explicit run-state resets: the diagnostic
    /// sample describes a link that may have changed while nobody was connected, and a different
    /// process may answer next. The feed re-sends it with every runtime report.
    pub moon_streamer: MoonStreamerReport,
    /// The subscriber report the core sent on the last request, or `None` when none was fetched
    /// on this connection. Cleared with [`Self::moon_streamer`]: moonproto asks for a new request
    /// after a reconnect, since a refresh does not bring the report.
    pub moon_streamer_subscribers: Option<std::sync::Arc<str>>,
    /// Moves whenever [`Self::moon_streamer`] or [`Self::moon_streamer_subscribers`] changes —
    /// what the Moon Streamer block gates its repaint on. An identical refresh does not move it.
    pub moon_streamer_rev: u64,
    /// Unix ms of the last Moon Streamer refresh this terminal sent the core, `0` for none; see
    /// `SessionManager::refresh_moon_streamer`. Bookkeeping of the request, not core state.
    pub moon_streamer_polled_ms: i64,
    /// Whether the core's global strategy engine is running, or `None` until it reports.
    ///
    /// `None` is a THIRD state, not a false: a core that has connected but has not yet sent
    /// `TStratRuntimeState` knows nothing about its own trading, and rendering that as "stopped"
    /// would offer a Start button for a core that may already be trading. Read it through
    /// [`super::SessionManager::core_run_state`] rather than field by field.
    pub strategies_running: Option<bool>,
    /// Sorted ids of the strategies the core is actually running, or `None` until it reports them.
    ///
    /// MoonBot 7.73 N12 tracks running strategies apart from the checkbox: a checked strategy
    /// may be stopped, and only a stopped one can be deleted. `None` is an older core or one that
    /// has not reported yet, never "nothing runs". Each row's [`crate::feed::StrategyRow::active`]
    /// is derived from it (`refresh_strategy_activity`), and that is what readers use.
    pub active_strategy_ids: Option<Arc<[u64]>>,
    /// Account hedge mode for dual-side positions, or `None` until the core responds.
    pub hedge_mode: Option<bool>,
    /// Exchange API-key expiration, or `None` while this core has never answered. A LATER failure
    /// does not clear it: the last successful answer is retained until the connection is replaced,
    /// so a core whose checks start failing keeps showing what it last reported.
    pub api_expiry: Option<crate::feed::ApiKeyExpiry>,
    /// Remaining exchange API request quota, or `None` while this core has published none. Only
    /// HyperLiquid cores publish it, and the counter belongs to the ADDRESS: two cores trading the
    /// same account report the same number.
    pub api_quota: Option<u64>,
    /// MoonBot build this core most recently reported, or `None`.
    ///
    /// The `FeedMsg::Status` arm drops it on any non-Ready status, so a replacement feed pointing
    /// at a different MoonBot cannot retain the previous host's build. That hook rather than
    /// `begin_connection_attempt`, which only the explicit respawn path calls: `live::run` is
    /// retried IN PLACE after a failure, and each attempt announces itself with
    /// `Status(Connecting)`, so the status arm is the one thing every attempt passes through.
    /// `begin_connection_attempt` sends that same status itself, so the respawn path is covered by
    /// the same line.
    ///
    /// `None` covers BOTH "not up, so nothing has been published" and "too old to report a build".
    /// Those are indistinguishable at the wire — see [`crate::feed::CoreIdentityFacts`] — so a
    /// consumer may render the absence but may never attribute a cause to it.
    ///
    /// It has NO revision counter, for the reason [`Self::fault`] states: the Core Status panel
    /// rebuilds on the backend observer rather than polling one, and a counter nothing reads is
    /// dead weight.
    pub server_version: Option<u32>,
    /// Build letter paired with [`Self::server_version`] from the same handshake, or `None`.
    ///
    /// The `FeedMsg::Status` arm drops it on any non-Ready status, on the same line as
    /// [`Self::server_version`], so a replacement feed cannot retain the previous host's letter.
    /// `begin_connection_attempt` sends that same status itself, so the respawn path is covered
    /// by the same line.
    ///
    /// `None` means the core did not send a letter (an older core, not a release). `Some("")`
    /// is a release. `Some("R3")` is a named build. Empty is never stored as `None`.
    ///
    /// It has NO revision counter, for the reason [`Self::fault`] states: the Core Status panel
    /// rebuilds on the backend observer rather than polling one, and a counter nothing reads is
    /// dead weight.
    pub server_version_suffix: Option<String>,
    /// The public exchange API key the core trades with, from the same handshake as
    /// [`Self::server_version`] and dropped on the same line: a key kept past the connection that
    /// reported it could be another exchange's or another core's. Read it through
    /// [`Self::exchange_key`], which says what its absence means.
    ///
    /// The outer `None` is "not read on this connection", the inner one "this build reports none".
    pub(crate) api_key: Option<Option<crate::config::Secret>>,
    /// Monotonic count of `Ready -> not-Ready` departures this core has made, wrapping on
    /// overflow.
    ///
    /// Advances on the EDGE only, in the `FeedMsg::Status` arm below, never once per message: a
    /// reconnect backoff emits many `Connecting` messages, and an episode is one departure, not
    /// one message. `server_version` alone cannot distinguish "came back on the same build" from
    /// "never left" — both read `Some(v)` before and after — so a caller that must prove a core
    /// actually left and returned (a pending update, for instance) compares this counter across
    /// the wait instead. Deliberately NOT reset by [`Self::begin_connection_attempt`]: a monotonic
    /// episode counter that resets on a retry is not one.
    pub conn_epoch: u64,
    /// Monotonic edge of a working connection dropping, retained across retries.
    lost_at: Option<Instant>,
    /// Grace deadline and, for an SDK switch, the request a refusal must match.
    reconnect_grace: Option<(Instant, Option<EngineActionKind>)>,
    /// Sustained link loss, refreshed by the status sampler even without feed events.
    pub link_lost: bool,
    /// Monotonic count of `FeedMsg::CoreUpdateRejected` this core has reported, wrapping on
    /// overflow.
    ///
    /// NEVER reset by the `Status` arm below, or by any other connection-epoch reset — unlike
    /// [`Self::server_version`]. `session::core_update`'s `Sent` arm attributes a rejection to one
    /// attempt by snapshotting this counter at send time and comparing `>` against that snapshot;
    /// clearing it on a reconnect blip would lose a rejection observed just before the blip and
    /// silently regress that attempt back to the 180s `NeverDropped` stall it exists to avoid.
    pub update_rejects: u64,
    /// Which refusal the latest `FeedMsg::CoreUpdateRejected` was, read together with
    /// [`Self::update_rejects`] to word the failure. `None` until the first one.
    pub last_update_refusal: Option<crate::feed::CoreUpdateRefusal>,
    /// The core keeps sending its log although this connection asked it not to
    /// (`FeedMsg::LogDeliveryIgnored`): an older core. Connections says so beside the flag rather
    /// than letting it read as though the stream had stopped.
    pub log_delivery_ignored: bool,
    /// Unshown Engine action results for toasts. The active window's shell drains them through
    /// [`CoreData::take_engine_actions`].
    engine_actions: VecDeque<EngineActionResult>,
    /// The process restart this terminal asked for and has not seen through yet. Core Status
    /// shows the row as restarting while it is set. A refusal or the core's return clears it,
    /// each with a toast; nothing else does, because the core can take minutes to shut down.
    pub restart: Option<CoreRestart>,
    /// Coins a Compact core still holds markets for although no checked whitelist names them
    /// any more — the pending, unshown offer to restart it. Drained by
    /// [`CoreData::take_restart_offer`].
    restart_offer: Option<Vec<String>>,
    /// The deployers this Hyperliquid futures core can be switched to, from its AuthCheck answer
    /// (`FeedMsg::KnownDexes`); empty on every other venue and before the answer. Replaced by
    /// each feed's first publication, so a respawned client restates it.
    pub deployers: Vec<crate::venue::market::Deployer>,
    /// The deployer switch this terminal sent and has not seen answered yet ([`DexSwitchWait`]).
    pub dex_switch: Option<DexSwitchWait>,
    /// Authoritative core chart alerts keyed by `(market, obj_uid)`, with opaque
    /// `TChartObject.Save()` blobs. The server owns the set; after reconnect, the feed requests a
    /// snapshot delivered through the same `Upserted` updates that overwrite entries by key. The
    /// blob is retained for re-upserts when toggling alerts and for format round-tripping.
    pub chart_alerts: HashMap<(String, u64), Vec<u8>>,
    /// Core-built strategy-filter overlay rows, keyed by market name.
    ///
    /// Replaced per market when `FeedMsg::ChartText` arrives. Kept across a brief disconnect so a
    /// chart that still shows the coin does not flash empty while the core rebuilds the strings.
    pub chart_text: HashMap<String, Vec<String>>,
    /// The latest manual-entry price correction per market (MoonBot 7.73 N2), for the chart to
    /// show the requested price and the allowed range for a moment.
    ///
    /// Keyed by market because the notice is a market-level hint with no order id. Entries older
    /// than [`crate::feed::ENTRY_NOTICE_RETAIN`] are dropped on the next arrival; how long one is
    /// actually DRAWN is the chart's decision, read from `received_at`.
    pub entry_price_notices: HashMap<String, EntryPriceNotice>,
    /// Archived order traces the core answered for closed report rows, by `ReportUID`.
    ///
    /// Filled by [`FeedMsg::ReportTraces`], observed through `report_traces_rev`, and evicted
    /// oldest-first past `MAX_REPORT_TRACES` — see `report_traces_order`. The UI's one trace
    /// resolver reads the rows it asked for here after `CoreCmd::RequestReportTraces`; a re-ask
    /// replaces the entry, which is how a user-driven retry after a failure works. Each entry
    /// carries the revision it landed under, so a reader that asked AFTER an older answer was filed
    /// can tell that stale entry from the one it is waiting for. The durable copy is the local
    /// archive (`db::order_traces`): the feed queues every `Ready` answer to its writer before
    /// sending the message here, and never files a `Failed` one.
    pub report_traces: HashMap<i64, ReportTracesEntry>,
    /// Insertion order of `report_traces`, for the eviction above.
    report_traces_order: VecDeque<i64>,
    /// Recent core server-log lines, trimmed as a ring buffer to `MAX_LOG`.
    pub log: VecDeque<LogLine>,
    /// Raw server-log lines capped at 512.
    ///
    /// Diagnostic consumers use [`Self::raw_server_log_since`]. The formatted
    /// [`Self::log`] stays the UI ring at [`MAX_LOG`].
    pub server_log_raw: VecDeque<crate::feed::CoreLogLine>,
    /// Latest typed core resource telemetry from protocol-v4 `Event::KernelHealth`.
    /// The Core Status panel observes it through `sys_rev`.
    pub sys: crate::feed::CoreSysStatus,
    /// The core's OWN confirmed diagnostics, observed through `problems_rev`.
    ///
    /// Distinct from this terminal's warning episodes in every way that matters — who measured,
    /// against which threshold, and whether an interval is even known. See
    /// [`crate::feed::CoreProblems`], and note that its default is "nothing known", never "clean".
    ///
    /// CLEARED by a replacement connection, under the same rule as `api_expiry` and `api_quota`:
    /// a finding belongs to the MoonBot behind the endpoint, and a replacement feed may point at a
    /// different one — or at the same host downgraded below the extension. Keeping the previous
    /// host's findings would attribute them to a core that never reported them, and keeping
    /// `supported` would report a capable core forever. The core re-sends its list unprompted on
    /// connection, so the cost of clearing is the seconds until it arrives, stated honestly as
    /// "not known" rather than as a clean bill.
    pub problems: crate::feed::CoreProblems,
    /// Latest Telegram reader snapshot from the core, observed through `telegram_rev`.
    ///
    /// `None` is a real answer — the library holds no snapshot — not an absence of the field.
    /// CLEARED by a replacement connection: the account belongs to the MoonBot behind the
    /// endpoint, and a replacement feed may point at a different one.
    pub telegram: Option<Arc<CoreTelegramState>>,
    /// Latest observer snapshot ("Защита от зависаний"), observed through `watchdog_rev`.
    ///
    /// `None` is a real answer — a core older than the service API, or one not asked yet. Cleared
    /// by a replacement connection for the reason [`Self::telegram`] is, and because its row ids
    /// belong to the session that issued them.
    pub watchdog: Option<Arc<crate::feed::CoreWatchdogState>>,
    /// False until a snapshot arrives, and again from the moment contact is lost: a stale
    /// snapshot is drawn muted, and nothing in it may be edited.
    pub watchdog_fresh: bool,
    /// Bumped on every observer receipt, staleness change and service-request change — the one
    /// counter the observer block repaints on.
    pub watchdog_rev: u64,
    /// Bumped whenever the snapshot stops describing the current session (stale or cleared): an
    /// edit built on an earlier epoch carries row ids the core no longer knows and is dropped.
    pub watchdog_epoch: u64,
    /// The newest tracked service-settings request per block and how the previous one ended,
    /// observed through `watchdog_rev` for the observers and `telegram_service_rev` for the
    /// outgoing bot.
    pub service: crate::feed::ServiceTracks,
    /// The VPS's Ubuntu update status as this core last reported it, observed through
    /// `linux_update_rev`. `None` is a real answer: a Windows core, or one older than the feature.
    ///
    /// Kept across a lost link on purpose: a rebooting VPS drops its cores, and the phase it
    /// rebooted in is exactly what a reader needs to see meanwhile. Cleared by a replacement
    /// connection, which may point at a different machine.
    pub linux_update: Option<Arc<crate::feed::LinuxUpdateState>>,
    /// True only while the state above came from the current session. moonproto asks again on
    /// reconnect, and a Start or Cancel is offered only against a fresh state.
    pub linux_update_fresh: bool,
    /// Bumped on every state receipt, freshness change, send and answer.
    pub linux_update_rev: u64,
    /// The Start or Cancel this terminal sent and is still waiting on, by request id.
    pub linux_update_pending: Option<u64>,
    /// Why the last request this terminal sent did not go through: the core's refusal or a local
    /// send failure. Cleared by the next send, by an accepting answer, and by a newer state
    /// revision — that state is what the refusal was about, and it has moved on.
    pub linux_update_error: Option<String>,
    /// The id of the last Start or Cancel this terminal sent, kept after a lost link stops the
    /// wait: an answer delivered just behind the link drop still reports its refusal.
    pub linux_update_last_request: Option<u64>,
    /// How many addressed core updates (MoonBot 7.73 N6+) this terminal has handed to the feed
    /// and heard back about, sent or not. The update queue snapshots it at the send and trusts
    /// `core_update_request` only once it has moved past that snapshot, so an earlier attempt's
    /// UID is never read as the current one.
    pub core_update_sends: u64,
    /// UID of the last addressed update this terminal sent; `None` when that send failed. Kept
    /// across a lost link: the same process keeps reporting the request's stage after reconnect.
    pub core_update_request: Option<u64>,
    /// The core's retained stage of its latest addressed update, possibly another terminal's.
    /// Cleared by a replacement connection, which re-reports it.
    pub core_update_progress: Option<crate::feed::CoreUpdateProgress>,
    /// The latest test build the core reports for its platform (MoonBot 7.73 N8+), read by the
    /// named-update prompts when they open. `None` before it arrives and on older cores.
    ///
    /// Kept across a lost link like [`Self::linux_update`]: the same process keeps its result.
    /// Cleared by a replacement connection, which may point at another core.
    pub core_test_build: Option<crate::feed::CoreTestBuild>,
    /// Running build used to evaluate `core_test_build` after an ordinary disconnect.
    ///
    /// `server_version` is deliberately cleared while not Ready, but the retained publisher result
    /// still needs its last comparison basis to draw a disabled offline offer. This pair survives
    /// that disconnect and is cleared only with the retained discovery on a replacement connection.
    pub test_offer_version: Option<u32>,
    /// Letter paired with [`Self::test_offer_version`], with the same replacement lifecycle.
    pub test_offer_version_suffix: Option<String>,
    /// The core's answer to `core_update_request`: its UID and the error text, empty when the
    /// package is ready.
    pub core_update_reply: Option<(u64, String)>,
    /// The order lines this core's chart still keeps, per market a chart asked about (MoonBot
    /// 7.73 N5+). Each answer replaces its market's entry; observed through
    /// `order_line_snapshots_rev`. Only markets a chart asked about are ever here, at most one
    /// answer each, and a replacement connection clears them all: bounded by the markets opened
    /// on one connection, each about a hundred legs.
    pub order_line_snapshots: HashMap<String, Arc<crate::feed::CoreOrderLines>>,
    /// Bumped on every answer and on every clear.
    pub order_line_snapshots_rev: u64,
    /// The core's folder tree, empty folders included, observed through `folders_rev`.
    ///
    /// Its `supported` flag is what tells a caller whether an empty folder can be sent to this core
    /// at all; see [`crate::feed::CoreFolders`].
    pub folders: crate::feed::CoreFolders,
    /// Latest startup progress and channel measurements polled from the moonproto client.
    /// The Core Status panel observes it through `startup_rev`. It FREEZES once the core settles,
    /// so after a successful startup `elapsed_ms` is how long that core took to come up, not a
    /// running clock.
    pub startup: crate::feed::CoreStartupStatus,
    /// The running report catch-up, `None` when none is running.
    ///
    /// Not cleared by [`Self::begin_connection_attempt`]: the library resumes an interrupted
    /// catch-up after a reconnect, and a replacement feed starts its own, which overwrites this.
    /// Readers show it only for a ready core. No revision counter — see [`FeedMsg::ReportSync`].
    pub report_sync: Option<crate::feed::ReportSyncProgress>,
    /// Only a completed catch-up on this connection permits unattended report transfer.
    pub report_caught_up: bool,
    /// Why the LAST connection attempt ended, typed, or `None` while nothing has gone wrong.
    ///
    /// It deliberately has NO revision counter of its own. Every consumer is already invalidated
    /// without one — the Core Status panel rebuilds on the backend observer rather than polling a
    /// counter, the status bar renders through the same observer, the Connections tab polls a
    /// signature hash that includes this value, and the workspace rail rebuilds with its roster —
    /// and a fault never changes without the accompanying `status` changing too, so anything gated
    /// on the connection already moves. A counter nothing reads is dead weight; add one only
    /// together with the first consumer that genuinely polls.
    ///
    /// It also SURVIVES [`Self::begin_connection_attempt`] on purpose — see the note there.
    pub fault: Option<crate::feed::ConnFault>,
    /// Endpoint decoded by the live feed from the exported key.
    ///
    /// It is stored beside health telemetry because the Core Status panel groups processes by the
    /// host address without ever reading the plaintext key.
    pub endpoint: Option<crate::feed::CoreEndpoint>,
    /// Latest reduced news snapshot (logical items + tags catalog) for this core. The News panel
    /// observes it through `news_rev` and merges across the scoped cores by `meta.id`.
    pub news: NewsSnapshot,
    /// Terminal receive time (Unix ms) per news `meta.id`, stamped on first sight, so the News
    /// panel's latency chain has a "received by terminal" anchor the wire does not carry. Pruned to
    /// the ids still in the current ring.
    news_seen_at: HashMap<String, i64>,
    /// Advances for every new combined order-row batch and gates the Orders table.
    pub orders_table_rev: u64,
    /// Have we received an actual snapshot, including an empty one, on this connection?
    pub orders_confirmed: bool,
    /// The core's round-trip commission in percent, kept from the last order batch that showed
    /// one: the order-line captions subtract it the way Moonbot's chart does.
    pub round_trip_fee_pct: Option<f64>,
    /// Advances only when chart order-line geometry or state changes.
    pub order_lines_rev: u64,
    /// Local time of the latest `order_lines_rev` increment.
    pub order_lines_rev_ms: i64,
    pub detects_rev: u64,
    pub strategies_rev: u64,
    /// Advances on each core acknowledgement of a checkbox delta.
    ///
    /// Separate from `strategies_rev` on purpose: that counter also advances for a snapshot the
    /// protocol library rebuilt from its OWN locally-applied change, so it cannot distinguish
    /// "we asked" from "the core agreed". Anything that must not act until the core has committed
    /// a checkbox change waits on this one.
    pub strategies_ack_rev: u64,
    pub schema_rev: u64,
    pub assets_rev: u64,
    pub transfer_rev: u64,
    /// The newest arrival time each wallet list has ever had on this core, in
    /// `WalletKind::ALL` order; `0` for a wallet never answered.
    ///
    /// It outlives the lists themselves. A replacement feed starts from empty, unanswered lists,
    /// and what this core knew of its wallets is gone with the old ones. A reader that then falls
    /// back on another core of the same account must be able to tell that the list it finds there
    /// is OLDER than one this core once held: the idle-money marks (`panels::assets::idle`) do
    /// not judge such a wallet until it is fetched again.
    pub transfer_seen_ms: [i64; 3],
    pub license_rev: u64,
    pub client_settings_rev: u64,
    pub core_config_rev: u64,
    /// Track both changes when an acknowledgement and a reversal arrive in one drain.
    pub ignore_sell_rev: u64,
    /// Advances when the core's marked-markets list changes — see
    /// [`moon_core_settings::CoreConfig::fav_markets`]. Beside [`Self::core_config_rev`] rather than
    /// inside it so a view drawing that one list is not woken by every other core setting.
    pub fav_markets_rev: u64,
    /// Advances on every FULL-SNAPSHOT arrival of `FeedMsg::CoreConfig`, even when the projected
    /// value is byte-identical to what is already retained.
    ///
    /// Separate from the compare-then-bump `core_config_rev` on purpose: a one-shot pull (the
    /// hotkey pull) needs to tell "the core answered with an unchanged value" from "the core never
    /// answered", which a revision that only advances on a CHANGE cannot express. A
    /// compact-overlay republication (`ClientSettingsUpdated` / `LevManageUpdated`) still refreshes
    /// the rendered values but must NOT advance this — see `FeedMsg::CoreConfig::from_full_snapshot`.
    pub core_config_recv_rev: u64,
    /// Advances on EVERY `FeedMsg::CoreConfigEdit`, unconditionally — including a `Pending ->
    /// GaveUp` transition, which repaints a per-cell notice without moving any data revision of
    /// its own, and a `Drained`, which moves [`Self::core_config_drained_rev`] beside this and no
    /// data revision.
    pub core_config_edit_rev: u64,
    /// Advances each time the core's write queue runs empty
    /// ([`moon_core_settings::CoreConfigEditEvent::Drained`]).
    ///
    /// The barrier for a surface that lays what it sent over its next write until the core has
    /// caught up: a write is behind it once this has moved past the value read when the write was
    /// enqueued. Not `core_config_recv_rev`: an edit the core already holds leaves the queue with
    /// no packet and no echo, and a surface waiting for a snapshot then holds its copy for a
    /// timeout the queue never had.
    pub core_config_drained_rev: u64,
    pub profit_state_rev: u64,
    pub runtime_state_rev: u64,
    /// Advances when `strategies_running` changes, including its first arrival.
    pub strategies_running_rev: u64,
    /// Counts the core's receipts for this terminal's Start/Stop commands (`FeedMsg::StartStopAck`).
    /// A run control waiting on a Start/Stop is answered once this moves past its value at the press.
    pub start_stop_acks: u64,
    /// The latest decided hide/restore requests of this terminal, `(ticket, confirmed)`, oldest
    /// first and bounded: a waiting caller reads its own ticket here.
    pub report_rows_outcomes: VecDeque<(u64, bool)>,
    /// Counts the core's refusals of a Report panel's hide/restore (`ReportRowsRejected`, MoonBot
    /// 7.74 F6+). A Report panel that sees this move drops its selected rows of this core and reads
    /// the report again: those rows were picked under a report database the core no longer has.
    pub report_rows_rejected: u64,
    /// Counts stop-loss moves of this terminal the core refused or never confirmed
    /// (`MoveStopLoss`). A chart still previewing a dropped stop line takes its preview down once
    /// this moves past the value at the drop, so the line returns to the core's own stop.
    pub stop_moves_failed: u64,
    /// Direction of the latest of those receipts (`true` = Start), `None` before the first.
    pub start_stop_ack_start: Option<bool>,
    /// Whether the CURRENT connection has reported the runtime state.
    ///
    /// Retained values are not dropped on a reconnect — MoonProto repeats neither init nor its
    /// post-init resync on `Connected { fresh: false }`, and the protocol has no request for this
    /// state, so a dropped value is one nobody will ever send again. What a reconnect does drop is
    /// the CLAIM that the value is current, which is what a control renders differently.
    pub runtime_state_confirmed: bool,
    /// Whether the current connection has reported the strategy-engine state.
    ///
    /// Separate from the runtime half because the two arrive over different commands: after a
    /// reconnect the core may volunteer one and stay silent about the other.
    pub strategies_running_confirmed: bool,
    /// The connection on which the feed last accepted a native strategy runtime packet
    /// (`FeedMsg::StrategyRuntimeObserved`). Automation reads it so a strategy's "active" and a
    /// deletion's "stopped" are vouched for by the process now answering; the terminal's own
    /// panels and commands never read it.
    pub(crate) strategy_runtime_origin: Option<crate::automation::ConnectionOrigin>,
    pub(crate) strategy_snapshot_origin: Option<crate::automation::ConnectionOrigin>,
    pub(crate) strategy_schema_origin: Option<crate::automation::ConnectionOrigin>,
    pub hedge_mode_rev: u64,
    /// Advances only when the API-key ANSWER changes — not when the same answer is re-received on
    /// the six-hourly poll, and not on the receipt stamp alone.
    pub api_expiry_rev: u64,
    /// Advances only when the quota VALUE changes, so a core republishing the same number every
    /// few minutes does not wake a reader.
    pub api_quota_rev: u64,
    pub log_rev: u64,
    /// Total number of log lines ever pushed into `log`, including those the ring has since
    /// evicted.
    ///
    /// Separate from `log_rev`, which counts BATCHES and so cannot say how many lines a reader
    /// missed. A consumer that keeps its own copy of the rows stores this value and asks
    /// [`CoreData::log_since`] for the difference, which is what lets the Log panel append new
    /// lines instead of re-reading and re-parsing the whole ring on every batch.
    pub log_seq: u64,
    pub chart_alerts_rev: u64,
    /// Advances when any market's filter-overlay rows change.
    pub chart_text_rev: u64,
    /// Advances with every filed entry-price notice; also the source of [`EntryPriceNotice::seq`].
    pub entry_price_rev: u64,
    /// Advances when an archived-trace answer lands in `report_traces`, and when the map is
    /// cleared by an explicit run-state reset. A reader waiting on an entry has to wake for both.
    pub report_traces_rev: u64,
    /// Advances each time a run-state reset clears `report_traces`. A reader that asked
    /// under an older epoch knows its answer can no longer be filed and must fail or re-ask,
    /// rather than wait for an entry that will never come.
    pub report_traces_epoch: u64,
    /// Advances when typed `KernelHealth` metric values or the decoded endpoint change, gating
    /// Core Status without repainting for receipt-time-only updates.
    pub sys_rev: u64,
    /// Cleared only by a health sample from the current connection.
    sys_stale: bool,
    /// Advances only when the core's confirmed-diagnostics projection actually differs.
    ///
    /// The gate earns its keep here rather than being ceremony: the core republishes its complete
    /// list on every reconnect and again for each newly confirmed row, so an ungated counter would
    /// repaint the panel for a list that has not changed at all.
    pub problems_rev: u64,
    /// Bumped on EVERY Telegram receipt, not only on a content change. See the apply arm.
    pub telegram_rev: u64,
    /// False until a real snapshot arrives, and again from the moment contact is lost.
    pub telegram_fresh: bool,
    /// Bumped whenever `service.telegram` changes — an outgoing-bot request registered, answered or
    /// lost. Separate from `telegram_rev` on purpose: that one is the Settings window's "sent,
    /// waiting" receipt, cleared by any new SNAPSHOT. The snapshot an acknowledgement carries still
    /// moves it, as any pushed snapshot does; the request's own bookkeeping does not.
    pub telegram_service_rev: u64,
    /// Advances when the reported folder tree actually differs.
    pub folders_rev: u64,
    /// Advances when the polled startup snapshot reports different PROGRESS, per
    /// `CoreStartupStatus::progress_eq`. Deliberately separate from `sys_rev`: that counter is
    /// documented as covering `KernelHealth` metrics and the decoded endpoint, its field is CLEARED
    /// on a new connection attempt while startup is RESTARTED, and a compound counter could not be
    /// gated on selectively by a later consumer.
    pub startup_rev: u64,
    /// Advances only when the reduced news snapshot changes, gating the News panel without
    /// repainting for duplicate frames that reduce to the same logical set.
    pub news_rev: u64,
    /// This core's measured clock offset, as last committed to the replica.
    ///
    /// Deliberately NOT cleared by [`Self::begin_connection_attempt`], unlike `sys`, `startup` and
    /// `clock_skew`. Those describe an EPISODE — how this connection came up, how far its clock
    /// drifted while it ran — and a new episode invalidates them. This describes the MACHINE: the
    /// time zone its wall clock is set to does not change because the socket dropped, and every
    /// report row already on disk was written on it. Clearing it would make a fleet's trade times
    /// jump back to the uncorrected axis on every reconnect and then quietly return, which is
    /// exactly the flicker the durable table exists to prevent.
    pub time_offset: crate::feed::CoreTimeOffsetStatus,
    /// Advances when the offset above changes, gating the Core Status column that renders it.
    pub time_offset_rev: u64,
    /// Shared fleet revision, also advanced by offsets seeded through apply.
    time_offset_epoch: Arc<AtomicU64>,
}

/// When a listed ban runs out, in Unix milliseconds.
///
/// The snapshot carries a REMAINDER measured when it arrived, and the feed does not republish one
/// merely for counting down, so the deadline is that remainder laid on the arrival instant. Stated
/// as an INSTANT because that is the form which does not move: a remainder recomputed against the
/// clock differs every time it is read, so every reader comparing what it last saw against what it
/// sees now finds a change on every frame. Every reader of these rows goes through here.
///
/// Args:
///     at_ms: When the snapshot holding this row arrived, Unix ms.
///     row: The listed row, carrying the remaining time the core reported then.
///
/// Returns:
///     The deadline, saturating rather than overflowing on an absurd remainder.
fn ban_deadline_ms(at_ms: i64, row: &TempBlacklistRow) -> i64 {
    at_ms.saturating_add(i64::try_from(row.remaining.as_millis()).unwrap_or(i64::MAX))
}

impl CoreData {
    /// Process-local identity of one retained core row, distinct after remove/recreate.
    pub fn incarnation(&self) -> u64 {
        self.incarnation
    }

    /// Changes on row replacement or a MoonProto-reported process restart.
    /// An ordinary reconnect of the same process keeps its receipts current.
    pub fn operation_incarnation(&self) -> u64 {
        self.operation_incarnation
    }

    /// What is known now about the exchange API key this core trades with.
    ///
    /// Only a live connection that has identified its core may answer, and only until the core is
    /// found to have moved to another exchange.
    pub fn exchange_key(&self) -> ExchangeKey<'_> {
        match &self.api_key {
            None => ExchangeKey::Unread,
            Some(None) => ExchangeKey::NotReported,
            Some(Some(key)) if key.is_empty() => ExchangeKey::NotSet,
            Some(Some(key)) => ExchangeKey::Set(key),
        }
    }

    /// Forget the exchange key while the core's identity is stale. The connection stays up until
    /// its replacement is due, and the key it reported may be the previous exchange's.
    pub(crate) fn forget_exchange_key(&mut self) {
        self.api_key = None;
    }

    /// Whether this connection's core reported itself Compact — what every core list's badge reads.
    ///
    /// Read from the live telemetry on purpose: a replacement feed clears it
    /// ([`Self::begin_connection_attempt`]) because the new connection may reach a different
    /// MoonBot, and an in-client reconnect keeps it. A core that has not reported is not Compact,
    /// so nothing is marked on a guess.
    pub fn is_compact(&self) -> bool {
        self.sys.is_compact()
    }

    /// Whether this core runs on Linux, by its own word: only a Linux core reports the update
    /// status of its host. One too old to report it reads as unknown, which is not Linux here.
    pub fn is_linux(&self) -> bool {
        self.linux_update.is_some()
    }

    /// Whether this core can be asked to look for a test build right now: connected, on a build
    /// that reports the discovery at all (MoonBot 7.73 N8+), and not checking already.
    pub fn can_check_test_build(&self) -> bool {
        matches!(self.status, ConnStatus::Ready)
            && self
                .core_test_build
                .as_ref()
                .is_some_and(|build| build.status != crate::feed::CoreTestBuildStatus::Checking)
    }

    /// Keep one Telegram event for the bot, numbered after the last; the oldest goes past
    /// [`MAX_TG_EVENTS`].
    ///
    /// Args:
    ///     at_utc_ms: When it happened, true UTC milliseconds.
    ///     event: The event.
    pub fn push_tg_event(&mut self, at_utc_ms: i64, event: CoreTgEvent) {
        self.tg_events_seq = self.tg_events_seq.wrapping_add(1);
        self.tg_events.push_back(TgEventRow {
            seq: self.tg_events_seq,
            at_utc_ms,
            event,
        });
        while self.tg_events.len() > MAX_TG_EVENTS {
            self.tg_events.pop_front();
        }
    }

    /// Remember `rec_id`'s entry as filed; `false` when it already was, so the trade is not
    /// announced twice.
    pub fn tg_opened_once(&mut self, rec_id: i64) -> bool {
        if self.tg_opened.contains(&rec_id) {
            return false;
        }
        self.tg_opened.push_back(rec_id);
        while self.tg_opened.len() > MAX_TG_OPENED {
            self.tg_opened.pop_front();
        }
        true
    }

    /// File entry-price corrections as each market's latest notice, stamped `now`.
    ///
    /// A later correction of the same market replaces the earlier one and restarts its display,
    /// which is what the core means by sending it again. Notices older than
    /// [`crate::feed::ENTRY_NOTICE_RETAIN`] are dropped here, so the map stays as small as the
    /// handful of markets corrected in the last minute.
    ///
    /// Args:
    ///     corrections: The corrections, in arrival order.
    ///     now: The receipt instant every one of them is stamped with.
    pub fn file_entry_price_notices(
        &mut self,
        corrections: Vec<crate::feed::EntryPriceCorrection>,
        now: std::time::Instant,
    ) {
        if corrections.is_empty() {
            return;
        }
        self.entry_price_notices.retain(|_, notice| {
            now.saturating_duration_since(notice.received_at) < crate::feed::ENTRY_NOTICE_RETAIN
        });
        for correction in corrections {
            self.entry_price_rev = self.entry_price_rev.wrapping_add(1);
            self.entry_price_notices.insert(
                correction.market.clone(),
                EntryPriceNotice {
                    correction,
                    received_at: now,
                    seq: self.entry_price_rev,
                },
            );
        }
    }

    /// Creates an empty connecting core and primes off-thread order-batch retirement.
    pub fn new() -> Self {
        order_retirement::warm_up();
        let incarnation = NEXT_INCARNATION.fetch_add(1, Ordering::Relaxed);
        Self {
            incarnation,
            operation_incarnation: incarnation,
            status: ConnStatus::Connecting,
            orders: Vec::new(),
            order_index: OrderIndex::default(),
            order_lines: OrderLineStore::default(),
            clock_skew: CoreClockSkew::default(),
            detects: VecDeque::new(),
            latest_detect: HashMap::new(),
            detect_seq: Arc::default(),
            tg_events: VecDeque::new(),
            tg_events_seq: 0,
            tg_opened: VecDeque::new(),
            strategies: Vec::new(),
            strategy_rows_current: false,
            strategy_schema_current: false,
            strategy_edits: Vec::new(),
            strategy_edit_rev: 0,
            strategy_edit_notes: VecDeque::new(),
            strategy_edit_note_seq: 0,
            strategy_edit_note_rev: 0,
            schema: None,
            assets: AssetsSnapshot::default(),
            transfer_assets: TransferAssetsSnapshot::default(),
            license: None,
            client_settings: None,
            client_settings_stale: false,
            temp_blacklist: Vec::new(),
            temp_blacklist_at_ms: None,
            temp_blacklist_rev: 0,
            core_config: None,
            core_config_stale: false,
            core_config_edit: None,
            profit_state: None,
            runtime_state: None,
            features: CoreFeatures::default(),
            moon_streamer: MoonStreamerReport::Unknown,
            moon_streamer_subscribers: None,
            moon_streamer_rev: 0,
            moon_streamer_polled_ms: 0,
            strategies_running: None,
            active_strategy_ids: None,
            hedge_mode: None,
            api_expiry: None,
            api_quota: None,
            server_version: None,
            server_version_suffix: None,
            api_key: None,
            conn_epoch: 0,
            lost_at: None,
            reconnect_grace: None,
            link_lost: false,
            update_rejects: 0,
            last_update_refusal: None,
            log_delivery_ignored: false,
            engine_actions: VecDeque::new(),
            restart: None,
            deployers: Vec::new(),
            dex_switch: None,
            restart_offer: None,
            chart_alerts: HashMap::new(),
            chart_text: HashMap::new(),
            entry_price_notices: HashMap::new(),
            log: VecDeque::new(),
            server_log_raw: VecDeque::new(),
            sys: crate::feed::CoreSysStatus::default(),
            startup: crate::feed::CoreStartupStatus::default(),
            report_sync: None,
            report_caught_up: false,
            fault: None,
            endpoint: None,
            news: NewsSnapshot::default(),
            news_seen_at: HashMap::new(),
            orders_table_rev: 0,
            orders_confirmed: false,
            round_trip_fee_pct: None,
            order_lines_rev: 0,
            order_lines_rev_ms: 0,
            detects_rev: 0,
            strategies_rev: 0,
            strategies_ack_rev: 0,
            schema_rev: 0,
            assets_stale: false,
            assets_rev: 0,
            transfer_rev: 0,
            transfer_seen_ms: [0; 3],
            license_rev: 0,
            client_settings_rev: 0,
            core_config_rev: 0,
            ignore_sell_rev: 0,
            fav_markets_rev: 0,
            core_config_recv_rev: 0,
            core_config_edit_rev: 0,
            core_config_drained_rev: 0,
            profit_state_rev: 0,
            runtime_state_rev: 0,
            strategies_running_rev: 0,
            start_stop_acks: 0,
            report_rows_outcomes: VecDeque::new(),
            report_rows_rejected: 0,
            stop_moves_failed: 0,
            start_stop_ack_start: None,
            runtime_state_confirmed: false,
            strategies_running_confirmed: false,
            strategy_runtime_origin: None,
            strategy_snapshot_origin: None,
            strategy_schema_origin: None,
            hedge_mode_rev: 0,
            api_expiry_rev: 0,
            api_quota_rev: 0,
            log_rev: 0,
            log_seq: 0,
            chart_alerts_rev: 0,
            chart_text_rev: 0,
            entry_price_rev: 0,
            report_traces: HashMap::new(),
            report_traces_order: VecDeque::new(),
            report_traces_rev: 0,
            report_traces_epoch: 0,
            sys_rev: 0,
            sys_stale: false,
            problems: crate::feed::CoreProblems::default(),
            folders: crate::feed::CoreFolders::default(),
            telegram: None,
            problems_rev: 0,
            telegram_rev: 0,
            telegram_fresh: false,
            telegram_service_rev: 0,
            watchdog: None,
            watchdog_fresh: false,
            watchdog_rev: 0,
            watchdog_epoch: 0,
            service: crate::feed::ServiceTracks::default(),
            linux_update: None,
            linux_update_fresh: false,
            linux_update_rev: 0,
            linux_update_pending: None,
            linux_update_error: None,
            linux_update_last_request: None,
            core_update_sends: 0,
            core_update_request: None,
            core_update_progress: None,
            core_test_build: None,
            test_offer_version: None,
            test_offer_version_suffix: None,
            core_update_reply: None,
            order_line_snapshots: HashMap::new(),
            order_line_snapshots_rev: 0,
            folders_rev: 0,
            startup_rev: 0,
            news_rev: 0,
            time_offset: crate::feed::CoreTimeOffsetStatus::default(),
            time_offset_rev: 0,
            time_offset_epoch: Arc::default(),
        }
    }

    /// Return the latest `max` core log lines from oldest to newest for the Log panel.
    pub fn log_snapshot(&self, max: usize) -> Vec<LogLine> {
        let start = self.log.len().saturating_sub(max);
        self.log.iter().skip(start).cloned().collect()
    }

    /// Return the log lines pushed since `cursor`, oldest first, and the cursor to store next.
    ///
    /// The count of missed lines comes from [`CoreData::log_seq`], so a reader gets exactly what it
    /// has not seen and never a duplicate. Two cases are deliberately NOT duplicates:
    ///
    /// * More lines arrived than the ring holds — the overflow is already evicted, so the whole ring
    ///   is returned and the gap is unrecoverable. That is the same history loss the ring imposes on
    ///   a full re-read; the alternative, returning nothing, would hide it.
    /// * `cursor` is ahead of `log_seq` — the store was rebuilt under the reader (a removed and
    ///   re-added core reuses its id). The counter restarted, so the whole ring is returned and the
    ///   caller's stale rows belong to a core that no longer exists.
    ///
    /// Args:
    ///     cursor: Value returned by the previous call, or 0 to read the whole ring.
    ///
    /// Returns:
    ///     An iterator over the unseen lines, oldest first, and the cursor for the next call.
    pub fn log_since(&self, cursor: u64) -> (impl Iterator<Item = &LogLine>, u64) {
        let missed = if cursor > self.log_seq {
            self.log.len()
        } else {
            (self.log_seq - cursor) as usize
        };
        let take = missed.min(self.log.len());
        (self.log.iter().skip(self.log.len() - take), self.log_seq)
    }

    /// Drop what the core said about Moon Streamer, moving the revision only if there was
    /// anything to drop. The poll stamp goes too, so the next connection is refreshed at once.
    fn forget_moon_streamer(&mut self) {
        self.moon_streamer_polled_ms = 0;
        if self.moon_streamer != MoonStreamerReport::Unknown
            || self.moon_streamer_subscribers.is_some()
        {
            self.moon_streamer = MoonStreamerReport::Unknown;
            self.moon_streamer_subscribers = None;
            self.moon_streamer_rev = self.moon_streamer_rev.wrapping_add(1);
        }
    }

    /// Drain queued Engine action results for the active window's shell.
    ///
    /// There is a single consumer, so each toast is shown exactly once.
    pub fn take_engine_actions(&mut self) -> Vec<EngineActionResult> {
        self.engine_actions.drain(..).collect()
    }

    /// Whether Engine action results are waiting for the shell's drain, so a drain that queued
    /// the first of them can wake the UI for it.
    pub fn has_engine_actions(&self) -> bool {
        !self.engine_actions.is_empty()
    }

    /// Drain the unshown offer to restart this Compact core, for the active window's shell.
    ///
    /// Two whitelist edits before a window shows the first make one offer naming the coins of
    /// both, not two toasts.
    pub fn take_restart_offer(&mut self) -> Option<Vec<String>> {
        self.restart_offer.take()
    }

    /// Queue a toast about an action this terminal follows itself, the process restart or a
    /// deployer switch: a failure when `error` carries text, a success otherwise.
    fn push_tracked_toast(&mut self, kind: EngineActionKind, error: String) {
        self.engine_actions.push_back(EngineActionResult {
            kind,
            success: error.is_empty(),
            error_code: 0,
            error_msg: error,
        });
        while self.engine_actions.len() > MAX_ENGINE_ACTIONS {
            self.engine_actions.pop_front();
        }
    }

    /// End the restart wait once the core is back, with the toast that says so — or once it ran
    /// past [`restart::RESTART_WAIT`], silently, so the row shows the core as it really is.
    ///
    /// Called after every status and startup change, the only two inputs [`CoreRestart::finished`]
    /// reads besides the connection epoch, which advances inside the status arm, and after every
    /// Ping. The link sampler also checks this deadline during a silent outage.
    pub(super) fn settle_restart(&mut self, now: Instant) -> bool {
        let Some(restart) = self.restart else {
            return false;
        };
        if restart.finished(self.conn_epoch, &self.status, self.startup.state) {
            self.push_tracked_toast(EngineActionKind::CoreRestarted, String::new());
        } else if restart.expired(now) {
            // No toast: nothing is known about why, and the row already shows the connection.
            log::warn!(
                "core restart request {:016x} not seen through within {} min; wait dropped",
                restart.request,
                restart::RESTART_WAIT.as_secs() / 60
            );
        } else {
            return false;
        }
        self.restart = None;
        true
    }

    /// End the deployer switch wait once the link dropped after the send — the core switched and
    /// closed every session, or the connection fell; the badge tells which after the reconnect —
    /// or with a toast once it ran past [`dex_switch::DEX_SWITCH_WAIT_MS`] with no answer at all.
    ///
    /// Called on the same inputs as [`Self::settle_restart`]: every status change, which moves
    /// the connection epoch, and the about-once-a-second Ping, which lets the wait expire.
    fn settle_dex_switch(&mut self) {
        let Some(wait) = &self.dex_switch else {
            return;
        };
        if wait.link_dropped(self.conn_epoch) {
            self.dex_switch = None;
        } else if wait.expired(now_unix_ms_i64()) {
            let to = wait.to.clone();
            self.dex_switch = None;
            log::warn!(
                "deployer switch to {to:?} neither refused nor followed by a session reset within {} s",
                dex_switch::DEX_SWITCH_WAIT_MS / 1000
            );
            // "timed out" is what the toast drain reads as no answer rather than a refusal.
            self.push_tracked_toast(
                EngineActionKind::DexSwitch { deployer: to },
                "timed out".to_string(),
            );
        }
    }

    /// Read raw diagnostic lines by the same absolute cursor as formatted logs, reporting gaps.
    pub fn raw_server_log_since(
        &self,
        cursor: u64,
    ) -> (impl Iterator<Item = &crate::feed::CoreLogLine>, u64, bool) {
        let missed = self.log_seq.saturating_sub(cursor);
        let gap = cursor > self.log_seq || missed > self.server_log_raw.len() as u64;
        let take = if cursor > self.log_seq {
            self.server_log_raw.len()
        } else {
            (missed as usize).min(self.server_log_raw.len())
        };
        (
            self.server_log_raw
                .iter()
                .skip(self.server_log_raw.len() - take),
            self.log_seq,
            gap,
        )
    }

    /// How much of a temporary ban on `symbol` is still to run, or `None` when this core holds no
    /// live one.
    ///
    /// The COUNTDOWN, not the received figure: the feed does not republish a remainder merely for
    /// counting down — see [`Self::temp_blacklist_at_ms`] — so the time since the snapshot arrived
    /// comes off it here. Kept beside the data rather than in either caller: the coin menu offers
    /// the lift and the chart's button prints the figure, and two copies of one extrapolation rule
    /// is how the menu and the button end up disagreeing about whether a ban is still running.
    ///
    /// Saturating rather than checked: once the local extrapolation runs past the received
    /// remainder the core may still hold the row — it has not said otherwise — and answering `None`
    /// there would take away the only control that lifts the ban.
    ///
    /// Args:
    ///     symbol: The MARKET the ban is keyed by, matched case-insensitively.
    ///     now_ms: Wall clock to measure the elapsed time against, Unix ms.
    ///
    /// Returns:
    ///     The remaining time, possibly zero, or `None` when no row holds this market.
    pub fn temp_ban_left(&self, symbol: &str, now_ms: i64) -> Option<std::time::Duration> {
        let until = self.temp_ban_until_ms(symbol)?;
        Some(std::time::Duration::from_millis(
            until.saturating_sub(now_ms).max(0) as u64,
        ))
    }

    /// When that ban runs out, in Unix milliseconds, or `None` when this core holds none.
    ///
    /// The same fact as [`Self::temp_ban_left`] stated as an INSTANT, which is what a reader that
    /// keeps the answer needs: the remainder decays with the clock, so anything comparing what it
    /// last saw against what it sees now finds a change every time it looks — the chart's button
    /// re-formatted its caption on every frame from that alone. The instant does not move until the
    /// core says something new.
    ///
    /// Args:
    ///     symbol: The MARKET the ban is keyed by, matched case-insensitively.
    ///
    /// Returns:
    ///     The deadline, which may already be past — see [`Self::temp_ban_left`] on why a row the
    ///     core still lists counts as a ban whatever the local countdown reached.
    pub fn temp_ban_until_ms(&self, symbol: &str) -> Option<i64> {
        self.temp_bans()
            .find(|(market, _)| market.eq_ignore_ascii_case(symbol))
            .map(|(_, until)| until)
    }

    /// Whether this core's own blacklist keeps it from trading `coin`: the coin is listed AND the
    /// list is switched on.
    ///
    /// The permanent counterpart of [`Self::temp_ban_until_ms`], and the fact the chart's lock
    /// closes on. The switch is part of the answer because the question is whether the core trades
    /// the coin — a listed coin on a switched-off list does trade. That is also why this differs
    /// from the coin menu's «Ядро» check mark, which says whether the coin is ON the list.
    ///
    /// Args:
    ///     coin: The core's own spelling of the coin (`market_currency`), matched the way the core
    ///         matches it — see `symbol::coin_list`.
    ///
    /// Returns:
    ///     `false` while the core has not reported its settings, and for an empty `coin`.
    pub fn core_blacklist_blocks(&self, coin: &str) -> bool {
        !coin.is_empty()
            && self.client_settings.as_ref().is_some_and(|settings| {
                settings.use_blacklist
                    && crate::symbol::coin_list::contains(&settings.blacklist_text, coin)
            })
    }

    /// Every temporary ban this core still holds, as `(market, deadline)`.
    ///
    /// THE reader of these rows: [`Self::temp_ban_until_ms`] is this list narrowed to one market,
    /// so a list and a single lookup cannot disagree about when a ban ends — which is exactly how
    /// the chart's lock and the coin menu's row would otherwise drift apart.
    ///
    /// A row the core reports as EXPIRED is not a ban it still holds: the settings queue considers
    /// a lift of it already done and sends nothing, so offering that lift would be a dead row.
    ///
    /// Returns:
    ///     Market and deadline per live row, in the order the core listed them. Empty before the
    ///     first snapshot arrives and for a core that holds no ban.
    pub fn temp_bans(&self) -> impl Iterator<Item = (&str, i64)> {
        let at = self.temp_blacklist_at_ms;
        self.temp_blacklist
            .iter()
            .filter(|row| !row.remaining.is_zero())
            .filter_map(move |row| Some((row.symbol.as_str(), ban_deadline_ms(at?, row))))
    }

    /// Return the open edit for one strategy, if any.
    pub fn strategy_edit(&self, id: u64) -> Option<&StrategyEditRow> {
        self.strategy_edits.iter().find(|row| row.id == id)
    }

    /// Only pending edits contribute to the displayed value. A timeout is not a confirmation.
    pub fn pending_strategy_edit(&self, id: u64) -> Option<&StrategyEditRow> {
        self.strategy_edit(id)
            .filter(|edit| edit.phase == StrategyEditPhase::Pending)
    }

    fn publish_strategies(&mut self, rows: Vec<StrategyRow>, current: bool) {
        self.strategy_rows_current = current;
        self.strategies = rows;
        self.refresh_strategy_activity();
        self.strategies_rev = self.strategies_rev.wrapping_add(1);
    }

    /// Pair a live strategy with the matching schema, never with one from another core.
    pub fn strategy_fields<'a>(
        &'a self,
        row: &'a StrategyRow,
        edit: Option<&'a StrategyEditRow>,
    ) -> Option<crate::feed::StrategySource<'a>> {
        Some(crate::feed::StrategySource {
            row,
            kind: self
                .schema
                .as_ref()?
                .kinds
                .iter()
                .find(|kind| kind.ordinal == row.kind_ordinal)?,
            edit,
        })
    }

    /// Return resolved strategy-edit notes pushed since `seq`, oldest first.
    ///
    /// `seq` is a value returned by [`StrategyEditNote::seq`] from a previous read, or `0` to read
    /// the whole retained ring. It is generated per `CoreData`, so a cursor carried across cores
    /// would suppress this core's lower-sequence notes — see the field's own note.
    pub fn strategy_edit_notes_since(&self, seq: u64) -> impl Iterator<Item = &StrategyEditNote> {
        self.strategy_edit_notes
            .iter()
            .filter(move |note| note.seq > seq)
    }

    /// A freshly allocated ID belongs to this batch, but queue acceptance alone cannot
    /// authorize deleting a source or checking a copy. Wait for the matching saved revision.
    pub fn created_strategies(
        &self,
        batch: &moon_strategy_ops::ops::create::CreateOutcome,
    ) -> Option<Vec<crate::feed::CreatedStrategy>> {
        use crate::feed::{CreatedStrategy::*, StrategyEditResult};
        use moon_strategy_ops::{fields::FieldOmission, ops::create::CreateItem};
        let notes: HashMap<_, _> = self
            .strategy_edit_notes
            .iter()
            .map(|note| (note.id, note))
            .collect();
        let rows: HashMap<_, _> = self.strategies.iter().map(|row| (row.id, row)).collect();
        let mut omitted: HashMap<u64, Vec<String>> = HashMap::new();
        for refusal in &batch.refusals {
            for field in &refusal.fields {
                if field.reason != FieldOmission::Service {
                    omitted
                        .entry(refusal.id)
                        .or_default()
                        .push(field.name.clone());
                }
            }
        }
        batch
            .items
            .iter()
            .map(|item| {
                let CreateItem::Queued(id) = item else {
                    return Some(Unverified(Vec::new()));
                };
                // Keep the reservation until the submitted ID actually owns a live row.
                let row = rows.get(id)?;
                let mut fields = omitted.remove(id).unwrap_or_default();
                if !fields.is_empty() {
                    return Some(Unverified(fields));
                }
                let note = notes.get(id)?;
                fields.extend(note.changes.iter().map(|change| change.name.clone()));
                if !fields.is_empty()
                    || note.result == StrategyEditResult::Superseded
                    || note.sent_revision.1 != batch.last_date
                    || self.strategy_edit(*id).is_some()
                    || row.last_edit_ms != note.actual.last_edit_time().unix_millis()
                {
                    return Some(Unverified(fields));
                }
                Some(Confirmed(*id))
            })
            .collect()
    }

    /// Capture the boundary between earlier replies and a new edit, including any
    /// timeout still visible until the feed publishes the replacement open row.
    pub fn strategy_edit_cursor(&self, id: u64) -> StrategyEditCursor {
        StrategyEditCursor {
            id,
            incarnation: self.operation_incarnation,
            since: self.strategy_edit_note_seq,
            previous_timeout: self
                .strategy_edit(id)
                .filter(|row| row.phase == StrategyEditPhase::TimedOut)
                .map(|row| row.submitted_at_ms),
        }
    }

    /// An open edit can be newer than a reply delivered in the same batch.
    /// Once the strategy settles, use the last echo since submission.
    pub fn resolve_strategy_edit(&self, cursor: StrategyEditCursor) -> StrategyEditOutcome<'_> {
        if self.operation_incarnation != cursor.incarnation {
            return StrategyEditOutcome::Interrupted;
        }
        if let Some(row) = self.strategy_edit(cursor.id) {
            return if row.phase == StrategyEditPhase::TimedOut
                && Some(row.submitted_at_ms) != cursor.previous_timeout
            {
                StrategyEditOutcome::TimedOut
            } else {
                StrategyEditOutcome::Pending
            };
        }
        self.strategy_edit_notes
            .iter()
            .rev()
            .take_while(|n| n.seq > cursor.since)
            .find(|n| n.id == cursor.id)
            .map_or(StrategyEditOutcome::Pending, StrategyEditOutcome::Resolved)
    }

    /// Begin a replacement feed without carrying endpoint-scoped telemetry across connections.
    ///
    /// Args:
    ///     self: Retained core state whose connection attempt is being replaced.
    ///
    /// Returns:
    ///     Nothing; status becomes connecting and Core Status inputs are cleared in place.
    pub(crate) fn begin_connection_attempt(&mut self) {
        // Replacing the feed is a local action. Preserve any outage that preceded it.
        let loss = self.lost_at;
        self.apply(FeedMsg::Status(ConnStatus::Connecting));
        self.lost_at = loss;
        let inputs_changed =
            self.endpoint.take().is_some() || self.sys != crate::feed::CoreSysStatus::default();
        self.sys = crate::feed::CoreSysStatus::default();
        if inputs_changed {
            self.sys_rev = self.sys_rev.wrapping_add(1);
        }
        // Startup is RESTARTED by a replacement feed, not merely stale: the previous connection's
        // "came up in 8.4 s" describes a startup that is over, and carrying it would render a
        // finished figure beside a core that is connecting again. Unlike `sys` this returns to the
        // DEFAULT `Connecting` snapshot rather than an absence, because that is what is now true.
        if self.startup != crate::feed::CoreStartupStatus::default() {
            self.startup = crate::feed::CoreStartupStatus::default();
            self.startup_rev = self.startup_rev.wrapping_add(1);
        }
        // The FAULT is deliberately NOT cleared here, and that asymmetry with `startup` above is
        // the feature. A finished startup must not be shown beside a core that is starting again,
        // but the reason the previous attempt died is the only explanation of the retry the user is
        // watching — clearing it would blank the verdict once per backoff cycle and put the user
        // back at a bare `Connection 0/1`. It is replaced by the next attempt's own fault, and
        // erased only by reaching Ready (see the `FeedMsg::Status` arm).
        //
        // The API key belongs to the MoonBot behind the endpoint, and a replacement feed may point
        // at a different one. Keeping the previous host's day count would warn — or stay silent —
        // about a key this core no longer uses.
        if self.api_expiry.take().is_some() {
            self.api_expiry_rev = self.api_expiry_rev.wrapping_add(1);
        }
        // The quota belongs to the same replaced MoonBot's account, and for the same reason must
        // not survive into a connection that may trade a different address.
        if self.api_quota.take().is_some() {
            self.api_quota_rev = self.api_quota_rev.wrapping_add(1);
        }
        // Confirmed diagnostics belong to the replaced MoonBot for the same reason, and clearing
        // `supported` with them is the point rather than a side effect: a core downgraded below the
        // extension must be able to go back to "not known", which a retained flag makes impossible.
        if self.problems != crate::feed::CoreProblems::default() {
            self.problems = crate::feed::CoreProblems::default();
            self.problems_rev = self.problems_rev.wrapping_add(1);
        }
        // The folder tree belongs to the replaced MoonBot too, and clearing `supported` with it is
        // again the point rather than a side effect: a replacement feed may point at a core that
        // cannot hold an empty folder, and a retained flag would keep promising that it can.
        if self.folders != crate::feed::CoreFolders::default() {
            self.folders = crate::feed::CoreFolders::default();
            self.folders_rev = self.folders_rev.wrapping_add(1);
        }
        // The Telegram snapshot belongs to the replaced MoonBot. An in-loop reconnect never
        // reaches here — only a REPLACEMENT feed does — so this is not the freshness latch;
        // that latch lives on `FeedMsg::TelegramStale` and on a non-Ready status.
        if self.telegram.take().is_some() || self.telegram_fresh {
            self.telegram_fresh = false;
            self.telegram_rev = self.telegram_rev.wrapping_add(1);
        }
        // The observers too, and every request waiting on the replaced process with them.
        self.forget_watchdog(true);
        // The VPS status belongs to the machine behind the replaced endpoint.
        // Every field is cleared; a short-circuit chain of `take()`s would leave the later ones.
        let had_linux = self.linux_update.take().is_some();
        let had_pending = self.linux_update_pending.take().is_some();
        let had_error = self.linux_update_error.take().is_some();
        self.linux_update_last_request = None;
        // The addressed update's stage is re-reported by the replacement; the request and its
        // answer stay, since the update queue still matches the restarted core against them.
        self.core_update_progress = None;
        // The discovered test build is the replaced core's; another core may run another platform.
        self.core_test_build = None;
        self.test_offer_version = None;
        self.test_offer_version_suffix = None;
        // The order-line snapshots link to order uids of the replaced session; the charts ask the
        // replacement again.
        if !self.order_line_snapshots.is_empty() {
            self.order_line_snapshots.clear();
            self.order_line_snapshots_rev = self.order_line_snapshots_rev.wrapping_add(1);
        }
        if had_linux || had_pending || had_error || self.linux_update_fresh {
            self.linux_update_fresh = false;
            self.linux_update_rev = self.linux_update_rev.wrapping_add(1);
        }
        // A replacement feed may point at a different MoonBot on a different clock, so last
        // connection's estimate carries no evidence about this one.
        //
        // Nothing is unwound here: a retained line's own start is RE-DERIVED from its next row
        // under the new correction generation, which `reset` bumps, so the store needs no
        // compensating shift and cannot be moved twice by one estimate.
        self.clock_skew.reset();
    }

    /// Applies a fresh combined order-row batch: observes and corrects clock skew in place, then
    /// updates the retained line store. Shared by the `FeedMsg::Orders` and `FeedMsg::OrderLines`
    /// arms below, which differ only in what they do with the corrected batch afterward.
    ///
    /// Returns:
    ///     Whether `order_lines` render state changed, from either the batch itself or a
    ///     newly-adopted skew repairing lines retained before it was known.
    fn ingest_order_rows(&mut self, orders: &mut Vec<OrderRow>) -> bool {
        let now_ms = now_unix_ms();
        let mut changed = false;
        let order_lines = &self.order_lines;
        let delta =
            self.clock_skew
                .observe(orders.as_slice(), |uid| order_lines.knows(uid), now_ms);
        if delta.is_some() {
            // The estimate moved. Every retained line re-derives its own start from its next row
            // under the bumped correction generation; nothing is delta-shifted, because a shift
            // cannot tell a real wire time from a `wire_line_start` fold.
            changed = true;
        }
        self.clock_skew.correct(orders.as_mut_slice());
        changed |= self
            .order_lines
            .update(orders.as_slice(), self.clock_skew.generation());
        changed
    }

    /// Replays captured event turns in order without applying the complete-snapshot backstop.
    fn ingest_captured_turns(&mut self, turns: &mut [Vec<OrderRow>]) -> bool {
        let mut changed = false;
        for turn in turns {
            changed |= self
                .clock_skew
                .observe(turn, |uid| self.order_lines.knows(uid), now_unix_ms())
                .is_some();
            self.clock_skew.correct(turn);
            changed |= self
                .order_lines
                .update_partial(turn, self.clock_skew.generation());
        }
        changed
    }

    fn refresh_strategy_activity(&mut self) {
        let stopped = self.strategies_running_confirmed && self.strategies_running == Some(false);
        for row in &mut self.strategies {
            row.active = match &self.active_strategy_ids {
                Some(ids) => Some(ids.binary_search(&row.id).is_ok()),
                None if stopped => Some(false),
                None => None,
            };
        }
    }

    /// Apply an account-plane message to this core.
    ///
    /// The coordinator routes `Identity`, `CoreBase`, and `MarketDataChanged` without applying them
    /// to `CoreData`.
    ///
    /// Args:
    ///     msg: Typed feed update for this core.
    ///
    /// Returns:
    ///     Nothing; retained state and the relevant revision counter update in place. Consumed
    ///     order batches transfer their allocation teardown to the retirement worker.
    pub fn apply(&mut self, msg: FeedMsg) {
        self.apply_with_retirement(msg, &mut order_retirement::retire);
    }

    /// Applies one UI-drained message, returning false when disposal needs the next drain.
    /// The manager retains that one batch and stops consuming until a disposal wake.
    pub(super) fn apply_for_drain(
        &mut self,
        msg: FeedMsg,
        retirement: &mut order_retirement::DeferredRetirement,
        mut wake: Option<crate::feed::FeedWakeTx>,
    ) -> bool {
        let mut admitted = true;
        self.apply_with_retirement(msg, &mut |rows| {
            admitted = retirement.enqueue(rows, wake.take())
        });
        admitted
    }

    /// Shares state publication between standalone application and nonblocking session drains.
    fn apply_with_retirement(
        &mut self,
        msg: FeedMsg,
        retire: &mut dyn FnMut(crate::feed::OrderRows),
    ) {
        // The two inputs that can complete a process restart, plus the about-once-a-second Ping
        // that lets the wait expire while the core stays connected; read before `msg` moves.
        let settles_restart = matches!(
            msg,
            FeedMsg::Status(_) | FeedMsg::StartupStatus(_) | FeedMsg::SysStatus(_)
        );
        match msg {
            FeedMsg::TimeOffset(status) => {
                // Compare before bumping, the same way every other polled counter here does: this
                // message arrives once per adoption, but a re-seed at startup can restate a value
                // the store already holds, and a bump for an unchanged fact is a repaint nothing
                // on screen could account for.
                if self.time_offset != status {
                    self.time_offset = status;
                    self.time_offset_rev = self.time_offset_rev.wrapping_add(1);
                    self.time_offset_epoch.fetch_add(1, Ordering::Relaxed);
                }
            }
            FeedMsg::Status(s) => {
                // Only a new SDK client starts with Connecting, including a retry after
                // a failed run. An in-place reconnect uses Stage and keeps its open edits.
                if s == ConnStatus::Connecting {
                    self.strategy_rows_current = false;
                    self.strategy_schema_current = false;
                    if !self.strategy_edits.is_empty() {
                        self.strategy_edits.clear();
                        self.strategy_edit_rev = self.strategy_edit_rev.wrapping_add(1);
                    }
                }
                // Any non-Ready status marks the retained snapshot stale, so a reconnect cannot
                // promote pre-outage figures on the strength of the status alone. What clears the
                // marker is documented on `assets_stale` — including what it does NOT prove. The
                // same asymmetric latch covers the core-config and client-settings projections.
                if !matches!(s, ConnStatus::Ready) {
                    self.orders_confirmed = false;
                    self.assets_stale = true;
                    self.sys_stale = true;
                    self.core_config_stale = true;
                    self.client_settings_stale = true;
                }
                // Reaching Ready is the ONLY thing that erases the retained reason. A core that is
                // working has nothing to explain, and leaving the last failure behind would put a
                // red verdict beside a healthy core for the rest of the session.
                if matches!(s, ConnStatus::Ready) {
                    self.fault = None;
                    self.lost_at = None;
                    self.link_lost = false;
                    if self.status != ConnStatus::Ready {
                        self.reconnect_grace = None;
                    }
                }
                // The reported BUILD describes the connection that reported it. MoonProto
                // publishes the snapshot behind it only at Ready, so a core that has left Ready has
                // no live claim to a build, and the replacement feed may reach a different MoonBot
                // entirely. Dropping it here is the inverse of the fault rule above: the fault
                // survives everything until Ready, the build survives nothing but Ready.
                //
                // The RUN state is retained but marked UNCONFIRMED, which is a different rule for
                // a different reason. MoonProto repeats neither init nor its post-init resync on a
                // reconnect (`Connected { fresh: false }`) and the protocol has no request for
                // either half, so dropping the values would leave every core that survived a link
                // blip reading as "never reported" while it trades normally. What the blip really
                // invalidates is the CLAIM that the values are current, and a control renders that
                // claim rather than hiding the value. The feed re-publishes both from MoonProto's
                // own retained snapshot when the core returns — see `feed::live`, which is what
                // usually restores the confirmation within the same second.
                if !matches!(s, ConnStatus::Ready) {
                    // Advance only on the Ready -> not-Ready EDGE, reading `self.status` here
                    // before it is overwritten below by the new value `s`. A reconnect backoff
                    // emits many `Connecting` messages while already down, and an episode is one
                    // DEPARTURE, not one message — a counter that advanced per message would let a
                    // later consumer's completion predicate fire on the first backoff tick and
                    // declare an update complete that never started. This is the
                    // highest-blast-radius line in the whole feature.
                    if matches!(self.status, ConnStatus::Ready) {
                        self.record_link_loss();
                        self.conn_epoch = self.conn_epoch.wrapping_add(1);
                        self.report_caught_up = false;
                    }
                    self.strategy_runtime_origin = None;
                    self.strategy_snapshot_origin = None;
                    self.strategy_schema_origin = None;
                    self.server_version = None;
                    self.server_version_suffix = None;
                    self.api_key = None;
                    self.features = CoreFeatures::default();
                    self.forget_moon_streamer();
                    if self.runtime_state_confirmed {
                        self.runtime_state_confirmed = false;
                        self.runtime_state_rev = self.runtime_state_rev.wrapping_add(1);
                    }
                    if self.strategies_running_confirmed {
                        self.strategies_running_confirmed = false;
                        self.active_strategy_ids = None;
                        self.refresh_strategy_activity();
                        self.strategies_running_rev = self.strategies_running_rev.wrapping_add(1);
                    }
                }
                self.status = s;
                // Ready does not mean the Telegram snapshot is current: an in-loop reconnect maps
                // straight to Ready without clearing retained state. Drop the latch here whenever
                // contact is lost, and only when it actually changed — a backoff of Connecting
                // messages must not bump `telegram_rev` on every tick.
                if !matches!(self.status, ConnStatus::Ready) && self.telegram_fresh {
                    self.telegram_fresh = false;
                    self.telegram_rev = self.telegram_rev.wrapping_add(1);
                }
                // The same latch for the observers, for the same reason; it moves their epoch and
                // settles their pending requests only on the first such message.
                if !matches!(self.status, ConnStatus::Ready) {
                    if self.service.telegram.note_lost() {
                        self.telegram_service_rev = self.telegram_service_rev.wrapping_add(1);
                    }
                    self.forget_watchdog(false);
                    // The VPS state stays on screen, but nothing may be started from it until the
                    // reconnect's own answer arrives, and an answer to a request sent before the
                    // drop may never come.
                    // Both evaluated: a short-circuit would leave `pending` set behind a fresh
                    // state and block the button after a reconnect that never re-reports it.
                    let had_pending = self.linux_update_pending.take().is_some();
                    if self.linux_update_fresh || had_pending {
                        self.linux_update_fresh = false;
                        self.linux_update_rev = self.linux_update_rev.wrapping_add(1);
                    }
                }
            }
            FeedMsg::OrdersConfirmed => self.orders_confirmed = true,
            FeedMsg::Orders(mut payload) => {
                // Observe and correct clock skew, then update the retained line store (traces,
                // nodes, and closures) from the corrected batch before moving it into the table
                // list. Separate revisions gate the table and chart: every batch matters to the
                // table, while only render-affecting order-line changes matter to the chart.
                let mut changed = self.ingest_captured_turns(&mut payload.captured_turns);
                changed |= self.ingest_order_rows(&mut payload.rows);
                self.order_lines.note_finals(&payload.finals);
                if let Some(fee) = payload.round_trip_fee_pct {
                    self.round_trip_fee_pct = Some(fee);
                }
                let retired = crate::feed::OrderRows {
                    rows: std::mem::replace(&mut self.orders, payload.rows),
                    captured_turns: payload.captured_turns,
                    finals: Vec::new(),
                    round_trip_fee_pct: None,
                };
                self.order_index = OrderIndex::new(&self.orders);
                self.orders_table_rev = self.orders_table_rev.wrapping_add(1);
                if changed {
                    self.order_lines_rev = self.order_lines_rev.wrapping_add(1);
                    self.order_lines_rev_ms = now_unix_ms_i64();
                }
                retire(retired);
            }
            FeedMsg::OrderLines(mut payload) => {
                let mut changed = self.ingest_captured_turns(&mut payload.captured_turns);
                changed |= self.ingest_order_rows(&mut payload.rows);
                self.order_lines.note_finals(&payload.finals);
                if changed {
                    self.order_lines_rev = self.order_lines_rev.wrapping_add(1);
                    self.order_lines_rev_ms = now_unix_ms_i64();
                }
                retire(payload);
            }
            FeedMsg::Detects(detects) => {
                if !detects.is_empty() {
                    // The detect diagnostic reached `CoreData` and is about to increment
                    // `detects_rev`, which gates `ChartTabs::ingest` through `chart_tabs_sig`.
                    // Enable this path with `channels.detect` in `cfg/diagnostics.toml`.
                    crate::detect_diag::line(&format!(
                        "[store] +{} detects → rev={}",
                        detects.len(),
                        self.detects_rev.wrapping_add(1)
                    ));
                    for mut det in detects {
                        // Never zero: the UI cursors start at zero and take only rows numbered
                        // above them.
                        det.seq = self.detect_seq.fetch_add(1, Ordering::Relaxed) + 1;
                        // Newest wins, and arrival order is the ring's order. One allocation is
                        // shared with the per-market index.
                        let det = Arc::new(det);
                        self.latest_detect
                            .insert(det.market.clone(), Arc::clone(&det));
                        self.detects.push_back(det);
                    }
                    if self.detects.len() > MAX_DETECTS {
                        while self.detects.len() > MAX_DETECTS {
                            if let Some(evicted) = self.detects.pop_front() {
                                // Only the final retained row for a market owns its index entry.
                                // An older row must never remove a newer detect of the same market.
                                if self.latest_detect.get(&evicted.market).is_some_and(|latest| {
                                    Arc::ptr_eq(latest, &evicted)
                                }) {
                                    self.latest_detect.remove(&evicted.market);
                                }
                            }
                        }
                    }
                    self.detects_rev = self.detects_rev.wrapping_add(1);
                }
            }
            FeedMsg::Strategies(rows) => self.publish_strategies(rows, true),
            FeedMsg::StrategiesRetained(rows) => self.publish_strategies(rows, false),
            FeedMsg::ReportRowsOutcome { ticket, confirmed } => {
                // A purge waits on a handful of tickets at most; 64 keeps every live one.
                if self.report_rows_outcomes.len() >= 64 {
                    self.report_rows_outcomes.pop_front();
                }
                self.report_rows_outcomes.push_back((ticket, confirmed));
            }
            FeedMsg::StartStopAck { start } => {
                self.start_stop_acks = self.start_stop_acks.wrapping_add(1);
                self.start_stop_ack_start = Some(start);
                self.strategies_running_rev = self.strategies_running_rev.wrapping_add(1);
            }
            FeedMsg::StrategiesAck => {
                self.strategies_ack_rev = self.strategies_ack_rev.wrapping_add(1);
            }
            FeedMsg::StrategyEdits(snapshot) => {
                self.strategy_edits = snapshot.open;
                self.strategy_edit_rev = self.strategy_edit_rev.wrapping_add(1);
                let at_ms = now_unix_ms_i64();
                let mut notes_pushed_this_apply = 0usize;
                for resolution in snapshot.resolved {
                    self.strategy_edit_note_seq = self.strategy_edit_note_seq.wrapping_add(1);
                    self.strategy_edit_notes.push_back(StrategyEditNote {
                        seq: self.strategy_edit_note_seq,
                        id: resolution.id,
                        result: resolution.result,
                        at_ms,
                        sent_revision: resolution.sent_revision,
                        actual: resolution.actual,
                        changes: resolution.changes,
                    });
                    notes_pushed_this_apply += 1;
                }
                // A note pushed by this apply must never be evicted by this same apply, so the
                // trim floor rises to cover a batch bigger than the steady-state cap. Nor may a
                // young note: a poller reading after a whole drain — the Station's MCP owner,
                // matching a batch of up to 500 sent strategies — would otherwise lose a batch
                // resolved in one message to the next message of the same drain.
                let young = self
                    .strategy_edit_notes
                    .iter()
                    // A clock stepped back gives a negative age; such a note is not young, or
                    // the ring would stop trimming until the clock caught up.
                    .filter(|note| {
                        (0..STRATEGY_EDIT_NOTE_KEEP_MS).contains(&at_ms.saturating_sub(note.at_ms))
                    })
                    .count();
                let trim_floor = STRATEGY_EDIT_NOTE_CAP
                    .max(notes_pushed_this_apply)
                    .max(young);
                while self.strategy_edit_notes.len() > trim_floor {
                    self.strategy_edit_notes.pop_front();
                }
                if notes_pushed_this_apply > 0 {
                    self.strategy_edit_note_rev = self.strategy_edit_note_rev.wrapping_add(1);
                }
            }
            FeedMsg::StrategySchema(schema) => {
                self.strategy_schema_current = true;
                self.schema = Some(schema);
                self.schema_rev = self.schema_rev.wrapping_add(1);
            }
            FeedMsg::Assets(assets) => {
                self.assets = assets;
                self.assets_stale = false;
                self.assets_rev = self.assets_rev.wrapping_add(1);
            }
            FeedMsg::TransferAssets(transfer) => {
                for (seen, arrived) in self.transfer_seen_ms.iter_mut().zip(transfer.arrived_ms) {
                    *seen = (*seen).max(arrived);
                }
                self.transfer_assets = transfer;
                self.transfer_rev = self.transfer_rev.wrapping_add(1);
            }
            FeedMsg::License(license) => {
                if self.license != Some(license) {
                    self.license = Some(license);
                    self.license_rev = self.license_rev.wrapping_add(1);
                }
            }
            FeedMsg::ClientSettings(settings) => {
                // Arrival alone proves this projection was freshly rebuilt, independent of whether
                // the rebuilt value differs from what was retained — the same asymmetry
                // `assets_stale` documents.
                self.client_settings_stale = false;
                if self.client_settings.as_ref() != Some(&settings) {
                    self.client_settings = Some(settings);
                    self.client_settings_rev = self.client_settings_rev.wrapping_add(1);
                }
            }
            FeedMsg::TempBlacklist(rows) => {
                // Stamped on ARRIVAL: the stamp is what a countdown counts from, and dating a
                // fresh list by an older snapshot would show every ban as shorter than it is.
                //
                // Freshness is NOT tracked here. These rows ride the same `ClientSettingsUpdated`
                // as the settings beside them, so `client_settings_stale` already answers "was
                // there an outage since the last one" — and a flag of its own could never be
                // cleared, because a reconnect that finds the bans unchanged publishes nothing.
                self.temp_blacklist_at_ms = Some(crate::util::time::now_unix_ms_i64());
                self.temp_blacklist = rows;
                // Unconditional, unlike the settings beside it: the stamp moved even when the rows
                // read the same, and the stamp IS the deadline every reader counts down from.
                self.temp_blacklist_rev = self.temp_blacklist_rev.wrapping_add(1);
            }
            FeedMsg::CoreConfig {
                config,
                from_full_snapshot,
            } => {
                // Unlike `assets_stale`/`client_settings_stale`, this message has THREE triggers
                // and `build_shared_config` OVERLAYS the compact two onto the RETAINED full
                // snapshot (see `feed::live::mod`'s publication comment). So on two of the three a
                // republication still carries the pre-outage manual block, and clearing the stale
                // marker there would mark that stale data Live before a real full snapshot has
                // landed since the reconnect. Only a real full-snapshot arrival may clear it — the
                // same distinction `core_config_recv_rev` already draws, for the same reason.
                if from_full_snapshot {
                    self.core_config_recv_rev = self.core_config_recv_rev.wrapping_add(1);
                    self.core_config_stale = false;
                }
                // The marked-markets list gets a revision of its own beside the whole
                // projection's, exactly as the temporary blacklist has one: a view that draws only
                // that list must not be woken by any of the hundreds of other fields moving, and a
                // string hashed per notify is the shape that revision exists to replace.
                // Compared as the LIST its readers see, not as raw text: a core that re-spaces
                // or re-punctuates the same markets has changed nothing anyone draws, and waking
                // the dropdown for it is the cost this revision exists to avoid.
                let fav_moved = self.core_config.as_ref().is_none_or(|held| {
                    moon_core_settings::fav_markets_list(&held.fav_markets)
                        != moon_core_settings::fav_markets_list(&config.fav_markets)
                });
                if self.core_config.as_ref() != Some(&config) {
                    if self.core_config.as_ref().is_none_or(|held| {
                        held.manual.ignore_strat_sell_price != config.manual.ignore_strat_sell_price
                    }) {
                        self.ignore_sell_rev = self.ignore_sell_rev.wrapping_add(1);
                    }
                    self.core_config = Some(config);
                    self.core_config_rev = self.core_config_rev.wrapping_add(1);
                    if fav_moved {
                        self.fav_markets_rev = self.fav_markets_rev.wrapping_add(1);
                    }
                }
            }
            FeedMsg::CoreConfigEdit(event) => {
                match event {
                    CoreConfigEditEvent::Submitted(row) => {
                        let CoreConfigEditRow {
                            phase,
                            submitted_at_ms,
                            config,
                            touched,
                            mismatches: _,
                        } = *row;
                        // A retry of the SAME work keeps the last rejection it received, so a
                        // `NotApplied` that reached the UI on a previous attempt is not wiped by
                        // this attempt's own `Submitted`. A genuinely different edit is treated as
                        // fresh — the rule [`CoreConfigEditRow::mismatches`] states.
                        //
                        // Three conditions, and each answers a way the old whole-projection
                        // equality got it wrong:
                        //
                        // 1. The row must still be a LIVE edit. A `GaveUp` row describes work that
                        //    left the queue, and a later submission repeating the same values is a
                        //    new edit, not a retry of a dead one. This stops the dead verdict from
                        //    being INHERITED; it does not preserve it. There is one row per core
                        //    and this arm overwrites it, so a give-up is blanked by whatever is
                        //    submitted next — `mismatches` is what the toolbar renders, and the
                        //    expert settings window draws a banner off `phase == GaveUp` while
                        //    the row lasts. Giving a give-up a life of its own needs a second
                        //    slot, or a row per edit; neither is here.
                        // 2. The new mask must be CONTAINED in the old. A send's mask is the union
                        //    of everything queued and narrows as entries leave, so a batch whose
                        //    head was confirmed re-sends the rest under a smaller mask — still the
                        //    same work. Scope GROWING means a new user edit joined the batch, and
                        //    that starts fresh.
                        // 3. The two must agree WITHIN the new mask. The row's `config` is the
                        //    projection of the packet that went out, so its unnamed areas carry
                        //    whatever the core held when it was built: comparing those made a
                        //    trader's own change elsewhere, landing between two attempts, read as a
                        //    different edit and drop the notice.
                        let mismatches = self
                            .core_config_edit
                            .as_ref()
                            .filter(|existing| {
                                existing.phase == CoreConfigEditPhase::Pending
                                    && existing.touched.contains(touched)
                                    && touched.agrees_within(&existing.config, &config)
                            })
                            .and_then(|existing| existing.mismatches.clone());
                        self.core_config_edit = Some(CoreConfigEditRow {
                            phase,
                            submitted_at_ms,
                            config,
                            touched,
                            mismatches,
                        });
                    }
                    CoreConfigEditEvent::Resolved(CoreConfigEditResult::Confirmed) => {
                        self.core_config_edit = None;
                    }
                    CoreConfigEditEvent::Resolved(CoreConfigEditResult::NotApplied(rejection)) => {
                        if let Some(row) = self.core_config_edit.as_mut() {
                            row.mismatches = Some(rejection);
                        }
                    }
                    CoreConfigEditEvent::Resolved(CoreConfigEditResult::GaveUp) => {
                        if let Some(row) = self.core_config_edit.as_mut() {
                            row.phase = CoreConfigEditPhase::GaveUp;
                        }
                    }
                    CoreConfigEditEvent::Drained => {
                        self.core_config_drained_rev = self.core_config_drained_rev.wrapping_add(1);
                    }
                }
                // Unconditional: a `Pending -> GaveUp` transition repaints a per-cell notice
                // without moving any data revision of its own.
                self.core_config_edit_rev = self.core_config_edit_rev.wrapping_add(1);
            }
            FeedMsg::ProfitState(profit) => {
                if self.profit_state != Some(profit) {
                    self.profit_state = Some(profit);
                    self.profit_state_rev = self.profit_state_rev.wrapping_add(1);
                }
            }
            FeedMsg::RuntimeState(state) => {
                // The REPORT re-confirms the half even when the value repeats: after a reconnect
                // "the core still says started" is exactly the fact a control was missing.
                let changed = self.runtime_state != Some(state) || !self.runtime_state_confirmed;
                self.runtime_state = Some(state);
                self.runtime_state_confirmed = true;
                if changed {
                    self.runtime_state_rev = self.runtime_state_rev.wrapping_add(1);
                }
            }
            FeedMsg::CoreFeatures(features) => self.features = features,
            FeedMsg::MoonStreamer(report) => {
                if self.moon_streamer != report {
                    self.moon_streamer = report;
                    self.moon_streamer_rev = self.moon_streamer_rev.wrapping_add(1);
                }
            }
            FeedMsg::MoonStreamerSubscribers(text) => {
                if self.moon_streamer_subscribers.as_deref() != Some(&*text) {
                    self.moon_streamer_subscribers = Some(text);
                    self.moon_streamer_rev = self.moon_streamer_rev.wrapping_add(1);
                }
            }
            FeedMsg::RunStateForgotten | FeedMsg::CoreProcessRestarted => {
                self.strategy_rows_current = false;
                if matches!(msg, FeedMsg::CoreProcessRestarted) {
                    self.orders_confirmed = false;
                    self.report_caught_up = false;
                    self.operation_incarnation = NEXT_INCARNATION.fetch_add(1, Ordering::Relaxed);
                    self.assets = Default::default();
                    self.assets_stale = true;
                    self.assets_rev = self.assets_rev.wrapping_add(1);
                    self.transfer_assets = Default::default();
                    self.transfer_rev = self.transfer_rev.wrapping_add(1);
                }
                self.strategy_runtime_origin = None;
                self.strategy_snapshot_origin = None;
                self.strategy_schema_origin = None;
                // A process restart or market change invalidates both retained halves. The build
                // goes with them so an older process never inherits the newer one's controls.
                self.features = CoreFeatures::default();
                self.forget_moon_streamer();
                self.test_offer_version = None;
                self.test_offer_version_suffix = None;
                if self.runtime_state.take().is_some() || self.runtime_state_confirmed {
                    self.runtime_state_confirmed = false;
                    self.runtime_state_rev = self.runtime_state_rev.wrapping_add(1);
                }
                if self.strategies_running.take().is_some() || self.strategies_running_confirmed {
                    self.strategies_running_confirmed = false;
                    self.active_strategy_ids = None;
                    self.refresh_strategy_activity();
                    self.strategies_running_rev = self.strategies_running_rev.wrapping_add(1);
                }
                // Archived-trace answers are keyed by `ReportUID`, which is unique only within
                // one report database; the replacement process may answer from another one that
                // reissues the same numbers, so what was filed can no longer be told from stale.
                self.report_traces.clear();
                self.report_traces_order.clear();
                self.report_traces_rev = self.report_traces_rev.wrapping_add(1);
                self.report_traces_epoch = self.report_traces_epoch.wrapping_add(1);
                // The configuration and the report counters describe the departed process too, and
                // the gear popup seeds an editable draft from the first: keeping them would let an
                // OK press write the old instance's whole AutoStart page into its replacement. A
                // different MoonBot process must blank the manual block the same way, for the same
                // reason: the "never clear the projection across a reconnect" rule applies to
                // RECONNECTS only, never to a replacement instance signalled by this message.
                if self.core_config.take().is_some() {
                    self.ignore_sell_rev = self.ignore_sell_rev.wrapping_add(1);
                    self.core_config_rev = self.core_config_rev.wrapping_add(1);
                }
                // An edit in flight against the departed process can never be confirmed by its
                // replacement's echo, so its notice must not linger on screen.
                if self.core_config_edit.take().is_some() {
                    self.core_config_edit_rev = self.core_config_edit_rev.wrapping_add(1);
                }
                if self.profit_state.take().is_some() {
                    self.profit_state_rev = self.profit_state_rev.wrapping_add(1);
                }
                // The client is kept across a restart now, so `begin_connection_attempt` no longer
                // runs for one: the facts it drops for a replaced MoonBot that are this process's
                // own, and that no moonproto reset covers, go here. The API key and the exchange
                // quota may belong to another account after the restart; the feed asks about the
                // key again at Ready and the core republishes the quota. The order-line snapshots
                // link to the departed session's order uids; charts ask again per connection.
                if self.api_expiry.take().is_some() {
                    self.api_expiry_rev = self.api_expiry_rev.wrapping_add(1);
                }
                if self.api_quota.take().is_some() {
                    self.api_quota_rev = self.api_quota_rev.wrapping_add(1);
                }
                if !self.order_line_snapshots.is_empty() {
                    self.order_line_snapshots.clear();
                    self.order_line_snapshots_rev = self.order_line_snapshots_rev.wrapping_add(1);
                }
            }
            FeedMsg::StrategyRuntimeObserved(origin) => {
                self.strategy_runtime_origin = origin;
            }
            FeedMsg::StrategySnapshotObserved { saved, schema } => {
                self.strategy_snapshot_origin = saved;
                self.strategy_schema_origin = schema;
            }
            FeedMsg::StrategiesRunning(running, ids) => {
                let changed = self.strategies_running != Some(running)
                    || !self.strategies_running_confirmed
                    || self.active_strategy_ids != ids;
                self.active_strategy_ids = ids;
                self.strategies_running = Some(running);
                self.strategies_running_confirmed = true;
                if changed {
                    self.refresh_strategy_activity();
                    self.strategies_running_rev = self.strategies_running_rev.wrapping_add(1);
                }
            }
            FeedMsg::Endpoint(endpoint) => {
                if self.endpoint != Some(endpoint) {
                    self.endpoint = Some(endpoint);
                    self.sys_rev = self.sys_rev.wrapping_add(1);
                }
            }
            FeedMsg::SysStatus(mut sys) => {
                // moonproto clears the Compact mode on a hard reconnect and reports health with it
                // unset until the next Ping. The core did not change modes in that gap (a mode
                // change restarts its service), so an unset mode keeps the one this connection
                // last read: the badge does not blink, and the manual-order refusal keeps knowing
                // which markets the core cannot take. A replacement feed still starts from none
                // (`begin_connection_attempt`).
                if sys.extreme_memory_mode.is_none() {
                    sys.extreme_memory_mode = self.sys.extreme_memory_mode;
                }
                // Keep every timestamp: server aggregation selects the freshest core sample.
                // Metric identity excludes that timestamp; the warning sampler owns periodic
                // presentation, so a health ping does not wake unrelated backend observers.
                let metrics_changed = self.sys_stale || !self.sys.metrics_eq(&sys);
                self.sys_stale = false;
                self.sys = sys;
                if metrics_changed {
                    self.sys_rev = self.sys_rev.wrapping_add(1);
                }
            }
            FeedMsg::Problems(problems) => {
                // A full replace, matching what the protocol delivers: the new list IS the truth,
                // and a row missing from it is a row the core no longer confirms. Merging by kind
                // instead would keep resolved findings on screen forever, because nothing ever
                // announces a removal.
                //
                // Taken as sent, with no latch across connections. An earlier version carried
                // `supported` forward on the theory that a capability cannot lapse; the store's own
                // rule for every other per-core fact says otherwise, because a replacement feed can
                // point at a DIFFERENT MoonBot. Within one connection the projection already
                // latches where it should — see `problems_from_proto`, which reads a delivered
                // finding as proof of support even before the first full list.
                if self.problems != problems {
                    self.problems = problems;
                    self.problems_rev = self.problems_rev.wrapping_add(1);
                }
            }
            FeedMsg::Telegram(state) => {
                // A RECEIPT, not a content gate. MoonProto emits `TelegramUpdated` for every
                // snapshot it receives with no value comparison, and its guide allows an unchanged
                // reply and an old-step snapshot right after an action. The UI clears its "sent,
                // waiting" banner on a rev change, so gating on `!=` would hang that banner on a
                // successful refresh of unchanged state or a repeated identical wrong-code error.
                // Safe where `Problems` is not: this event is never a heartbeat.
                self.telegram = state;
                self.telegram_fresh = true;
                self.telegram_rev = self.telegram_rev.wrapping_add(1);
            }
            FeedMsg::TelegramStale => {
                // The snapshot is KEPT so the panel can render it muted; only its freshness dies.
                // An outgoing-bot request in flight dies with the link: nothing replays it.
                if self.service.telegram.note_lost() {
                    self.telegram_service_rev = self.telegram_service_rev.wrapping_add(1);
                }
                self.telegram_fresh = false;
                self.telegram_rev = self.telegram_rev.wrapping_add(1);
            }
            FeedMsg::Watchdog(state) => {
                // A receipt, like Telegram's: the block clears its "applying" state on the answer,
                // and an unchanged snapshot is still an answer. A `None` (older core, replaced
                // process) also ends the epoch, since its rows are gone with it.
                if state.is_none() {
                    self.forget_watchdog(true);
                }
                self.watchdog_fresh = state.is_some();
                self.watchdog = state;
                self.watchdog_rev = self.watchdog_rev.wrapping_add(1);
            }
            FeedMsg::WatchdogStale => {
                self.forget_watchdog(false);
            }
            FeedMsg::LinuxUpdate(state) => {
                // A receipt: an unchanged state is still the answer that makes it fresh again.
                // A newer revision supersedes the state a refusal was about (typically another
                // terminal started first), so the refusal stops covering the live progress.
                let old_revision = self.linux_update.as_ref().map(|s| s.revision);
                let new_revision = state.as_ref().map(|s| s.revision);
                if new_revision > old_revision {
                    self.linux_update_error = None;
                }
                self.linux_update_fresh = state.is_some();
                self.linux_update = state;
                self.linux_update_rev = self.linux_update_rev.wrapping_add(1);
            }
            FeedMsg::LinuxUpdateSent(sent) => {
                match sent {
                    Ok(request_id) => {
                        self.linux_update_pending = Some(request_id);
                        self.linux_update_last_request = Some(request_id);
                        self.linux_update_error = None;
                    }
                    Err(error) => {
                        self.linux_update_pending = None;
                        // The failed send is now the last request; a late answer to an earlier
                        // one must not overwrite what this failure says.
                        self.linux_update_last_request = None;
                        self.linux_update_error = Some(error);
                    }
                }
                self.linux_update_rev = self.linux_update_rev.wrapping_add(1);
            }
            FeedMsg::LinuxUpdateReply { reply_to, error } => {
                // Only the answer to this terminal's LAST request reports anything. Matched on the
                // last request rather than the wait: a lost link ends the wait first, and an answer
                // queued just behind it must still show its refusal.
                if self.linux_update_last_request == Some(reply_to) {
                    if self.linux_update_pending == Some(reply_to) {
                        self.linux_update_pending = None;
                    }
                    self.linux_update_error = (!error.is_empty()).then_some(error);
                    self.linux_update_rev = self.linux_update_rev.wrapping_add(1);
                }
            }
            FeedMsg::CoreUpdateSent(sent) => {
                self.core_update_sends = self.core_update_sends.wrapping_add(1);
                self.core_update_request = sent.ok();
                self.core_update_reply = None;
            }
            FeedMsg::CoreUpdateProgress(progress) => {
                self.core_update_progress = progress;
            }
            FeedMsg::CoreTestBuild(build) => {
                self.core_test_build = build;
            }
            FeedMsg::CoreOrderLines(snapshot) => {
                self.order_line_snapshots
                    .insert(snapshot.market.clone(), snapshot);
                self.order_line_snapshots_rev = self.order_line_snapshots_rev.wrapping_add(1);
            }
            FeedMsg::CoreUpdateReply { reply_to, error } => {
                // An answer to any older request describes an attempt the queue has closed.
                if self.core_update_request == Some(reply_to) {
                    self.core_update_reply = Some((reply_to, error));
                }
            }
            FeedMsg::ServiceRequest { action, sent } => {
                let domain = action.domain();
                if self.service.get_mut(domain).note_sent(action, sent) {
                    self.bump_service_rev(domain);
                }
            }
            FeedMsg::ServiceResult(result) => {
                if self.service.get_mut(result.domain).note_result(&result) {
                    self.bump_service_rev(result.domain);
                }
            }
            FeedMsg::Folders(folders) => {
                // Compared before adopting, like the diagnostics above: the tree is republished
                // whenever the strategies move, and an unconditional revision would rebuild the
                // window's whole strategy tree for a folder list that did not change.
                if self.folders != folders {
                    self.folders = folders;
                    self.folders_rev = self.folders_rev.wrapping_add(1);
                }
            }
            FeedMsg::ConnFault(fault) => {
                // A plain overwrite: the newest attempt is the one being explained, and the feed
                // emits this exactly once per terminal failure. No revision counter — see the
                // field's own note for why none of the four consumers needs one.
                self.fault = Some(fault);
            }
            FeedMsg::StartupStatus(startup) => {
                // Same shape as `SysStatus` above and for the same reason: retain every snapshot so
                // the panel reads the freshest figures, but bump the repaint signature ONLY when
                // the progress a reader can actually see changed. `progress_eq` also treats two
                // snapshots in the same terminal phase as equal, so a core that has finished
                // starting stops costing bumps entirely.
                let progress_changed = !self.startup.progress_eq(&startup);
                self.startup = startup;
                if progress_changed {
                    self.startup_rev = self.startup_rev.wrapping_add(1);
                }
            }
            FeedMsg::ReportSync(progress) => {
                self.report_caught_up = progress.is_none() && self.status == ConnStatus::Ready;
                self.report_sync = progress;
            }
            FeedMsg::HedgeMode(on) => {
                if self.hedge_mode != Some(on) {
                    self.hedge_mode = Some(on);
                    self.hedge_mode_rev = self.hedge_mode_rev.wrapping_add(1);
                }
            }
            FeedMsg::ApiExpiry(expiry) => {
                // Compare the ANSWER, not the receipt stamp: an unchanged key answered again six
                // hours later is not a change.
                let changed = self
                    .api_expiry
                    .is_none_or(|current| !current.answer_eq(&expiry));
                self.api_expiry = Some(expiry);
                if changed {
                    self.api_expiry_rev = self.api_expiry_rev.wrapping_add(1);
                }
            }
            FeedMsg::ApiQuota(left) => {
                // Compare the VALUE: the core republishes the same quota every few minutes, and a
                // rev bumped on receipt would wake every reader on an unchanged number.
                if self.api_quota != left {
                    self.api_quota = left;
                    self.api_quota_rev = self.api_quota_rev.wrapping_add(1);
                }
            }
            FeedMsg::ReconnectExpected(kind) => self.expect_engine_switch(kind),
            FeedMsg::EngineActions(results) => {
                self.settle_engine_switch(&results);
                // Counted here, not at the toast drain: the drain names the core by its display
                // name, while every Report panel must learn which core refused so it can drop
                // that core's selection and read again.
                let rejected = results
                    .iter()
                    .filter(|r| matches!(r.kind, crate::feed::EngineActionKind::ReportRowsRejected))
                    .count() as u64;
                self.report_rows_rejected = self.report_rows_rejected.wrapping_add(rejected);
                let stops = results
                    .iter()
                    .filter(|r| matches!(r.kind, EngineActionKind::MoveStopLoss { .. }))
                    .count() as u64;
                self.stop_moves_failed = self.stop_moves_failed.wrapping_add(stops);
                // A periodic request's answers are not news to toast; what they brought is
                // already in the state they refreshed.
                for result in results.into_iter().filter(|r| !r.kind.is_silent()) {
                    // A bulk entry cancellation fans out by market. Keep all destinations in
                    // one notification per refusal without coalescing unrelated account replies.
                    if let EngineActionKind::CancelMarketBuys { markets } = &result.kind {
                        if let Some(previous) = self.engine_actions.iter_mut().find_map(|r| match &mut r.kind {
                            EngineActionKind::CancelMarketBuys { markets } if r.error_msg == result.error_msg => Some(markets),
                            _ => None,
                        }) {
                            previous.push_str(", ");
                            previous.push_str(markets);
                            continue;
                        }
                    }
                    self.engine_actions.push_back(result);
                }
                while self.engine_actions.len() > MAX_ENGINE_ACTIONS {
                    self.engine_actions.pop_front();
                }
            }
            FeedMsg::ChartAlerts(updates) => {
                for u in updates {
                    match u {
                        ChartAlertUpdate::Upserted(row) => {
                            self.chart_alerts
                                .insert((row.market, row.obj_uid), row.blob);
                        }
                        ChartAlertUpdate::Deleted { market, obj_uid } => {
                            self.chart_alerts.remove(&(market, obj_uid));
                        }
                    }
                }
                self.chart_alerts_rev = self.chart_alerts_rev.wrapping_add(1);
            }
            FeedMsg::ChartText(rows) => {
                let mut changed = false;
                // The relay tracks one selected market per core. Rows from the previous selection
                // have no reader now; an empty snapshot clears them on deselection.
                let selected: HashSet<&str> = rows.iter().map(|row| row.market.as_str()).collect();
                if self
                    .chart_text
                    .keys()
                    .any(|market| !selected.contains(market.as_str()))
                {
                    self.chart_text
                        .retain(|market, _| selected.contains(market.as_str()));
                    changed = true;
                }
                for ChartTextRows {
                    market,
                    filter_lines,
                } in rows
                {
                    if self.chart_text.get(&market) != Some(&filter_lines) {
                        self.chart_text.insert(market, filter_lines);
                        changed = true;
                    }
                }
                if changed {
                    self.chart_text_rev = self.chart_text_rev.wrapping_add(1);
                }
            }
            FeedMsg::EntryPriceCorrections(corrections) => {
                self.file_entry_price_notices(corrections, std::time::Instant::now());
            }
            FeedMsg::ReportTraces {
                report_uid,
                outcome,
            } => {
                self.report_traces_rev = self.report_traces_rev.wrapping_add(1);
                let entry = ReportTracesEntry {
                    rev: self.report_traces_rev,
                    outcome,
                };
                if self.report_traces.insert(report_uid, entry).is_none() {
                    self.report_traces_order.push_back(report_uid);
                    while self.report_traces_order.len() > MAX_REPORT_TRACES {
                        if let Some(old) = self.report_traces_order.pop_front() {
                            self.report_traces.remove(&old);
                        }
                    }
                }
            }
            FeedMsg::ServerLog(lines) => {
                if !lines.is_empty() {
                    let pushed = lines.len() as u64;
                    // A batch larger than the raw cap clones only its newest lines into the raw
                    // ring. The formatted log still takes every line, then trims to `MAX_LOG`.
                    let raw_from = lines.len().saturating_sub(MAX_SERVER_LOG_RAW);
                    for (idx, l) in lines.into_iter().enumerate() {
                        if idx >= raw_from {
                            self.server_log_raw.push_back(l.clone());
                        }
                        // The server stamps its local wall clock. The UI ring sorts UTC instants;
                        // until ping measures the server offset, reception is our only UTC clock.
                        let utc_ms = self.time_offset.offset_secs.map_or(l.recv_ms, |offset| {
                            l.time_ms.saturating_sub(i64::from(offset) * 1000)
                        });
                        self.log.push_back(LogLine::core(utc_ms, l.msg));
                    }
                    if self.log.len() > MAX_LOG {
                        let drop = self.log.len() - MAX_LOG;
                        self.log.drain(0..drop);
                    }
                    if self.server_log_raw.len() > MAX_SERVER_LOG_RAW {
                        let drop = self.server_log_raw.len() - MAX_SERVER_LOG_RAW;
                        self.server_log_raw.drain(0..drop);
                    }
                    self.log_rev = self.log_rev.wrapping_add(1);
                    self.log_seq = self.log_seq.saturating_add(pushed);
                }
            }
            FeedMsg::News(mut news) => {
                // Stamp each item's terminal-receive time from the first sight of its id (the wire
                // carries none), then prune ids that dropped out of the ring so the map stays bounded.
                let now = now_unix_ms_i64();
                let mut live: HashSet<String> = HashSet::with_capacity(news.items.len());
                for item in &mut news.items {
                    let t = *self.news_seen_at.entry(item.id.clone()).or_insert(now);
                    item.recv_terminal_ms = Some(t);
                    live.insert(item.id.clone());
                }
                self.news_seen_at.retain(|id, _| live.contains(id));
                // Bump the repaint signature only when the reduced snapshot actually changed, so a
                // duplicate frame or an unchanged tags relay does not wake the panel.
                if self.news != news {
                    self.news = news;
                    self.news_rev = self.news_rev.wrapping_add(1);
                }
            }
            FeedMsg::CoreVersion {
                version,
                suffix,
                api_key,
            } => {
                self.api_key = Some(api_key);
                self.server_version = Some(version);
                self.server_version_suffix = suffix.clone();
                self.test_offer_version = Some(version);
                self.test_offer_version_suffix = suffix;
            }
            FeedMsg::CoreUpdateRejected(refusal) => {
                self.update_rejects = self.update_rejects.wrapping_add(1);
                self.last_update_refusal = Some(refusal);
            }
            FeedMsg::LogDeliveryIgnored(ignored) => {
                self.log_delivery_ignored = ignored;
            }
            FeedMsg::CoreRestartSent(Ok(request)) => {
                // Opened at the epoch the request left on, so only a drop AFTER it counts.
                self.restart = Some(CoreRestart {
                    request,
                    conn_epoch: self.conn_epoch,
                    sent_at: Instant::now(),
                });
            }
            FeedMsg::CoreRestartSent(Err(error)) => {
                // Never left this terminal: nothing to wait for, and the press must not look
                // accepted. A wait opened by an earlier press stays open.
                self.push_tracked_toast(EngineActionKind::CoreRestart, error);
            }
            FeedMsg::CoreRestartReply { request_uid, error } => {
                if self
                    .restart
                    .is_some_and(|restart| restart.refused_by(request_uid, &error))
                {
                    self.restart = None;
                    self.push_tracked_toast(EngineActionKind::CoreRestart, error);
                }
            }
            FeedMsg::KnownDexes(deployers) => self.deployers = deployers,
            FeedMsg::DexSwitchSent(to) => {
                // Opened at the epoch the switch left on, so only a drop AFTER it counts. A second
                // pick replaces the first wait: the core answers the latest request.
                self.dex_switch = Some(DexSwitchWait {
                    to,
                    conn_epoch: self.conn_epoch,
                    sent_ms: now_unix_ms_i64(),
                });
            }
            FeedMsg::DexSwitchRejected(reason) => {
                // Only while this terminal waits: outside a wait another terminal's refused switch
                // is no news to this one. The line names no client, so one refused during this
                // terminal's wait is taken as its answer; the core refuses the same open orders or
                // position for both, so the reason still holds for this core.
                if let Some(wait) = self.dex_switch.take() {
                    self.push_tracked_toast(
                        EngineActionKind::DexSwitch { deployer: wait.to },
                        reason,
                    );
                }
            }
            FeedMsg::CompactRestartOffer(coins) => {
                // Merged with an offer no window has shown yet, so a second edit adds its coins
                // instead of hiding the first edit's.
                let pending = self.restart_offer.get_or_insert_with(Vec::new);
                pending.extend(coins);
                pending.sort();
                pending.dedup();
            }
            // Identity, base-currency, and market wake-up messages are not routed into this store.
            // The build number above IS, which is why it sits in an arm of its own: it belongs to
            // one core's retained state, while a venue and a base currency belong to the session
            // manager's cross-core coordination.
            FeedMsg::Identity { .. }
            | FeedMsg::IdentityStale(_)
            | FeedMsg::RestartConfirmed
            | FeedMsg::CoreBase { .. }
            | FeedMsg::CoreMarket(_)
            | FeedMsg::SpotCurrencies(_)
            | FeedMsg::MarketDataChanged(_)
            | FeedMsg::MarketCatalogChanged
            | FeedMsg::ChartArchiveAnswered { .. }
            | FeedMsg::TradeSounds(_)
            | FeedMsg::TradeOpened { .. }
            | FeedMsg::TradeClosed { .. }
            // Stamped by the session, which owns the time axis (`push_tg_event`).
            | FeedMsg::TelegramEvents(_) => {}
        }
        if settles_restart {
            self.settle_restart(Instant::now());
            self.settle_dex_switch();
        }
    }

    /// Repaint whatever surface reads the track of `domain`: the observer block on `watchdog_rev`,
    /// the Remote block on `telegram_service_rev`.
    fn bump_service_rev(&mut self, domain: crate::feed::ServiceDomain) {
        match domain {
            crate::feed::ServiceDomain::Watchdog => {
                self.watchdog_rev = self.watchdog_rev.wrapping_add(1);
            }
            crate::feed::ServiceDomain::Telegram => {
                self.telegram_service_rev = self.telegram_service_rev.wrapping_add(1);
            }
        }
    }

    /// The observer snapshot stops describing the current session: muted — or dropped when
    /// `drop_snapshot` — its epoch over, and a pending observer request settled as lost.
    ///
    /// Idempotent, so every non-Ready status may call it: a backoff of Connecting messages moves
    /// the epoch and the revision only on the first one.
    ///
    /// Args:
    ///     drop_snapshot: Whether the snapshot itself goes too (a replaced process), rather than
    ///         staying on screen muted (a dropped link).
    fn forget_watchdog(&mut self, drop_snapshot: bool) {
        // Only a CURRENT snapshot ends an epoch: a stale one already ended its own when it went
        // stale, and a replacement feed passes through a non-Ready status first, so counting the
        // drop as well would move the epoch twice for one session change.
        let ended = self.watchdog_fresh;
        let mut changed = self.service.watchdog.note_lost();
        if ended {
            self.watchdog_epoch = self.watchdog_epoch.wrapping_add(1);
            self.watchdog_fresh = false;
            changed = true;
        }
        if drop_snapshot && self.watchdog.take().is_some() {
            changed = true;
        }
        if changed {
            self.watchdog_rev = self.watchdog_rev.wrapping_add(1);
        }
    }
}

#[cfg(test)]
/// Checks for the balance trust classifier every UI surface reads through.
mod tests;
