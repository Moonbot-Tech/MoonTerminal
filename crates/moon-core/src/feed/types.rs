//! Domain types sent from the backend to the UI. They are independent of moonproto so the UI and
//! rendering layer do not need to know about the transport.

mod chart_archive;
mod compact_mode;
mod core_features;
mod core_folders;
mod core_problem;
mod core_status;
mod core_telegram;
mod core_test_build;
mod core_update_progress;
mod core_watchdog;
mod linux_update;
mod moon_streamer;

pub use chart_archive::ChartArchiveAnswer;
pub use compact_mode::{COMPACT_MARKET_LIMIT, CompactWhitelist, compact_whitelist};
pub use core_features::{CoreFeatures, ForceCancelGate};
pub use core_folders::CoreFolders;
pub use core_problem::{CoreProblem, CoreProblemCategory, CoreProblems};
pub use core_status::{
    ApiKeyExpiry, ConnFault, ConnFaultKind, CoreEndpoint, CoreIdentityFacts, CoreInitStep,
    CoreStartupState, CoreStartupStatus, CoreSysStatus, INIT_STEPS_TOTAL, ReportSyncProgress,
};
pub use core_telegram::{
    AuthStep, CoreTelegramActiveProxy, CoreTelegramAuthDetails, CoreTelegramCodeType,
    CoreTelegramError, CoreTelegramLoginMode, CoreTelegramProxy, CoreTelegramService,
    CoreTelegramState, ResendState, TelegramCmd, auth_controls_visible, auth_step, resend_state,
};
pub use core_test_build::{CoreTestBuild, CoreTestBuildStatus, CoreTestBuildVersion};
pub use core_update_progress::{
    CoreUpdateProgress, CoreUpdateStage, addressed_update_supported, core_extreme_memory_supported,
    core_restart_supported, dex_switch_supported, report_chart_supported,
    stop_loss_confirm_supported, strategy_history_supported,
};
pub use core_watchdog::{
    CoreServiceResult, CoreWatchdogEntry, CoreWatchdogState, ServiceAction, ServiceDomain,
    ServicePending, ServiceTrack, ServiceTracks, ServiceVerdict, WATCHDOG_MIN_CREDENTIAL_CHARS,
    WatchdogCmd, WatchdogEditError, WatchdogEntryEdit, WatchdogSettingsEdit, WatchdogStatus,
};
pub use linux_update::{
    LINUX_UPDATE_PROBLEM_KIND, LinuxUpdateAction, LinuxUpdateEvent, LinuxUpdatePhase,
    LinuxUpdateSeverity, LinuxUpdateState,
};
pub use moon_core_settings::{CoreConfig, CoreConfigEditEvent, ProfitState};
pub use moon_streamer::{
    CoreMoonStreamer, MoonStreamerAction, MoonStreamerCmd, MoonStreamerDistribution,
    MoonStreamerListener, MoonStreamerReceiver, MoonStreamerReception, MoonStreamerReport,
    MoonStreamerSource,
};

mod client_trade;
mod command_vocab;
mod connection;
mod entry_price;
mod market_order;
mod signals_log;
mod strategy;
mod wallet;

pub use client_trade::*;
pub use command_vocab::*;
pub use connection::*;
pub use entry_price::{ENTRY_NOTICE_RETAIN, EntryPriceCorrection, EntryPriceNotice};
pub use market_order::*;
pub use signals_log::*;
pub use strategy::*;
pub use wallet::*;

#[cfg(test)]
use client_trade::TEMP_BLACKLIST_MAX;

/// A final complete order view and the captured event turns preceding it.
#[derive(Debug, Clone)]
pub struct OrderRows {
    /// Complete snapshot overlaid with every captured turn in arrival order.
    pub rows: Vec<OrderRow>,
    /// Ordered partial turns retained so intermediate line reprices reach the store.
    pub captured_turns: Vec<Vec<OrderRow>>,
    /// The final states of the orders that left the core's list since the last publication.
    pub finals: Vec<crate::automation::order_trace::OrderFinal>,
    /// The core's round-trip commission in percent, read off a filled order (see
    /// `feed::live::convert::round_trip_fee_pct`); `None` while no order shows it.
    pub round_trip_fee_pct: Option<f64>,
}

