//! Live backend that owns one Moonbot core connection and its MoonProtoBeta event loop.
//!
//! Flow: event-driven. `MoonEventSink` wakes the backend thread after an actual event; market data
//! remains in an immutable read-model snapshot, and only a lightweight signal reaches this module.
//!
//! `run()` is the main event loop; commands live in [`commands`], persistent market assignment in
//! [`market_role`], pure moonproto-to-terminal converters in [`convert`], and dirty-market
//! calculation in [`dirty`].

mod alive_map;
mod client_slot;
mod loop_helpers;
mod publish_gate;
mod run_guards;
mod strategy_publish;

use alive_map::{AliveAction, alive_map_action};
pub(crate) use client_slot::connection_target;
use client_slot::{ClientSlotGuard, RunStateSeen};
use loop_helpers::{
    closed_row_uid, hex_dump, listed_names, should_publish_assets, tg_opened, trace_field_indices,
};
use publish_gate::{
    ORDER_LINES_PERIOD, ORDERS_TABLE_PERIOD, OrderDebts, OrdersPublish, order_waits,
};
pub(super) use run_guards::RequalifyStrategies;
pub(in crate::feed) use run_guards::{EndpointUnusable, KeyUnreadable, NeverOperational};
use run_guards::{StrategyReconnect, reconnect_is_operational, run_failed, startup_poll_settled};
use strategy_publish::{
    apply_strategy_delivery_ack, record_strategy_edit_resolution, strategy_db_export_due,
    strategy_edit_sig,
};

use super::strategies;

mod account_reconciliation;
mod archive_probe;
mod automation_origin;
mod beside;
mod capture;
mod client_settings;
mod commands;
mod compact_expand;
mod market_probes;
// The format a new strategy is sent in; the automation create stamps through it too.
pub(crate) use commands::revision_stamp;
pub(crate) use moon_strategy_ops::wire;
mod convert;
mod deadline;
mod default_settings;
mod dex_switch;
mod dirty;
mod identity_refresh;
mod linux_update;
mod market_role;
pub(crate) mod parked;
mod pending_turns;
mod ping_clock;
mod report_sync;
mod service;
mod shared_config;
mod shared_config_diag;
mod stale;
mod startup_watchdog;
mod telegram;
mod temp_blacklist;
#[cfg(test)]
mod tests;
mod trace_backfill;
mod ui_trace_asks;
mod watchdog;

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, sync_channel};
use std::time::{Duration, Instant, SystemTime};

use moon_core_settings::{CoreConfigEditEvent, core_config_from_proto};
use moonproto::state::{
    AccountEvent, MarketHistorySizing, OrderEvent, ServiceSettingsState, SettingsEvent, StratEvent,
    StrategyEditStatus,
};
use moonproto::{
    ClientConfig, ConnectConfig, Event, InitConfig, InitialStrategies, LifecycleEvent, MoonClient,
    MoonEventSink, MoonStateSnapshot, ReportAliveMapOutcome, ReportAliveMapTicket, ReportEvent,
    ReportSyncCheckpoint, ReportSyncComplete, TransportMode,
};

use super::assets::{
    WalletArrivals, balance_identity, build_assets, build_transfer_assets, cached_market_names,
};
use super::exit_fills::ExitFillTracker;
use super::strategies::{
    alert_params, build_schema_model, detect_strat_name, fmt_field, schema_default_fields,
    strat_db_dump, strat_field_bool, tg_detect,
};
use super::{
    ChartTextRows, ConnStatus, CoreLogLine, CoreStartupStatus, CoreTgEvent, CoreTimeOffsetStatus,
    DetectRow, ExchangeId, FeedMsg, FeedTx, LatestMarketRole, SharedMoonClient, StrategyEditPhase,
    StrategyEditResolution, StrategyEditResult, StrategyEditRow, StrategyEditSnapshot, StrategyRow,
};
use crate::config::{ServerConfig, TransportVersion};
use crate::db::order_traces::{AskSink, TraceDbMsg};
use crate::db::{DbMsg, ReportTx};
use crate::session::core_time_offset::OffsetSource;
use crate::util::{now_unix_ms as now_ms, now_unix_ms_i64 as now_ms_i64};
use moon_strategy_ops::fields::{strat_display_name, strat_kind_name};

/// How often a still-starting core's startup snapshot is read.
///
/// Fast enough that the progress figure visibly advances, slow enough that the store's own
/// whole-second gate on `elapsed_ms` dominates it rather than the other way round. It costs nothing
/// on a settled core: the poll is gated on the core still coming up. If MoonProto publishes more
/// slowly than this, the extra reads simply return the same snapshot and
/// `CoreStartupStatus::progress_eq` suppresses the send — the cadence can be too fast, never wrong.
const STARTUP_POLL: Duration = Duration::from_millis(500);

use account_reconciliation::{
    AccountReconciliation, BALANCE_TRACE_LEVEL, balance_refresh_log_window,
};
pub(in crate::feed) use client_settings::ClientSettingsSequence;
pub(in crate::feed) use commands::ChartTextWanted;
use commands::{CommandDrain, LocalStratEdits, PlacementGuard, drain_commands};
pub(in crate::feed) use convert::order_market_display;
use convert::{
    build_captured_rows, build_snapshot_rows, client_settings_from_proto, core_features_from_proto,
    core_test_build_from_proto, core_update_progress_from_proto, license_state_from_proto,
    moon_streamer_from_proto, order_finals, overlay_captured_rows, profit_state_from_proto,
    runtime_state_from_proto, settings_event_snapshot, sys_status_from_proto, telegram_from_proto,
};
pub use convert::{percentage_stop_price, percentage_take_price};
use deadline::CoalescedDeadline;
pub(in crate::feed) use default_settings::default_core_settings;
pub(crate) use dirty::market_dirty_from_events;
pub(in crate::feed) use market_role::MarketRoleState;
pub(super) use shared_config::LiveSharedConfig;
use startup_watchdog::{StartupStalled, StartupWatchdog};

/// Combines the snapshot with the last event turn, replaying only earlier turns separately.
pub(crate) fn coalesced_order_rows(
    mut rows: Vec<crate::feed::OrderRow>,
    mut captured_turns: Vec<Vec<crate::feed::OrderRow>>,
    finals: Vec<crate::automation::order_trace::OrderFinal>,
) -> crate::feed::OrderRows {
    // An empty last turn marks a newer snapshot-only update and intentionally overlays nothing.
    // The overlaid turn is ingested once through the complete rows, including its evictions.
    if let Some(last) = captured_turns.pop() {
        overlay_captured_rows(&mut rows, last);
    }
    crate::feed::OrderRows {
        rows,
        captured_turns,
        finals,
        round_trip_fee_pct: None,
    }
}

/// Hand changed automation proofs to their readers: the connection proof to the client
/// slot the session's automation reads, the runtime proof to the store as
/// `FeedMsg::StrategyRuntimeObserved`.
fn publish_automation_proofs(
    changed: automation_origin::Changed,
    proofs: &automation_origin::ProofLifecycle<crate::automation::ConnectionOrigin>,
    slot: &SharedMoonClient,
    tx: &FeedTx,
) {
    if changed.origin {
        slot.set_automation_origin(
            proofs
                .origin()
                .filter(|origin| origin.has_market_identity())
                .cloned(),
        );
        let _ = tx.send(FeedMsg::StrategySnapshotObserved {
            saved: proofs.saved().cloned(),
            schema: proofs.schema().cloned(),
        });
    }
    if changed.runtime {
        let _ = tx.send(FeedMsg::StrategyRuntimeObserved(proofs.runtime().cloned()));
    }
}