impl From<Vec<OrderRow>> for OrderRows {
    /// Wraps a complete snapshot that has no captured event turns.
    fn from(rows: Vec<OrderRow>) -> Self {
        Self {
            rows,
            captured_turns: Vec::new(),
            finals: Vec::new(),
            round_trip_fee_pct: None,
        }
    }
}

/// Account updates and transient notifications delivered from one core's feed.
// `CoreConfig` is delivered by value on the feed. Boxing it allocates on every such message.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum FeedMsg {
    /// Already deduplicated actual trade edges; independent of order-table publication.
    TradeSounds(Vec<super::trade_sound::TradeSound>),
    Status(ConnStatus),
    /// A core's clock offset was measured and its durable write has already been HANDED to the
    /// report writer.
    ///
    /// Emission is durability-ORDERED, which is a weaker promise than durability-confirmed and is
    /// stated that way on purpose: no acknowledgement path back from the writer exists. The feed
    /// sends `DbMsg::CoreTimeOffset` first and this message second, and it sends this one ONLY
    /// when a report sink exists at all — a core replicating nothing would otherwise have the
    /// panel claim a correction that reaches no table and vanishes on the next restart. The
    /// writer applies its queue strictly in send order, so nothing sent afterwards can reach the
    /// report table ahead of the segment. What remains is a window of the writer's own queue
    /// latency in which the panel names an offset that is not yet on disk, and a failed writer
    /// transaction leaves the panel briefly ahead of the data until the next restart re-seeds it
    /// from that same table. Bounded and self-correcting; do not read this as a commit receipt.
    TimeOffset(CoreTimeOffsetStatus),
    /// Network endpoint selected from the exported MoonBot key before the connection attempt.
    ///
    /// The live feed publishes this domain value after parsing the key so UI consumers never need
    /// access to plaintext credentials. Several cores may use different ports on one host.
    Endpoint(CoreEndpoint),
    /// Core exchange from `server_info` after BaseCheck, sent once.
    ///
    /// Everything the terminal knows about a core's venue arrives here, once per connection, and
    /// is retained by `SessionManager`. Consumers therefore read it from memory: nothing needs to
    /// re-derive a venue from a client snapshot while rendering.
    Identity {
        /// Grouping and provider-election key: platform code plus HIP-3 DEX discriminator.
        id: ExchangeId,
        /// HIP-3 DEX name as the core reported it, empty for every regular exchange.
        ///
        /// [`ExchangeId`] keeps only a hash of this, which distinguishes two DEXes but cannot name
        /// either. The caption needs the name itself, so it travels alongside the key rather than
        /// being reconstructed from it.
        dex: String,
        /// Free-form venue caption from `server_info`, such as `Binance Quarterly`.
        ///
        /// Carried for the one case the venue directory cannot answer — an ordinal newer than this
        /// build. Never an identity: its spelling belongs to the core build that sent it.
        reported: String,
    },
    /// Core account base currency such as USDT or BTC from `server_info`, sent once alongside
    /// `Identity`. The UI uses it to convert a group-local USD-equivalent size before placement.
    CoreBase {
        base: String,
    },
    /// The book a Hyperliquid core trades — its deployer on futures, Crypto or Predict on spot —
    /// read from the same handshake as `Identity` (#855).
    ///
    /// Sent when the client's handshake first yields one and again whenever a later handshake on
    /// the same client reads differently; only for a core that has one: silence means a venue
    /// with no book of its own, exactly like an absent `CoreBase`.
    CoreMarket(crate::venue::market::CoreMarket),
    /// The quote currencies the core offers to switch to (MoonBot 7.73 N11 BaseCheck,
    /// `ServerInfo::spot_currencies`), the current one included, as their wire names: a spot core's,
    /// or a Binance futures core's USDT and USDC.
    ///
    /// Sent from the same handshake as `CoreBase` when the list differs from the one this client
    /// last published; never sent by an older core, whose BaseCheck carries no list. An empty list
    /// means a core that offers no switch.
    SpotCurrencies(Vec<String>),
    /// MoonBot build number the core reported in its `BaseCheck` payload, sent at most once per
    /// connection independently of `Identity` and `CoreBase`.
    ///
    /// Unlike those venue-scoped messages, this is published even when the core reported no
    /// exchange code: a build identifies the MoonBot process, not its venue.
    ///
    /// Sent ONLY when the core actually reported one, exactly like `CoreBase`: absence travels as
    /// SILENCE — no message, so no entry — rather than as a `None` inside an otherwise-populated
    /// payload. Nothing downstream may read that silence as a fault. MoonProto publishes the
    /// snapshot behind it only once init reaches Ready, and an unpublished snapshot is
    /// byte-identical to the empty payload a genuinely ancient core answers with, so the two are
    /// indistinguishable here and neither may be claimed — see [`CoreIdentityFacts`].
    ///
    /// Deliberately its own message rather than a field on [`FeedMsg::Identity`]: that variant is
    /// scoped to a core's VENUE and is published only when the core also reported an exchange
    /// code, so riding it would silently withhold the build number from every core that reports no
    /// venue. `suffix` is the letter from that same handshake, so it cannot be stale relative
    /// to `version`.
    CoreVersion {
        version: u32,
        /// Build letter from the same handshake as `version`.
        ///
        /// `None` means the core did not send a letter (an older core, not a release).
        /// `Some("")` is a release. `Some("R3")` is a named build. An empty string is never
        /// normalized to `None`.
        suffix: Option<String>,
        /// The public exchange API key the core is configured with, from that same handshake, so
        /// it shares the build's lifetime: withheld until a restarted process is identified and
        /// dropped with the connection. `None` means the build does not report it (MoonBot before
        /// 7.73 N9); an empty one means the core has no key. Not a secret, but kept in a
        /// [`Secret`](crate::config::Secret) so no `Debug` dump or log line prints it.
        api_key: Option<crate::config::Secret>,
    },
    /// Notify that the market read model changed. This lightweight wake-up makes
    /// `SessionManager` mark particular markets dirty while visible charts pull the snapshots they
    /// need. The ticks and order book themselves do not travel through the UI channel.
    MarketDataChanged(Vec<MarketDirty>),
    /// A client's market catalog changed or its client slot was installed/cleared. Unlike
    /// market-data wakes, this is sent even without an elected provider or an open chart.
    MarketCatalogChanged,
    /// The core answered this client's chart-archive request for the market — merged it into the
    /// retained rings (`Ready`) or failed it. Sent by EVERY core, provider or not, chart open or
    /// not: the tuner's tape stage asks any connected core of the venue and waits for exactly this
    /// (`market::source::archive`), while [`Self::MarketDataChanged`] only ever comes from an
    /// elected provider with a wanted market. `epoch` is the client slot's epoch the answering
    /// client was installed under: a network reconnect keeps the slot and bumps the epoch, and an
    /// answer still in this channel from the previous connection must not settle the new one's
    /// request for the same market. `ticket` is MoonProto's request id, which tells the core's own
    /// archive apart from a ChartServer download of the same market; `answer` says whether it
    /// merged or why it was refused.
    ChartArchiveAnswered {
        market: String,
        epoch: u64,
        ticket: u64,
        answer: ChartArchiveAnswer,
    },
    /// Open core orders across all markets.
    Orders(OrderRows),
    /// The preceding table includes an order snapshot from this connection.
    OrdersConfirmed,
    /// Fast order snapshot only for the chart/order-line store. The Orders table remains gated by
    /// `Orders`, while the chart retains a brief terminal status between `OrderEvent::Updated` and
    /// deferred removal.
    OrderLines(OrderRows),
    /// Batch of new detects accumulated during one event-drain tick.
    Detects(Vec<DetectRow>),
    /// What this core's strategies asked to report to Telegram during one event-drain tick, for
    /// the bot to relay. Produced whatever the feed's `detects` flag says, on a station too.
    TelegramEvents(Vec<CoreTgEvent>),
    /// Batch of new core server-log lines accumulated during one event-drain tick.
    ServerLog(Vec<CoreLogLine>),
    /// Core strategy snapshot sent when its signature changes.
    Strategies(Vec<StrategyRow>),
    /// Display updates from a kept SDK client awaiting its first full set after a core restart.
    StrategiesRetained(Vec<StrategyRow>),
    /// The core acknowledged a checkbox delta this terminal sent (`TStratCheckedEcho` /
    /// `TStratCheckedSync`).
    ///
    /// This is the ONLY evidence that a checkbox change was committed by the core.
    /// `Strategies` cannot serve: the protocol library flips its own snapshot the moment
    /// `set_checked` is called — before a single byte is sent — so a `checked` flag read back from
    /// `Strategies` only proves the terminal asked, never that the core agreed.
    StrategiesAck,
    /// In-flight strategy-edit state: open pending/timed-out edits plus newly resolved ones.
    ///
    /// Published on its own faster cadence than [`Self::Strategies`] — see [`StrategyEditSnapshot`]
    /// for why `open` and `resolved` travel together.
    StrategyEdits(StrategyEditSnapshot),
    /// Core strategy schema with sections and fields by kind, sent when its revision changes.
    StrategySchema(StrategySchemaModel),
    /// Core asset and position snapshot for the Assets window, sent after domain events at most
    /// once per second while the window is active and once every five seconds otherwise.
    Assets(AssetsSnapshot),
    /// Snapshot of transferable core assets by wallet for the transfer tree, sent when its revision
    /// changes after a `RefreshTransferAssets` request.
    TransferAssets(TransferAssetsSnapshot),
    /// Core License, Free-PRO, and MoonCredits state.
    License(LicenseState),
    /// Core client-settings snapshot for TP, SL, sell, iceberg, and related settings, sent on
    /// `ClientSettingsUpdated`.
    ClientSettings(ClientSettings),
    /// The core's temporary-blacklist rows, sent on `ClientSettingsUpdated` — but only when they
    /// are NEWS: a row appearing, going away, being respelled, or being re-timed in either
    /// direction.
    ///
    /// What is not news is a remainder counting down by roughly the time that passed, which is
    /// what these rows do; publishing that would wake every reader once per snapshot to say the
    /// same thing. A reader that wants a live countdown subtracts the elapsed time from what it
    /// was handed. See `feed::live::temp_blacklist`.
    TempBlacklist(Vec<TempBlacklistRow>),
    /// Core runtime and passive-mode state sent on `RuntimeStateUpdated`.
    RuntimeState(RuntimeState),
    /// Optional commands the connected build acts on, derived from the same runtime report as
    /// [`Self::RuntimeState`] and sent beside it — see [`CoreFeatures`] for which tail drives
    /// which flag. Deliberately its own message: [`RuntimeState`] is the run/detect state the RUN
    /// controls compare and re-confirm, and the build is a property of the process, not of that.
    CoreFeatures(CoreFeatures),
    /// Projection of the core's full safe-share configuration, sent on `SharedConfigUpdated`,
    /// `ClientSettingsUpdated`, or `LevManageUpdated` — the projection overlays the compact
    /// snapshots, so any of the three can change it even with no new full snapshot.
    ///
    /// The runtime requests that snapshot on its own after `Ready` and retries until it arrives, so
    /// this costs no extra request; it carries the settings the compact `ClientSettings` snapshot
    /// has no room for, such as the whole AutoStart page.
    CoreConfig {
        config: CoreConfig,
        /// Whether this arrival came from a real `SharedConfigUpdated` full-snapshot echo, rather
        /// than a compact-overlay republication (`ClientSettingsUpdated` / `LevManageUpdated`).
        /// `session::store::CoreData::core_config_recv_rev` must advance ONLY when this is `true`:
        /// a one-shot pull acknowledging the LATTER would let an unrelated compact event confirm a
        /// refresh of the manual block that never actually happened.
        from_full_snapshot: bool,
    },
    /// Lifecycle event for a queued core-config write: submitted-and-awaiting-echo, or the verdict
    /// one echo reached. Published beside [`Self::CoreConfig`] by
    /// the live shared-config writer, for the toolbar and popup's per-cell
    /// notices.
    CoreConfigEdit(CoreConfigEditEvent),
    /// Core report profit counters sent on `ProfitStateUpdated`, shown beside the AutoStart loss
    /// caps and reset through [`CoreCmd::ResetProfit`].
    ProfitState(ProfitState),
    /// Forget the retained run state after a market change stopped the core's strategies.
    RunStateForgotten,
    /// A different MoonBot process now answers on the retained client
    /// (`LifecycleEvent::ServerRestart`, a changed `PeerAppToken`).
    /// Forget the old run state and retire current links on operation receipts.
    CoreProcessRestarted,
    /// The exchange identity this client published may no longer describe the core, and only a
    /// fresh client can learn the new one (#734).
    ///
    /// The feed publishes the venue once per client; see `feed::live::identity_refresh` for the
    /// signals that make it stale. The session answers with the same respawn the Settings Reconnect button issues, debounced
    /// per core; see `session::identity_respawn`.
    IdentityStale(IdentityStaleCause),
    /// The core process restarted on the same market and MoonProto confirmed the new process's
    /// version and account on the client this feed kept (`publish_gate::RestartIdentity`).
    ///
    /// The client and its retained rings stay, but whatever was asked of the departed process once
    /// per client belongs to it: the session hands this to the chart archive gate, which asks the
    /// new process again — its own archive, then ChartServer — as it would a fresh client. A
    /// market change or an unconfirmed restart takes the respawn instead and never sends this.
    RestartConfirmed,
    /// Whether the core's global strategy engine is running, sent on
    /// `Event::Strat(StratEvent::RuntimeState)`.
    ///
    /// Deliberately NOT a field of [`RuntimeState`]: the core reports the two over different
    /// commands (`TRuntimeStateCommand` and `TStratRuntimeState`) and at different moments, so
    /// merging them would force one arrival to invent a value for the other half.
    StrategiesRunning(bool, Option<std::sync::Arc<[u64]>>),
    /// The core decided a hide/restore request of this terminal (MoonBot 7.74 F6+): every batch of
    /// `ticket` echoed back under its request UID and epoch (`confirmed`), or one was rejected
    /// because the report database changed. Older cores answer neither.
    ReportRowsOutcome {
        ticket: u64,
        confirmed: bool,
    },
    /// The core executed this terminal's latest Start/Stop: its receipt (MoonBot 7.74 F6+) matched
    /// the command's request UID. Says nothing about what is running; older cores never send it.
    StartStopAck {
        /// Whether the receipted command was a Start (`false`: a Stop).
        start: bool,
    },
    /// A native strategy runtime packet was accepted on this connection: automation's proof that
    /// "active" and "stopped" describe the process now answering, not a retained earlier one.
    /// Read only by automation and never sent while AI access is off; `None` withdraws the proof.
    StrategyRuntimeObserved(Option<crate::automation::ConnectionOrigin>),
    /// The SDK applied a full saved-strategy snapshot on this connection. Used by automation reads.
    StrategySnapshotObserved {
        saved: Option<crate::automation::ConnectionOrigin>,
        schema: Option<crate::automation::ConnectionOrigin>,
    },
    /// Core account hedge mode for dual-side positions, sent on `HedgeModeUpdated`.
    HedgeMode(bool),
    /// Exchange API-key expiration for this core, sent on a successful
    /// `ApiExpirationUpdated`. A failed check publishes nothing, so the store keeps the last
    /// known answer instead of falling back to "unknown" on one dropped request.
    ApiExpiry(ApiKeyExpiry),
    /// Remaining exchange API request quota for this core's account, or `None` when the core
    /// publishes none.
    ///
    /// Today only HyperLiquid cores report it (`THLRequestLimitStateCommand`), and the counter is
    /// address-level: two cores on the same address report the same number. `None` is both "this
    /// exchange does not publish a quota" and "the core has not answered yet" — the protocol draws
    /// no distinction between them.
    ApiQuota(Option<u64>),
    /// Batch of Engine-action results such as leverage, hedge, cancel-all, or transfer accumulated
    /// during one event-drain tick. The UI displays them as toasts in the active window.
    EngineActions(Vec<EngineActionResult>),
    /// Batch of core chart-alert changes from one drain tick, gated by `feed.alerts`.
    ChartAlerts(Vec<ChartAlertUpdate>),
    /// The core's answer to [`super::CoreCmd::RequestReportTraces`] for one report row.
    ///
    /// Keyed by the row's `ReportUID` rather than by MoonProto's per-request ticket: every
    /// surface wanting the same trade wants the same answer, and the store holds one entry per row.
    /// Sent for the backfill's answers too, which nothing in the UI waits for. A `Ready` answer
    /// is also queued to the local archive's writer before this message is sent — queued, not
    /// yet on disk — and a `Failed` one is never filed there: it is not evidence of anything.
    ReportTraces {
        report_uid: i64,
        outcome: super::report_traces::ReportTracesOutcome,
    },
    /// The core's answer to [`super::CoreCmd::RequestOrderLines`]: every order line its chart
    /// still keeps on that market. Replaces whatever an earlier answer held for the market.
    CoreOrderLines(std::sync::Arc<super::core_order_lines::CoreOrderLines>),
    /// A report row of this core just OPENED a trade: the first live `RowUpsert` that carries its
    /// coin and entry (`live::capture`). Not sent for rows a catch-up page carried; but the
    /// open-row check after a (re)connect resends open rows as upserts, and those ARE sent again —
    /// the listener tells a real entry by its stamp. Read by the tape recorder alone
    /// (`market::tape_recorder`), which asks the core's archive for the run-up while it still
    /// holds it.
    TradeOpened {
        /// The report row — with the core, what tells two trades of one coin apart.
        rec_id: i64,
        coin: String,
        quote: String,
        buy: crate::db::ReportStamp,
        /// Unknown on older cores; unknown trades remain recordable.
        emulator: Option<bool>,
    },
    /// A report row of this core just CLOSED, read off the same `RowUpsert` the replica gets.
    ///
    /// Carries what the session needs to file the trade's prints from the core's retained
    /// archive while the archive still holds them (`market::trade_replay::worker::capture`):
    /// the row's own coin token and the core's quote setting — the two inputs of the
    /// coin-to-market rule — and both stamps as the core wrote them, core-local, for the
    /// session's time axis to lift. A closing upsert is partial and rarely carries the coin or
    /// the entry itself; the feed completes it from the open row it saw earlier
    /// (`live::capture`), and announces each row once. A close it cannot complete is not a
    /// trade this can locate and is not sent.
    TradeClosed {
        /// The report row — with the core, what tells two trades of one coin apart.
        rec_id: i64,
        coin: String,
        quote: String,
        buy: crate::db::ReportStamp,
        close: crate::db::ReportStamp,
        /// Closing row, open row or filed metadata, in that order.
        emulator: Option<bool>,
    },
    /// Core-built strategy-filter rows for the selected market, from `Event::ChartText`.
    ///
    /// These are ready strings, not typed skip codes. The UI paints them; it does not recompute
    /// volume/EMA/tag matches. A selection change or deselection clears the previous market's rows;
    /// an empty vector is the explicit deselection snapshot.
    ChartText(Vec<ChartTextRows>),
    /// Manual entry prices the core moved onto an exchange price limit (MoonBot 7.73 N2,
    /// `Event::EntryPriceCorrection`), in arrival order. A chart hint, not an order update: the
    /// store keeps the latest one per market for the chart to show for a moment.
    EntryPriceCorrections(Vec<EntryPriceCorrection>),
    /// Core resource telemetry from protocol-v4 `Event::KernelHealth`.
    /// Emitted for every health event; the store gates the Core Status panel with
    /// `sys_rev` only when metric values change.
    SysStatus(CoreSysStatus),
    /// The core's own confirmed diagnostics, rebuilt from the retained snapshot whenever the core
    /// republishes them.
    ///
    /// A FULL replace, never a delta, because that is what the protocol delivers: a new list
    /// removes rows it no longer contains, and there is no per-row "resolved". `problems_rev` moves
    /// only when the projection actually differs, and `session::lifecycle` wakes the UI on that
    /// counter rather than on arrival — the core republishes the same list on reconnect and on
    /// every newly confirmed row alike.
    Problems(CoreProblems),
    /// A Telegram snapshot RECEIVED from the core. `None` means the library holds no snapshot.
    Telegram(Option<std::sync::Arc<CoreTelegramState>>),
    /// The retained Telegram snapshot is no longer current: keep showing it, muted, but treat
    /// no part of it as actionable until a real `Telegram(..)` arrives.
    TelegramStale,
    /// An observer snapshot RECEIVED from the core, pushed or answering a request. `None` means
    /// the library holds none — an older core, or a replaced MoonBot process.
    Watchdog(Option<std::sync::Arc<CoreWatchdogState>>),
    /// The retained observer snapshot belongs to a connection that dropped: keep it on screen,
    /// muted, but treat nothing in it — row ids above all — as actionable until a new one
    /// arrives. Also settles a pending observer request as lost (`TelegramStale` does the same for
    /// the outgoing-bot requests).
    WatchdogStale,
    /// A tracked service-settings request left this terminal as `Ok(request_id)`, or could not
    /// (`Err` carries a technical token for the log). Sent by the feed BEFORE any answer to it can
    /// be processed, so the store always knows the id it is waiting on first.
    ServiceRequest {
        action: ServiceAction,
        sent: Result<u64, String>,
    },
    /// The core acknowledged a service-settings request — this terminal's or anyone's.
    ServiceResult(CoreServiceResult),
    /// The host's Ubuntu update status RECEIVED from the core, read from MoonProto's retained
    /// state (newest revision per host). `None` means the library holds none — an older core, or
    /// a Windows one.
    LinuxUpdate(Option<std::sync::Arc<LinuxUpdateState>>),
    /// A Start or Cancel left this terminal as `Ok(request_id)`, or could not (`Err` carries a
    /// technical token for the log). Sent before any answer to it can be processed.
    LinuxUpdateSent(Result<u64, String>),
    /// The core answered a Linux update request: an empty `error` means it was accepted, and the
    /// outcome then shows in the following states.
    LinuxUpdateReply {
        reply_to: u64,
        error: String,
    },
    /// An addressed core update left this terminal as `Ok(request_uid)`, or could not (`Err`
    /// carries a technical token for the log). Sent before any answer to it can be processed.
    CoreUpdateSent(Result<u64, String>),
    /// A process restart request (`settings().request_core_restart()`, MoonBot 7.73 N10+) left
    /// this terminal as `Ok(request_uid)`, or could not (`Err` carries a technical token for the
    /// log). Sent before the core can answer it, so the store opens the wait first.
    CoreRestartSent(Result<u64, String>),
    /// The SDK accepted a mode or currency switch which can close the link before replying.
    ReconnectExpected(EngineActionKind),
    /// The core answered a restart request: an empty `error` means it accepted and is shutting
    /// down. The answer can be lost when the process exits first, so the wait never depends on it.
    CoreRestartReply {
        request_uid: u64,
        error: String,
    },
    /// A Compact core still holds markets for coins its checked strategies' whitelists no longer
    /// name: the core unloads a market only when it starts again. Upper-cased coins, sorted.
    CompactRestartOffer(Vec<String>),
    /// The core's retained progress of its latest addressed update, on every runtime-state report
    /// and on a reconnect. `None` before the first addressed update in this core process.
    CoreUpdateProgress(Option<CoreUpdateProgress>),
    /// What the core reports about Moon Streamer, from the same runtime report as
    /// [`Self::CoreFeatures`] and sent beside it — on every report, including the one replayed
    /// after a reconnect. Its own message rather than a field of [`RuntimeState`]: the diagnostic
    /// sample moves on every refresh, and the RUN controls that compare `RuntimeState` must not
    /// wake for a trade-rate change.
    MoonStreamer(MoonStreamerReport),
    /// The display-ready subscriber report a 7.73 N2+ core sends after
    /// [`MoonStreamerCmd::RequestSubscribers`]. An empty text is a valid empty report.
    MoonStreamerSubscribers(std::sync::Arc<str>),
    /// The core's latest test-build discovery (MoonBot 7.73 N8+), on every change moonproto
    /// announces. A reconnect to the same process announces nothing new, so the store keeps the
    /// last value across a lost link. `None` after the core process was replaced.
    CoreTestBuild(Option<CoreTestBuild>),
    /// The core answered this terminal's addressed update: an empty `error` means the package is
    /// ready, and preparation can still fail afterward.
    CoreUpdateReply {
        reply_to: u64,
        error: String,
    },
    /// The core's folder tree, empty folders included, whenever it or the folders the strategies
    /// imply have changed.
    ///
    /// A FULL replace like `Problems`, for the same reason: the protocol delivers the whole tree
    /// and a folder that vanished from it has no event of its own. `folders_rev` moves only when
    /// the projection actually differs, so a core republishing an identical tree on reconnect
    /// wakes nothing.
    Folders(CoreFolders),
    /// Core startup progress and channel measurements, POLLED from the moonproto client rather
    /// than pushed by an event — MoonProto publishes it as a passive snapshot at its own bounded
    /// rate. Sent only while the core is starting, plus once when it settles, so an already-started
    /// core costs nothing. Moonproto-free — the projection lives in `feed::live::convert`, and the
    /// store gates the Core Status panel with `startup_rev` only when progress changes.
    StartupStatus(CoreStartupStatus),
    /// Report catch-up progress: `Some` while one runs, `None` once it completes.
    ///
    /// Sent per page, which is the rate catch-up itself runs at. Carries no revision: its only
    /// reader, the status bar, renders on every backend notify anyway.
    ReportSync(Option<ReportSyncProgress>),
    /// Why the current connection attempt ended, TYPED, so the UI can localize it.
    ///
    /// Emitted exactly once per terminal failure, immediately BEFORE the `Status(Failed)` that
    /// accompanies it, and never for a healthy core. It exists because the accompanying
    /// `ConnStatus::Failed(String)` cannot survive the trip: the application-level reconnect loop
    /// in `feed::run` overwrites that payload with its own text on every retry, and a string built
    /// in this crate could not be translated anyway.
    ConnFault(ConnFault),
    /// Core news snapshot: logical news items plus the tags catalog, rebuilt from the retained
    /// moonproto `NewsState` when any `Event::News` arrives. Moonproto-free — the reduction lives in
    /// `feed::news` and the projection in `feed::live::convert`. The store gates the News panel with
    /// `news_rev` only when the reduced snapshot changes.
    News(super::news::NewsSnapshot),
    /// The core answered a `request_version_update` with [`CORE_UPDATE_REJECT_CODE`].
    ///
    /// `request_version_update` is fire-and-forget (moonproto `send_no_reply`, no ack exists), so
    /// a `ServerLog` line carrying the code as its error code (`BGF-SUB4:` plus the
    /// refusal text) is the ONLY reply channel for a refused target. A line that
    /// only names the core or a folder with those letters is not one. Published
    /// from the feed's UNCONDITIONAL `ServerLog` ingestion loop — ahead of `want_log` — so a core
    /// with logging disabled in the UI still surfaces the refusal. Carries NO payload and
    /// deliberately no timestamp: a consumer comparing it against a `sent_at_ms` would be mixing
    /// two different clocks (see `session::core_update`'s counter-not-timestamp design), so this
    /// message exists purely as a tick for a monotonic counter on `CoreData`, plus WHICH refusal
    /// the line was (also `[updater] Command result: Version not found`, see
    /// [`core_update_refusal`]).
    CoreUpdateRejected(CoreUpdateRefusal),
    /// The deployers a Hyperliquid futures core can be switched to, from its AuthCheck answer
    /// (`venue::market::switchable_deployers`).
    ///
    /// Sent when a client's answer first yields a list, empty included, and again whenever a later
    /// answer on the same client reads differently. Every non-Hyperliquid core sends an empty one.
    KnownDexes(Vec<crate::venue::market::Deployer>),
    /// This terminal's deployer switch (`CoreCmd::SwitchDex`) left for the core, by the wire name
    /// it asked for. Opens the store's wait for the core's refusal or its session reset.
    DexSwitchSent(String),
    /// The core refused a deployer switch: a log line of the form MoonBot 7.73 N13 writes
    /// (`SwitchDex rejected …`), with the core's reason. Published from the same unconditional log
    /// ingestion as [`Self::CoreUpdateRejected`] — the log is the only reply this command has — so a
    /// core whose Log panel is turned off still surfaces it. It names no client: another
    /// terminal's refused switch reads the same, and the store only acts on it while it waits.
    DexSwitchRejected(String),
    /// Whether this core ignores the request to stop its log (`FeedFlags::log_delivery` off).
    ///
    /// The request is local intent with no acknowledgement (MoonProto), and a core older than it
    /// simply keeps sending, so the only evidence is the stream itself: `true` once a log line
    /// still arrives [`crate::feed::LOG_DELIVERY_GRACE`] after Ready, `false` at the start of
    /// every connection so a stale verdict never outlives the feed that reached it.
    LogDeliveryIgnored(bool),
}

/// How long after Ready a log line may still arrive from a core asked not to send its log before
/// the core counts as ignoring the request (`FeedMsg::LogDeliveryIgnored`).
///
/// MoonProto says lines already sent, and the startup lines, may still arrive after the request:
/// they ride the same connection that carried it. Thirty seconds is far past that burst and short
/// enough that the Connections menu says so while the user still looks at it.
pub const LOG_DELIVERY_GRACE: std::time::Duration = std::time::Duration::from_secs(30);

#[cfg(test)]
mod tests;