/// Run one core's live MoonProto event loop until shutdown or a terminal connection error.
///
/// Each published balance uses the venue and currency from the same snapshot.
///
/// Publishes account snapshots and lifecycle state through `tx`, consumes commands from `cmd_rx`,
/// exposes the active client through `client_slot`, and applies the retained `market_role` for this
/// connection attempt. Returns an error when setup or the live loop cannot continue; dropping the
/// internal guard clears the shared client slot.
///
/// Args:
///     server: Core configuration containing the exported MoonBot key.
///     chart_memory_percent: Retained market-history budget for the MoonProto client.
///     tx: Account-plane channel, including the decoded endpoint and lifecycle updates.
///     cmd_rx: Commands directed to this core.
///     wake_tx: Coordinator wake sender.
///     wake_rx: Feed wake receiver.
///     reports: Optional report-database channel.
///     client_slot: Shared active-client slot cleared when this attempt ends.
///     client_settings_sequence: Reconnect-safe manual-settings sequence.
///     shared_config_sequence: Reconnect-safe safe-share configuration sequence.
///     market_role: Market-provider role retained between attempts.
///     latest_market_role: Latest successfully queued role, independent of the bounded backlog.
///     chart_text: Last requested overlay market, retained between attempts like `market_role`.
///
/// Returns:
///     Success after orderly shutdown, or the terminal setup/live-loop error.
///
/// Errors:
///     Returns [`KeyUnreadable`] when the configured key cannot be decoded; otherwise an error
///     when the client cannot connect, or the event loop fails.
pub(super) fn run(
    server: &ServerConfig,
    chart_memory_percent: u16,
    tx: &FeedTx,
    cmd_rx: &Receiver<crate::feed::QueuedCmd>,
    wake_tx: &Sender<()>,
    wake_rx: &Receiver<()>,
    reports: Option<&ReportTx>,
    client_slot: SharedMoonClient,
    client_settings_sequence: &mut ClientSettingsSequence,
    shared_config_sequence: &mut LiveSharedConfig,
    market_role: &mut MarketRoleState,
    latest_market_role: &LatestMarketRole,
    chart_text: &mut ChartTextWanted,
) -> anyhow::Result<()> {
    let _ = tx.send(FeedMsg::Status(ConnStatus::Connecting));
    // Read once per client: the switch is set before any feed starts and never cleared.
    let station = crate::feed::station::profile();
    // The account path — orders, balances, run state, Assets: a terminal's, and the Mini App
    // station's; the light station runs none of it.
    let account = station.is_none_or(crate::feed::station::Profile::runs_account);
    market_role.begin_client();
    chart_text.begin_client();
    let mut market_probes = market_probes::MarketProbes::default();

    // 1. Decode the key into master/MAC keys and its suggested network.
    let raw = server.key.expose();
    let Some(info) = moonproto::parse_key_info(raw) else {
        let empty = raw.trim().is_empty();
        let _ = tx.send(FeedMsg::ConnFault(convert::key_fault(empty)));
        return Err(KeyUnreadable { empty }.into());
    };

    // 2. Derive the endpoint from the key, which embeds host and port, with the row's hand-typed
    //    override laid over it; the transport mode, too, is only seeded by the key, and a
    //    configured one wins (see `connection_target`). An override that is not an address is
    //    reported, never quietly replaced by the key's: the user typed it to stop dialing that.
    let Ok(endpoint_override) = crate::config::parse_endpoint_override(&server.endpoint_override)
    else {
        let _ = tx.send(FeedMsg::ConnFault(convert::endpoint_fault(false)));
        return Err(EndpointUnusable { unresolved: false }.into());
    };
    let (target, transport) = connection_target(
        info.network.as_ref(),
        server.transport,
        endpoint_override.as_ref(),
    );
    // A host name blocks here on the system resolver; this is the core's own feed thread.
    let Ok(resolved) = target.resolve() else {
        let _ = tx.send(FeedMsg::ConnFault(convert::endpoint_fault(true)));
        return Err(EndpointUnusable { unresolved: true }.into());
    };
    let endpoint = resolved.endpoint;
    let port = endpoint.port;
    let host = resolved.client_host;
    // The resolver above can block for seconds, and a Save in the meantime respawns this core on
    // a NEW thread and drops this one's receiver. A thread that wakes up superseded must stop here,
    // before it builds a client and dials the core with the old address and the same key.
    if tx.send(FeedMsg::Endpoint(endpoint)).is_err() {
        return Ok(());
    }
    // Name the core, never its address: the endpoint still reaches the UI through `FeedMsg::
    // Endpoint` for Core Status, but a log file is shared far more casually than a screen is.
    log::info!(
        "live connect {} market={} transport={transport:?}",
        crate::feed::core_label(server.id),
        server.market
    );

    let client_cfg = crate::feed::station::with_application(
        ClientConfig::new(host, port, info.keys.master_key, info.keys.mac_key)
            .with_transport_mode(transport),
    );
    // The station charts nothing and elects no provider: the smallest rings. The light station
    // also drops the periodic market-list and tag refresh — the Init steps still load the catalog
    // once; the Mini App's keeps it, since its balances are priced from those ticks.
    let client_cfg = match station {
        Some(profile) => {
            let compact = client_cfg.with_market_history(MarketHistorySizing::Compact);
            if profile.runs_account() {
                compact
            } else {
                compact.with_refresh(moonproto::RefreshConfig {
                    update_markets_every: None,
                    check_tags_every: None,
                })
            }
        }
        None => client_cfg.with_market_history(MarketHistorySizing::auto_with_budget_percent(
            chart_memory_percent,
        )),
    };

    // 3. Initialize WITHOUT market subscriptions. The coordinator assigns the core's market role
    //    via SetMarket after learning its exchange (Identity) and electing a provider. Only ONE
    //    core per exchange and account currency calls subscribe_all_trades; the others publish
    //    account data only. This fetches each group's trades once instead of once per core. A
    //    group of Compact cores alone is split instead: each core that owns markets keeps only
    //    those (subscribe_trades_for), and one that owns none stays account-only.
    //    initial_strategies IS REQUIRED, or initialization hangs after Connected.
    //    Whether the core sends its log at all is the user's `log_delivery` (Connections). The
    //    station never asks for it — the clock offset comes from the Ping (`ping_clock`) and it
    //    keeps no journal; a core older than the request keeps sending, and its event filter
    //    drops the lines.
    let init = InitConfig {
        initial_strategies: Some(InitialStrategies::new(0, Vec::new())),
        subscribe_logs: server.feed.log_delivery && station.is_none(),
        ..Default::default()
    };

    // `connect` is nonblocking; bound the transport/authorization phase before the per-step Init
    // deadlines and the terminal-owned startup watchdog take over.
    let event_wake_tx = wake_tx.clone();
    let (event_sink, event_queue) = MoonEventSink::queue_with_waker(move || {
        let _ = event_wake_tx.send(());
    });
    // The client's own threads are named `mp-N`, apart from this `feed-N` thread (#1081).
    let client = Arc::new(crate::util::thread_name::spawning_as(
        &format!("mp-{}", server.id),
        || {
            MoonClient::connect_with_sink(
                client_cfg,
                ConnectConfig::new(init).with_connect_timeout(Duration::from_secs(15)),
                event_sink,
            )
        },
    )?);
    let client_epoch = client_slot.set(Some(client.clone()));
    let _client_slot_guard = ClientSlotGuard {
        slot: client_slot.clone(),
        tx,
    };
    let _ = tx.send(FeedMsg::MarketCatalogChanged);

    // Whether an open-row check has STARTED since this feed last asked for one. An
    // `OpenRowsCheckComplete` names only its ids, not the request it answers, so a completion of a
    // check that started before a reconnect can be read after the reconnect restarted the walk —
    // and, when nothing changed, it carries exactly the new walk's first page. Only a check the
    // library began after the latest request may move the walk on (#742).
    let mut open_rows_check_started = false;
    // Catch-up progress for the status bar, published only while the replica is written.
    let mut report_sync = report_sync::ReportSyncTracker::default();
    // Typed report-database replica: declare catch-up as soon as the writer knows where it starts
    // (`report_sync::writer_pending`). That is at once when the writer is already running. During
    // a start it is not: the writer waits for the replica's integrity check, and this thread must
    // not wait with it — it leaves a wake behind and declares from the loop below. `true` while
    // the writer has not opened the replica: the declaration is owed for as long, and nothing
    // that tells the UI about a fact the writer is meant to store may go out, whether or not
    // this core replicates its reports.
    let mut report_writer_pending = false;
    if let Some(sink) = reports {
        report_writer_pending = report_sync::writer_pending(&client, sink, server);
        if report_writer_pending {
            let wake = wake_tx.clone();
            sink.wake_when_started(move || {
                let _ = wake.send(());
            });
        }
    }

    let mut identity_sent = false;
    let mut last_base_sent: Option<String> = None;
    // The Hyperliquid book last published (#855). Compared rather than latched: a later handshake
    // on the same client may name another book.
    let mut last_market_sent: Option<crate::venue::market::CoreMarket> = None;
    // Address of the `ServerInfo` the book was last read from. The read allocates the deployer
    // name, so it runs only when the answer was replaced, not on every pass.
    let mut market_read_from: Option<usize> = None;
    // The spot currencies last published (MoonBot 7.73 N11). Read with the book, from the same
    // replaced answer, and compared for the same reason.
    let mut last_spot_sent: Option<Vec<String>> = None;
    let mut deployers = dex_switch::DeployerPublisher::default();
    // Tracked separately from `identity_sent`: the two facts come from one payload but are gated
    // on different fields, so one can be publishable while the other is not.
    let mut version_sent = false;
    // Withholds the build from a `ServerRestart` until MoonProto confirms the new process's
    // identity with `Event::IdentityUpdated`; see `publish_gate::RestartIdentity`.
    let mut restart_identity = publish_gate::RestartIdentity::default();
    // The automation proofs; see `automation_origin`. While AI access is off none is minted, so
    // nothing below publishes one.
    let mut automation_proofs = match station {
        Some(_) => automation_origin::ProofLifecycle::default(),
        None => automation_origin::ProofLifecycle::for_kept_client(),
    };
    let mut strategy_reconnect = StrategyReconnect::default();
    let mut saved_snapshot_pull = automation_origin::SavedSnapshotPull::Idle;
    // Which run-state halves the MoonBot instance CURRENTLY on the other end has reported.
    //
    // Not "has the terminal ever seen them": MoonProto keeps its retained state across a server
    // restart, so the snapshot can hold a previous instance's answer, and the reconnect republish
    // must not pass that off as this one's. Reset by `LifecycleEvent::ServerRestart`.
    let mut run_state_seen = RunStateSeen::default();
    // The order table's publication throttle. One value, not an `Instant` plus a `bool`: the
    // loop below sleeps on the earliest of every deadline it owns, so "is it due" and "how long
    // until it is" have to come from the same state, or the two answers drift. See `deadline.rs`.
    // `idle_since`, not `new`: the table starts life up to date, and arming the cooldown here
    // keeps the first publication of a connection where it has always been rather than one
    // interval earlier.
    let mut orders_table = CoalescedDeadline::idle_since(ORDERS_TABLE_PERIOD, Instant::now());
    // A settings change can publish a table before the new connection supplies any orders.
    let mut order_snapshot_pending = false;
    let mut orders_lines = CoalescedDeadline::new(ORDER_LINES_PERIOD);
    let mut pending_turns = pending_turns::PendingTurns::default();
    // One per order that ended since the last publication, so bounded by the orders like the turns.
    let mut pending_finals = Vec::new();
    // Latched while the client has no state snapshot to build order rows from, so the condition is
    // reported once per episode instead of on every turn.
    let mut snapshotless_orders = false;
    let mut last_strats = Instant::now();
    // Assets snapshot rate cap: minimum 1 s between publishes while the Assets view is active,
    // otherwise 5 s. Publication still requires a domain event; this is not a periodic timer.
    let mut last_assets = Instant::now();
    let mut market_names_cache = None;
    // The account the retained balances belong to while the core confirms its identity again.
    let mut last_balance_identity = None;
    let mut waiting_for_balance = false;
    // Coalesced repair requests for account changes that need a fresh balance or wallet snapshot,
    // plus the recurring API-key expiration poll.
    let mut account_reconciliation = AccountReconciliation::new(Instant::now());
    let mut trade_sounds = crate::feed::trade_sound::TradeSoundState::default();
    // Both station profiles archive traces, but only a terminal observes exit executions.
    let mut exit_fills = if station.is_none() && server.feed.orders && server.feed.reports {
        crate::db::exit_fills::sink().map(|sink| (ExitFillTracker::new(server.uid), sink))
    } else {
        None
    };
    // Window for logging Balance events after our refresh, used to diagnose phantom Assets entries.
    let mut balance_refresh_log_until: Option<Instant> = None;
    // Transfer-assets cursor: publish only when the revision changes (request/response).
    let mut last_transfer_rev: u64 = u64::MAX;
    // When each wallet list last arrived. A publish carries all three lists, so each needs its
    // own time: only the wallets the core has just answered are re-dated.
    let mut wallet_arrivals = WalletArrivals::default();
    // Strategy-export cursors: schema revision plus the contents/checked signature. Publish only
    // changes because strategy fields are expensive and need not be sent every second.
    let mut last_schema_rev: u64 = u64::MAX;
    let mut last_strat_sig: u64 = u64::MAX;
    let mut waiting_for_strategy_rows = false;
    // The checked strategies' whitelist coins this client last saw confirmed; a Compact core is
    // asked to load new ones when the set gains a coin (`compact_expand`).
    let mut whitelist_watch = compact_expand::WhitelistWatch::default();
    // Whether the core runs Compact, kept across the Ping-less gap after a hard reconnect.
    let mut compact_flag = compact_expand::CompactFlag::default();
    // The mode last handed to the station's recorders, so only a change is sent.
    let mut compact_published: Option<bool> = None;
    // Folder-tree cursors. Two of them because the tree moves for two independent reasons: the core
    // versions it whenever a folder is created or deleted, and the folders the STRATEGIES imply
    // change whenever a strategy's path does — which the version does not see.
    let mut last_folders_version: i64 = i64::MIN;
    // Seeded with the digest of an EMPTY tree, which is what a core reports before it has said
    // anything: `u64::MAX` would make the first pass publish that nothing-yet as a change.
    let mut last_folders_digest: u64 = 0;
    // Strategy-edit publish cadence, independent of the 1 Hz strategies gate below. The retained
    // latch is set on ANY edit event and cleared only once a publish actually goes out, so a
    // resolution arriving inside the 250 ms shadow of the previous publish is delayed, never
    // dropped, by the rate limit. Resolutions carry their exact snapshots from ActiveLib.
    let mut last_strat_edit_pub = Instant::now();
    let mut last_strat_edit_sig: u64 = 0;
    let mut strat_edit_publish_pending = false;
    let mut pending_strat_edit_notes: Vec<StrategyEditResolution> = Vec::new();
    let mut last_strat_db_generation: Option<(u64, u64)> = None;
    let mut pending_strat_db_delivery: Option<((u64, u64), Receiver<bool>)> = None;
    let mut strat_db_retry_due = false;
    // strat_db: per-kind defaults for dump normalization, a 30-second timestamp heuristic for
    // `origin=local`, and the flag for the first set published by this run, whose origins can
    // predate the run. Recent remote changes can look local, delayed local echoes can look remote,
    // and an internal reconnect does not reset the first-set flag; a restarted core does.
    let mut strat_schema_defaults: std::collections::HashMap<
        u8,
        Vec<(String, moonproto::FieldValue)>,
    > = std::collections::HashMap::new();
    let mut local_strat_edits = LocalStratEdits::new();
    // Shadow full-list syncs already accepted by MoonProto's asynchronous runtime queue. Its
    // public snapshot can lag these commands, so conditional destructive actions check both.
    let mut strategy_placements = PlacementGuard::new();
    let mut selection_guard = commands::SelectionGuard::default();
    let mut report_tickets = commands::ReportRowTickets::default();
    // Stop-loss moves waiting for the core's receipt. A local of this attempt like `pending_alive`:
    // the tickets belong to the client that issued them.
    let mut stop_moves = crate::feed::trade::StopMoves::new(tx.clone());
    let mut strat_db_initial = true;
    // Last HyperLiquid quota written to `channels.hl_limit`, so the channel reports the value the
    // snapshot HOLDS and not only the moments it changes. `None` means nothing written yet.
    let mut hl_last_logged: Option<Option<u64>> = None;
    // Whether this core process has sent an observer snapshot to this run; reset when moonproto
    // drops the observers on `SessionReset`. A reconnect asks for a fresh one only then: a core too old for the service API would never answer, and a core
    // whose observer block nobody opened has no surface waiting for one — the expert window asks
    // for itself when it opens the block.
    let mut watchdog_seen = false;
    // The core's temporary blacklist: what the UI was last told, what the diagnostic channel last
    // wrote, and the test that tells an edit from a countdown.
    let mut temp_blacklist = temp_blacklist::TempBlacklistPublisher::new();
    // The catch-up whose alive map this feed is waiting for, paired with its request ticket.
    // A `run()` local on purpose: a hard drop ends this loop and discards it, and the next `run()`
    // re-syncs from the writer's durable start state and reconciles again. Hoisting it into the
    // shared sink would let a stale completion outlive the connection that produced it.
    let mut pending_alive: Option<(ReportAliveMapTicket, ReportSyncComplete)> = None;
    // Archived order traces. EVERY `request_traces` this connection sends goes through one paced
    // queue — a window's ask, a row that just closed, the startup backfill — and the writer of the
    // local trace store is the one that says what is still unknown, answering through
    // `trace_ask_rx`. Locals of this attempt like `pending_alive`: a reconnect starts the queue
    // empty, and MoonProto fails what was in flight on its own.
    let mut trace_asks = ui_trace_asks::UiTraceAsks::new(tx);
    let trace_sink = crate::db::order_traces::sink();
    let (trace_ask_sink, trace_ask_rx) = AskSink::new(wake_tx.clone());
    // Field indices of `ReportUID` and `CloseDate`, resolved once per schema revision as the
    // protocol asks, never by name per row.
    let mut trace_fields: Option<(u16, u16)> = None;
    // Per-feed memory of open report rows, so a partial closing upsert can be completed into
    // a print capture — see `capture::CaptureTracker`.
    let mut capture: Option<capture::CaptureTracker> = None;
    // File writer for this core's server log (logs/<date>_<core>.log), with daily rotation. Write
    // on the FEED THREAD rather than the UI thread because log volume is high and the UI must not
    // wait for disk. Only an in-memory copy reaches the UI for live viewing and search.
    let mut log_writer = crate::applog::DatedWriter::new(&server.name);
    let _log_interval = crate::problem_report::runs::note_log_file(server.uid, &server.name);
    let mut events = Vec::new();
    let mut lifecycle_events = Vec::new();
    // A fresh client's first market list can report every market as new (a price row or a
    // listing notice before it flags a refresh), so turnover counts only once this client has
    // applied a list before the current batch.
    let mut turnover_armed = false;
    let mut force_market_sample = false;
    // Latest lifecycle state, and whether this core has already failed one API-key check: an older
    // MoonBot never answers that method, and a warn per retry for the life of the session would be
    // noise. The first failure is worth seeing; the rest are not.
    let mut is_ready = false;
    // The exchange host this core shares an address with this process on, and the note of it to the
    // request gate while the core is connected: one that is not may have been shut down, and nothing
    // here tells that from a lost link.
    let mut beside_host = None;
    let mut core_beside = None;
    // When the connection last became operational, `None` while it is not: the gate a live action
    // in the command queue must pass (`stale`) so one that waited out an outage is not delivered.
    let mut ready_since: Option<Instant> = None;
    let mut api_expiry_failed_before = false;
    // Per-connection clock offset, sampled from the core's Ping on its own deadline whatever the
    // feed's flags say; see the sampling step at the end of the loop and `note_ready` at Ready.
    // A verdict about the log request belongs to the connection that reached it: cleared here and
    // again at every Ready, since an in-run reconnect may land on a core that was upgraded.
    let _ = tx.send(FeedMsg::LogDeliveryIgnored(false));
    let log_delivery_off = !server.feed.log_delivery && station.is_none();
    let mut log_delivery_ignored = false;
    let mut ping_clock = ping_clock::PingClock::new(Instant::now());
    let mut alerts_after_ping = false;
    // The offset in force, read once per connection: one indexed row from the replica the writer
    // keeps. Without a report sink nothing is stored for this core and nothing would be adopted
    // into the axis anyway (the adoption below is gated on the same sink). A read that fails
    // starts from `None`, which only means the first adoption is compared with nothing — the
    // writer still skips a value equal to the stored one.
    // The segment's start rides along: a confirmation re-publishes it unchanged, so the report axis
    // the UI builds from this status (`report_axis`, whose segment starts at `observed_at_utc`)
    // does not move — a moved axis re-queries the Report and resets Analytics.
    let mut segment_start_ms: Option<i64> = None;
    if reports.is_some() {
        let stored = crate::db::open_reader()
            .ok()
            .and_then(|conn| crate::db::latest_segment(&conn, server.uid));
        ping_clock.seed(stored.map(|(offset, _)| offset));
        segment_start_ms = stored.map(|(_, from_utc)| from_utc.saturating_mul(1_000));
    }
    // Startup telemetry is POLLED, not pushed: MoonProto publishes it as a passive snapshot behind
    // a lock at its own bounded rate, so nothing wakes us when it advances. `startup_sent` is the
    // last snapshot that actually left, so the send gate compares against what the store holds
    // rather than re-sending an unchanged one.
    let mut last_startup = Instant::now();
    let mut startup_sent: Option<CoreStartupStatus> = None;
    // Whether MoonProto has finished this client's one-time initialization, and the clock that
    // gives up when it never does. Both exist because `Connected { fresh: false }` does NOT mean
    // "already initialized" — see `reconnect_is_operational`, which owns that rule and the reason
    // for it.
    let mut init_completed = false;
    let mut history_clock = client_slot
        .history
        .as_ref()
        .map(|history| history.begin_client());
    let mut startup_watchdog = StartupWatchdog::default();
    // Stamps each `Submitted` row's wall-clock time (the shared-config writer has none of its own)
    // and forwards the batch as `FeedMsg::CoreConfigEdit`. Returns `false` on a closed channel, the
    // same break-on-send-error idiom every other publication in this loop follows.
    let send_core_config_events = |batch: Vec<CoreConfigEditEvent>| -> bool {
        for event in batch {
            let event = match event {
                CoreConfigEditEvent::Submitted(mut row) => {
                    row.submitted_at_ms = now_ms_i64();
                    CoreConfigEditEvent::Submitted(row)
                }
                other => other,
            };
            if tx.send(FeedMsg::CoreConfigEdit(event)).is_err() {
                return false;
            }
        }
        true
    };
    loop {
        // The report catch-up the writer could not place when this feed started: one lock read
        // per pass until the writer's wake arrives, nothing afterwards.
        if report_writer_pending {
            if let Some(sink) = reports {
                report_writer_pending = report_sync::writer_pending(&client, sink, server);
            }
        }
        let stop_failures = stop_moves.poll(&client, server.id);
        if !stop_failures.is_empty() && tx.send(FeedMsg::EngineActions(stop_failures)).is_err() {
            return Ok(());
        }
        // `SetMarket` contains complete desired state; the other coordinator commands are deltas
        // or actions. A closed channel means the coordinator has exited, so disconnect.
        let mut orders_mutated = false;
        let mut problems_relist = false;
        let mut core_config_events = Vec::new();
        // Trace asks from windows: queued ahead of the backfill and sent below at the pacer's rate.
        let command_drain = drain_commands(
            cmd_rx,
            tx,
            &client,
            server,
            latest_market_role,
            market_role,
            &mut force_market_sample,
            &mut orders_mutated,
            &mut problems_relist,
            &mut local_strat_edits,
            &mut strategy_placements,
            &mut selection_guard,
            client_settings_sequence,
            shared_config_sequence,
            &mut core_config_events,
            chart_text,
            &mut market_probes,
            &mut trace_asks,
            &mut report_tickets,
            &mut stop_moves,
            ready_since,
            crate::automation::StrategyProofs {
                runtime: automation_proofs.runtime(),
                saved: automation_proofs.saved(),
                schema: automation_proofs.schema(),
            },
        );
        if command_drain == CommandDrain::Disconnected {
            return Ok(());
        }
        while let Ok(uids) = trace_ask_rx.try_recv() {
            trace_asks.pacer.push_back(uids);
        }
        // A request that never left this process is reported through the same message the core's
        // own answer takes, so a window waiting on it sees a failure rather than silence — and it
        // frees its slot like an answered one.
        let trace_now = Instant::now();
        while let Some(report_uid) = trace_asks.pacer.take_due(trace_now) {
            let Err(error) = client.reports().request_traces(report_uid) else {
                continue;
            };
            log::warn!(
                "{} request_traces({report_uid}) failed: {error}",
                crate::feed::core_label(server.id)
            );
            trace_asks.answered(
                report_uid,
                crate::feed::ReportTracesOutcome::Failed(error.to_string()),
            );
        }
        // The edit events the drain produced are NOT sent here: they go out below, after this
        // iteration's configuration snapshot, together with the ones the drive there produces —
        // see the send at the end of the settings block.
        // Publish an immediate best-effort order snapshot after a flagged command, bypassing the
        // event gate and 250 ms throttle. Some retained-order edits may already be visible locally,
        // but queued work such as new-order creation may not be; this snapshot can precede the
        // asynchronous mutation, and later order events reconcile the rows.
        // Without a snapshot this simply does not publish: queuing the table here would arm a
        // wake for work that, in the only state where the snapshot is missing, can never run.
        if orders_mutated && server.feed.orders {
            if let Some(snap) = client.snapshot() {
                if tx.order_batch_admitted() {
                    snapshotless_orders = false;
                    let mut rows = coalesced_order_rows(
                        build_snapshot_rows(server.id, &snap),
                        pending_turns.take(),
                        std::mem::take(&mut pending_finals),
                    );
                    rows.round_trip_fee_pct = convert::round_trip_fee_pct(&snap);
                    let published_at = Instant::now();
                    orders_table.mark_attempt(published_at);
                    orders_lines.mark_attempt(published_at);
                    if tx.send(FeedMsg::Orders(rows)).is_err() {
                        break;
                    }
                    if std::mem::take(&mut order_snapshot_pending) {
                        let _ = tx.send(FeedMsg::OrdersConfirmed);
                    }
                } else {
                    // The consumer has not taken this core's previous batch. Owe the table past
                    // its cooldown, as this snapshot was: it goes out when that batch is taken.
                    orders_table.force(Instant::now());
                }
            }
        }

        // Publish what `server_info` reported after BaseCheck: the core's exchange (for grouping
        // and provider election), its MoonBot build and account currency. Account currency can
        // arrive later or change after identity, so examine it on every snapshot.
        //
        // The build number deliberately does NOT ride the identity gate below. A venue is what
        // `exchange_code` establishes; a build number is a fact about the core process itself, and
        // a core that reports no exchange code — which lands it in the unidentified group, the
        // rows an operator inspects most — would otherwise never report its build either.
        // Raised when a confirmed identity releases the build later in this pass, so the loop runs
        // the next publication pass at once instead of sleeping to its next deadline.
        let mut publish_build_now = false;
        // A restart MoonProto has not confirmed within the bound leaves the kept client without
        // its build and its domain; only a fresh client recovers that, so ask for one.
        if restart_identity.take_overdue(Instant::now()) {
            log::warn!(
                "{} identity not confirmed {}s after a restart, respawn requested",
                crate::feed::core_label(server.id),
                publish_gate::RESTART_CONFIRM_BOUND.as_secs()
            );
            let _ = tx.send(FeedMsg::IdentityStale(
                crate::feed::IdentityStaleCause::RestartUnconfirmed,
            ));
        }
        if let Some(snap) = client.snapshot() {
            // Address of the Arc's `ServerInfo`. `set_session_identity`
            // allocates a new Arc when the new process's BaseCheck lands, even if the bytes
            // compare equal. Held only for the comparison below.
            let info_addr = snap.server_info() as *const _ as usize;
            let info = snap.server_info();
            // Gated on `is_ready`, which carries the last drained lifecycle batch's verdict.
            // MoonProto sets the snapshot behind `server_info` ONCE, at the first Ready, and
            // never clears it for an internal reconnect — so it keeps answering `Some` all
            // through a `Reconnecting` episode. Without this gate the latch release below would
            // republish the build on the very next pass and repopulate a store that had just
            // cleared it, leaving a core displaying a build while it is visibly not connected.
            //
            // After a `ServerRestart` the retained snapshot describes the process that went away
            // until MoonProto confirms the new one's version and account together; the build waits
            // for that, number and letter alike, and goes out on the pass right after the
            // confirmation, which `publish_build_now` wakes.
            //
            // `version_sent` limits only CoreVersion publication, including an absent build.
            // The snapshot is still examined every pass for account-currency changes.
            if is_ready && !version_sent && !restart_identity.withholds() {
                if let Some(version) = info.server_version {
                    // Preserve the snapshot's letter distinction: `Some("")` is a release and
                    // `None` means no letter was reported.
                    let _ = tx.send(FeedMsg::CoreVersion {
                        version,
                        suffix: info.version_suffix.clone(),
                        api_key: info.api_key.as_deref().map(crate::config::Secret::new),
                    });
                }
                version_sent = true;
            }
            if !identity_sent {
                if let Some(code) = info.exchange_code {
                    // dex_name is nonempty only for Hyperliquid HIP-3 futures. Include it in
                    // the identity so cores from different DEXes are NOT deduplicated onto one
                    // provider with an incomplete market list; see ExchangeId.
                    let dex = info.dex_name.as_deref().unwrap_or("");
                    let id = ExchangeId::with_dex(code.stable_id(), dex);
                    log::info!(
                        "{} identity: exchange_code={}",
                        crate::feed::core_label(server.id),
                        code.stable_id()
                    );
                    let _ = tx.send(FeedMsg::Identity {
                        id,
                        dex: dex.to_string(),
                        // The core's own caption travels with the identity so no consumer has
                        // to reach back into a client snapshot for it while rendering.
                        reported: info.exchange_name.clone().unwrap_or_default(),
                    });
                    identity_sent = true;
                    beside_host = beside::shared_host(endpoint.address, code.stable_id());
                }
            }
            let trades_beside = beside_host.filter(|_| is_ready);
            if trades_beside.is_some() != core_beside.is_some() {
                core_beside = trades_beside.map(beside::note);
            }
            if identity_sent {
                if let Some(base) = publish_gate::base_to_publish(
                    last_base_sent.as_deref(),
                    info.base_currency_name.as_deref(),
                ) {
                    let _ = tx.send(FeedMsg::CoreBase { base: base.clone() });
                    last_base_sent = Some(base);
                }
                if market_read_from != Some(info_addr) {
                    market_read_from = Some(info_addr);
                    let market = crate::venue::market::CoreMarket::from_handshake(info);
                    if market.is_some() && market != last_market_sent {
                        if let Some(market) = &market {
                            let _ = tx.send(FeedMsg::CoreMarket(market.clone()));
                        }
                        last_market_sent = market;
                    }
                    let spot = crate::venue::market::spot_currencies_from_handshake(info);
                    if spot.is_some() && spot != last_spot_sent {
                        if let Some(spot) = &spot {
                            let _ = tx.send(FeedMsg::SpotCurrencies(spot.clone()));
                        }
                        last_spot_sent = spot;
                    }
                }
                deployers.publish(&snap, tx);
            }
        }

        // Map lifecycle events to status so stages and errors appear directly in the badge.
        // ConnectFailed is a TERMINAL failure of the initial connect/init. The moonproto background
        // runtime breaks and does NOT reconnect; its auto-reconnect handles only link loss AFTER a
        // successful connection. Meanwhile MoonClient::connect is nonblocking and has already
        // returned Ok, so without an explicit exit this loop would run forever in Failed state and
        // the app-level reconnect in feed/mod.rs would never start. Catch ConnectFailed and return
        // Err so the outer loop recreates the client with backoff. This is the exact "5/7, no
        // auto-reconnect" bug.
        let mut connect_failed: Option<String> = None;
        lifecycle_events.clear();
        event_queue.drain_lifecycle_events_into(&mut lifecycle_events);
        // `is_ready` is overwritten INSIDE the drain below, so the transition into a settled core
        // is only observable against a value captured before it. Without this the one final
        // startup send would never fire, and because the poll gate is `!is_ready` it could never
        // re-open either — the cell would freeze at its last in-progress figure forever.
        let was_ready = is_ready;
        // A pass that drained a lifecycle boundary: a strategy runtime packet drained after it may
        // predate the boundary (see `automation_origin`).
        let mut boundary_pass = false;
        // The Ready that ends an interrupted initialization: no boundary for the rest of the
        // feed, but its packets prove nothing.
        let mut mixed_init_pass = false;
        let mut requalifying = false;
        let mut request_alerts = false;
        for ev in lifecycle_events.drain(..) {
            if matches!(
                &ev,
                LifecycleEvent::Connecting
                    | LifecycleEvent::Connected { .. }
                    | LifecycleEvent::Disconnected
            ) {
                trade_sounds.reset();
            }
            // The core is named because these lines are the only record of a connection's shape,
            // and every core in the process writes them into ONE file: without the label, telling
            // which of twenty-two cores never reached `Ready` means correlating by timestamp
            // against unrelated lines that happen to carry a name.
            //
            // `MarketChanged` carries two whole `ServerInfo`s, whose derived `Debug` prints the
            // core's exchange API key; its own arm below logs the venue fields instead.
            if matches!(ev, LifecycleEvent::MarketChanged { .. }) {
                log::info!(
                    "{} lifecycle: MarketChanged",
                    crate::feed::core_label(server.id)
                );
            } else {
                log::info!("{} lifecycle: {ev:?}", crate::feed::core_label(server.id));
            }
            let reinitialize =
                !requalifying && strategy_reconnect.reinitialize(init_completed, &ev);
            if station.is_some() && reinitialize {
                // This SDK requests the strategy schema only during initialization. A resume
                // carries retained rows and has no schema refresh API. Stop the old client at the
                // first observed loss and use the existing retry path with an empty SDK client.
                let _ = client.disconnect();
                requalifying = true;
                let changed = automation_proofs.boundary();
                publish_automation_proofs(changed, &automation_proofs, &client_slot, tx);
                market_probes.connection_lost();
                if tx
                    .send(FeedMsg::Status(ConnStatus::Stage(
                        "refreshing strategy snapshot…".into(),
                    )))
                    .is_err()
                {
                    return Ok(());
                }
            }
            // Honor a co-drained process reset. No other old-client event can make it ready again.
            if requalifying && !matches!(&ev, LifecycleEvent::ServerRestart) {
                continue;
            }
            // A market switch, including a restarted process that came back on another market,
            // replaced the venue this run published once: only a respawn can publish the new one.
            if let Some(cause) = identity_refresh::stale_on_lifecycle(&ev) {
                let _ = tx.send(FeedMsg::IdentityStale(cause));
            }
            let request_license_state = match &ev {
                LifecycleEvent::Ready => true,
                // Asking a core that is still coming up buys a pending timeout, not a licence, so
                // this reads the same predicate as the status mapping below.
                LifecycleEvent::Connected { fresh } => {
                    reconnect_is_operational(*fresh, init_completed)
                }
                _ => false,
            };
            if request_license_state {
                // A resumed transport may have lost the overlay even though MoonClient survived.
                chart_text.begin_client();
                if !market_probes.chart_active() {
                    chart_text.send(&client, server.id);
                }
            }
            // Captured before `match ev` moves `ev`. Same predicate as the Ready mapping: an
            // in-loop reconnect is operational only once init has finished.
            let reconnected = matches!(
                &ev,
                LifecycleEvent::Connected { fresh }
                    if reconnect_is_operational(*fresh, init_completed)
            );
            if matches!(
                &ev,
                LifecycleEvent::MarketChanged { .. }
                    | LifecycleEvent::Connected { fresh: false }
                    | LifecycleEvent::Reconnecting
                    | LifecycleEvent::ServerRestart
                    | LifecycleEvent::Disconnected
            ) {
                selection_guard.connection_changed();
                if !matches!(&ev, LifecycleEvent::MarketChanged { .. }) {
                    order_snapshot_pending = false;
                }
                report_tickets.connection_changed();
                boundary_pass = true;
            }
            let changed = match &ev {
                LifecycleEvent::MarketChanged { .. } => automation_proofs.retire(),
                LifecycleEvent::ServerRestart => automation_proofs.server_restarted(),
                // The SDK buffers an interrupted initialization's packets until this Ready, so
                // the ones drained up to this pass may predate the interruption. The station has
                // already left for a fresh client; the kept client waits for the next packets.
                LifecycleEvent::Ready if reinitialize => {
                    mixed_init_pass = true;
                    automation_proofs.interrupted_init()
                }
                LifecycleEvent::Connected { fresh: false }
                | LifecycleEvent::Reconnecting
                | LifecycleEvent::Disconnected => automation_proofs.boundary(),
                _ => automation_origin::Changed::default(),
            };
            if boundary_pass {
                market_probes.connection_lost();
            }
            publish_automation_proofs(changed, &automation_proofs, &client_slot, tx);
            if let Some(history) = &client_slot.history {
                history.lifecycle(&ev);
            }
            let st = match ev {
                LifecycleEvent::Connecting => ConnStatus::Stage("connecting…".into()),
                LifecycleEvent::Connected { fresh } => {
                    // fresh=true means one-time initialization follows, so wait for Ready.
                    //
                    // fresh=false does NOT mean initialization already ran — that rule and its
                    // reason live on `reconnect_is_operational`. Once it HAS finished, a reconnect
                    // is immediately Ready: moonproto repeats neither init nor `Ready`, but restores
                    // subscriptions and indexes, so waiting for an event that will never arrive
                    // would leave the status stuck at "reconnected" (0/N) forever while data flows.
                    if reconnect_is_operational(fresh, init_completed) {
                        // A new connection confirms the zone in force once more.
                        ping_clock.note_ready();
                        if std::mem::take(&mut log_delivery_ignored) {
                            let _ = tx.send(FeedMsg::LogDeliveryIgnored(false));
                        }
                        ConnStatus::Ready
                    } else {
                        ConnStatus::Stage("connected, init…".into())
                    }
                }
                // The per-step fact now travels typed on `FeedMsg::StartupStatus`, where the UI can
                // localize it and show it against a denominator. This badge keeps only the coarse
                // phase, so the two can never disagree about what the core is doing — and it stops
                // emitting a raw English step name that no locale could ever translate, since
                // `ConnStatus` lives in this crate and `i18n!` is declared in the UI one.
                LifecycleEvent::InitStepCompleted { .. } => {
                    ConnStatus::Stage("connected, init…".into())
                }
                LifecycleEvent::Ready => {
                    // The one moment initialization is known to have finished. Everything that
                    // treats a later re-handshake as a resumed connection — the status mapping
                    // above, the licence re-request, the startup watchdog — hangs off this latch,
                    // and nothing clears it: a client that is rebuilt gets a fresh `run` with a
                    // fresh latch. The one re-init inside a client, after `MarketChanged`, starts
                    // on a new MoonProto connection that announces itself `Connected { fresh: true }`;
                    // a link blip later in that re-init can still read as resumed here, until the
                    // respawn the event requests (up to `MIN_RESPAWN_GAP` later) replaces the client.
                    init_completed = true;
                    ping_clock.note_ready();
                    if std::mem::take(&mut log_delivery_ignored) {
                        let _ = tx.send(FeedMsg::LogDeliveryIgnored(false));
                    }
                    ConnStatus::Ready
                }
                LifecycleEvent::Reconnecting => ConnStatus::Stage("reconnecting…".into()),
                LifecycleEvent::ServerRestart => {
                    // A DIFFERENT MoonBot process now answers on this address. MoonProto keeps its
                    // retained settings and strategy state across the event — it clears only news
                    // and session profits — so everything known about the run state belongs to the
                    // process that just went away, and the republish below must not resurrect it.
                    waiting_for_strategy_rows = true;
                    let _ = tx.send(FeedMsg::CoreProcessRestarted);
                    if let Some((tracker, _)) = &mut exit_fills {
                        tracker.server_restarted();
                    }
                    run_state_seen = RunStateSeen::default();
                    // Queued settings describe the process that went away. This event does not
                    // return from `run`, so `prepare_reconnect` never fires for it — without this
                    // an unsent OK would land on the REPLACEMENT instance.
                    shared_config_sequence.forget_queue();
                    // Same rule, higher stakes: this queue also holds manual ORDERS, priced off a
                    // chart the departed process was feeding.
                    client_settings_sequence.drop_lost_connection(server.id, tx);
                    // Telegram, the observers, the VPS Ubuntu state, the test build and the
                    // diagnostics are cleared by MoonProto itself, which announces it with
                    // `SettingsEvent::SessionReset`; the settings block re-reads them on it.
                    // An addressed update's stage is this terminal's, not MoonProto's: it belongs
                    // to the process that went away, and the replacement starts without one.
                    let _ = tx.send(FeedMsg::CoreUpdateProgress(None));
                    // The wallet lists were answered by the process that went away, and MoonProto
                    // keeps them. Republish them as never answered: the replacement may run
                    // another account, and only its own answer may date them again.
                    wallet_arrivals.forget();
                    last_balance_identity = None;
                    waiting_for_balance = true;
                    last_transfer_rev = u64::MAX;
                    // The retained version and account belong to the departed process until
                    // MoonProto confirms the new pair.
                    restart_identity.server_restarted(Instant::now());
                    if restart_identity.take_restart_confirmed() {
                        let _ = tx.send(FeedMsg::RestartConfirmed);
                    }
                    // This run used to end here: the session replaced the client on every
                    // restart. It keeps the client now, so the per-process facts a fresh run
                    // would have started without are dropped here instead. The Ping-borne
                    // Compact mode is re-read from the new process's first Ping, the whitelist
                    // baseline is what the new process loaded at its start, its first market
                    // list is not a turnover, and its API key is asked about at its Ready.
                    // Reset together, as a fresh run starts them: the mode stays unpublished
                    // through the Ping-less gap instead of reaching the recorders as unknown.
                    compact_flag = compact_expand::CompactFlag::default();
                    compact_published = None;
                    whitelist_watch = compact_expand::WhitelistWatch::default();
                    turnover_armed = false;
                    account_reconciliation = AccountReconciliation::new(Instant::now());
                    // The new process brings its own schema, and the retained strategies are
                    // archived again under it: a first set, not outside edits. A delivery still in
                    // flight counts as made. Waiting for its ack would clear the flag, and sending
                    // that set again would spend the flag before the new schema arrives.
                    strat_db_initial = true;
                    if let Some((generation, _)) = pending_strat_db_delivery.take() {
                        last_strat_db_generation = Some(generation);
                    }
                    ConnStatus::Stage("server restart…".into())
                }
                LifecycleEvent::MarketChanged { previous, current } => {
                    // The core switched its exchange, quote currency, DEX or prediction book
                    // (MoonBot 7.73 N11) and closed every session. MoonProto re-enters through a
                    // primary Hello, which never fires `ServerRestart`, and runs a fresh Init on
                    // an empty market universe; the respawn requested above rebuilds this feed
                    // on it. Until then nothing queued for the old market may reach the new one:
                    // the core stopped its strategies on the switch, and a queued manual order
                    // was priced off a chart of the market that is gone.
                    log::info!(
                        "{} market changed: {:?}/{:?} -> {:?}/{:?}",
                        crate::feed::core_label(server.id),
                        previous.exchange_code,
                        previous.base_currency_code,
                        current.exchange_code,
                        current.base_currency_code,
                    );
                    let _ = tx.send(FeedMsg::RunStateForgotten);
                    run_state_seen = RunStateSeen::default();
                    // The new market starts without balances; none of them is the old account's.
                    last_balance_identity = None;
                    shared_config_sequence.forget_queue();
                    client_settings_sequence.drop_lost_connection(server.id, tx);
                    ConnStatus::Stage("market change…".into())
                }
                LifecycleEvent::ConnectFailed { error } => {
                    // The typed failure is the whole point of this arm. `ConnStatus::Failed` keeps
                    // only MoonProto's English `Display` text, which is a technical token for the
                    // log and for the honest "could not determine" fallback — the reconnect loop in
                    // `feed::run` overwrites that payload on every retry anyway, so nothing the user
                    // must read may live in it. The fact travels typed instead.
                    let msg = error.to_string();
                    let fault = convert::conn_fault_from_proto(
                        error,
                        client.server_info(),
                        client.startup_status(),
                    );
                    // The panel's live snapshot is republished from the fault's own frozen copy, so
                    // the progress figure beside a reason describes the attempt that reason
                    // explains. The poll below runs on its own cadence and would otherwise leave the
                    // two up to one interval apart.
                    let snap = fault.startup;
                    let _ = tx.send(FeedMsg::ConnFault(fault));
                    startup_sent = Some(snap);
                    let _ = tx.send(FeedMsg::StartupStatus(snap));
                    connect_failed = Some(msg.clone());
                    ConnStatus::Failed(msg)
                }
                LifecycleEvent::BindFailed {
                    consecutive_failures,
                } => {
                    // THIS machine could not bind its own UDP socket. The sentence that used to be
                    // built here named a VPN and a firewall in Russian, inside a crate that cannot
                    // localize; the same advice now lives in `locales/<lang>/core_status.<lang>.yml` behind the
                    // typed kind, and only an English token stays on the status.
                    let _ = tx.send(FeedMsg::ConnFault(convert::bind_fault(
                        consecutive_failures,
                        client.server_info(),
                        client.startup_status(),
                    )));
                    ConnStatus::Failed(format!("udp bind failed x{consecutive_failures}"))
                }
                LifecycleEvent::Disconnected => {
                    let _ = tx.send(FeedMsg::TelegramStale);
                    let _ = tx.send(FeedMsg::WatchdogStale);
                    ConnStatus::Disconnected
                }
            };
            // Tracked for the API-key poll below: an Engine API request sent to a core that is not
            // Ready buys nothing but a pending timeout. Reaching Ready is also the moment to ask —
            // the key may have been replaced while this core was away — subject to the poll's own
            // cooldown, which is what keeps a flapping core from asking on every reconnect.
            let ready = st == ConnStatus::Ready;
            if !ready {
                let changed = automation_proofs.not_ready();
                publish_automation_proofs(changed, &automation_proofs, &client_slot, tx);
            }
            if ready && !is_ready {
                ready_since = Some(Instant::now());
            } else if !ready {
                // Lost, including a moonproto reconnect inside this run: no echo or stale price
                // from the old connection may reach the next Ready.
                if ready_since.take().is_some() {
                    market_probes.connection_lost();
                    client_settings_sequence.drop_lost_connection(server.id, tx);
                    shared_config_sequence
                        .cancel_automation("connection lost before settings confirmation");
                }
            }
            is_ready = ready;
            if is_ready {
                account_reconciliation.poll_api_expiry_on_ready(Instant::now());
            }
            // The store drops the reported BUILD on exactly this status, so the latch that stops us
            // republishing it has to be released by exactly this status too. `Reconnecting` and
            // `ServerRestart` are handled INSIDE this loop and never return from `run`, so a local
            // flag that only resets on a fresh `run` would leave the column permanently blank after
            // the first link blip of a session: the store would clear the build, the next
            // `Connected { fresh: false }` would put an already-initialized core back to Ready, and
            // nothing would ever resend it. The two halves must move on the same event or they
            // disagree.
            if !is_ready {
                version_sent = false;
            }
            if let Some(history) = &client_slot.history {
                history.status(super::unix_ms_now(), ready);
            }
            let _ = tx.send(FeedMsg::Status(st));
            if reconnected {
                // Mark the retained snapshot stale BEFORE asking for a new one, so a pre-outage
                // QR cannot become actionable the instant the badge flips to Ready. The station
                // runs no bot of the core's and asks nothing about it.
                if station.is_none() {
                    let _ = tx.send(FeedMsg::TelegramStale);
                    if let Err(error) = client.telegram().refresh() {
                        log::warn!(
                            "{} telegram refresh failed: {error}",
                            crate::feed::core_label(server.id)
                        );
                    }
                    // The observers' row ids belong to the session that just ended: mark the
                    // snapshot stale first, then ask for one that carries this session's. Nothing
                    // the user staged is replayed — the window rebuilds its edit on the new one.
                    let _ = tx.send(FeedMsg::WatchdogStale);
                    if watchdog_seen {
                        if let Err(error) = client.watchdogs().refresh() {
                            log::warn!(
                                "{} watchdog refresh failed: {error}",
                                crate::feed::core_label(server.id)
                            );
                        }
                    }
                }
                // A close that happened while the link was down updated a row BELOW the catch-up
                // cursor, so catch-up will not bring it. The library does repeat its retained
                // open-row check after a reconnect, but with the set it was last given, which
                // cannot hold a trade opened since then. Replace it with the replica's open rows
                // as they are now (#742). Not while the catch-up itself is still owed: its
                // declaration asks for this same check, with the open rows as they are then.
                if server.feed.reports && !report_writer_pending {
                    if let Some(sink) = reports {
                        open_rows_check_started = false;
                        sink.send(DbMsg::RecheckOpenRows {
                            core_uid: server.uid,
                            after: None,
                            reports: client.reports(),
                        });
                    }
                }
            }
            // The light station asks the core for none of what a terminal shows — license, run
            // state, settings, hedge mode, balances, chart alerts. The Mini App's asks what a
            // terminal does; chart alerts stay behind `feed.alerts`, which it leaves off.
            if request_license_state && account {
                if let Err(error) = client.settings().request_kernel_license_state() {
                    log::warn!(
                        "{} request kernel license state failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                }
                // Re-publish the RUN state from MoonProto's retained snapshot.
                //
                // A reconnect (`Connected { fresh: false }`) repeats neither init nor the post-init
                // resync, and the protocol has no request for either half — so nothing would
                // re-report them. The library, however, KEEPS them: `SettingsState` has no reset at
                // all and `StratsState::clear` is only reached when the strategy list itself is
                // rebuilt, never from the reconnect path. Reading the snapshot here is therefore
                // the whole recovery: the values return CONFIRMED rather than as a retained guess.
                // Empty only when this is a replacement client, which is exactly when a guess would
                // have been wrong anyway.
                if let Some(state) = client.snapshot() {
                    // Only the halves THIS MoonBot instance has already reported: the library keeps
                    // its retained state across a server restart, so anything it holds that the
                    // current instance never sent describes the previous one.
                    if run_state_seen.runtime {
                        if let Some(runtime) = state.settings().runtime_state.as_ref() {
                            let _ = tx.send(FeedMsg::RuntimeState(
                                convert::runtime_state_from_proto(runtime),
                            ));
                            // The store forgets the build on every departure from Ready, like
                            // `server_version`, so the same report has to vouch for it again.
                            let _ = tx.send(FeedMsg::CoreFeatures(
                                convert::core_features_from_proto(runtime),
                            ));
                            let _ = tx.send(FeedMsg::MoonStreamer(
                                convert::moon_streamer_from_proto(runtime),
                            ));
                            // An addressed update survives a dropped link on the same process: its
                            // stage is retained here and nowhere else.
                            let _ = tx.send(FeedMsg::CoreUpdateProgress(
                                core_update_progress_from_proto(runtime),
                            ));
                        }
                    }
                    if run_state_seen.trading {
                        if let Some(running) = state.strats().strategies_running() {
                            let _ = tx.send(FeedMsg::StrategiesRunning(
                                running,
                                state.strats().active_strategy_ids(),
                            ));
                        }
                    }
                }
                // Request the complete ClientSettings snapshot (TP/SL/sell/...). The core sends
                // LevManage/RuntimeState after connection itself, so only refresh settings here.
                // Kept beside moonproto's own settings recovery (`80f99ca`), which asks only for a
                // core session that has not answered yet: after a blip on the SAME session it asks
                // nothing, and only a fresh snapshot clears `CoreData::client_settings_stale`.
                if let Err(error) = client.settings().refresh() {
                    log::warn!(
                        "{} request client settings failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                }
                // Account hedge mode for the toolbar toggle.
                if let Err(error) = client.account().refresh_hedge_mode() {
                    log::warn!(
                        "{} request hedge mode failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                }
                // The API-key check is deliberately NOT fired from here. It reaches the exchange, and
                // a flapping core would issue one per reconnect; the recurring poll below owns it and
                // is due immediately on the first pass, so the first value still arrives at startup.

                // Balances are NOT re-pushed on a reconnect: moonproto skips init, so the
                // retained snapshot keeps feeding pre-outage figures while the status is already
                // back to Ready — and `CoreData::balance_state()` would then classify them Live.
                // Request a refresh here so a successful response can shorten that window. This
                // remains best-effort: a failed request, missing response, or unrelated Assets
                // rebuild can still leave pre-outage figures classified as Live, so authoritative
                // freshness needs a connection generation or balance revision on the payload.
                if let Err(error) = client.balances().refresh() {
                    log::warn!(
                        "{} post-connect balance refresh failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                }
                account_reconciliation.mark_balance_attempt(Instant::now());
                // A reconnect starts a new series even when there are no live alerts.
                let _ = tx.send(FeedMsg::ChartAlerts(vec![
                    crate::feed::ChartAlertUpdate::Reset,
                ]));
                request_alerts = server.feed.alerts;
            }
        }
        // Prices alone need no clock. Ask again only if a timed object arrived before
        // the first Ping, without retaining a second set of objects.
        if is_ready
            && (request_alerts || alerts_after_ping && client.server_utc_offset_minutes().is_some())
        {
            alerts_after_ping = false;
            if let Err(error) = client.chart_alerts().request_snapshot() {
                log::warn!(
                    "{} request chart alerts snapshot failed: {error}",
                    crate::feed::core_label(server.id)
                );
            }
        }
        if requalifying {
            return Err(run_failed(init_completed, RequalifyStrategies));
        }
        restart_identity.lifecycle_drained();
        // After the lifecycle drain and before the domain drain: a proof is minted only once every
        // boundary queued ahead of the current identity has been seen (see `automation_origin`).
        // The switch is read here, once per pass: it moves while the core stays connected.
        let ai_access = crate::feed::ai_access::enabled();
        let changed = automation_proofs.pass(
            ai_access,
            is_ready && !boundary_pass && !restart_identity.withholds(),
            |origin| !origin.current(&client),
            || {
                client
                    .snapshot()
                    .and_then(|snap| crate::automation::ConnectionOrigin::capture(&client, &snap))
            },
        );
        publish_automation_proofs(changed, &automation_proofs, &client_slot, tx);
        // Propagate a terminal startup failure as Err so the app-level loop recreates the client;
        // moonproto cannot revive this runtime itself.
        if let Some(e) = connect_failed {
            return Err(run_failed(init_completed, anyhow::anyhow!("{e}")));
        }

        // Drain domain events from MoonEventSink. Read ticks/order books/orders from the snapshot
        // only after an actual event instead of polling continuously every 8 ms.
        events.clear();
        event_queue.drain_events_into(&mut events);
        let receipt = client_slot
            .history
            .as_ref()
            .zip(history_clock.as_mut())
            .map(|(history, clock)| {
                (
                    history,
                    clock.drain(
                        Instant::now(),
                        super::unix_ms_now(),
                        client
                            .server_time_delta_ms()
                            .zip(client.server_utc_offset_minutes()),
                    ),
                )
            });
        market_probes.drive_books(
            &client,
            &events,
            // Access switched off ends the AI's book leases now instead of at their deadline.
            ai_access && ready_since.is_some() && !boundary_pass,
            market_role,
            server.id,
        );
        market_probes.drive(
            &client,
            chart_text,
            &events,
            ready_since.is_some(),
            server.key.expose(),
        );
        // Read before the station filter, which keeps no identity event: a restart's build is
        // withheld on every host until MoonProto confirms the new process's version and account.
        let mut restart_confirmed_in_batch = false;
        if events.iter().any(|ev| matches!(ev, Event::IdentityUpdated)) {
            let current = client
                .snapshot()
                .is_some_and(|snap| snap.identity_is_current());
            if restart_identity.identity_updated(current) {
                version_sent = false;
                publish_build_now = true;
            }
            restart_confirmed_in_batch = restart_identity.take_restart_confirmed();
        }
        if let Some((history, turn)) = receipt {
            history.observe(turn, &events, parked::waiting(&client));
        }
        // Read before the station filter, which has no reason to keep market-list events: a hot
        // exchange switch shows only as a refresh that adds most of a new venue's universe.
        let mut list_applied = false;
        let mut catalog_changed = false;
        // `Some(included_funding)` once a market-list price update was applied in this batch.
        let mut prices_applied: Option<bool> = None;
        let mut prices_skipped = false;
        let mut strategy_packets = automation_origin::StrategyPackets::default();
        for ev in &events {
            let markets_ev = match ev {
                Event::Markets(markets_ev) => markets_ev,
                Event::Strat(strat_ev) => {
                    strategy_packets.note(strat_ev);
                    continue;
                }
                _ => continue,
            };
            if let moonproto::state::MarketsEvent::PricesUpdated {
                included_funding, ..
            } = markets_ev
            {
                if let Some((history, turn)) = receipt {
                    history.prices_updated(turn.now_ms);
                }
                // The retained snapshot only has the latest prices. Earlier lists in this drain
                // cannot vouch for the stretch before it.
                prices_skipped |= prices_applied.is_some();
                prices_applied = Some(prices_applied.unwrap_or(false) | *included_funding);
            }
            list_applied |= matches!(
                markets_ev,
                moonproto::state::MarketsEvent::MarketsListReplaced { .. }
            );
            catalog_changed |= matches!(
                markets_ev,
                moonproto::state::MarketsEvent::MarketsListReplaced { .. }
                    | moonproto::state::MarketsEvent::NewMarketsAdded { .. }
            );
            if !turnover_armed {
                continue;
            }
            let catalog = || {
                let snap = client.snapshot();
                // Through the remembered flag: the turnover after a hard reconnect lands before the
                // first Ping refills the mode, and that is exactly when a Compact core's grown
                // catalogue arrives in one piece.
                let health = snap.as_ref().map(|s| s.kernel_health()).unwrap_or_default();
                identity_refresh::RetainedCatalog {
                    total: snap.map_or(0, |snap| snap.markets().iter().count()),
                    compact: compact_flag.read(&health) == Some(true),
                }
            };
            if let Some(cause) = identity_refresh::stale_on_markets(markets_ev, catalog) {
                let _ = tx.send(FeedMsg::IdentityStale(cause));
            }
        }
        // After the loop above, which read the strategy packets, and before the station's filter,
        // which drops them on the light profile.
        let unproven_pass = boundary_pass || mixed_init_pass;
        if automation_proofs.origin().is_some()
            && events.iter().any(|ev| matches!(ev, Event::IdentityUpdated))
            && automation_proofs
                .origin()
                .is_some_and(|origin| !origin.current(&client))
        {
            let changed = automation_proofs.identity_updated();
            publish_automation_proofs(changed, &automation_proofs, &client_slot, tx);
        }
        if strategy_packets.runtime {
            let changed =
                automation_proofs.runtime_packet(unproven_pass, |origin| origin.current(&client));
            publish_automation_proofs(changed, &automation_proofs, &client_slot, tx);
        }
        let full = !unproven_pass && strategy_packets.full_snapshot;
        // After a restart the SDK retains the old rows and its serializer schema.
        // Republish the first complete set even if its IDs and revisions are identical.
        let first_after_restart = full && std::mem::take(&mut waiting_for_strategy_rows);
        let saved =
            saved_snapshot_pull.full_observed(full, |ticket: &moonproto::EngineActionTicket| {
                events.iter().any(
                    |event| matches!(event, Event::EngineAction(action) if ticket.matches(action)),
                )
            }) && automation_proofs
                .full_saved_snapshot(unproven_pass, |origin| origin.current(&client));
        let schema = strategy_packets.schema.is_some_and(|applied| {
            automation_proofs
                .schema_packet(applied, unproven_pass, |origin| origin.current(&client))
        });
        if saved || schema {
            let _ = tx.send(FeedMsg::StrategySnapshotObserved {
                saved: automation_proofs.saved().cloned(),
                schema: automation_proofs.schema().cloned(),
            });
        }
        // Some cores send a full saved snapshot during init. For a known capable core
        // without one, ask once on this client. Only the SDK's applied SnapshotFull can
        // qualify it, whether pushed by the core or returned in answer to this read.
        // Never from a terminal: the answer replaces the strategy list together with the edits
        // its user has not seen confirmed yet.
        if station.is_some()
            && server.feed.strategies
            && matches!(
                saved_snapshot_pull,
                automation_origin::SavedSnapshotPull::Idle
            )
            && automation_proofs.saved().is_none()
        {
            if let Some((origin, snap)) = automation_proofs.origin().zip(client.snapshot()) {
                let info = snap.server_info();
                if let Some(version) = info
                    .server_version
                    .filter(|_| origin.matches(&client, &snap))
                    // An open edit postpones the one attempt. A timeout is still open.
                    .filter(|_| snap.strats().strategy_edits().next().is_none())
                {
                    let ticket = if automation_origin::supports_saved_snapshot_request(
                        version,
                        info.version_suffix.as_deref(),
                    ) {
                        match client.strategies().request_snapshot() {
                            Ok(ticket) => Some(ticket),
                            Err(error) => {
                                log::warn!(
                                    "{} request saved strategy snapshot failed: {error}",
                                    crate::feed::core_label(server.id)
                                );
                                None
                            }
                        }
                    } else {
                        None
                    };
                    saved_snapshot_pull.attempted(ticket);
                }
            }
        }
        turnover_armed |= list_applied;
        // The station's filter below drops market events; the price recorder reads the list here.
        if let Some(included_funding) = prices_applied {
            crate::market::price_recorder::on_prices_updated(
                server.id,
                included_funding,
                prices_skipped,
                &client,
            );
        }
        if catalog_changed {
            client_slot.note_catalog_change();
            let _ = tx.send(FeedMsg::MarketCatalogChanged);
            // A Compact core's list decides which pairs the tape recorder takes from it; a few
            // hundred names, read only for a core whose Ping said Compact.
            if compact_published == Some(true) {
                crate::market::tape_recorder::core_catalog(server.id, listed_names(&client));
            }
        }
        // The tape and price recorders pick their source by the core's Compact mode, on every
        // profile — the light station's filter below drops the health events that carry it.
        if events.iter().any(|ev| matches!(ev, Event::KernelHealth(_))) {
            let health = client
                .snapshot()
                .map(|snap| snap.kernel_health())
                .unwrap_or_default();
            let mode = compact_flag.read(&health);
            if mode != compact_published {
                compact_published = mode;
                let catalog = (mode == Some(true))
                    .then(|| listed_names(&client))
                    .flatten();
                crate::market::tape_recorder::core_compact(server.id, mode, catalog);
                crate::market::price_recorder::core_compact(server.id, mode);
            }
        }
        if let Some(profile) = station {
            // Temporary diagnostic consumers use this client's existing subscription registry.
            let logs = client.active_subscriptions().server_logs;
            events.retain(|event| {
                profile.keeps(event) || (logs && matches!(event, Event::ServerLog(_)))
            });
        }
        let had_domain_event = !events.is_empty();
        // v4 delivers Stop/VStop changes as ordinary `OrderEvent::Updated` field
        // mutations rather than dedicated events, so `Updated` (already matched
        // below) covers them.
        // A client-settings snapshot rebuilds the order rows too: an unfixed stop is drawn from the
        // general drop level it carries (`convert::orders::armed_unfixed_stop_price`), so an SL edit
        // from the toolbar, or settings arriving after the orders, must move the line on a held
        // position that sends no order event of its own.
        let settings_moved_stops = events
            .iter()
            .any(|ev| matches!(ev, Event::Settings(SettingsEvent::ClientSettingsUpdated)));
        let has_order_line_event = settings_moved_stops
            || events.iter().any(|ev| {
                matches!(
                    ev,
                    Event::Order(
                        OrderEvent::Created(_)
                            | OrderEvent::Updated(_)
                            | OrderEvent::Removed(_)
                            | OrderEvent::TracePoint { .. }
                            | OrderEvent::CorridorChanged(_)
                            | OrderEvent::Snapshot
                    )
                )
            });
        let has_orders_table_event = settings_moved_stops
            || events.iter().any(|ev| {
                matches!(
                    ev,
                    Event::Order(
                        OrderEvent::Created(_)
                            | OrderEvent::Updated(_)
                            | OrderEvent::Removed(_)
                            | OrderEvent::Snapshot
                            | OrderEvent::CorridorChanged(_)
                    )
                )
            });
        // Account changes normally produce incremental balance/wallet pushes. Explicit repair
        // requests run immediately after an idle period and then coalesce inside their cooldown:
        // presentation-only order events are ignored, and authoritative full/Spot updates cancel
        // pending work.
        let account_now = Instant::now();
        // A station plays no sound: the Mini App station takes orders, and nobody would take the
        // sounds they ring.
        if server.feed.orders && station.is_none() {
            if let Some((tracker, sink)) = exit_fills.as_mut().filter(|_| has_orders_table_event) {
                // A snapshot can collapse several partial executions into one remainder.
                let orders = events.iter().filter_map(|event| match event {
                    Event::Order(order) => Some(order),
                    _ => None,
                });
                for event in tracker.observe(orders, now_ms_i64()) {
                    sink.send(event);
                }
            }
            let sound_snapshot = client.snapshot();
            let sounds = trade_sounds.observe(
                &events,
                is_ready,
                sound_snapshot.as_ref().map(|snapshot| snapshot.orders()),
            );
            if !sounds.is_empty() && tx.send(FeedMsg::TradeSounds(sounds)).is_err() {
                break;
            }
        }
        // The light station never repairs an account: it shows the repairs no event, so none is
        // ever queued and no repair deadline exists to hold the wait below at zero.
        if account {
            account_reconciliation.observe_events(&events, account_now);
        }
        if account_reconciliation.balance_due(account_now) {
            match client.balances().refresh() {
                Ok(()) => {
                    balance_refresh_log_until = Some(Instant::now() + balance_refresh_log_window());
                    log::log!(
                        BALANCE_TRACE_LEVEL,
                        "{} balance repair requested (account order change)",
                        crate::feed::core_label(server.id)
                    );
                }
                Err(error) => {
                    log::warn!(
                        "{} balance refresh request failed: {error}",
                        crate::feed::core_label(server.id)
                    )
                }
            }
            account_reconciliation.mark_balance_attempt(account_now);
        }
        // On wallet-based spot exchanges such as Bitget and Hyperliquid spot, purchased coins exist
        // ONLY in transfer_assets; the core sends no per-market balances. Without polling again, a
        // newly purchased coin does not appear in Assets until the core is clicked manually. Use the
        // same account-relevant signal but a separate 10-second cooldown because this request reaches
        // the exchange (CheckAssets can time out in core logs).
        if account_reconciliation.spot_wallet_due(account_now) {
            if let Err(error) = client
                .balances()
                .refresh_transfer_assets_kind(moonproto::ExchangeKind::Spot)
            {
                log::warn!(
                    "{} spot wallet refresh request failed: {error}",
                    crate::feed::core_label(server.id)
                );
            }
            account_reconciliation.mark_spot_wallet_attempt(account_now);
        }
        // Startup progress: polled while the core is still coming up, and stopped only once the
        // SNAPSHOT ITSELF reports a terminal phase. A settled core then costs nothing at all here —
        // no lock read, no message, no revision bump.
        //
        // The stop condition deliberately reads the snapshot rather than the lifecycle events,
        // because MoonProto publishes the two in the opposite order on its two paths. First startup
        // writes the status and THEN fires `Ready` (`runtime_loop`'s `mark_ready` sits immediately
        // before that `fire_lifecycle`), so there the event implies the write. An internal reconnect
        // does the reverse: `Connected{fresh:false}` is fired from inside `run_protocol_step`, while
        // the `publish` that flips the status to `Ready` runs later in the same iteration. This is a
        // different thread, woken BY that event, so it can read the pre-reconnect `Reconnecting`
        // snapshot — and stopping on `is_ready` would close the poll forever and freeze the cell
        // showing progress on a core that is actually up.
        //
        // BOTH halves are required. The snapshot alone would latch: once a core reports `Ready` that
        // phase is terminal forever, so a later reconnect episode — which MoonProto does re-publish,
        // and which its own `reconnect_count` exists to report — would never be polled for again.
        // The lifecycle side supplies the RESUME edge, the snapshot side supplies the honest STOP.
        let settled = startup_poll_settled(is_ready, startup_sent);
        let startup_edge = !was_ready && is_ready;
        if !settled && (startup_edge || last_startup.elapsed() >= STARTUP_POLL) {
            // Named rather than reused from `last_startup`: it is the instant the watchdog's clock
            // is measured against, and a later edit moving that assignment must not silently
            // redefine it.
            let polled_at = Instant::now();
            last_startup = polled_at;
            let snap = convert::startup_status_from_proto(client.startup_status());
            if startup_sent.is_none_or(|prev| !prev.progress_eq(&snap)) {
                startup_sent = Some(snap);
                let _ = tx.send(FeedMsg::StartupStatus(snap));
            }
            // Give up on a FIRST startup that has stopped advancing. MoonProto's init spine has no
            // terminal failure of its own — a required step that times out is re-sent forever, and
            // the phases that wait for authorization park indefinitely — so nothing else in this
            // process would ever rebuild the client, and the core would stay half-initialized for
            // the session. Failing the run hands it to the app-level reconnect in `feed::spawn`.
            //
            // `init_completed` is the SINGLE owner of "initialization has finished", and the
            // watchdog checks it itself. The snapshot cannot serve as a second guard: after startup
            // MoonProto publishes `Ready`/`Reconnecting` in step with authorization rather than
            // freezing, so a post-init blip looks exactly like a stalled one from there.
            if startup_watchdog.observe(&snap, polled_at, init_completed) {
                // The fault carries the reason across the crate boundary as FACTS, so the panel
                // words this attempt through the existing "stalled at this step" verdict. Without
                // it the store would keep the PREVIOUS attempt's fault — cleared only on Ready —
                // and explain the stall with an unrelated earlier cause. The reconnect loop logs
                // the error itself, beside the retry it is about to make.
                let _ = tx.send(FeedMsg::ConnFault(convert::stall_fault(
                    client.server_info(),
                    snap,
                )));
                return Err(run_failed(init_completed, StartupStalled::of(&snap)));
            }
        }
        // API-key expiration: a pure poll, since no event announces that a key aged a day. Gated on
        // Ready — a request to a core that is not connected only buys a pending timeout — and the
        // attempt is marked whether or not the request left, so a core stuck mid-connect cannot ask
        // on every wake-up.
        if account_reconciliation.api_expiry_due(account_now) {
            if station.is_some() {
                // Never asked; pushed out a full interval so the due deadline cannot hold the
                // wait below at zero.
                account_reconciliation.defer_api_expiry(account_now);
            } else if is_ready {
                if let Err(error) = client.account().refresh_api_expiration_time() {
                    log::debug!(
                        "{} api expiration poll not sent: {error}",
                        crate::feed::core_label(server.id)
                    );
                }
                account_reconciliation.mark_api_expiry_attempt(account_now);
            } else {
                // A due deadline that the Ready gate declines must still move, or the wait below
                // computes zero every pass and this thread spins on `recv_timeout(0)` for as long
                // as the core stays down.
                account_reconciliation.defer_api_expiry(account_now);
            }
        }
        // Track the outcome of the bulk 5-minute candle snapshot that moonproto requests
        // automatically after subscribe_all_trades. Retained-history candle metrics such as
        // screener H.vol/72h depend on it, and failure would otherwise be completely silent because
        // no one consumed the event. Account for a known moonproto bug reported upstream: the
        // snapshot can be silently discarded even AFTER Ready because of the server timezone.
        // Surface Engine action results (leverage/hedge/cancel-all/transfer/...) as UI toasts. They
        // also arrive on disconnect with `success=false`, making "did not reach the server" visible.
        let mut engine_actions: Vec<crate::feed::EngineActionResult> = Vec::new();
        // Chart alerts (figures with Alert checked): the core is the authoritative source.
        let mut chart_alerts: Vec<crate::feed::ChartAlertUpdate> = Vec::new();
        let mut chart_texts: Vec<ChartTextRows> = Vec::new();
        let mut entry_corrections: Vec<crate::feed::EntryPriceCorrection> = Vec::new();
        for ev in &events {
            match ev {
                Event::Order(OrderEvent::Snapshot) if !unproven_pass => {
                    order_snapshot_pending = true
                }
                // MoonBot 7.73 N2: a manual entry price moved onto an exchange limit. A chart
                // hint only — the order itself arrives through the order updates as usual.
                Event::EntryPriceCorrection(notice) => {
                    log::info!(
                        "{} entry price corrected: {} requested {} allowed {}..{}",
                        crate::feed::core_label(server.id),
                        notice.market_name,
                        notice.requested_price,
                        notice.min_price,
                        notice.max_price
                    );
                    entry_corrections.extend(crate::feed::EntryPriceCorrection::from_wire(
                        &notice.market_name,
                        notice.requested_price,
                        notice.min_price,
                        notice.max_price,
                    ));
                }
                Event::ChartAlert(ev) if server.feed.alerts => {
                    // During reverse engineering of the TChartObject.Save blob, log the full hex.
                    // Alerts are created manually and are few, so log volume is not a concern.
                    match ev {
                        moonproto::ChartAlertEvent::Upserted(obj) => {
                            log::info!(
                                "{} chart alert upserted: {} uid={} blob[{}]={}",
                                crate::feed::core_label(server.id),
                                obj.market_name,
                                obj.obj_uid,
                                obj.blob.len(),
                                hex_dump(&obj.blob)
                            );
                            let offset = client.server_utc_offset_minutes().map(|minutes| -minutes);
                            let mut blob = obj.blob.clone();
                            if !crate::alert_blob::shift_points(&mut blob, offset) {
                                alerts_after_ping |= offset.is_none();
                                continue;
                            }
                            chart_alerts.push(crate::feed::ChartAlertUpdate::Upserted(
                                crate::feed::ChartAlertRow {
                                    market: obj.market_name.clone(),
                                    obj_uid: obj.obj_uid,
                                    blob,
                                },
                            ));
                        }
                        moonproto::ChartAlertEvent::Deleted {
                            market_name,
                            obj_uid,
                        } => {
                            log::info!(
                                "{} chart alert deleted: {} uid={}",
                                crate::feed::core_label(server.id),
                                market_name,
                                obj_uid
                            );
                            chart_alerts.push(crate::feed::ChartAlertUpdate::Deleted {
                                market: market_name.clone(),
                                obj_uid: *obj_uid,
                            });
                        }
                    }
                }
                Event::ChartText(snapshot) if chart_text.accepts(&snapshot.market_name) => {
                    chart_texts.push(ChartTextRows {
                        market: snapshot.market_name.clone(),
                        filter_lines: snapshot.filter_lines.clone(),
                    });
                }
                Event::EngineAction(e) => {
                    if !e.success {
                        log::warn!(
                            "{} engine action failed: {:?} code={} msg={}",
                            crate::feed::core_label(server.id),
                            e.kind,
                            e.error_code,
                            e.error_msg
                        );
                    }
                    // A hedge-mode switch reports its outcome HERE and nowhere else: the account
                    // snapshot is not republished by the write, and `HedgeModeUpdated` — the one
                    // event that feeds `CoreData::hedge_mode` — is only ever answered to a
                    // `refresh_hedge_mode` request. Without this re-read the toolbar checkbox kept
                    // the pre-switch value until the next connect, while the toast already said
                    // the mode was on. Ask the core rather than trusting the echoed flag, so the
                    // stored value stays something the core confirmed.
                    if e.success
                        && matches!(e.kind, moonproto::EngineActionKind::SetHedgeMode { .. })
                    {
                        if let Err(error) = client.account().refresh_hedge_mode() {
                            log::warn!(
                                "{} re-read hedge mode after switch failed: {error}",
                                crate::feed::core_label(server.id)
                            );
                        }
                    }
                    let result = convert::engine_action_result(e);
                    if matches!(
                        result.kind,
                        crate::feed::EngineActionKind::ExpandCompactMarkets { .. }
                    ) {
                        whitelist_watch.settled(result.success);
                    }
                    if compact_expand::toasts(&result) {
                        engine_actions.push(result);
                    } else {
                        log::info!(
                            "{} compact market expansion added no markets",
                            crate::feed::core_label(server.id)
                        );
                    }
                }
                Event::CandlesSnapshot(moonproto::state::CandlesSnapshotEvent::Ready {
                    summary,
                    ..
                }) => {
                    log::debug!(
                        "{} candles snapshot ready: markets {}/{} candles {}/{}",
                        crate::feed::core_label(server.id),
                        summary.retained_markets,
                        summary.received_markets,
                        summary.retained_candles,
                        summary.received_candles
                    );
                }
                Event::CandlesSnapshot(moonproto::state::CandlesSnapshotEvent::Failed {
                    error,
                    ..
                }) => {
                    log::warn!(
                        "{} candles snapshot failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                }
                // The demand-driven chart archive. `received` counts the rows the core sent;
                // `retained` counts what the ring holds after archive and live tail are merged —
                // NOT how much of the archive survived. MoonProto trims the merged set from the
                // FRONT, so a ring already full of live rows can report a large `retained` while
                // every archive row was discarded. Both numbers are logged because their ratio is
                // the only hint available from here; neither one alone means success.
                Event::MarketHistory(moonproto::state::MarketHistoryEvent::Ready {
                    ticket,
                    summary,
                }) => {
                    log::info!(
                        "{} chart archive {} merged: sent trades {} minis {} prices {} liq {}; \
                         rings now hold {} / {} / {} / {}",
                        crate::feed::core_label(server.id),
                        ticket.market,
                        summary.received.futures_trades,
                        summary.received.mini_candles,
                        summary.received.last_prices,
                        summary.received.liquidations,
                        summary.retained.futures_trades,
                        summary.retained.mini_candles,
                        summary.retained.last_prices,
                        summary.retained.liquidations,
                    );
                    // `Ready` is an apply barrier, so this is the first moment the merged rings can
                    // be measured. Off unless MOON_ARCHIVE_PROBE is set.
                    archive_probe::probe(
                        &client,
                        &ticket.market,
                        crate::feed::core_label(server.id),
                    );
                    let _ = tx.send(FeedMsg::ChartArchiveAnswered {
                        market: ticket.market.clone(),
                        epoch: client_epoch,
                        ticket: ticket.id(),
                        answer: crate::feed::ChartArchiveAnswer::Merged {
                            trades: summary.received.futures_trades,
                            range_ms: summary
                                .received_trade_range
                                .map(|(first, last)| (first.unix_millis(), last.unix_millis())),
                        },
                    });
                }
                Event::MarketHistory(moonproto::state::MarketHistoryEvent::Failed {
                    ticket,
                    error,
                }) => {
                    log::warn!(
                        "{} chart archive {} failed: {error}",
                        crate::feed::core_label(server.id),
                        ticket.market
                    );
                    let _ = tx.send(FeedMsg::ChartArchiveAnswered {
                        market: ticket.market.clone(),
                        epoch: client_epoch,
                        ticket: ticket.id(),
                        answer: crate::feed::ChartArchiveAnswer::Failed {
                            error: error.clone(),
                        },
                    });
                }
                // A failed CoinCard request for deep chart history used to fall into `_ => {}`
                // SILENTLY, so candles "did not arrive" without any trace in the log.
                Event::CoinCardCandles(moonproto::state::CoinCardCandlesEvent::UpdateFailed {
                    market,
                    kind,
                    error,
                    ..
                }) => {
                    log::warn!(
                        "{} coin-card {market} {kind:?} failed: {error}",
                        crate::feed::core_label(server.id)
                    );
                }
                // Diagnostic window after our balance refresh for phantom Assets entries. Response
                // type determines the stuck coin's fate: Snapshot clears missing entries while
                // Incremental does not. Do not log outside this window because balances are pushed
                // continuously — and see BALANCE_TRACE_LEVEL for why the window alone was not
                // enough to keep this quiet.
                Event::Balance(bev) => {
                    if balance_refresh_log_until.is_some_and(|t| Instant::now() < t) {
                        log::log!(
                            BALANCE_TRACE_LEVEL,
                            "{} balance event after refresh: {bev:?}",
                            crate::feed::core_label(server.id)
                        );
                    }
                }
                // News/tags feed is consumed below via `news_snapshot_from_proto` reading the
                // retained `client.snapshot().news()`, matching the license/KernelHealth idiom.
                Event::News(_) => {}
                // Strategy-edit lifecycle. The retained latch and note accumulator below are what
                // make the ~250 ms publish block (further down) safe against the 1 Hz strategies
                // gate's cadence; see `strategy_edit_sig` and `record_strategy_edit_resolution`.
                Event::Strat(strat_ev) => match strat_ev {
                    StratEvent::Deleted {
                        strategy_id,
                        strategy_deleted: true,
                        ..
                    } => {
                        strategy_placements.reserve_strategy_ids([*strategy_id]);
                        selection_guard.observe_checks(client.as_ref(), false);
                    }
                    // A checkbox changes locally before transmission. Its separate echo
                    // must reach Analytics even when logs and detects are disabled.
                    StratEvent::CheckedEcho { .. } | StratEvent::CheckedSynced { .. } => {
                        if !boundary_pass
                            && matches!(
                                strat_ev,
                                StratEvent::CheckedSynced {
                                    is_delta: false,
                                    ..
                                }
                            )
                        {
                            selection_guard.checks_synced();
                        }
                        selection_guard.observe_checks(client.as_ref(), false);
                        let _ = tx.send(FeedMsg::StrategiesAck);
                    }
                    StratEvent::EditSubmitted { .. } | StratEvent::EditTimedOut { .. }
                        if server.feed.strategies =>
                    {
                        strat_edit_publish_pending = true;
                    }
                    StratEvent::EditResolved { resolutions } if server.feed.strategies => {
                        strat_edit_publish_pending = true;
                        let snapshot = client.snapshot();
                        record_strategy_edit_resolution(
                            snapshot.as_ref().and_then(|s| s.strats().strategy_schema()),
                            resolutions,
                            server.id,
                            &mut pending_strat_edit_notes,
                        );
                    }
                    // The core executed a Start/Stop (MoonBot 7.74 F6+ answers only the client
                    // that sent it). A reapply can settle the disable latch, but only the latest
                    // manual receipt releases the run control's waiting face. An automation
                    // request's own receipt confirms its Station operation.
                    StratEvent::StartStopAck { request_uid } => {
                        selection_guard
                            .automation_start_stop
                            .acknowledged(*request_uid);
                        let published = client.snapshot().map(|state| {
                            (
                                state.strats().strategies_running(),
                                state.strats().active_strategy_ids(),
                            )
                        });
                        let (running, active) = published.unwrap_or((None, None));
                        if let Some(start) = selection_guard.observe_start_stop_ack(
                            *request_uid,
                            running,
                            active.as_deref(),
                        ) {
                            let _ = tx.send(FeedMsg::StartStopAck { start });
                        }
                    }
                    // The core's whole list replaced moonproto's: a coin missing from the
                    // whitelists from here on is really gone, not still arriving.
                    StratEvent::SnapshotFull { .. } => {
                        whitelist_watch.note_full_snapshot();
                        if !boundary_pass {
                            selection_guard.observe_checks(client.as_ref(), true);
                        }
                    }
                    _ => {}
                },
                // `Event::KernelHealth` is consumed below via `settings_event_snapshot`
                // reading the retained `kernel_health()` snapshot, not here.
                _ => {}
            }
        }
        // After this batch's archive answers went out above, so the session settles them before
        // it reopens what the departed process answered. Answers that come later (MoonProto's own
        // re-send of a request still open) belong to requests the gate leaves untouched.
        if restart_confirmed_in_batch && tx.send(FeedMsg::RestartConfirmed).is_err() {
            break;
        }
        if !engine_actions.is_empty() && tx.send(FeedMsg::EngineActions(engine_actions)).is_err() {
            break;
        }
        if !chart_alerts.is_empty() && tx.send(FeedMsg::ChartAlerts(chart_alerts)).is_err() {
            break;
        }
        if !chart_texts.is_empty() && tx.send(FeedMsg::ChartText(chart_texts)).is_err() {
            break;
        }
        if !entry_corrections.is_empty()
            && tx
                .send(FeedMsg::EntryPriceCorrections(entry_corrections))
                .is_err()
        {
            break;
        }
        let license_state = settings_event_snapshot(
            &events,
            &client,
            |ev| {
                matches!(
                    ev,
                    &Event::Settings(SettingsEvent::KernelLicenseStateUpdated)
                )
            },
            |state| {
                state
                    .settings()
                    .kernel_license_state
                    .map(license_state_from_proto)
            },
        );
        if let Some(license) = license_state {
            if tx.send(FeedMsg::License(license)).is_err() {
                break;
            }
        }
        // ClientSettings/LevManage/RuntimeState are core settings snapshots. Read each from the
        // snapshot ONLY when its event arrives rather than on every tick, as with license above.
        let client_settings = settings_event_snapshot(
            &events,
            &client,
            |ev| matches!(ev, &Event::Settings(SettingsEvent::ClientSettingsUpdated)),
            |state| {
                state
                    .settings()
                    .client_settings
                    .as_ref()
                    .map(client_settings_from_proto)
            },
        );
        let client_settings_arrived = client_settings.is_some();
        if let Some(settings) = client_settings {
            client_settings_sequence.observe_update();
            client_settings_sequence.drive(&client, server.id, tx);
            if tx.send(FeedMsg::ClientSettings(settings)).is_err() {
                break;
            }
        }
        // TempBL travels with the settings above but on its own terms — it is deliberately not a
        // field of the projection they carry (`feed::TempBlacklistRow` says why) — and only what
        // survives subtracting the expected countdown reaches the UI. See `temp_blacklist`.
        if let Some(rows) = temp_blacklist.poll(&client, server.id, client_settings_arrived) {
            if tx.send(FeedMsg::TempBlacklist(rows)).is_err() {
                break;
            }
        }
        let runtime_state = settings_event_snapshot(
            &events,
            &client,
            |ev| matches!(ev, &Event::Settings(SettingsEvent::RuntimeStateUpdated)),
            |state| {
                state.settings().runtime_state.as_ref().map(|runtime| {
                    (
                        runtime_state_from_proto(runtime),
                        core_features_from_proto(runtime),
                        core_update_progress_from_proto(runtime),
                        moon_streamer_from_proto(runtime),
                    )
                })
            },
        );
        if let Some((state, features, update, streamer)) = runtime_state {
            run_state_seen.runtime = true;
            if tx.send(FeedMsg::RuntimeState(state)).is_err()
                || tx.send(FeedMsg::CoreFeatures(features)).is_err()
                || tx.send(FeedMsg::CoreUpdateProgress(update)).is_err()
                || tx.send(FeedMsg::MoonStreamer(streamer)).is_err()
            {
                break;
            }
        }
        // The subscriber report a Moon Streamer request asked for (MoonBot 7.73 N2+). The library
        // keeps the latest text; `None` means none was fetched, which sends nothing.
        let subscribers = settings_event_snapshot(
            &events,
            &client,
            |ev| {
                matches!(
                    ev,
                    &Event::Settings(SettingsEvent::MoonStreamerSubscribersUpdated)
                )
            },
            |state| state.settings().moon_streamer_subscribers.clone(),
        );
        if let Some(text) = subscribers {
            if tx.send(FeedMsg::MoonStreamerSubscribers(text)).is_err() {
                break;
            }
        }
        // Answers to this terminal's addressed update, after the stage above, so the queue finds
        // the stage the answer refers to already in the store. A result without `reply_to` came
        // from a core that does not correlate it and identifies no request.
        let mut update_replies_sent = true;
        for ev in &events {
            if let Event::Settings(SettingsEvent::CoreUpdateResult {
                reply_to: Some(reply_to),
                error,
                ..
            }) = ev
            {
                let msg = FeedMsg::CoreUpdateReply {
                    reply_to: *reply_to,
                    error: error.clone(),
                };
                if tx.send(msg).is_err() {
                    update_replies_sent = false;
                    break;
                }
            }
        }
        if !update_replies_sent {
            break;
        }
        // Answers to a process restart request. Only a refusal changes what the row shows: an
        // acceptance is followed by the core leaving, and the reconnect is what ends the wait.
        let mut restart_replies_sent = true;
        for ev in &events {
            if let Event::Settings(SettingsEvent::CoreRestartResult { request_uid, error }) = ev {
                let msg = FeedMsg::CoreRestartReply {
                    request_uid: *request_uid,
                    error: error.clone(),
                };
                if tx.send(msg).is_err() {
                    restart_replies_sent = false;
                    break;
                }
            }
        }
        if !restart_replies_sent {
            break;
        }
        // Full safe-share configuration. The runtime requests it in the background after Ready
        // and retries until it arrives, so reading it here adds no request of its own; it carries
        // the settings pages the compact snapshot above has no room for.
        //
        // Built through `build_shared_config`, NOT read from the retained full snapshot: that
        // builder overlays whatever compact settings arrived after it, and it is what every write
        // and echo comparison uses. Projecting the raw snapshot instead would show — and then let
        // OK write back — values already superseded by a coin blacklisted from the context menu or
        // a take profit changed on the toolbar.
        //
        // Hence the compact events in the predicate too: they change the overlay, so they change
        // this projection even when no new full snapshot arrived.
        let raw_shared = events
            .iter()
            .any(|ev| {
                matches!(
                    ev,
                    &Event::Settings(
                        SettingsEvent::SharedConfigUpdated
                            | SettingsEvent::ClientSettingsUpdated
                            | SettingsEvent::LevManageUpdated
                    )
                )
            })
            .then(|| client.settings().build_shared_config().ok())
            .flatten();
        // Kept beside the projection for `channels.settings` alone: the probe reads fields the
        // projection does not carry, and asking the client twice would take the snapshot twice.
        if let Some(raw) = raw_shared.as_ref() {
            shared_config_sequence.note_settings_text(server.id, raw);
        }
        let core_config = raw_shared.map(|cfg| core_config_from_proto(&cfg));
        if let Some(config) = core_config {
            // What the core actually holds in its marked-markets list, for `channels.settings`;
            // see `LiveSharedConfig::note_fav_markets`.
            shared_config_sequence.note_fav_markets(server.id, &config);
            // Only a FULL snapshot lifts the write barrier. The core re-broadcasts both snapshots
            // after applying a write, and the compact one can arrive in an earlier batch: treating
            // it as the echo would replan the whole config against a still-unconfirmed base,
            // provoke another compact echo, and burn the attempt budget on a write already in
            // flight. The other two events only mean the OVERLAY changed, which is why they
            // republish the projection above.
            if events
                .iter()
                .any(|ev| matches!(ev, &Event::Settings(SettingsEvent::SharedConfigUpdated)))
            {
                shared_config_sequence.observe_update();
            }
            if client_settings_sequence.is_idle() || shared_config_sequence.automation_pending() {
                shared_config_sequence.drive(&client, server.id, &mut core_config_events);
            } else {
                shared_config_sequence.note_gated(server.id);
            }
            // Provenance travels with the message: only a real `SharedConfigUpdated` full-snapshot
            // echo may advance `core_config_recv_rev` in the store, for the same reason the write
            // barrier above does not lift on a compact-overlay republication.
            let from_full_snapshot = events
                .iter()
                .any(|ev| matches!(ev, &Event::Settings(SettingsEvent::SharedConfigUpdated)));
            if tx
                .send(FeedMsg::CoreConfig {
                    config,
                    from_full_snapshot,
                })
                .is_err()
            {
                break;
            }
        }
        // After the snapshot, never before it — and once per iteration, whichever drive produced
        // them: a `Drained` among these tells a surface that the retained page reflects everything
        // it sent, and that page must already be in the store when the surface reads it. The drive
        // in the command drain compares against the client's snapshot as it stands NOW, which is
        // the one published just above when a settings event arrived in this same iteration.
        if !send_core_config_events(core_config_events) {
            break;
        }
        let profit_state = settings_event_snapshot(
            &events,
            &client,
            |ev| matches!(ev, &Event::Settings(SettingsEvent::ProfitStateUpdated)),
            |state| {
                state
                    .settings()
                    .profit_state
                    .as_ref()
                    .map(profit_state_from_proto)
            },
        );
        if let Some(profit) = profit_state {
            if tx.send(FeedMsg::ProfitState(profit)).is_err() {
                break;
            }
        }
        // The core's own confirmed diagnostics. Read from the RETAINED snapshot rather than from
        // the event payload, and on BOTH of its events: `ProblemsUpdated` carries a replacement
        // list, while `ProblemConfirmed` carries one row that moonproto has ALREADY folded into
        // that same retained state. Rebuilding from the snapshot on either one means the two paths
        // cannot disagree, and it is what makes removals work at all — a row that vanished from a
        // full list has no event of its own.
        //
        // Nothing is ever requested here: the core sends its list unprompted on connection, and a
        // core too old for the extension simply never sends one. That is the whole compatibility
        // story — see `CoreProblems::supported`.
        //
        // `SessionReset` is the third: moonproto empties this state when a new session or a new
        // core process begins, and the re-read replaces the previous instance's findings with the
        // honest "this core has not told this connection anything" until the core pushes its own.
        //
        // An operator-requested re-read is one more reason to read the same retained state, so it
        // joins the event gate rather than branching beside it — see `CoreCmd::RefreshProblems`.
        // Every reason reads the same snapshot through the same projection, so one gate is all
        // the difference between them.
        // moonproto dropped this session's problems, Telegram, observers and update states.
        let session_reset = events
            .iter()
            .any(|ev| matches!(ev, Event::Settings(SettingsEvent::SessionReset)));
        let want_problems = problems_relist
            || events.iter().any(|ev| {
                matches!(
                    ev,
                    &Event::Settings(
                        SettingsEvent::ProblemsUpdated
                            | SettingsEvent::ProblemConfirmed { .. }
                            | SettingsEvent::SessionReset
                    )
                )
            });
        // Wrapped in `Some` because an EMPTY list is a real answer — the core looked and found
        // nothing — and the helper would otherwise drop it as "nothing to report", which is the one
        // reading this feature must never produce.
        let problems = convert::snapshot_when(want_problems, &client, |state| {
            Some(convert::problems_from_proto(&state.settings().problems))
        });
        if let Some(problems) = problems {
            if tx.send(FeedMsg::Problems(problems)).is_err() {
                break;
            }
        }
        // The core's Telegram reader snapshot. Read from the RETAINED snapshot on
        // `TelegramUpdated`, wrapping the inner `Option` in `Some` because `None` is a real
        // answer — the library holds no snapshot — and the helper would otherwise drop it.
        // No republish flag: a user Refresh is `client.telegram().refresh()` only.
        //
        // A Telegram service acknowledgement counts too: moonproto folds the state it carries into
        // the retained snapshot WITHOUT emitting `TelegramUpdated` for it, so reading on that event
        // alone would leave the outgoing-bot answer (#1174) off screen until the next push. So
        // does `SessionReset`, on which moonproto has dropped the previous session's snapshot.
        let telegram = settings_event_snapshot(
            &events,
            &client,
            |ev| {
                matches!(
                    ev,
                    &Event::Settings(SettingsEvent::TelegramUpdated | SettingsEvent::SessionReset)
                ) || matches!(
                    ev,
                    Event::Settings(SettingsEvent::ServiceSettingsApplied(result))
                        if matches!(result.state, ServiceSettingsState::Telegram(_))
                )
            },
            |state| {
                Some(
                    state
                        .settings()
                        .telegram
                        .as_ref()
                        .map(|t| Arc::new(telegram_from_proto(t))),
                )
            },
        );
        if let Some(telegram) = telegram {
            if tx.send(FeedMsg::Telegram(telegram)).is_err() {
                break;
            }
            // A reset is not an answer: the store reads any snapshot as one, so a reset with no
            // Telegram reply beside it ends stale until the core's push or a refresh answers.
            let answered = events.iter().any(|ev| {
                matches!(ev, &Event::Settings(SettingsEvent::TelegramUpdated))
                    || matches!(
                        ev,
                        Event::Settings(SettingsEvent::ServiceSettingsApplied(result))
                            if matches!(result.state, ServiceSettingsState::Telegram(_))
                    )
            });
            if session_reset && !answered && tx.send(FeedMsg::TelegramStale).is_err() {
                break;
            }
        }
        // The core's observers. Read from the RETAINED snapshot — moonproto keeps the newest
        // revision, so a delayed reply cannot roll it back — on a push AND on an observer
        // acknowledgement, which carries the resulting state without a `WatchDogsUpdated` of its
        // own (a refresh is answered that way alone), and on `SessionReset`, which drops the
        // previous session's observers and their row ids. Wrapped in `Some` because `None` is a
        // real answer: an older core holds none.
        let watchdog = settings_event_snapshot(
            &events,
            &client,
            |ev| {
                matches!(
                    ev,
                    &Event::Settings(SettingsEvent::WatchDogsUpdated | SettingsEvent::SessionReset)
                ) || matches!(
                    ev,
                    Event::Settings(SettingsEvent::ServiceSettingsApplied(result))
                        if matches!(result.state, ServiceSettingsState::Watchdog(_))
                )
            },
            |state| {
                Some(
                    state
                        .settings()
                        .watchdogs
                        .as_ref()
                        .map(|w| Arc::new(watchdog::watchdog_from_proto(w))),
                )
            },
        );
        if let Some(watchdog) = watchdog {
            // The reset dropped the previous session's observers; this read is the new start.
            if session_reset {
                watchdog_seen = false;
            }
            watchdog_seen |= watchdog.is_some();
            if tx.send(FeedMsg::Watchdog(watchdog)).is_err() {
                break;
            }
        }
        // The VPS Ubuntu status. Read from the RETAINED state, where moonproto keeps the newest
        // revision per host, so a reply carrying an older one cannot roll the screen back. The
        // event arrives before `Ready` too, which is what lets a rebooting host show its recovery
        // while the core is still logging in. Answers to this terminal's requests follow the
        // state, so a refusal finds the state it was refused against already in the store.
        // `SessionReset` drops it; the new session's own state refills it.
        let linux = settings_event_snapshot(
            &events,
            &client,
            |ev| {
                matches!(
                    ev,
                    Event::Settings(
                        SettingsEvent::LinuxUpdate { .. } | SettingsEvent::SessionReset
                    )
                )
            },
            |state| {
                Some(
                    state
                        .settings()
                        .linux_update
                        .as_ref()
                        .map(|s| Arc::new(linux_update::state_from_proto(s))),
                )
            },
        );
        if let Some(linux) = linux {
            if tx.send(FeedMsg::LinuxUpdate(linux)).is_err() {
                break;
            }
        }
        // The latest test build (MoonBot 7.73 N8+). Read from the RETAINED state, where moonproto
        // keeps the newest revision, so a delayed duplicate cannot roll it back. It arrives before
        // `Ready`; a reconnect to the same process re-announces nothing, which is why the store
        // keeps it across a lost link. A new session or process is different: moonproto drops the
        // state and says so with `SessionReset`, and the re-read clears the store with it.
        // Reading it starts no check and installs nothing.
        let test_build = settings_event_snapshot(
            &events,
            &client,
            |ev| {
                matches!(
                    ev,
                    Event::Settings(SettingsEvent::TestUpdateChanged | SettingsEvent::SessionReset)
                )
            },
            |state| {
                Some(
                    state
                        .settings()
                        .test_update
                        .as_deref()
                        .map(core_test_build_from_proto),
                )
            },
        );
        if let Some(test_build) = test_build {
            if tx.send(FeedMsg::CoreTestBuild(test_build)).is_err() {
                break;
            }
        }
        let mut linux_sent = true;
        for ev in &events {
            if let Event::Settings(SettingsEvent::LinuxUpdate {
                reply_to, error, ..
            }) = ev
            {
                if *reply_to == 0 {
                    continue;
                }
                let msg = FeedMsg::LinuxUpdateReply {
                    reply_to: *reply_to,
                    error: error.clone(),
                };
                if tx.send(msg).is_err() {
                    linux_sent = false;
                    break;
                }
            }
        }
        if !linux_sent {
            break;
        }
        // Every acknowledgement, for either service block, AFTER the snapshots above: a banner
        // that settles on one must find the state it describes already in the store.
        let mut service_sent = true;
        for ev in &events {
            if let Event::Settings(SettingsEvent::ServiceSettingsApplied(result)) = ev {
                let msg = FeedMsg::ServiceResult(service::result_from_proto(result));
                if tx.send(msg).is_err() {
                    service_sent = false;
                    break;
                }
            }
        }
        if !service_sent {
            break;
        }
        // Remaining exchange API request quota (HyperLiquid `THLRequestLimitStateCommand`). Read
        // from the RETAINED snapshot on its own event, like every settings value above: the core
        // republishes it every few minutes, so an event-driven read costs nothing between them.
        let api_quota = settings_event_snapshot(
            &events,
            &client,
            |ev| {
                matches!(
                    ev,
                    &Event::Settings(SettingsEvent::HyperliquidRequestLimitUpdated)
                )
            },
            // Wrapped in `Some` on purpose: the inner `None` is a real answer — the protocol cannot
            // represent a quota it failed to decode — and the helper would drop it as "nothing".
            |state| Some(state.settings().hyperliquid_requests_left),
        );
        if let Some(left) = api_quota {
            if tx.send(FeedMsg::ApiQuota(left)).is_err() {
                break;
            }
        }
        // Diagnostics (`channels.hl_limit`): the same number, written to its own file with the core
        // and the exchange beside it. Unlike the publication above this reports the value the
        // snapshot HOLDS, so switching the channel on mid-session answers immediately instead of
        // waiting for the next command. Gated on the switch FIRST, so the off case costs one atomic
        // load rather than a snapshot per batch.
        if crate::hl_diag::enabled() {
            if let Some(left) = client
                .snapshot()
                .map(|s| s.settings().hyperliquid_requests_left)
            {
                if api_quota.is_some() || hl_last_logged != Some(left) {
                    hl_last_logged = Some(left);
                    let exchange = client
                        .server_info()
                        .and_then(|i| i.exchange_code)
                        .map(|c| c.stable_id().to_string())
                        .unwrap_or_else(|| "-".to_string());
                    let value = match left {
                        Some(v) => v.to_string(),
                        None => "none".to_string(),
                    };
                    crate::hl_diag::line(&format!(
                        "{} exchange={exchange} requests_left={value} on_command={}",
                        crate::feed::core_label(server.id),
                        api_quota.is_some()
                    ));
                }
            }
        }
        // The global strategy engine's run state (`TStratRuntimeState`), which is NOT part of the
        // runtime state above: the core sends the two over different commands and at different
        // moments. Read from the RETAINED snapshot on its own event, like every settings value
        // here — the event carries the same flag, but the snapshot is the authority the terminal
        // renders from, so nothing can drift if the core repeats or reorders them.
        let strategies_running = settings_event_snapshot(
            &events,
            &client,
            |ev| matches!(ev, &Event::Strat(StratEvent::RuntimeState { .. })),
            |state| {
                state
                    .strats()
                    .strategies_running()
                    .map(|running| (running, state.strats().active_strategy_ids()))
            },
        );
        if let Some((running, ids)) = strategies_running {
            selection_guard.observe_runtime(running, ids.as_deref());
            run_state_seen.trading = true;
            if tx.send(FeedMsg::StrategiesRunning(running, ids)).is_err() {
                break;
            }
        }
        // Core resource telemetry (protocol v4 `Event::KernelHealth`). Read from the
        // RETAINED snapshot (`kernel_health()`), not the event payload, matching the
        // license/settings idiom above: the retained value keeps the last memory sample
        // between CPU-only Pings. The store bumps `sys_rev` only on a metric change, and
        // repaints are capped by the 250ms backend throttle + the panel `RenderGate`.
        let sys_status = settings_event_snapshot(
            &events,
            &client,
            |ev| matches!(ev, &Event::KernelHealth(_)),
            |state| sys_status_from_proto(state.kernel_health(), now_ms_i64()),
        );
        if let Some(sys) = sys_status {
            if tx.send(FeedMsg::SysStatus(sys)).is_err() {
                break;
            }
        }
        // News/tags: read the retained `NewsState` only when an `Event::News` arrived, matching the
        // license/settings idiom. The store gates the panel with `news_rev` only on a real change,
        // so a duplicate frame that reduces to the same logical set does not repaint.
        let news = settings_event_snapshot(
            &events,
            &client,
            |ev| matches!(ev, &Event::News(_)),
            |state| Some(convert::news_snapshot_from_proto(state.news())),
        );
        if let Some(news) = news {
            if tx.send(FeedMsg::News(news)).is_err() {
                break;
            }
        }
        // Account-plane answers, both of which arrive directly in an Engine API response event.
        // ONE pass over the batch: `events` is the whole domain drain (ticks, book, orders) on a
        // thread that runs per core, and these two answers are rare enough that a second traversal
        // would cost far more than it carries.
        //
        // API-key expiration publishes successful answers only. A failed check is logged and
        // otherwise ignored, so one dropped request does not erase the last known day count and
        // cannot be mistaken for "this key has no expiration".
        let mut hedge_mode = None;
        let mut api_expiry = None;
        for ev in &events {
            match ev {
                Event::Account(AccountEvent::HedgeModeUpdated { hedge_mode: on, .. }) => {
                    // FIRST match in the batch, as the `find_map` this replaced took — the single
                    // pass is an efficiency change, not a behaviour one.
                    hedge_mode = hedge_mode.or(Some(*on));
                }
                Event::Account(AccountEvent::ApiExpirationUpdated { expiration, .. }) => {
                    let exchange = client.server_info().and_then(|info| info.exchange_code);
                    let Some(expiry) = convert::api_key_expiry_from_proto(
                        *expiration,
                        SystemTime::now(),
                        exchange,
                    ) else {
                        log::warn!(
                            "{} ignored implausible API key expiry",
                            crate::feed::core_label(server.id)
                        );
                        continue;
                    };
                    // Logged because nothing else observes this path: the value changes about once
                    // a day, so a silent success is indistinguishable from a request that never
                    // left. Rare enough (once per connect, then six-hourly) to cost nothing. The
                    // RAW count is logged beside the accepted one so core-side oddities stay
                    // visible instead of vanishing into the display: a legacy answer's `-1000`,
                    // which the sanity range drops, and the round `+1000` current cores send.
                    log::info!(
                        "{} api key: known={} days_left={:?} reported={:?}",
                        crate::feed::core_label(server.id),
                        expiry.known,
                        expiry.days_left,
                        expiration.reported_days_left()
                    );
                    api_expiry = Some(expiry);
                }
                Event::Account(AccountEvent::ApiExpirationUpdateFailed { error, .. }) => {
                    // Retry sooner than the full interval: a core that was merely busy should not
                    // wait six hours for its first day count.
                    account_reconciliation.retry_api_expiry(Instant::now());
                    if api_expiry_failed_before {
                        log::debug!(
                            "{} api expiration check failed again: {error}",
                            crate::feed::core_label(server.id)
                        );
                    } else {
                        api_expiry_failed_before = true;
                        log::warn!(
                            "{} api expiration check failed: {error}",
                            crate::feed::core_label(server.id)
                        );
                    }
                }
                _ => {}
            }
        }
        if let Some(on) = hedge_mode {
            if tx.send(FeedMsg::HedgeMode(on)).is_err() {
                break;
            }
        }
        if let Some(expiry) = api_expiry {
            if tx.send(FeedMsg::ApiExpiry(expiry)).is_err() {
                break;
            }
        }
        let wanted = market_role.wanted();
        let dirty_markets = if market_role.is_provider() {
            market_dirty_from_events(&events, wanted, force_market_sample)
        } else {
            None
        };
        let want_log =
            server.feed.log || (station.is_some() && client.active_subscriptions().server_logs);
        // detect-diag: report a subset of server feed flags once per process. The line includes
        // detects/reports/log but not alerts; `Event::Detect` can still run with detects=false when
        // alerts=true. Controlled by `channels.detect`, off by default.
        {
            use std::sync::OnceLock;
            static FLAGS_ONCE: OnceLock<()> = OnceLock::new();
            if crate::detect_diag::enabled() && FLAGS_ONCE.set(()).is_ok() {
                crate::detect_diag::line(&format!(
                    "[live] flags: feed.detects={} feed.reports={} feed.log={}",
                    server.feed.detects, server.feed.reports, want_log
                ));
            }
        }
        // `want_log` gates only UI/disk PUBLICATION further below. A rejected
        // `request_version_update` is fire-and-forget, so `ServerLog` is its only reply channel,
        // and `feed.log = false` must not be able to hide it from the update state machine: read
        // it here, ahead of and independent from the publication-gated block.
        for ev in &events {
            if let Event::ServerLog(l) = ev {
                // Asked not to send its log, the core still does, well after the lines a core
                // flushes around Ready: it does not understand the request.
                if log_delivery_off
                    && !log_delivery_ignored
                    && ready_since.is_some_and(|t| t.elapsed() >= crate::feed::LOG_DELIVERY_GRACE)
                {
                    log_delivery_ignored = true;
                    log::info!(
                        "[{}] the core keeps sending its log after it was asked to stop",
                        crate::feed::core_label(server.id)
                    );
                    let _ = tx.send(FeedMsg::LogDeliveryIgnored(true));
                }
                if let Some(refusal) = crate::feed::core_update_refusal(&l.msg) {
                    log::warn!(
                        "[{}] core update refused: {}",
                        crate::feed::core_label(server.id),
                        crate::applog::redact::addresses(&l.msg)
                    );
                    let _ = tx.send(FeedMsg::CoreUpdateRejected(refusal));
                }
                dex_switch::forward_rejection(server.id, &l.msg, tx);
            }
        }
        // Requested traces and order-line replies are independent of the feed subscriptions.
        if !events.is_empty() {
            // A strategy may notify Telegram even when the detects panel is disabled.
            let has_detect = events.iter().any(|ev| matches!(ev, Event::Detect(_)));
            let mut detects: Vec<DetectRow> = Vec::new();
            let mut logs: Vec<CoreLogLine> = Vec::new();
            let mut tg_events: Vec<CoreTgEvent> = Vec::new();
            // Snapshot for fields of the strategy that produced the detect (SoundAlert/KeepAlert/sound).
            let detect_snap = has_detect.then(|| client.snapshot()).flatten();
            // Strategy schema for fallback to default_value: the server omits fields equal to the
            // schema default, including sound/SoundAlert.
            let detect_schema = detect_snap
                .as_ref()
                .and_then(|s| s.strats().strategy_schema());
            for ev in &events {
                match ev {
                    Event::ServerLog(l) if want_log => {
                        let ms = l.unix_millis();
                        let recv_ms = now_ms_i64();
                        // Core text is foreign input and can name the machine it runs on. The file
                        // writer redacts on its own; this call covers the UI copy below, which does
                        // not pass through it.
                        let msg = crate::applog::redact::addresses(&l.msg);
                        // Write to disk immediately through the buffer; split time into date and clock.
                        let (date, hms) = crate::applog::split_unix_ms(ms);
                        log_writer.write(&date, &hms, "INFO", "", &msg);
                        logs.push(CoreLogLine {
                            time_ms: ms,
                            recv_ms,
                            msg: msg.into_owned(),
                        });
                    }
                    Event::Detect(d)
                        if server.feed.detects || (server.feed.alerts && d.is_alert_fire()) =>
                    {
                        tg_events.extend(tg_detect(detect_snap.as_deref(), d));
                        let strat = detect_snap
                            .as_ref()
                            .and_then(|s| s.strats().snapshot(d.strategy_id));
                        let params = strat
                            .map(|st| alert_params(st, detect_schema))
                            .unwrap_or_default();
                        // Empty ONLY when no strategy produced this — an alert firing. An unnamed
                        // strategy still names itself by id, so neither the card nor the chart
                        // caption has to guess which of the two it is looking at.
                        let strat_name = detect_strat_name(strat);
                        let strat_name = if station.is_some() {
                            crate::applog::redact::core_diagnostic(&strat_name, server.key.expose())
                        } else {
                            strat_name
                        };
                        if crate::detect_diag::enabled() {
                            crate::detect_diag::line(&format!(
                                "[feed] detect market={} {} strat_found={} sound_alert={} is_alert={}",
                                d.market_name,
                                crate::feed::strat_label(Some(d.strategy_id), &strat_name),
                                strat.is_some(),
                                params.sound_alert,
                                d.is_alert_fire(),
                            ));
                        }
                        let (native, msg) = crate::feed::NativeDetect::from_sdk(
                            d,
                            station.map(|_| server.key.expose()),
                        );
                        detects.push(DetectRow {
                            native: Some(native),
                            // Numbered by the store on arrival, which outlives this run.
                            seq: 0,
                            market: d.market_name.clone(),
                            time_ms: now_ms(),
                            sound_alert: params.sound_alert,
                            keep_alert_secs: params.keep_alert_secs,
                            add_to_chart: params.add_to_chart,
                            keep_in_chart_secs: params.keep_in_chart_secs,
                            sound_name: params.sound_name,
                            is_alert: d.is_alert_fire(),
                            // Kind of the strategy that produced the detect, used for its type badge.
                            // Without a strategy snapshot, mark an alert fire as Alerts kind (22).
                            kind: strat
                                .map(|st| st.kind().ordinal())
                                .unwrap_or(if d.is_alert_fire() { 22 } else { 0 }),
                            is_short: strat.map(|st| st.is_short()).unwrap_or(false),
                            msg,
                            strat_name,
                        });
                    }
                    // Not wanted for the detects feed, but still one its strategy may report.
                    Event::Detect(d) => {
                        tg_events.extend(tg_detect(detect_snap.as_deref(), d));
                    }
                    // The archived order traces of one closed trade, asked for by a trade window.
                    // Ahead of the replica arm and outside its `feed.reports` gate: the answer is
                    // the window's, not the writer's, and a core whose report feed is off can
                    // still be asked about a trade the terminal read from an older replica.
                    Event::Report(ReportEvent::TraceReady { ticket, traces }) => {
                        log::debug!(
                            "{} report traces uid={}: {} archived line(s)",
                            crate::feed::core_label(server.id),
                            ticket.report_uid,
                            traces.len()
                        );
                        let lines: Arc<[crate::feed::ArchivedOrderTrace]> = Arc::from(
                            crate::feed::report_traces::archived_traces_from_proto(traces),
                        );
                        // Filed locally first — empty included, so the row is not asked about
                        // again on every start — then handed to whoever asked.
                        if let Some(sink) = &trace_sink {
                            sink.send(TraceDbMsg::Answer {
                                core_uid: server.uid,
                                report_uid: ticket.report_uid,
                                lines: lines.clone(),
                            });
                        }
                        trace_asks.answered(
                            ticket.report_uid,
                            crate::feed::ReportTracesOutcome::Ready(lines),
                        );
                    }
                    // The order lines the core's chart still keeps on one market, asked for by a
                    // chart that opened it. Only answers to a one-market request are this
                    // terminal's: it never asks for all markets at once.
                    Event::OrderLines(moonproto::OrderLinesEvent::Ready {
                        ticket,
                        lines,
                        segments,
                    }) => {
                        if let Some(market) = ticket.market.as_deref() {
                            let snapshot =
                                crate::feed::core_order_lines::core_order_lines_from_proto(
                                    market,
                                    lines,
                                    segments.as_deref(),
                                );
                            // The size of one market's answer, which is what decides whether
                            // asking per chart opening stays cheap.
                            log::info!(
                                "{} order lines {market}: {} segment(s), {} figure(s), {} point(s)",
                                crate::feed::core_label(server.id),
                                snapshot.segments.len(),
                                snapshot.figures.len(),
                                snapshot.point_count()
                            );
                            let _ = tx.send(FeedMsg::CoreOrderLines(snapshot));
                        }
                    }
                    Event::OrderLines(moonproto::OrderLinesEvent::Failed { ticket, error }) => {
                        log::warn!(
                            "{} order lines {:?} failed: {error}",
                            crate::feed::core_label(server.id),
                            ticket.market
                        );
                    }
                    Event::Report(ReportEvent::TraceFailed { ticket, error }) => {
                        log::warn!(
                            "{} report traces for uid={} failed: {error}",
                            crate::feed::core_label(server.id),
                            ticket.report_uid
                        );
                        trace_asks.answered(
                            ticket.report_uid,
                            crate::feed::ReportTracesOutcome::Failed(error.clone()),
                        );
                    }
                    // Typed report-database replica: send schema, rows, catch-up state, and
                    // reconciliation results to the SQLite writer, the sole write-connection owner.
                    // Addressed to this client only (MoonBot 7.74 F6+): its hide/restore batch was
                    // selected under a report database the core no longer has, and nothing in it
                    // changed. Surfaced whether or not this terminal replicates the report.
                    Event::Report(ReportEvent::RowsChangeRejected {
                        request_uid,
                        current_epoch,
                    }) => {
                        if let Some(message) = report_tickets.rejected(*request_uid) {
                            let _ = tx.send(message);
                        }
                        log::warn!(
                            "{} отклонило скрытие/восстановление сделок uid={request_uid}: \
                             база отчёта сменилась или не проверена (epoch={current_epoch:?})",
                            crate::feed::core_label(server.id)
                        );
                    }
                    Event::Report(rev) if server.feed.reports => {
                        // The echo of this terminal's own batch confirms its request.
                        if let ReportEvent::RowsDeleted(change) = rev {
                            if let Some(ticket) =
                                report_tickets.confirmed(change.request_uid, change.epoch)
                            {
                                let _ = tx.send(FeedMsg::ReportRowsOutcome {
                                    ticket,
                                    confirmed: true,
                                });
                            }
                        }
                        // The trace store's three inputs, read off the same events the replica
                        // writer gets and independent of whether that writer is running: a closed
                        // row's traces are worth keeping even when the replica file is not.
                        match rev {
                            ReportEvent::Schema(schema) => {
                                trace_fields = trace_field_indices(schema);
                                if let Some((tracker, _)) = &mut exit_fills {
                                    tracker.set_schema(schema);
                                }
                                // A revision keeps the rows: what was remembered of them stays.
                                capture = match (
                                    capture.take(),
                                    capture::CaptureFields::from_schema(schema),
                                ) {
                                    (Some(mut tracker), Some(fields)) => {
                                        tracker.refield(fields);
                                        Some(tracker)
                                    }
                                    (None, Some(fields)) => {
                                        Some(capture::CaptureTracker::new(fields))
                                    }
                                    (_, None) => None,
                                };
                            }
                            ReportEvent::RowUpsert(row) => {
                                if let Some((tracker, sink)) = &mut exit_fills {
                                    if let Some(link) = tracker.on_report_row(row, now_ms_i64()) {
                                        sink.send(link);
                                    }
                                }
                                if let (Some(fields), Some(sink)) = (trace_fields, &trace_sink) {
                                    if let Some(report_uid) = closed_row_uid(row, fields) {
                                        sink.send(TraceDbMsg::RowClosed {
                                            core_uid: server.uid,
                                            report_uid,
                                            ask: trace_ask_sink.clone(),
                                        });
                                    }
                                }
                                match capture.as_mut().and_then(|tracker| tracker.on_row(row)) {
                                    Some(capture::RowEdge::Opened {
                                        rec_id,
                                        coin,
                                        buy,
                                        strategy,
                                        emulator,
                                    }) => {
                                        tg_events.extend(tg_opened(
                                            client.snapshot().as_deref(),
                                            strategy,
                                            emulator,
                                            rec_id,
                                            &coin,
                                            buy,
                                        ));
                                        let _ = tx.send(FeedMsg::TradeOpened {
                                            rec_id,
                                            coin,
                                            quote: server.market.clone(),
                                            buy,
                                            emulator,
                                        });
                                    }
                                    Some(capture::RowEdge::Closed(rec_id, closed)) => {
                                        let _ = tx.send(FeedMsg::TradeClosed {
                                            rec_id,
                                            coin: closed.coin,
                                            quote: server.market.clone(),
                                            buy: closed.buy,
                                            close: closed.close,
                                            emulator: closed.emulator,
                                        });
                                    }
                                    None => {}
                                }
                            }
                            ReportEvent::RowDelete { rec_id } => {
                                if let Some((tracker, _)) = &mut exit_fills {
                                    tracker.forget_row(*rec_id);
                                }
                            }
                            // A page row carries the core's whole column set: the open rows on
                            // it are what a later partial close completes itself from, and its
                            // waiting buys what a later partial fill is announced from.
                            ReportEvent::SyncPage(page) => {
                                if let Some((tracker, _)) = &mut exit_fills {
                                    for row in page.rows.iter() {
                                        tracker.on_page_row(row);
                                    }
                                }
                                if let Some(tracker) = capture.as_mut() {
                                    for row in page.rows.iter() {
                                        tracker.on_page_row(row);
                                    }
                                }
                            }
                            ReportEvent::SyncComplete(_) => {
                                if let Some(sink) = &trace_sink {
                                    sink.send(TraceDbMsg::Backfill {
                                        core_uid: server.uid,
                                        ask: trace_ask_sink.clone(),
                                    });
                                }
                            }
                            _ => {}
                        }
                        if reports.is_some() {
                            if let Some(progress) =
                                report_sync.observe(rev, crate::util::time::now_unix_ms_i64())
                            {
                                let _ = tx.send(FeedMsg::ReportSync(progress));
                            }
                        }
                        if let Some(sink) = reports {
                            match rev {
                                ReportEvent::Schema(s) => sink.send(DbMsg::Schema {
                                    core_uid: server.uid,
                                    schema: s.clone(),
                                }),
                                ReportEvent::RowUpsert(row) => sink.send(DbMsg::Upsert {
                                    core_uid: server.uid,
                                    core_name: server.name.clone(),
                                    row: row.clone(),
                                }),
                                ReportEvent::RowDelete { rec_id } => sink.send(DbMsg::Delete {
                                    core_uid: server.uid,
                                    rec_id: *rec_id,
                                }),
                                // Bulk soft-delete/restore echo: flip the `deleted` flag on the
                                // named rows rather than dropping them, so a restore can undo it.
                                ReportEvent::RowsDeleted(change) => sink.send(DbMsg::SetDeleted {
                                    core_uid: server.uid,
                                    change: change.clone(),
                                }),
                                ReportEvent::SyncStarted { request, .. } => log::info!(
                                    "отчёты: {} sync начат (from_rec_id={})",
                                    crate::feed::core_label(server.id),
                                    request.from_rec_id,
                                ),
                                // Catch-up page: the writer applies it in a transaction and
                                // acknowledges it with `page_applied` after commit. Until then the
                                // library requests no next page. A recreation also clears the local
                                // replica and re-declares the terminal's full-history policy after ACK.
                                ReportEvent::SyncPage(page) => sink.send(DbMsg::Page {
                                    core_uid: server.uid,
                                    core_name: server.name.clone(),
                                    page: page.clone(),
                                    ack: client.reports(),
                                }),
                                // Catch-up advances by newRecID, so it cannot see a soft-delete,
                                // restore or retention removal of an OLDER row that happened while
                                // this terminal was offline. Ask for the core's compact alive map
                                // and hold the completion: its checkpoint is committed by the
                                // transaction that applies that map, never here.
                                ReportEvent::SyncComplete(done) => {
                                    sink.send(DbMsg::SyncComplete {
                                        core_uid: server.uid,
                                        done: done.clone(),
                                    });
                                    match client.reports().reconcile_alive(done) {
                                        Ok(ticket) => {
                                            pending_alive = Some((ticket, done.clone()));
                                        }
                                        // Fail-closed by construction: with no map the checkpoint
                                        // does not advance, and the next connection repeats
                                        // catch-up from the last committed start state.
                                        Err(e) => {
                                            pending_alive = None;
                                            log::warn!(
                                                "отчёты: {} запрос карты живых строк не \
                                                 ушёл: {e:?}",
                                                crate::feed::core_label(server.id),
                                            );
                                        }
                                    }
                                }
                                ReportEvent::OpenRowsCheckStarted { rec_ids } => {
                                    open_rows_check_started = true;
                                    log::info!(
                                        "отчёты: {} проверка открытых строк начата ({} шт)",
                                        crate::feed::core_label(server.id),
                                        rec_ids.len(),
                                    );
                                }
                                ReportEvent::OpenRowsCheckComplete { rec_ids } => {
                                    log::info!(
                                        "отчёты: {} проверка открытых строк завершена \
                                         ({} шт)",
                                        crate::feed::core_label(server.id),
                                        rec_ids.len(),
                                    );
                                    // A full page may have more open rows below it. Each step
                                    // goes strictly below the page it follows, so the walk ends;
                                    // the writer drops the step if a newer walk replaced it.
                                    if open_rows_check_started
                                        && rec_ids.len() >= crate::db::OPEN_ROWS_PAGE
                                    {
                                        open_rows_check_started = false;
                                        sink.send(DbMsg::RecheckOpenRows {
                                            core_uid: server.uid,
                                            after: Some(rec_ids.clone()),
                                            reports: client.reports(),
                                        });
                                    }
                                }
                                // Authoritative visibility for 1..=covered_up_to. Only a map that
                                // describes the catch-up this feed asked about may be applied;
                                // anything else would hide live rows and then record that as
                                // reconciled.
                                ReportEvent::AliveMapComplete(map) => {
                                    match alive_map_action(
                                        pending_alive.as_ref(),
                                        map.ticket,
                                        map.epoch,
                                        map.covered_up_to,
                                        map.outcome,
                                    ) {
                                        AliveAction::Apply(checkpoint) => {
                                            pending_alive = None;
                                            sink.send(DbMsg::AliveMap {
                                                core_uid: server.uid,
                                                map: map.clone(),
                                                checkpoint,
                                            });
                                        }
                                        AliveAction::Wipe => {
                                            pending_alive = None;
                                            sink.send(DbMsg::ReplicaRecreated {
                                                core_uid: server.uid,
                                                reports: client.reports(),
                                            });
                                        }
                                        AliveAction::Ignore(why) => log::warn!(
                                            "отчёты: {} карта живых строк отклонена \
                                             ({why}): epoch={}, covered_up_to={}, outcome={:?}",
                                            crate::feed::core_label(server.id),
                                            map.epoch,
                                            map.covered_up_to,
                                            map.outcome,
                                        ),
                                    }
                                }
                                ReportEvent::SchemaRejected { reason } => log::error!(
                                    "отчёты: {} схема отвергнута: {reason}",
                                    crate::feed::core_label(server.id),
                                ),
                                // Matched by the arms above this one, before the replica gate.
                                ReportEvent::TraceReady { .. }
                                | ReportEvent::TraceFailed { .. }
                                | ReportEvent::RowsChangeRejected { .. } => {}
                            }
                        }
                    }
                    // Diagnostics through the moonproto-diagnostics feature, OFF by default. In a
                    // normal build, packets rejected by the library parser/validation disappear
                    // without a trace. This is how BB1 report sync stalled: a page was rejected
                    // silently and the cursor did not move for days. For a catch-up page (CmdId=39),
                    // decode the header to show WHAT the server sent (row_count/last/max_rec_id)
                    // and why validation failed.
                    #[cfg(feature = "moonproto-diagnostics")]
                    Event::ParseFailed { cmd, len, payload } => {
                        let mut extra = String::new();
                        if payload.first() == Some(&39) && payload.len() >= 37 {
                            let i = |a: usize| {
                                i64::from_le_bytes(payload[a..a + 8].try_into().unwrap())
                            };
                            let ru = u64::from_le_bytes(payload[11..19].try_into().unwrap());
                            let rc = u16::from_le_bytes(payload[35..37].try_into().unwrap());
                            extra = format!(
                                " sync-page: request_uid={ru} last_rec_id={} max_rec_id={} row_count={rc}",
                                i(19),
                                i(27),
                            );
                        }
                        log::warn!(
                            "отчёты(diag): {} пакет отвергнут: cmd={cmd:?} len={len}{extra}",
                            crate::feed::core_label(server.id),
                        );
                    }
                    _ => {}
                }
            }
            if !logs.is_empty() {
                log_writer.flush(); // One flush per batch, not per line, keeps disk from becoming a bottleneck.
                if tx.send(FeedMsg::ServerLog(logs)).is_err() {
                    break;
                }
            }
            // detect-diag: count the Event::Detect items actually drained and those with
            // AddToChart>0. raw>0 with with_chart=0 means the strategy lacks AddToChart, so no tab
            // should appear and this is not a chart bug. This block runs only when `detects` is
            // nonempty, so it never logs raw=0.
            if server.feed.detects && !detects.is_empty() && crate::detect_diag::enabled() {
                let raw = detects.len();
                let with_chart = detects.iter().filter(|d| d.add_to_chart > 0).count();
                crate::detect_diag::line(&format!(
                    "[live] drained detects raw={raw} add_to_chart>0={with_chart}"
                ));
            }
            if !detects.is_empty() && tx.send(FeedMsg::Detects(detects)).is_err() {
                break;
            }
            if !tg_events.is_empty() && tx.send(FeedMsg::TelegramEvents(tg_events)).is_err() {
                break;
            }
        }

        // Capture this turn now so terminal states survive removal during the line cooldown, or
        // until the next table on a station, which sends no line copies.
        // Full row construction is reserved for a due table or leading-edge line publication.
        let orders_now = Instant::now();
        let debts = OrderDebts::of_turn(
            station.is_some(),
            has_orders_table_event,
            has_order_line_event,
        );
        if server.feed.orders && debts.table {
            orders_table.queue(orders_now);
        }
        if server.feed.orders && debts.lines {
            orders_lines.queue(orders_now);
        }
        if server.feed.orders && has_order_line_event {
            pending_finals.extend(order_finals(&events, now_ms_i64()));
            if let Some(snap) = client.snapshot() {
                pending_turns.push(build_captured_rows(server.id, &snap, &events));
            }
        }
        if server.feed.orders
            && (had_domain_event || orders_table.is_queued() || orders_lines.is_queued())
        {
            // Nothing is built while the consumer still holds this core's previous batch: a full
            // table four times a second into a loop that is not reading is what exhausted a
            // station's memory (#1081). Both debts and the captured turns stay here, taking that
            // batch wakes this loop, and the sleep below leaves the held deadlines out.
            let publish = OrdersPublish::decide(
                orders_table.is_due(orders_now),
                orders_lines.is_due(orders_now),
            )
            .filter(|_| tx.order_batch_admitted());
            // Read the snapshot only for a publication that is actually owed, as above.
            if let Some(publish) = publish {
                match client.snapshot() {
                    Some(snap) => {
                        snapshotless_orders = false;
                        let mut rows = coalesced_order_rows(
                            build_snapshot_rows(server.id, &snap),
                            pending_turns.take(),
                            std::mem::take(&mut pending_finals),
                        );
                        rows.round_trip_fee_pct = convert::round_trip_fee_pct(&snap);
                        let published_at = Instant::now();
                        orders_lines.mark_attempt(published_at);
                        if publish == OrdersPublish::Table {
                            // Not `orders_now`: that is when the turn DECIDED, and the cooldown
                            // has to run from when the table actually went out, after the rows
                            // were built. Stamping the earlier moment shortens every period by
                            // the cost of building them.
                            orders_table.mark_attempt(published_at);
                        }
                        if tx.send(publish.message(rows)).is_err() {
                            break;
                        }
                        if publish == OrdersPublish::Table
                            && std::mem::take(&mut order_snapshot_pending)
                        {
                            let _ = tx.send(FeedMsg::OrdersConfirmed);
                        }
                    }
                    // Retain both debts while preventing a zero-wait loop at client teardown.
                    None => {
                        orders_table.defer(orders_now);
                        orders_lines.defer(orders_now);
                        if !snapshotless_orders {
                            snapshotless_orders = true;
                            log::warn!(
                                "{} has no state snapshot while orders are due; the table \
                                 waits for one",
                                crate::feed::core_label(server.id)
                            );
                        }
                    }
                }
            }
        }

        // Strategy-edit carrier: publish `open`/`resolved` on their own ~250 ms cadence, well
        // under the 1 Hz gate below, so a button press gets pending feedback before a user
        // concludes it did nothing. Runs every tick, not only ones with a fresh domain event: the
        // retained latch is what decides whether there is anything to send, so a publish delayed
        // by the rate limit still goes out on the very next tick instead of waiting for another
        // edit event that may never come.
        if let Some(snap) = server.feed.strategies.then(|| client.snapshot()).flatten() {
            let strats = snap.strats();
            let edit_sig = strategy_edit_sig(strats.strategy_edits());
            strat_edit_publish_pending |= edit_sig != last_strat_edit_sig;
            let publish_edits = strat_edit_publish_pending
                && last_strat_edit_pub.elapsed() >= Duration::from_millis(250);
            // A delayed echo may be the only reason this turn woke. Publish any changed rows
            // before releasing their pending edits, using the same SDK snapshot for both.
            let had_resolution = publish_edits && !pending_strat_edit_notes.is_empty();
            let check_strategies =
                (had_domain_event || pending_strat_db_delivery.is_some() || strat_db_retry_due)
                    && last_strats.elapsed() >= Duration::from_secs(1);
            if first_after_restart || had_resolution || check_strategies {
                last_strats = Instant::now();

                // Publish the schema (per-kind sections/fields) when its revision changes.
                let sr = strats.strategy_schema_revision();
                if sr != last_schema_rev {
                    last_schema_rev = sr;
                    if let Some(schema) = strats.strategy_schema() {
                        // Field defaults used to normalize strat_db dumps; see below.
                        strat_schema_defaults = schema_default_fields(schema);
                        if tx
                            .send(FeedMsg::StrategySchema(build_schema_model(schema)))
                            .is_err()
                        {
                            break;
                        }
                    }
                }

                // Publish contents/values when the signature changes (id/ver/last_date/checked).
                let sig = convert::strategies_publish_sig(
                    strats
                        .snapshots()
                        .map(|s| (s.strategy_id, s.strategy_ver, s.last_date, s.checked)),
                );
                let delivery_result =
                    pending_strat_db_delivery
                        .as_ref()
                        .and_then(|(generation, ack)| match ack.try_recv() {
                            Ok(committed) => Some((*generation, committed)),
                            Err(TryRecvError::Empty) => None,
                            Err(TryRecvError::Disconnected) => Some((*generation, false)),
                        });
                if let Some((generation, committed)) = delivery_result {
                    pending_strat_db_delivery = None;
                    apply_strategy_delivery_ack(
                        generation,
                        committed,
                        &mut last_strat_db_generation,
                        &mut strat_db_retry_due,
                        &mut strat_db_initial,
                    );
                }
                let strategies_changed = first_after_restart || sig != last_strat_sig;
                if strategies_changed {
                    last_strat_sig = sig;
                    // The archive writer can lag behind a deletion. Retain the IDs observed on
                    // this connection before publishing the replacement strategy set.
                    strategy_placements
                        .reserve_strategy_ids(strats.snapshots().map(|row| row.strategy_id));
                    // A confirmed whitelist edit or a check toggle moves the signature, so it lands
                    // here; a same-revision completion of fields does not, and is seen with the
                    // next change instead.
                    let info = snap.server_info();
                    let compact = compact_flag.read(&snap.kernel_health());
                    let eligible = compact_expand::eligibility(
                        compact,
                        compact_expand::supports_expand(
                            info.server_version,
                            info.version_suffix.as_deref(),
                        ),
                    );
                    let restartable = compact == Some(true)
                        && crate::feed::core_restart_supported(
                            info.server_version,
                            info.version_suffix.as_deref(),
                        );
                    let change = whitelist_watch.observe(
                        strats.snapshots().filter_map(|s| {
                            match s.fields.get(crate::feed::FIELD_COINS_WHITE_LIST) {
                                Some(moonproto::FieldValue::String(text)) if s.checked => {
                                    Some(text.as_str())
                                }
                                _ => None,
                            }
                        }),
                        eligible,
                        restartable,
                    );
                    if !change.unloaded.is_empty() {
                        log::info!(
                            "{} whitelists dropped {} coin(s) the Compact core keeps until a restart: {}",
                            crate::feed::core_label(server.id),
                            change.unloaded.len(),
                            change.unloaded.join(",")
                        );
                        let _ = tx.send(FeedMsg::CompactRestartOffer(change.unloaded));
                    }
                    if change.expand {
                        match client.markets().expand_compact() {
                            Ok(_) => log::info!(
                                "{} whitelist gained a coin; compact market expansion requested",
                                crate::feed::core_label(server.id)
                            ),
                            Err(error) => {
                                whitelist_watch.settled(false);
                                log::warn!(
                                    "{} compact market expansion request failed: {error}",
                                    crate::feed::core_label(server.id)
                                );
                            }
                        }
                    }
                    // The order table's Strat column resolves strat_id to kind through this same
                    // registry in `build_order_row`. The registry is populated AFTER orders, while
                    // the table normally rebuilds only on order events, so raw strat_id values are
                    // visible until then. A strategy-set change must resolve the names again:
                    // queue the table so it rebuilds within its own period even without a new order
                    // event, and `order_wait` below wakes the loop on that deadline.
                    if server.feed.orders {
                        orders_table.queue(Instant::now());
                    }
                    let strategies: Vec<StrategyRow> = strats
                        .snapshots()
                        .map(|s| {
                            let name = strat_display_name(s);
                            let fields = s
                                .fields
                                .iter()
                                .map(|(n, v)| (n.to_string(), fmt_field(v)))
                                .collect();
                            StrategyRow {
                                id: s.strategy_id,
                                name,
                                kind: strat_kind_name(s.kind().ordinal()).to_string(),
                                kind_ordinal: s.kind().ordinal(),
                                folder_path: s.path.to_string(),
                                last_edit_ms: s.last_edit_time().unix_millis(),
                                active: None,
                                checked: s.checked,
                                is_short: s.is_short(),
                                fields,
                            }
                        })
                        .collect();
                    let rows = if waiting_for_strategy_rows {
                        FeedMsg::StrategiesRetained(strategies)
                    } else {
                        FeedMsg::Strategies(strategies)
                    };
                    if tx.send(rows).is_err() {
                        break;
                    }
                }

                // The core's folder tree, empty folders included. Read on its own cursor rather
                // than inside the block above: a folder created or deleted with no strategy in it
                // moves nothing the strategy signature covers, and that folder is exactly the one
                // this list exists to carry.
                let folders_version = strats.folders_last_modified();
                if folders_version != last_folders_version || strategies_changed {
                    last_folders_version = folders_version;
                    let folders = convert::folders_from_proto(strats);
                    // Digested rather than compared: the tree is republished on every strategy
                    // change, and holding a second copy of every path per core to answer "did it
                    // move" costs more than the fold does.
                    let digest = folders.paths.iter().fold(
                        u64::from(folders.supported) | (u64::from(folders.editable) << 1),
                        |acc, path| {
                            let mut hasher = std::collections::hash_map::DefaultHasher::new();
                            std::hash::Hash::hash(path, &mut hasher);
                            acc.wrapping_mul(1099511628211)
                                .wrapping_add(std::hash::Hasher::finish(&hasher))
                        },
                    );
                    if digest != last_folders_digest {
                        last_folders_digest = digest;
                        if tx.send(FeedMsg::Folders(folders)).is_err() {
                            break;
                        }
                    }
                }
                // The database cursor is separate from the UI cursor: schema defaults can arrive
                // after an unchanged strategy set, and a full writer queue must leave the set due
                // for retry. Dumps are incomplete until defaults are available. A station with the
                // account profile keeps the archive too: it watches all the time, so it is where a
                // new terminal fills its history from (`strat_db::sync`).
                if account
                    && pending_strat_db_delivery.is_none()
                    && strategy_db_export_due(
                        !strat_schema_defaults.is_empty(),
                        sr,
                        sig,
                        last_strat_db_generation,
                    )
                {
                    if let Some(sink) = crate::strat_db::sink() {
                        local_strat_edits.prune();
                        let dumps: Vec<crate::strat_db::StratDump> = strats
                            .snapshots()
                            .map(|s| {
                                strat_db_dump(
                                    s,
                                    &strat_schema_defaults,
                                    local_strat_edits.is_local(s.strategy_id),
                                )
                            })
                            .collect();
                        let (ack, ack_rx) = sync_channel(1);
                        if sink.send(crate::strat_db::StratMsg::FullSet {
                            core_uid: server.uid,
                            core_name: server.name.clone(),
                            initial: strat_db_initial,
                            strategies: dumps,
                            ack,
                        }) {
                            pending_strat_db_delivery = Some(((sr, sig), ack_rx));
                            strat_db_retry_due = false;
                        } else {
                            strat_db_retry_due = true;
                        }
                    }
                }
            }
            if publish_edits {
                let open: Vec<StrategyEditRow> = strats
                    .strategy_edits()
                    .map(|(id, edit)| StrategyEditRow {
                        id,
                        phase: match edit.status() {
                            StrategyEditStatus::Pending => StrategyEditPhase::Pending,
                            StrategyEditStatus::TimedOut => StrategyEditPhase::TimedOut,
                        },
                        submitted_at_ms: edit.submitted_at().unix_millis(),
                        fields: edit
                            .desired()
                            .fields
                            .iter()
                            .map(|(n, v)| (n.to_string(), fmt_field(v)))
                            .collect(),
                    })
                    .collect();
                last_strat_edit_sig = edit_sig;
                last_strat_edit_pub = Instant::now();
                strat_edit_publish_pending = false;
                let resolved = std::mem::take(&mut pending_strat_edit_notes);
                if tx
                    .send(FeedMsg::StrategyEdits(StrategyEditSnapshot {
                        open,
                        resolved,
                    }))
                    .is_err()
                {
                    break;
                }
            }
        }

        // Core assets for the Assets window: publish balance changes immediately because the header
        // reads free/total funds from this snapshot. Other domain events remain rate-limited to about
        // 1 Hz while the window is active and 0.2 Hz otherwise; a quiet core emits nothing. Prices
        // come from the market, so publish the full snapshot; the UI gates repainting by placing
        // assets_rev into one-second buckets. Publish transfer assets only on revision changes.
        let assets_every = if crate::feed::assets_view_active() {
            Duration::from_secs(1)
        } else {
            Duration::from_secs(5)
        };
        if account
            && should_publish_assets(
                &events,
                last_assets.elapsed(),
                assets_every,
                waiting_for_balance,
            )
        {
            last_assets = Instant::now();
            if let Some(snap) = client.snapshot() {
                let names = cached_market_names(
                    &mut market_names_cache,
                    client_slot.catalog_revision(),
                    || {
                        snap.markets()
                            .iter()
                            .map(|h| h.name().to_string())
                            .collect()
                    },
                );
                if waiting_for_balance
                    && loop_helpers::replacement_balance_arrived(&events, boundary_pass)
                {
                    waiting_for_balance = false;
                }
                let balances = (!waiting_for_balance).then(|| snap.balances());
                let identity = balances
                    .and_then(|_| balance_identity(snap.auth_info(), &mut last_balance_identity));
                let assets = build_assets(
                    snap.markets(),
                    names,
                    balances,
                    snap.server_info(),
                    identity,
                );
                if tx.send(FeedMsg::Assets(assets)).is_err() {
                    break;
                }
            }
        }

        // Check transfer assets on EVERY iteration rather than in the 1 Hz/domain-event block so a
        // `refresh_transfer_assets` response, requested by clicking the core in the Assets window,
        // reaches the UI immediately even when the core has no stream of market events.
        if let Some(snap) = client.snapshot().filter(|_| station.is_none()) {
            let tr = snap.transfer_assets();
            let rev = tr.revision();
            if rev != last_transfer_rev {
                last_transfer_rev = rev;
                let arrived_ms = wallet_arrivals.observe(
                    moonproto::ExchangeKind::ALL.map(|kind| tr.kind_revision(kind)),
                    crate::util::now_unix_ms_i64(),
                );
                let msg = build_transfer_assets(snap.markets(), tr, arrived_ms);
                if tx.send(FeedMsg::TransferAssets(msg)).is_err() {
                    break;
                }
            }
        }

        // Do NOT copy market data here. The feed only signals that the provider has a fresh
        // read-model snapshot; the visible chart pulls the markets it needs itself.
        if let Some(dirty_markets) = dirty_markets {
            if tx.send(FeedMsg::MarketDataChanged(dirty_markets)).is_err() {
                let _ = client.disconnect();
                return Ok(());
            }
        }
        force_market_sample = false;

        // The core's timezone, on its own deadline: nothing announces a new Ping, so this runs on
        // every pass and `ping_clock` decides whether a reading is due — and reads only while
        // Ready, since the getter holds the previous connection's last Ping through a reconnect.
        // Not while the replica writer has yet to open the replica, either: an offset adopted
        // now would reach Core Status minutes before the segment it claims reaches the table the
        // report reader takes it from.
        let recv_ms = now_ms_i64();
        let reading = ping_clock.poll(
            Instant::now(),
            client.server_utc_offset_minutes(),
            is_ready && !report_writer_pending,
        );
        // A confirmation stores nothing — the offset in force is already the newest segment — but
        // tells Core Status the value is live, with the Ping as its source. Its instant
        // stays the segment's own start, so the axis built from this status is the same axis.
        if let (Some(ping_clock::PingOffset::Confirmed(offset_secs)), Some(_)) = (reading, reports)
        {
            let _ = tx.send(FeedMsg::TimeOffset(CoreTimeOffsetStatus {
                offset_secs: Some(offset_secs),
                observed_at_utc: segment_start_ms.unwrap_or(recv_ms),
                source: OffsetSource::Ping,
            }));
        }
        if let Some(ping_clock::PingOffset::Adopted(offset_secs)) = reading {
            // The writer opens the new segment at this instant (`DbMsg::CoreTimeOffset`).
            segment_start_ms = Some(recv_ms);
            // Durability-first ORDERING, not a durability GUARANTEE: this loop cannot observe the
            // writer thread's own commit, so the DbMsg is only QUEUED ahead of the FeedMsg, on the
            // writer's one ordered channel, rather than waited on through an acknowledgement path
            // that does not exist. The writer still applies its messages strictly in send order,
            // so nothing this loop sends afterwards can reach the report table ahead of this
            // segment.
            // The screen only ever learns about an offset the WRITER was told about. With no
            // report sink this core replicates nothing, so the segment would never reach the
            // table, the report reader would keep running on the uncorrected axis, and Core Status
            // would stand there claiming a correction nothing applies — and it would vanish on the
            // next restart, since the seed reads that same table. Staying silent is the honest
            // outcome: the core genuinely has no measured offset as far as anything downstream is
            // concerned.
            if let Some(sink) = reports {
                sink.send(DbMsg::CoreTimeOffset {
                    core_uid: server.uid,
                    offset_secs,
                    observed_at_utc: recv_ms,
                    source: OffsetSource::Ping.label().into(),
                });
                let _ = tx.send(FeedMsg::TimeOffset(CoreTimeOffsetStatus {
                    offset_secs: Some(offset_secs),
                    observed_at_utc: recv_ms,
                    source: OffsetSource::Ping,
                }));
            }
        }

        if !command_drain.may_wait() {
            continue;
        }

        // The table's deadline is asked against the same reading as the account ones below, so
        // the two describe one moment. The startup poll below still reads its own clock.
        let wait_now = Instant::now();
        // A publication held for the consumer is left out of the sleep: see `order_waits`.
        let (order_wait, order_lines_wait) = if server.feed.orders {
            order_waits(&orders_table, &orders_lines, wait_now, || {
                tx.order_batch_admitted()
            })
        } else {
            (None, None)
        };
        // Without this a deferred strategy-edit publish would sleep until whichever unrelated
        // deadline fires next — the API-key poll, minutes out on a quiet core — instead of the
        // ~250 ms rate-limit window it is actually waiting on. The latch never loses the edit,
        // but a confirmed edit would keep rendering as pending long after the core answered.
        let strat_edit_wait = strat_edit_publish_pending
            .then(|| Duration::from_millis(250).saturating_sub(last_strat_edit_pub.elapsed()));
        let account_wait = account_reconciliation.next_wait(wait_now);
        // The API-key poll is the one deadline that is ALWAYS pending, so the wait now always has a
        // ceiling — which is what makes the poll fire on a core whose event stream went quiet. The
        // loop therefore no longer blocks indefinitely, and the former unbounded `recv()` arm is
        // gone with it.
        let poll_wait = account_reconciliation.api_expiry_wait(wait_now);
        // Without this the feature silently half-works: a core that is still starting but whose
        // event stream went quiet would sleep past its next poll on the API-key deadline (minutes),
        // freezing the progress figure mid-startup — the exact symptom this telemetry exists to
        // explain.
        let startup_settled = startup_poll_settled(is_ready, startup_sent);
        let startup_wait =
            (!startup_settled).then(|| STARTUP_POLL.saturating_sub(last_startup.elapsed()));
        let trace_wait = trace_asks.pacer.next_due(wait_now);
        let wake_wait = [
            order_wait,
            order_lines_wait,
            account_wait,
            startup_wait,
            strat_edit_wait,
            trace_wait,
            (!market_probes.chart_active())
                .then(|| chart_text.repair_wait(wait_now))
                .flatten(),
            market_probes.wait(wait_now, ready_since.is_some()),
            Some(ping_clock.wait(wait_now)),
            publish_build_now.then_some(Duration::ZERO),
            stop_moves.wait(),
            restart_identity.wait(wait_now),
        ]
        .into_iter()
        .flatten()
        .fold(poll_wait, Duration::min);
        let wait_start = history_clock.as_ref().map(|_| Instant::now());
        let wake_result = wake_rx.recv_timeout(wake_wait).map_err(|err| match err {
            std::sync::mpsc::RecvTimeoutError::Timeout => None,
            std::sync::mpsc::RecvTimeoutError::Disconnected => Some(()),
        });
        if let Some((clock, start)) = history_clock.as_mut().zip(wait_start) {
            clock.waited(start, Instant::now(), wake_wait);
        }
        match wake_result {
            Ok(()) => while wake_rx.try_recv().is_ok() {},
            Err(None) => {}
            Err(Some(())) => {
                let _ = client.disconnect();
                return Ok(());
            }
        }
    }

    let _ = client.disconnect();
    Ok(())
}
