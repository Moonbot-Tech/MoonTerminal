//! Everything the terminal builds once the configuration is available.
//!
//! Split out of `startup::run` when the login window arrived. That window can only exist inside
//! `App::run`, and there is exactly one of those per process, so the work that used to follow
//! `AppConfig::load` had to become something callable LATER — either straight away, or at the
//! moment the user finishes typing a password. That is this function.
//!
//! Nothing here changed in the move except its indentation and where its inputs come from.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use gpui::*;
use moon_ui::Root;

use super::{
    ReportRevisionGate, TickEdges, apply_persistence_ack, consume_report_commit,
    dispatch_live_persistence, install_moon_theme_for_config, recovery_notice_changed,
};
use crate::persistence::coordinator::{PersistenceCoordinator, PersistenceSnapshot};
use crate::persistence::{chart_persist, dock_persist};
use crate::window::detached;
use crate::{Backend, UiSessionState, firetest};
use moon_core::config::{AppConfig, WindowLayout};
use moon_core::metrics::MetricsSnapshot;
use moon_core::session::{CoreId, SessionManager};

/// Startup state gathered before the configuration was available.
pub(super) struct BootInput {
    /// Whether boot should show the one-time recovery notification.
    pub update_recovered: bool,
    /// Window layout, read before the config so its core uids could raise the uid floor.
    pub layout: WindowLayout,
    /// Chart-tab state read alongside the layout.
    pub chart_specs: Vec<chart_persist::ChartTabSpec>,
    /// A stalled rollback supplies the matching pre-save journal and user definitions.
    pub read_only_presets: Option<Box<moon_core::config::presets::PresetState>>,
    /// A failed rollback must also read the dock pair from the same before-image.
    pub read_only_desktop: Option<crate::persistence::preset_commit::Desktop>,
    /// User chart figures read alongside the layout.
    pub figures: moon_core::figures::FigureStore,
    /// Shared time origin for sessions and chart views.
    pub epoch: f64,
    /// FireTest scenario, when the process was launched as a diagnostic run.
    pub firetest: Option<firetest::Config>,
    /// Permit proving this process owns the reports lease and preserved any damaged replica.
    ///
    /// Taken before the event loop, where it belongs: the damaged main/WAL/SHM set must be
    /// preserved after the uid floor has been read from it and before any writer exists, and none
    /// of that depends on the configuration being open.
    pub report_write_permit: Option<moon_core::db::report_recovery::ReportWritePermit>,
    /// Process-lifetime install lock. `None` when this launch is exempt (FireTest, fixture, atlas).
    pub instance: Option<super::instance::InstanceGuard>,
}

/// Build sessions and windows, gating local Telegram before constructing any saved transport.
pub(super) fn boot(cfg: AppConfig, input: BootInput, cx: &mut App) {
    moon_core::market::trade_replay::archive::set_disk_guard(
        moon_core::market::trade_replay::archive::data_disk_budget,
    );
    moon_core::market::trade_replay::worker::set_chart_station(
        crate::backend::station::known_cached,
        crate::trade_window::station_tape,
    );
    let BootInput {
        mut layout,
        read_only_presets,
        read_only_desktop,
        chart_specs: saved_chart_specs,
        figures,
        epoch,
        firetest: firetest_config,
        report_write_permit,
        update_recovered,
        instance,
    } = input;

    // FireTest drives production surfaces but must not create durable backups.
    if firetest_config.is_none() {
        moon_core::backups::start_daily();
    }
    // Apply the configured UI language to the global rust-i18n locale used by t! here and in MoonUI.
    rust_i18n::set_locale(cfg.language.code());
    // The same for the spelling of shortened figures, read by every `fmt::short` call (#1390).
    moon_core::util::fmt::set_notation(cfg.number_notation);
    // Configure file logging from the config and purge old log files once at startup.
    moon_core::applog::set_file_logging(cfg.log_to_file, cfg.log_retention_days);
    // Per-market closed-order keep. One call, beside the other process-wide config
    // knobs, and nowhere near the feed-wake channel or its drain loop.
    moon_core::session::order_lines::apply_orders_config(&cfg.orders);
    moon_core::applog::purge_old();
    let group_list = crate::window::group_window::groups(&cfg);
    log::info!(
        "groups: {} (servers: {})",
        group_list.len(),
        cfg.servers.len()
    );

    install_moon_theme_for_config(&cfg, cx);
    let persistence = Rc::new(RefCell::new(PersistenceCoordinator::start()));

    let detects_view = read_only_desktop
        .as_ref()
        .and_then(|desktop| desktop.detects.clone())
        .unwrap_or_else(moon_core::config::DetectViewFile::load);
    let ((dock_states, detached), auto_dock_startup) = if let Some(desktop) = read_only_desktop {
        (
            (desktop.docks, desktop.detached),
            crate::persistence::auto_dock_persist::AutoDockStartupState {
                topology: desktop.auto,
                automatic_persistence_allowed: false,
            },
        )
    } else {
        (
            crate::persistence::window_state_persist::load_all(),
            crate::persistence::auto_dock_persist::load().into_startup_state(),
        )
    };

    let report_migrated =
        crate::panels::ReportPanel::migrate_ctx_visible(&mut layout, "report-table-v2");
    let StartupPresets {
        state: presets,
        dirty: presets_dirty,
        writable: presets_writable,
        policy_changed,
    } = if let Some(state) = read_only_presets {
        StartupPresets {
            state: *state,
            writable: false,
            dirty: false,
            policy_changed: false,
        }
    } else {
        load_presets(
            &group_list,
            &mut layout,
            &dock_states,
            auto_dock_startup.topology.as_ref().map(|s| &s.topology),
            &detects_view,
            &saved_chart_specs,
            &detached,
            firetest_config.is_none(),
        )
    };

    // One-time charts.json remap: before schema v11, tabs stored POSITIONAL CoreId values;
    // CoreId is now a stable uid. Rebind while server order still matches the order recorded
    // in the file (the flag is set only when upgrading from an older version).
    let chart_specs = {
        let mut specs = saved_chart_specs;
        if cfg.chart_core_remap_needed {
            chart_persist::remap_core_ids(&mut specs, &cfg.servers);
            chart_persist::save_all(&specs);
        }
        specs
    };

    // Start the report writer. The session receives its `tx` for typed `Event::Report`
    // replication, while Backend retains `generation` for report-derived views. The
    // The two one-bit signals distinguish immediate live data from coalesced catch-up data.
    // Generation remains the source of truth, and already-set bits safely coalesce bursts.
    let reports = report_write_permit.and_then(moon_core::db::spawn_writer);
    let report_immediate_dirty = reports
        .as_ref()
        .map(|reports| reports.immediate_commit_dirty.clone());
    let report_background_dirty = reports
        .as_ref()
        .map(|reports| reports.background_commit_dirty.clone());
    let valuation = reports
        .as_ref()
        .and_then(|reports| moon_core::db::valuation::spawn_worker(reports.tx.clone()));
    let valuation_dirty = valuation
        .as_ref()
        .map(|valuation| valuation.commit_dirty.clone());
    let valuation_status_dirty = valuation
        .as_ref()
        .map(|valuation| valuation.status_dirty.clone());
    // A mode restored from settings.toml has to reach the worker before anything renders, or
    // the first current-rate view would wait out a park for a snapshot nobody had asked for.
    if let Some(valuation) = &valuation {
        valuation.set_current_wanted(
            cfg.report_valuation_mode == moon_core::db::valuation::ValuationMode::Current,
        );
    }
    // A run that is not a person watching the market gets the seeded stand-in: `--fixture` is a
    // bench on recorded data and `--debug-script` is FireTest, and both assert that nothing reaches
    // the network.
    let crowd_live = moon_core::fixture::active().is_none() && !crate::firetest::scripted();
    let (backend, feed_wake_rx) = new_backend(
        BackendParts {
            cfg: cfg.clone(),
            layout_dirty: layout.is_first_run_profile() || policy_changed || report_migrated,
            layout,
            epoch,
            persistence: persistence.clone(),
            reports,
            valuation,
            crowd_live,
            detects_view,
            presets,
            presets_dirty,
            presets_writable,
            dock_states,
            auto_dock_startup,
            firetest: firetest_config.clone(),
            detached,
            chart_specs,
            figures,
        },
        cx,
    );
    run(
        backend,
        RunInput {
            cfg,
            epoch,
            persistence,
            group_list,
            feed_wake_rx,
            report_immediate_dirty,
            report_background_dirty,
            valuation_dirty,
            valuation_status_dirty,
            firetest_config,
            update_recovered,
            instance,
        },
        cx,
    );
}

/// The preset journal as startup leaves it.
pub(crate) struct StartupPresets {
    pub state: moon_core::config::presets::PresetState,
    /// The journal still has to be written.
    pub dirty: bool,
    pub writable: bool,
    /// The layout received its first shortcut policy and has to be saved.
    pub policy_changed: bool,
}

/// Load the preset journal, or start one from what the profile already has.
///
/// Without a journal the profile's age decides. A profile that was used before the presets
/// keeps its window as "Mine", and only a new one opens on the ready presets.
///
/// Args:
///     groups: Workspace groups of the active cores.
///     layout: Saved layout, which receives the shortcut policy of each captured window.
///     docks: Saved MANUAL docks.
///     auto: Saved shared AUTO dock.
///     detects: Saved detect card settings.
///     charts: Saved chart tabs.
///     detached: Saved windows of detached panels.
///     persist: Whether the journal may be written. FireTest runs on a throwaway state.
pub(crate) fn load_presets(
    groups: &[String],
    layout: &mut WindowLayout,
    docks: &dock_persist::DockMap,
    auto: Option<&moon_ui::DockTopologyByName>,
    detects: &moon_core::config::DetectViewFile,
    charts: &[chart_persist::ChartTabSpec],
    detached: &[detached::DetachedSpec],
    persist: bool,
) -> StartupPresets {
    let (mut presets, dirty, writable) = crate::shell::presets::boot_state(
        moon_core::config::presets::PresetState::load(),
        moon_core::config::profile_age(),
        groups,
        layout,
        docks,
        auto,
        detects,
    );
    let reconciled = writable && presets.load_users(&moon_core::config::paths::user_presets_dir());
    presets.library = moon_core::config::presets::library::Library::load(
        &moon_core::config::paths::blocks_path(),
    )
    .into();
    let dropped = writable && presets.refresh_removed_blocks();
    // Built-ins and personal baselines are known here, after the user catalogue is reconciled.
    let mut drafts = std::mem::take(&mut presets.drafts);
    // The catalogue reader alone can distinguish an unreadable user file from an absent one.
    let pruned = writable
        && drafts.retain(|d| {
            d.preset().id.0.starts_with("user.")
                || crate::shell::editor::session::valid_draft(&presets, d)
        });
    use moon_core::config::presets::{MINE_AUTO, PresetMode};
    let auto_owner = drafts
        .get(&MINE_AUTO.into(), PresetMode::Auto)
        .and_then(|d| crate::shell::editor::session::personal_auto_owner(&presets, d))
        .map(str::to_owned);
    let charts_migrated =
        writable && crate::shell::presets::seed_charts(&mut presets, layout, charts);
    let detached_migrated =
        writable && crate::shell::presets::seed_detached(&mut presets, layout, detached);
    if charts_migrated || detached_migrated {
        drafts.refresh_personal_baselines(&presets, auto_owner.as_deref());
    }
    presets.drafts = drafts;
    // Freeze original dock data before building any Shell. The worker retries a failed save.
    let dirty = (dirty || charts_migrated || detached_migrated || reconciled || pruned || dropped)
        && writable
        && persist
        && (crate::persistence::preset_commit::unresolved() || !presets.save());
    let policy_changed = writable && crate::shell::presets::seed_policies(&presets, layout);
    StartupPresets {
        state: presets,
        dirty,
        writable,
        policy_changed,
    }
}

/// What [`new_backend`] takes: the state already read from disk and the writers already started.
pub(crate) struct BackendParts {
    pub cfg: AppConfig,
    pub layout: WindowLayout,
    /// Whether the layout has to be saved although nobody has edited it yet.
    pub layout_dirty: bool,
    pub epoch: f64,
    pub persistence: Rc<RefCell<PersistenceCoordinator>>,
    pub reports: Option<moon_core::db::ReportsHandle>,
    pub valuation: Option<moon_core::db::valuation::ValuationHandle>,
    /// Whether the crowd service may reach the network.
    pub crowd_live: bool,
    pub detects_view: moon_core::config::DetectViewFile,
    pub presets: moon_core::config::presets::PresetState,
    pub presets_dirty: bool,
    pub presets_writable: bool,
    pub dock_states: dock_persist::DockMap,
    pub auto_dock_startup: crate::persistence::auto_dock_persist::AutoDockStartupState,
    pub firetest: Option<firetest::Config>,
    pub detached: Vec<detached::DetachedSpec>,
    pub chart_specs: Vec<chart_persist::ChartTabSpec>,
    pub figures: moon_core::figures::FigureStore,
}

/// Protect recovered preset installs before any window can consume a replay request.
///
/// Opens no window and runs no coordination loop, so a test can hold the real state too.
pub(crate) fn new_backend(
    parts: BackendParts,
    cx: &mut App,
) -> (Entity<Backend>, moon_core::feed::FeedWakeRx) {
    let BackendParts {
        cfg,
        layout,
        layout_dirty,
        epoch,
        persistence,
        reports,
        valuation,
        crowd_live,
        detects_view,
        presets,
        presets_dirty,
        presets_writable,
        dock_states,
        auto_dock_startup,
        firetest: firetest_config,
        detached,
        chart_specs,
        figures,
    } = parts;
    if presets_writable {
        persistence.borrow().resume_installs(&presets);
    }
    let report_revision = cx.new(|_| crate::ReportRevision);
    let core_status_revision = cx.new(|_| crate::CoreStatusRevision);
    let market_data_revision = cx.new(|_| crate::MarketDataRevision);
    let market_catalog_revision = cx.new(|_| crate::MarketCatalogRevision);
    let display_time_revision = cx.new(|_| crate::DisplayTimeRevision);
    let workspace_revision = cx.new(|_| crate::workspace::WorkspaceRevision::default());
    let auto_workspace_layout_revision = cx.new(|_| crate::workspace::AutoWorkspaceLayoutRevision);
    let core_filter_revision = cx.new(|_| crate::CoreFilterRevision);
    let traces_revision = cx.new(|_| crate::backend::traces::TracesRevision);
    let price_imports = cx.new(|_| crate::backend::station::prices_pull::PriceImports);
    let station_tape = cx.new(|_| crate::backend::station::StationTape);
    // The saved rule is handed over at construction, so a profile that opted in is watching from
    // the first second rather than from whenever a window first draws an empty Main.
    // `_for_run` applies the same guard to the rule: a bench invents trades, and a profile that had
    // switched the rule on would see invented crowd cards in a panel measuring something else.
    let crowd_rule = crate::chart_tabs::crowd_rule_for_run(&layout);
    let crowd = cx.new(|cx| crate::crowd::service::CrowdService::new(crowd_live, crowd_rule, cx));
    crate::chartdx::axes::set_display_zone(&moon_core::util::display_time::zone_or_utc(
        layout.header_clock_zone.as_deref(),
    ));
    let (feed_wake_tx, feed_wake_rx) = moon_core::feed::feed_wake_pair();
    let updater = cx.new(|_| crate::update::UpdateController::new());

    // Read station presence and ownership before the constructor can start saved transport.
    let station = crate::backend::station::StationJobs::load();
    let mut telegram = if !station.allows_terminal_bot() {
        let mut state = moon_tg::TelegramState::new(
            &moon_core::config::TelegramConfig::default(),
            moon_tg::HostKind::Terminal,
        );
        state.suspend();
        state
    } else {
        moon_tg::TelegramState::new(&cfg.telegram, moon_tg::HostKind::Terminal)
    };
    let telegram_wake = feed_wake_tx.clone();
    telegram.set_work_waker(std::sync::Arc::new(move || telegram_wake.notify()));
    let tape_bar = std::rc::Rc::<crate::backend::tape_download::OnBar>::default();
    let window_looks = crate::shell::presets::sections::look::initial(&presets, &cfg);
    let backend = cx.new(|cx| Backend {
        persistence: persistence.clone(),
        telegram,
        ai: crate::backend::ai_access::AiAccess::new(feed_wake_tx.clone()),
        station,
        core_moves: Default::default(),
        core_cmds: Default::default(),
        key_changes: Default::default(),
        connect_login_request: None,
        core_status_updates_request: None,
        wizard_move_request: None,
        core_new: None,
        local_cores: Default::default(),
        connect_ai: None,
        connect_wizard_window: None,
        servers_changed_outside: 0,
        second_core_waiting: Vec::new(),
        updater: updater.clone(),
        session: SessionManager::start(
            &cfg,
            epoch,
            reports.as_ref().map(|h| &h.tx),
            Some(feed_wake_tx.clone()),
        ),
        epoch,
        reports,
        valuation,
        report_revision: report_revision.clone(),
        core_status_revision,
        report_axes: Default::default(),
        market_data_revision: market_data_revision.clone(),
        market_catalog_revision,
        display_time_revision: display_time_revision.clone(),
        workspace_revision: workspace_revision.clone(),
        auto_workspace_layout_revision: auto_workspace_layout_revision.clone(),
        traces: Default::default(),
        traces_revision,
        price_imports,
        station_tape,
        tape_download: {
            let (backend, bar) = (cx.weak_entity(), tape_bar.clone());
            cx.new(|cx| crate::backend::tape_download::TapeDownloads::new(backend, bar, cx))
        },
        tape_bar,
        core_filter: HashSet::new(),
        run_pending: Default::default(),
        core_filter_revision,
        crowd,
        workspace_focus: None,
        metrics: moon_core::metrics::spawn_sampler(),
        snap: MetricsSnapshot::default(),
        // open = markets of OPEN chart panels, as in App::about_to_wait in egui.
        // Empty at startup; opening a coin populates it (ported with the chart panels).
        // set_open still elects a provider/exchange at startup, which calls
        // subscribe_all_trades (retaining all exchange trades as before so coins open instantly).
        desired: Vec::new(),
        chart_market_refs: HashMap::new(),
        chart_text_refs: HashMap::new(),
        chart_text_last: HashMap::new(),
        chart_text_sent: HashMap::new(),
        chart_orderbook_refs: HashMap::new(),
        mini_chart_leases: HashMap::new(),
        desired_orderbook: Vec::new(),
        desired_open_dirty: true,
        last_open_sync: Instant::now() - Duration::from_secs(10),
        main_chart_targets: HashMap::new(),
        tab_charts: HashMap::new(),
        main_open_markets: HashMap::new(),
        chart_books: crate::backend::ChartBooks::default(),
        config: cfg.clone(),
        preview: None,
        open_main_request: crate::backend::OpenMainRequest::default(),
        auto_workspace_surface_requests: crate::workspace::AutoWorkspaceSurfaceRequests::default(),
        open_compare_request: None,
        open_compare_request_rev: 0,
        diag_open_first_market: std::env::var_os("MOON_RENDER_DIAG_OPEN_FIRST_MARKET").is_some(),
        diag_open_done: false,
        #[cfg(any(debug_assertions, moon_profile_debug, feature = "debug-tools"))]
        diag_open_10_btc: std::env::var_os("MOON_RENDER_DIAG_OPEN_10_BTC").is_some(),
        #[cfg(any(debug_assertions, moon_profile_debug, feature = "debug-tools"))]
        diag_open_10_btc_done: false,
        #[cfg(any(debug_assertions, moon_profile_debug, feature = "debug-tools"))]
        debug_fill_main_chart_group: None,
        #[cfg(any(debug_assertions, moon_profile_debug, feature = "debug-tools"))]
        debug_fill_main_chart_rev: 0,
        #[cfg(any(debug_assertions, moon_profile_debug, feature = "debug-tools"))]
        debug_main_chart_handles: HashMap::new(),
        layout,
        // Persist first-run workspace geometry even when the user makes no edits.
        layout_dirty,
        layout_save_failed: false,
        ui_session: UiSessionState::default(),
        detects_view,
        presets,
        bar_cache: Default::default(),
        presets_dirty,
        preset_switch_pending: false,
        preset_charts: Default::default(),
        preset_books: Default::default(),
        book_panels: Default::default(),
        presets_writable,
        preset_guards: Default::default(),
        detects_view_dirty: false,
        news_tag_settings: moon_core::config::NewsTagSettings::load(),
        arb_view: std::rc::Rc::new(moon_core::config::ArbViewCfg::load()),
        tab_badges: moon_core::config::TabBadgeSettings::load(),
        tab_badges_dirty: false,
        core_updates_dirty: false,
        header_ticker_default: None,
        last_header_ticker_refresh: None,
        dock_states,
        manual_fits: Default::default(),
        dock_dirty: false,
        dock_layout_reset_generation: 0,
        dock_open_requests: Vec::new(),
        auto_dock_topology: auto_dock_startup.topology,
        auto_dock_automatic_persistence_allowed: auto_dock_startup.automatic_persistence_allowed,
        auto_dock_dirty: false,
        super_zoom_group: None,
        super_zoom_host: crate::persistence::chart_persist::FIRST_HOST.to_owned(),
        super_zoom_in: true,
        super_zoom_rev: 0,
        switch_charts_group: None,
        switch_charts_host: crate::persistence::chart_persist::FIRST_HOST.to_owned(),
        switch_charts_rev: 0,
        close_all_charts_rev: 0,
        center_chart_rev: 0,
        market_switch_log: Vec::new(),
        market_switch_seq: 0,
        close_active_chart_group: None,
        close_active_chart_host: crate::persistence::chart_persist::FIRST_HOST.to_owned(),
        close_active_chart_rev: 0,
        close_marks: Default::default(),
        follow: true,
        follow_persistent: false,
        live_resume_gen: 0,
        last_live_chart_interaction_ms: None,
        order_size_rev: 0,
        own_button_slots: Default::default(),
        own_button_labels: Default::default(),
        manual: crate::backend::ManualTrading::default(),
        fav_local: HashMap::new(),
        fav_rev: 0,
        backend_dirty_since_notify: false,
        last_backend_notify: None,
        core_chart_hist: Default::default(),
        core_line_hist: Default::default(),
        core_endpoint_ips: HashMap::new(),
        server_ping_hist: Default::default(),
        server_exch_hist: Default::default(),
        warn: Default::default(),
        warn_store: crate::backend::core_warn::store::WarnStore::open(
            &moon_core::config::paths::core_warnings_db_path(),
        )
        .map_err(|e| log::warn!("core warnings db open failed: {e}"))
        .ok(),
        warn_pending_slices: Vec::new(),
        warn_last_prune_ms: 0,
        warn_persisted_rev: 0,
        reconnect_request: Vec::new(),
        group_windows: HashMap::new(),
        preset_windows: Default::default(),
        window_looks,
        opening_group_windows: HashSet::new(),
        settings_window: None,
        strategies_window: None,
        pending_creates: Default::default(),
        strategies_goto: None,
        core_settings_goto: None,
        assets_window: None,
        screener_window: None,
        core_expert_window: None,
        core_expert_view: None,
        analytics_window: None,
        profit_monitor_window: None,
        profit_monitor_open_pending: None,
        report_window: None,
        multi_coin_windows: Vec::new(),
        report_window_view: None,
        firetest: firetest_config.clone().map(firetest::Runtime::new),
        // A diagnostic run never persists: it drives the real app, so everything it does would
        // otherwise land in the developer's saved workspace.
        persist_allowed: firetest_config.is_none(),
        edit_gate: Default::default(),
        hovered_chart: None,
        chart_pointer_guard: Default::default(),
        last_chart: HashMap::new(),
        cancel_hold: crate::hotkeys::cancel_hold::CancelHold::default(),
        detached,
        detached_dirty: false,
        repin_request: Vec::new(),
        panel_detach_request: Vec::new(),
        detached_panel_windows: HashMap::new(),
        chart_repin_request: Vec::new(),
        chart_apply_all: Vec::new(),
        chart_defaults_clear: std::collections::VecDeque::new(),
        chart_defaults_rev: 0,
        chart_x_sync: None,
        chart_x_sync_rev: 0,
        detached_chart_windows: Vec::new(),
        trade_windows: Vec::new(),
        last_main_input: std::collections::HashMap::new(),
        #[cfg(any(debug_assertions, moon_profile_debug, feature = "debug-tools"))]
        debug_window: None,
        #[cfg(any(debug_assertions, moon_profile_debug, feature = "debug-tools"))]
        debug_chart_windows: Vec::new(),
        chart_consumers: Vec::new(),
        chart_specs,
        chart_specs_dirty: false,
        figures: std::rc::Rc::new(std::cell::RefCell::new(figures)),
        fig_draw_mode: true,
        fig_tool: moon_core::figures::FigureTool::HLine,
        sells_zone_arm: None,
        cut_armed: false,
        fig_styles: std::collections::HashMap::new(),
        fig_tool_settings: std::collections::HashMap::new(),
        fig_selected: None,
        fig_selected_host: None,
        trade_playback: Default::default(),
        trade_sound_toast: None,
        last_detect_seq: std::collections::HashMap::new(),
        last_orders_alert_rev: std::collections::HashMap::new(),
        price_alert_near: std::collections::HashMap::new(),
        problem_sound: Default::default(),
        // Seeded right after construction from the persisted schedule, once the clock zone is
        // settled; see `refresh_quiet_state` below.
        quiet_sleeping: false,
        quiet_last_min: 0,
        config_dirty: false,
        quitting: false,
        strategy_edit_watches: Vec::new(),
    });
    backend.update(cx, |b, cx| {
        crate::panels::instance::own::slots::seed(b);
        // Feed, routing and settings changes all publish here. A price tick alone
        // cannot change the name, so it must not take the catalogue lock again.
        cx.observe(&b.market_catalog_revision, |b, _, cx| {
            if b.own_button_labels.clear() {
                cx.notify();
            }
        })
        .detach();
    });
    (backend, feed_wake_rx)
}

/// What [`run`] takes beside the application state.
struct RunInput {
    cfg: AppConfig,
    epoch: f64,
    persistence: Rc<RefCell<PersistenceCoordinator>>,
    group_list: Vec<String>,
    feed_wake_rx: moon_core::feed::FeedWakeRx,
    report_immediate_dirty: Option<Arc<AtomicBool>>,
    report_background_dirty: Option<Arc<AtomicBool>>,
    valuation_dirty: Option<Arc<AtomicBool>>,
    valuation_status_dirty: Option<Arc<AtomicBool>>,
    firetest_config: Option<firetest::Config>,
    update_recovered: bool,
    instance: Option<super::instance::InstanceGuard>,
}

/// Install the application-wide interceptor before any window registers its listeners.
pub(crate) fn install_key_interceptor(backend: &Entity<Backend>, cx: &mut App) {
    // Tab over an order line cancels the order, matching Del. MoonRoot binds the "tab" key to
    // the root::Tab action (focus_next), and GPUI dispatches actions BEFORE on_key_down, ahead
    // of the hotkey resolver (`hotkeys::resolve` -> CancelHoveredOrder). Tab therefore never
    // reached the resolver and merely moved focus across controls. This interceptor runs BEFORE
    // actions: cancel the hovered order and stop the event when one exists; otherwise let a
    // PRESS through so Tab remains focus navigation — but never a repeat, see below.
    let tab_backend = backend.clone();
    cx.intercept_keystrokes(move |ev, window, cx| {
        if crate::shell::editor::gate::intercept(&tab_backend, ev, window, cx) {
            return;
        }
        // Interceptors run before ACTIONS and before element dispatch, so this is the only place
        // that sees a keystroke no matter what the window's focus is doing. That makes it the probe
        // for the one failure a root listener cannot report: GPUI routes a key event to the
        // dispatch path of the FOCUSED node, and when the focus id no longer resolves to a node in
        // the rendered frame it silently falls back to the tree's ROOT node — whose path carries no
        // element listeners at all. Every window-root `on_key_down` is then skipped and the press
        // vanishes without a trace. Pairing this line with the root's own says which happened.
        crate::hotkeys::trace_key_intercepted(ev, window, cx);
        // The typing rule reaches this path too, and it needs it most: an interceptor runs BEFORE
        // actions and before either window root, so a Tab pressed to leave a text field would
        // cancel a live order before the field ever saw the key. Spelled inline rather than
        // through the resolver — this path holds no `KeyDownEvent` and resolves no binding — and
        // placed after the key test so a non-Tab press, which is most of them, never pays for it.
        if ev.keystroke.key == "tab" && !window.is_text_input_active() {
            let bare = ev.keystroke.modifiers == Modifiers::default();
            let cancelled = bare
                && crate::hotkeys::cancel_hovered_order(
                    &tab_backend,
                    &crate::hotkeys::HotkeyPress::key(&ev.keystroke, ev.is_held),
                    window,
                    cx,
                );
            // A held Tab auto-repeats at the system rate, and the desk holds it while sweeping the
            // pointer across the order lines to be cancelled. Between two lines nothing is hovered,
            // and every repeat let through would be one `focus_next`: focus walks the whole
            // terminal control by control, and each hop is `Window::refresh` — a full draw of the
            // window at the repeat rate (measured: shell_render 1/s -> 23/s, one draw per repeat).
            // So a repeat OVER A CHART is spent whether or not it cancelled anything: there Tab is
            // the cancel key. A fresh press with nothing under the pointer still navigates, and
            // away from a chart a held Tab keeps its ordinary auto-repeat walk. Shift+Tab is the
            // same walk backwards (`root::TabPrev` -> `focus_prev`) with the same draw per repeat
            // and nothing to cancel, so its repeat follows the same rule.
            let repeat_over_chart = ev.is_held
                && (bare || ev.keystroke.modifiers == Modifiers::shift())
                && crate::hotkeys::chart_hovered(&tab_backend, cx);
            if cancelled || repeat_over_chart {
                cx.stop_propagation();
            }
        }
    })
    .detach();
}

/// Start everything that lives on the built state: recovery jobs, key interceptors, the
/// coordination loops and the windows.
fn run(backend: Entity<Backend>, input: RunInput, cx: &mut App) {
    let RunInput {
        cfg,
        epoch,
        persistence,
        group_list,
        feed_wake_rx,
        report_immediate_dirty,
        report_background_dirty,
        valuation_dirty,
        valuation_status_dirty,
        firetest_config,
        update_recovered,
        instance,
    } = input;
    let (updater, report_revision) = {
        let b = backend.read(cx);
        (b.updater.clone(), b.report_revision.clone())
    };
    #[cfg(uidoc)]
    crate::uidoc::note_backend(backend.clone());
    backend.update(cx, |b, cx| b.station_recover(cx));
    backend.update(cx, |b, _| b.key_changes_resume());
    // Only a run that is a person at their terminal has cores on this computer to start and stop.
    if moon_core::fixture::active().is_none() && !crate::firetest::scripted() && !cfg!(uidoc) {
        backend.update(cx, |b, cx| b.local_cores_open(cx));
        // The tray icon that shows them, where there can be such cores at all.
        if cfg!(any(windows, target_os = "linux")) {
            crate::window::tray::install(&backend, cx);
        }
    }
    backend.update(cx, |b, _| b.reconcile_ai_access());
    backend.update(cx, |b, cx| b.core_cmds_track(cx));
    // One off-thread read of the station, so its Settings pages open filled. After recovery: an
    // outstanding hand-over's read already runs and this one then stands down.
    backend.update(cx, |b, cx| b.station_prefetch(cx));
    crate::analytics::answer_status_bar(&backend, cx);
    backend.update(cx, |b, _| b.refresh_header_ticker_default(true));
    // The user's sounds folder, read off-thread and swapped in whole; the embedded set answers
    // until it lands. Here rather than earlier because the data-directory override (a fixture
    // run) must already be in place for the folder to resolve to the right root.
    crate::media::sound::rescan(cx, |_| {});
    // Seed the queue's retained history from disk exactly once, before any campaign can run.
    // `SessionManager` is the single capped authority for it from here on; persistence only
    // borrows from `core_update_history()` and never drains it (see `core_updates.rs`).
    backend.update(cx, |b, _| {
        let history = moon_core::config::CoreUpdateHistory::load();
        b.session.seed_core_update_history(history.records);
    });
    // Settle the header clock fields once before any window reads them: detect an untouched
    // profile's OS zone, migrate an old nonzero offset, or refresh a saved zone's offset mirror.
    crate::chrome::clock::reconcile_clock_zone(&backend, cx);
    // Quiet mode reads the wall clock in that zone, so it is seeded only after the zone is settled:
    // a terminal started at 3 a.m. inside a sleep window must come up already silent, before the
    // first detect arrives.
    backend.update(cx, |b, _| b.refresh_quiet_state());

    // Register panel factories used to restore dock layouts (PanelRegistry is global).
    dock_persist::register_panels(cx, backend.clone(), epoch);
    let names = dock_persist::instance_names(backend.read(cx));
    dock_persist::register_instances(cx, &backend, epoch, names);

    install_key_interceptor(&backend, cx);

    // Closing a MAIN (group) window triggers a full exit when it removes the last entry from
    // group_windows; quit then closes detached chart windows too. Detached chart windows never
    // request quit themselves because their ids are absent from group_windows.
    let quit_backend = backend.clone();
    cx.on_window_closed(move |app, closed_id| {
        // Return (detached windows to close, whether the app should quit).
        let (to_close, quit) = quit_backend.update(app, |b, bcx| {
            crate::shell::editor::gate::closed(b, closed_id, bcx);
            if let Some((group, last_group_window)) = b.close_group_window(closed_id, bcx) {
                b.presets.drafts.open.remove(&group);
                if last_group_window {
                    // The last group window triggers a full exit; quit closes everything detached
                    // too. Unregister the detached panel windows FIRST, for the same reason the
                    // multi-window branch below does: they die with the application, and a release
                    // that still finds itself in the map queues a repin — which docks the panel and
                    // DELETES its `DetachedSpec`, so the final save would persist every panel docked
                    // and the next launch would lose the detachment. `quitting` covers the exits
                    // that close no group window at all (the macOS menu, Cmd+Q).
                    b.quitting = true;
                    let doomed = detached::take_windows(b, |_| true);
                    detached::prune_requests(b, |_| true);
                    return (doomed, true);
                }
                // Otherwise close detached charts belonging to this group only.
                let mut close: Vec<WindowHandle<Root>> = b
                    .detached_chart_windows
                    .iter()
                    .filter(|(g, _)| *g == group)
                    .map(|(_, h)| *h)
                    .collect();
                b.detached_chart_windows.retain(|(g, _)| *g != group);
                // Their queued repins go too, for the same reason as the panels' below: no
                // `ChartTabs` for this group survives to drain them, so they would wait for a
                // future window of the same name and be replayed against it.
                b.chart_repin_request.retain(|(g, _, _, _)| *g != group);
                // The group's detached PANEL windows are OS-owned by the window that just closed
                // and die with it. `take_windows` unregisters them first, so their release
                // cannot queue a repin into a dock that no longer exists — such a request would
                // sit in the queue until some later window for this group name replays it and
                // deletes the panel's `DetachedSpec` out of context. The specs stay, so
                // reopening the group — or the next launch — restores the panels detached.
                close.extend(detached::take_windows(b, |g| g == group));
                detached::prune_requests(b, |g| g == group);
                (close, false)
            } else {
                // A detached chart window (or another window) closed. Its registry entry is
                // NOT removed here: that registry is the authority for "this window may repin",
                // and the host itself clears its entry on release, on the same edge that queues
                // the repin. Removing it here would make a user-driven close look like a
                // deliberate teardown and silently drop the tab instead of returning it.
                #[cfg(any(debug_assertions, moon_profile_debug, feature = "debug-tools"))]
                {
                    if b.debug_window
                        .as_ref()
                        .is_some_and(|h| h.window_id() == closed_id)
                    {
                        b.debug_window = None;
                    }
                    // A debug chart window is the one exception to the rule above: its host is
                    // `DebugChartHost`, which has no release hook to clear the entry itself, so
                    // this branch must do it or the registry grows every time one is closed.
                    let was_debug_chart = b
                        .debug_chart_windows
                        .iter()
                        .any(|h| h.window_id() == closed_id);
                    b.debug_chart_windows.retain(|h| h.window_id() != closed_id);
                    if was_debug_chart {
                        b.detached_chart_windows
                            .retain(|(_, h)| h.window_id() != closed_id);
                    }
                }
                (Vec::new(), false)
            }
        });
        crate::window::windowing::close_all(to_close, app);
        if quit {
            app.quit();
        }
    })
    .detach();

    // Capture chart state as quit begins, before removing windows can clear detached=Some.
    // The serial worker flushes this final snapshot before exit; quitting suppresses repin
    // draining so later window-close events cannot replace it with an attached chart state.
    let app_quit_backend = backend.clone();
    let app_quit_persistence = persistence.clone();
    let mut chart_files = moon_core::market::trade_replay::archive::open_chart_files();
    cx.on_app_quit(move |cx| {
        drop(chart_files.take());
        moon_core::detect_diag::line("[quit] on_app_quit → сохраняю charts.json");
        let final_persistence = app_quit_backend.update(cx, |b, c| {
            crate::shell::presets::windows::flush_moves(b, c);
            b.quitting = true;
            b.telegram.request_stop();
            // One of the two DEBOUNCED flush sites; the other is the coordinator tick below.
            // Not reached by FireTest at all, which exits through `std::process::exit` — kept
            // gated so the rule holds however the run ends.
            if !b.persist_allowed {
                return PersistenceSnapshot::empty();
            }
            // D4: no dangling "updating" row survives a restart. This is the ONLY place that
            // closes out an in-flight campaign gracefully -- `on_app_quit` is itself skipped by
            // `std::process::exit`, so a crash, a forced termination, or a power loss still drops
            // the queue with no `Abandoned` record (see `SessionManager::abandon_core_updates`).
            b.session.abandon_core_updates();
            // The full final authorities supersede any debounced snapshot already in flight.
            // The serial worker receives this request behind prior work, so no second writer
            // can race the same atomic temp paths during shutdown.
            let mut snapshot = PersistenceSnapshot::empty()
                .with_layout(b.layout.clone())
                .with_detects(b.detects_view.clone())
                .with_classic(b.dock_states.clone(), b.detached.clone())
                .with_charts(b.chart_specs.clone())
                .with_figures(b.figures.borrow().snapshot())
                .with_badges(b.tab_badges.clone())
                .with_updates(moon_core::config::CoreUpdateHistory {
                    records: b.session.core_update_history().iter().cloned().collect(),
                });
            let desktop = b.presets_writable
                && (b.preset_windows.files_dirty || b.persistence.borrow().has_pending_desktop());
            b.presets_dirty |= desktop;
            snapshot = snapshot.with_desktop(desktop);
            if b.presets_writable
                && (b.presets_dirty || b.persistence.borrow().has_pending_presets())
            {
                snapshot = snapshot.with_presets(b.presets.clone());
            }
            if b.config_dirty || b.persistence.borrow().has_pending_config() {
                match b.config.persistence_snapshot() {
                    Ok(config) => snapshot = snapshot.with_config(config),
                    Err(e) => log::warn!(
                        "config snapshot (quit) failed: {}",
                        moon_core::config::save_error_for_log(&e)
                    ),
                }
            }
            snapshot.with_quit_auto(
                b.auto_dock_topology.as_ref(),
                b.auto_dock_automatic_persistence_allowed,
                b.auto_dock_dirty,
                b.persistence.borrow().has_pending_auto(),
            )
        });
        let final_acknowledgement = app_quit_persistence
            .borrow_mut()
            .shutdown(final_persistence);
        app_quit_backend.update(cx, |b, _| {
            apply_persistence_ack(b, final_acknowledgement);
            // Joined LAST: every persisted authority is already written, so a transport that is
            // still inside a blocking long poll can no longer delay the save behind it.
            b.telegram.stop();
        });
        if !moon_core::db::exit_fills::shutdown(std::time::Duration::from_secs(2)) {
            log::warn!("exit fills: shutdown did not finish");
        }
        // What the open trades' prices hold since the last 30-second flush; a few milliseconds.
        if let Err(error) =
            moon_core::market::price_recorder::shutdown(std::time::Duration::from_secs(2))
        {
            log::warn!("price recorder shutdown failed: {error}");
        }
        async move {}
    })
    .detach();

    // Feed event path: feed threads send causal wakes after real MoonProto events.
    // Market-only wakes update MarketDataSource/store; visible charts pull it from
    // gpu_canvas.frame() without dirtying Backend/Shell. Account/order wakes still notify
    // Backend through the slow gate and update only chart order overlays here.
    let data_backend = backend.clone();
    cx.spawn(async move |cx| {
        let executor = cx.update(|cx| cx.background_executor().clone());
        let mut feed_wake_rx = feed_wake_rx;
        loop {
            let (rx, woke) = executor
                .spawn(async move {
                    let woke = feed_wake_rx.recv().is_ok();
                    (feed_wake_rx, woke)
                })
                .await;
            feed_wake_rx = rx;
            if !woke {
                break;
            }
            while feed_wake_rx.try_recv().is_ok() {}
            // Clear after the tokens already queued, and before the session drain. A
            // message that arrives during the drain must still be able to send a wake.
            feed_wake_rx.clear();

            cx.update(|cx| {
                data_backend.update(cx, |b, cx| {
                    let drain = b.session.drain();
                    b.drain_telegram_work(cx);
                    b.drain_ai_calls();
                    if let Some(change) = b.take_sets_change() {
                        crate::backend::tape_download::follow_ai(b, change, cx);
                    }
                    if !drain.any {
                        return;
                    }
                    if !drain.chart_alerts.is_empty() {
                        let mut figures = b.figures.borrow_mut();
                        for (core, update) in drain.chart_alerts {
                            figures.apply_alert(core, update);
                        }
                    }
                    // Scans walk every core. Run them only when this drain carried something
                    // they read, including the status that seeds a core the first time.
                    if drain.sound_inputs {
                        // Play core detect/alert sounds for new detects that specify a sound.
                        b.play_detect_sounds();
                        // Moonbot's price-approach alerts and network-problem alarm, each behind
                        // its own per-core gate and its own once-per-drain rule. A detect in the
                        // same drain no longer holds them back: the scheduler plays notices before
                        // a waiting detect and never cuts the playing clip (#1447).
                        b.play_price_alert_sounds();
                        b.play_problem_sounds();
                    }
                    b.collect_trade_sounds();
                    b.pump_sounds(cx);
                    if drain.order_lines_data {
                        let chart_consumers = b.live_chart_consumers();
                        for chart in chart_consumers {
                            chart.sync_orders_if_visible(&b.session, false);
                        }
                    }
                    if drain.market_data {
                        b.market_data_revision.update(cx, |_, cx| cx.notify());
                    }
                    if drain.market_catalog {
                        b.market_catalog_revision.update(cx, |_, cx| cx.notify());
                    }
                    if !drain.report_traces.is_empty() {
                        b.adopt_traces(drain.report_traces, cx);
                    }
                    if drain.ui_state {
                        // A market switch arrives as an identity-stale message, which is UI state.
                        let switched = b.session.take_market_switches();
                        if !switched.is_empty() {
                            b.note_market_switches(switched);
                        }
                        b.mark_backend_dirty(cx);
                    }
                });
            });
        }
    })
    .detach();

    // Slow coordination path: provider roles, metrics, reconnects and persistence. This may
    // wake the GPUI tree through Backend notify, but it never stages high-rate chart pixels.
    let coord_backend = backend.clone();
    let mut startup_report = crate::problem_report::startup::Offers::new(instance.is_some());
    let coord_instance = instance;
    let coord_report_immediate_dirty = report_immediate_dirty;
    let coord_report_background_dirty = report_background_dirty;
    let coord_valuation_dirty = valuation_dirty;
    let coord_valuation_status_dirty = valuation_status_dirty;
    let coord_report_revision = report_revision;
    let coord_persistence = persistence.clone();
    cx.spawn(async move |cx| {
        use crate::diag::stall::{self, FrameSample, StallKind};

        let executor = cx.update(|cx| cx.background_executor().clone());
        let mut report_revision_gate = ReportRevisionGate::new(Instant::now());
        let mut recovery_notice_shown = None;
        let mut last_report = Instant::now();
        let warning_clock = last_report;
        // GPUI times every `Window::draw`; the collector follows the active trace's cursor.
        let mut frame_timings = gpui::FrameTimingCollector::new();
        let mut render_since = None;
        let mut stall_since = None;
        let mut stall_writer = stall::Writer::default();
        // Sum of assets_rev across all cores in the previous sample, used for assets_apply delta.
        let mut last_assets_rev_sum: u64 = 0;
        // Sum of every core's Report hide/restore refusal count (`CoreData::report_rows_rejected`)
        // at the previous tick; a change wakes the Report panels.
        let mut last_report_rows_rejected: u64 = 0;
        loop {
            // How late this wake-up lands is the measurement, not an implementation detail: the
            // timer is a BACKGROUND one, but this task runs on the foreground executor, so
            // everything past the requested 100 ms is time the main thread would not give it.
            // See `diag::SCHED_LATE_US`.
            let asked_at = Instant::now();
            executor.timer(Duration::from_millis(100)).await;
            crate::diagnostics::watchdog::stamp();
            let late = asked_at
                .elapsed()
                .saturating_sub(Duration::from_millis(100));
            crate::diag::bump_by(&crate::diag::SCHED_LATE_US, late.as_micros() as u64);
            if late >= Duration::from_millis(20) {
                crate::diag::bump(&crate::diag::SCHED_LATE_TICKS);
            }
            // The tick is the largest block of main-thread work outside drawing; a single slow
            // run shows up as a gap in the frames around it. See `diag::COORD_TICK_US`.
            let tick_us = crate::diag::scope_slow(
                &crate::diag::COORD_TICK_US,
                &crate::diag::COORD_TICK_SLOW,
                20_000,
            );
            let stall_tick = stall::span(StallKind::Tick, "coord_tick");
            cx.update(|cx| {
                if let Some(guard) = &coord_instance
                    && super::instance::poll_activation(guard) {
                        // Raises the main windows, or opens them again from the tray.
                        crate::window::tray::show(&coord_backend, cx);
                    }
                startup_report.tick(&coord_backend, cx);
                let mut edges = TickEdges::default();
                consume_report_commit(coord_report_immediate_dirty.as_deref(), || {
                    edges.immediate_report = true;
                });
                consume_report_commit(coord_report_background_dirty.as_deref(), || {
                    edges.background_report = true;
                });
                consume_report_commit(coord_valuation_dirty.as_deref(), || {
                    edges.valuation = true;
                });
                consume_report_commit(coord_valuation_status_dirty.as_deref(), || {
                    edges.valuation_status = true;
                });
                edges.recovery_notice = recovery_notice_changed(
                    &mut recovery_notice_shown,
                    moon_core::db::report_recovery::status(),
                );
                edges.exit_archive = moon_core::db::exit_fills::take_dirty();
                let revision = report_revision_gate.observe(edges, Instant::now());
                let open_debug_10 = coord_backend.update(cx, |b, cx| {
                    if revision.wake_valuation
                        && let Some(valuation) = &b.valuation {
                            valuation.wake();
                        }
                    b.tick_telegram(cx);
                    b.tick_ai_access();
                    b.station_reconnect_tick(moon_core::util::time::now_unix_ms_i64(), cx);
                    // The startup cleanup of the trade tape, then the tape autoload of the
                    // tuner's Entry/Exit axis — in that order, the autoload waits for the
                    // cleanup: a switch read and a clock compare each on every tick, a
                    // background pass when one is due.
                    crate::settings::trades_cleanup_startup::tick(b, cx);
                    crate::analytics::tape_autoload::tick(b);
                    // The station's tape for rows Entry/Exit left without it: wake the open
                    // table when one is worth asking about again, and read the station's status
                    // when its hourly catch-up may have filed tape for a row it refused. A
                    // clock compare and a revision compare on every tick, a quiet read when due.
                    b.station_tape_tick(moon_core::util::time::now_unix_ms_i64(), cx);
                    // The station's order traces, once per run a minute after start.
                    crate::backend::station::pull::tick(b, cx);
                    // Its market-list prices around trades, once per run after that; a pull that
                    // filed some wakes the open trade windows, and only them.
                    if crate::backend::station::prices_pull::tick(b) {
                        b.price_imports.update(cx, |_, cx| cx.notify());
                    }
                    // The strategy version history shared with the station, both ways.
                    crate::backend::station::strategies_sync::tick(b);
                    // A core removed from the session cannot answer what was asked of it; the
                    // drain edge does not fire for a removal, so the slow tick settles those.
                    // Nothing to walk while no ask is out.
                    b.adopt_traces(Vec::new(), cx);
                    b.maybe_diag_open_first_market(cx);
                    b.refresh_header_ticker_default(false);
                    b.sync_open_markets_if_due(cx);
                    b.sync_manual_settings();
                    // Background-originated correction, not a user press: goes through the 250 ms
                    // coalescing gate `flush_backend_notify` flushes below on the same tick, rather
                    // than a bare `cx.notify()`.
                    if b.tick_panic_local() {
                        b.mark_backend_dirty(cx);
                    }
                    if b.manual_mut().tick_ignore_sell() {
                        b.mark_backend_dirty(cx);
                    }
                    // The favourite star's own overrides, reconciled on the same tick and for the
                    // same three reasons; see `Backend::tick_fav_local`.
                    if b.tick_fav_local() {
                        b.mark_backend_dirty(cx);
                    }
                    // The second reconciliation on this same unconditional tick: a visible stop
                    // waiting for the manual order it belongs to. Kept as its own statement so the
                    // panic contract above stays a single, greppable condition.
                    let (changed, check_stops) = b.tick_pending_stops();
                    if changed {
                        b.mark_backend_dirty(cx);
                    }
                    for (core, market) in check_stops {
                        crate::hotkeys::warn_in_active_window(
                            cx,
                            rust_i18n::t!("errors.check_stops", market = market, core = moon_core::feed::core_label(core).identity()).to_string(),
                        );
                    }
                    // Adopting a core's own manual-strategy mode the first time it reports one, so
                    // an upgrade keeps the strategy the trader was working with. It needs a live
                    // settings snapshot AND a confirmed strategy list, which is why it waits on a
                    // tick rather than being decided at config load.
                    if b.tick_manual_strat_seed() {
                        b.mark_backend_dirty(cx);
                    }
                    {
                        // A lock and a copy of five floats. The polling that used to happen
                        // HERE, blocking this thread for 12 to 27 ms once a second, now runs on
                        // the metrics worker; this counter is what proves it left.
                        let _sample_us = crate::diag::scope(&crate::diag::METRICS_SAMPLE_US);
                        b.snap = b.metrics.snapshot();
                    }
                    // Before the warning engine: a schedule boundary crossed on this very tick must
                    // already be in force for the alerts this tick opens.
                    b.tick_quiet(cx);
                    // Whole-config writers can restore hidden selections. Recheck each
                    // group's shortcut policy and shared core limits before repainting.
                    if b.bound_lite_selection() {
                        b.mark_backend_dirty(cx);
                    }
                    // A wizard core that just connected may be its group's second: offer AUTO.
                    // Nothing at all while no wizard row is waiting.
                    b.tick_second_core(cx);
                    // Audio must finish its queue even when no more market events arrive.
                    b.pump_sounds(cx);
                    let now_ms_f = moon_chart::paint::now_unix_ms();
                    let now_ms = now_ms_f as i64;
                    let elapsed_ms = warning_clock.elapsed().as_millis() as i64;
                    let telemetry_tick = b.warn.tick_due(elapsed_ms);
                    b.observe_warning_commit();
                    if telemetry_tick {
                        crate::shell::presets::windows::display_tick(b, cx);
                        if b.session.refresh_link_warnings(Instant::now()) {
                            b.mark_backend_dirty(cx);
                        }
                        b.tick_core_warnings(now_ms, elapsed_ms);
                        b.core_status_revision.update(cx, |_, cx| cx.notify());
                    }
                    // Idle auto-return to Live uses this 100 ms loop rather than a per-chart
                    // timer, so a parked chart does not become
                    // a new repaint source: only the transition dirties.
                    if b.tick_auto_live(now_ms_f) {
                        b.mark_backend_dirty(cx);
                    }
                    // The update queue spawns no timer of its own: this coordination loop already
                    // runs at 100 ms with no window open, unlike
                    // `controls/core_run/actions.rs`'s `expire_later`/`claim_sweep` dance, which
                    // exists because THAT state only ticks while a run panel is on screen.
                    // The update queue takes a separate monotonic timestamp for its deadlines.
                    // The dirty flag is gated on the HISTORY revision specifically, never on the
                    // coarse `changed` bool `tick_core_updates` returns: that bool ORs all four
                    // internal steps together, including `refresh_held_flags`, which touches no
                    // history at all. Only `finish_core` appends a record, and it already
                    // advances `core_update_history_rev()` -- so without this a busy fleet
                    // mid-campaign re-serializes and atomically rewrites the whole up-to-2000-
                    // record JSON on nearly every 100 ms tick. `mark_backend_dirty` stays on the
                    // coarse signal: the PANEL must still repaint on a phase-only change, only
                    // the disk write moves to the narrower trigger.
                    let core_updates_hr0 = b.session.core_update_history_rev();
                    if b.session.tick_core_updates(now_ms) {
                        b.mark_backend_dirty(cx);
                    }
                    if b.session.core_update_history_rev() != core_updates_hr0 {
                        b.core_updates_dirty = true;
                    }
                    // Moon Streamer counters arrive only when asked, and Core Status reads them
                    // to tell a silent stream from a live one. The session asks each core that
                    // uses the streamer at its own slow interval; this tick only gives it a clock.
                    b.session.tick_moon_streamer(now_ms);
                    crate::firetest::tick_backend(b, cx);

                    // A core whose exchange identity went stale (a market switch, a hot exchange
                    // switch, or a restart MoonProto could not confirm, #734) takes the manual
                    // Reconnect's respawn, already debounced per core by the session, and
                    // deduplicated here against a manual press already pending for the same core.
                    let respawns = b
                        .session
                        .take_identity_respawn_requests(std::time::Instant::now());
                    for id in respawns {
                        if !b.reconnect_request.contains(&id) {
                            b.reconnect_request.push(id);
                        }
                    }

                    let recon: Vec<CoreId> = b.reconnect_request.drain(..).collect();
                    for id in recon {
                        // `reconnect` silently declines a core that left the configuration or
                        // whose server/group went inactive; nothing here waits on the answer.
                        b.session
                            .reconnect(id, &b.config, b.reports.as_ref().map(|h| &h.tx));
                    }
                    // The debounced workspace flush. Guarded as a whole rather than per file so
                    // a newly persisted thing added below cannot forget the rule; the dirty
                    // flags stay set, so nothing is lost, it is simply never written.
                    //
                    // This is the flush a diagnostic run actually reaches. It does NOT make the
                    // run write-free: the report DB writer, `strat_db`, `AppConfig::load`'s own
                    // uid save, log purging and panels that write straight through all bypass
                    // the dirty-flag mechanism entirely. `order-cancel-lag` in particular
                    // places a real order that lands permanently in `reports.sqlite`.
                    if b.persist_allowed {
                        {
                            // Only capture and enqueue here: a synchronised folder may stall I/O.
                            let _persist_us = crate::diag::scope(&crate::diag::PERSIST_DISPATCH_US);
                            dispatch_live_persistence(b, &mut coord_persistence.borrow_mut());
                        }
                    }
                    b.flush_backend_notify(cx);
                    #[cfg(any(debug_assertions, moon_profile_debug, feature = "debug-tools"))]
                    { b.take_diag_open_10_btc() }
                    #[cfg(not(any(
                        debug_assertions,
                        moon_profile_debug,
                        feature = "debug-tools"
                    )))]
                    { false }
                });
                let rejected = coord_backend
                    .read(cx)
                    .session
                    .store()
                    .cores()
                    .fold(0u64, |sum, (_, d)| sum.wrapping_add(d.report_rows_rejected));
                let rejections_moved = rejected != last_report_rows_rejected;
                last_report_rows_rejected = rejected;
                if revision.notify {
                    coord_report_revision.update(cx, |_, cx| cx.notify());
                } else if rejections_moved {
                    // A core refused a Report hide/restore. Woken here rather than in a shell: a
                    // Report opened as its own tool window has none, and the toast drain runs only
                    // in the active one. The panels judge the per-core counts themselves.
                    coord_report_revision.update(cx, |_, cx| cx.notify());
                }

                #[cfg(any(debug_assertions, moon_profile_debug, feature = "debug-tools"))]
                if open_debug_10 {
                    log::info!("diag auto-open: spawning 10 live-market chart windows");
                    crate::diagnostics::debug_window::spawn_debug_chart_windows(
                        cx,
                        coord_backend.clone(),
                    );
                }
            });
            drop(stall_tick);
            drop(tick_us);
            if last_report.elapsed().as_millis() >= 1000 {
                let ms = last_report.elapsed().as_secs_f64() * 1000.0;
                last_report = Instant::now();
                // File metadata and parsing can stall on a slow volume, so poll off the UI thread.
                let (diagnostics_update, polled_at) = executor
                    .spawn(async {
                        let update = moon_core::diagnostics::poll();
                        (update, Instant::now())
                    })
                    .await;
                let render_enabled = crate::diag::is_enabled();
                let stall_enabled = stall::enabled();
                let trace_wanted = render_enabled || stall_enabled;
                if trace_wanted && gpui::set_frame_trace_enabled(true) {
                    // Disabling tracing cleared the buffer and reset its sequence counter.
                    frame_timings = gpui::FrameTimingCollector::new();
                }
                render_since = render_enabled.then(|| render_since.unwrap_or(polled_at));
                let stall_capture = stall_since.or(stall_enabled.then_some(polled_at));
                if gpui::frame_trace_enabled() {
                    let frames = frame_timings.collect_unseen();
                    for frame in frames
                        .iter()
                        .filter(|frame| stall::frame_started_since(frame.draw_start, render_since))
                    {
                        crate::diag::note_frame_draw(
                            frame.draw_duration(),
                            frame.dirty_to_draw_duration(),
                        );
                    }
                    if stall_capture.is_some() {
                        stall::note_frames(
                            frames
                                .into_iter()
                                .filter(|frame| {
                                    stall::frame_started_since(frame.draw_start, stall_capture)
                                        && (stall_enabled || frame.draw_start < polled_at)
                                })
                                .map(|frame| FrameSample {
                                    window_id: frame.window_id.as_u64(),
                                    draw_start: frame.draw_start,
                                    draw_end: frame.draw_end,
                                }),
                        );
                    }
                    // GPUI clears its frame buffer on disable, so fold the final stall frames first.
                    if !trace_wanted {
                        gpui::set_frame_trace_enabled(false);
                    }
                }
                stall_since = stall_capture.filter(|_| stall_enabled);
                // The capture is thread-local. Only the owned batch crosses to the writer.
                let drained = stall::drain();
                stall_writer.submit(&executor, drained);
                if let Some(cfg) = diagnostics_update {
                    moon_core::diagnostics::announce(&cfg);
                }
                // Point-in-time context for the diagnostics line: process/system CPU, counts of
                // windows and open chart panels, plus the assets_rev delta (Assets snapshots
                // collected by feed threads during the interval, even with no window open).
                // Calculate it BEFORE take_sample so assets_apply lands in the same sample.
                let ctx = if crate::diag::is_enabled() {
                    cx.update(|cx| {
                        let windows = cx.windows().len();
                        coord_backend.update(cx, |b, _| {
                            let charts = b.live_chart_consumers().len();
                            let rev_sum: u64 =
                                b.session.store().cores().map(|(_, d)| d.assets_rev).sum();
                            // A core may have reconnected and reset its revision; in that case
                            // the delta is undefined, so take the new sum without a bump.
                            if rev_sum >= last_assets_rev_sum {
                                crate::diag::bump_by(
                                    &crate::diag::ASSETS_APPLY,
                                    rev_sum - last_assets_rev_sum,
                                );
                            }
                            last_assets_rev_sum = rev_sum;
                            // `gapmax` is the worst gap between two window repaints in this
                            // interval, in milliseconds. It rides the context rather than the
                            // counter table because `take_sample` turns every counter into a rate,
                            // which would make nonsense of a maximum. Read it against
                            // `shell_render`: at rest the window repaints about once a second and
                            // this reports roughly a thousand, meaning nothing.
                            // `gpu` is this process's share of the GPU engines (PDH, Windows
                            // only, zero elsewhere) and `mem` its working set in MB — the two
                            // figures a "did the chart get more expensive" question is asked in,
                            // and the same sampler the status bar already pays for.
                            format!(
                                "cpu={:.1} sys={:.1} gpu={} mem={:.0} windows={} charts={} gapmax={:.0} drawmax={:.0} dirtymax={:.0}",
                                b.snap.cpu_process,
                                b.snap.cpu_system,
                                b.snap.gpu_process.map_or_else(|| "-".to_string(),|gpu|format!("{gpu:.1}")),
                                b.snap.mem_mb,
                                windows,
                                charts,
                                crate::diag::take_frame_gap_max_ms(),
                                crate::diag::take_frame_draw_max_ms(),
                                crate::diag::take_frame_latency_max_ms()
                            )
                        })
                    })
                } else {
                    String::new()
                };
                if let Some(sample) = cx.update(|cx| crate::diag::take_sample(ms, cx)) {
                    crate::diag::write_sample(ms, &sample, &ctx);
                    cx.update(|cx| {
                        coord_backend.update(cx, |b, _| {
                            crate::firetest::record_diag_sample(b, &sample);
                        });
                    });
                }
            }
        }
    })
    .detach();
    // Open one window per group through the same helper used by the "show group" eye button.
    for (i, group) in group_list.iter().enumerate() {
        crate::window::group_window::spawn_group_window(
            cx,
            &backend,
            group.clone(),
            i as f32 * 40.0,
            true,
        );
    }
    if firetest_config.is_some() {
        // The run starts with the real group window visible, before settling or measuring idle.
        let first_window = cfg
            .servers
            .iter()
            .find_map(|server| backend.read(cx).group_windows.get(&server.group).copied());
        if let Some(handle) = first_window {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
    } else {
        // Windows and Linux replace the executable in place; macOS opens the release .dmg. Any
        // other target has no update path, so it never spends GitHub quota on discovery.
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        crate::update::UpdateController::start_polling(&updater, cx);
    }
    // Does nothing until the tuner's "Backtest" page has installed the library.
    crate::analytics::keep_backtest_library_current();
    let mut notices = profile_notices(moon_core::config::config_problems());
    if update_recovered {
        notices.push(rust_i18n::t!("update.recovered").to_string());
    }
    if !notices.is_empty() {
        let handles = &backend.read(cx).group_windows;
        let windows = group_list
            .iter()
            .filter_map(|group| handles.get(group).copied())
            .collect::<Vec<_>>();
        show_startup_notice(windows, notices.join("\n"), cx);
    }

    // Detached-panel WINDOWS are not opened here: each group window opened above reclaims its
    // own detached panels through `detached::respawn_all`, the single restore route shared with
    // the Settings paths and the show-group button. A second loop here would race it — its
    // deferred body flushes inside the first `open_window` that follows, before that window has
    // registered itself, and both loops would then open a window for every spec.
    //
    // What startup DOES own is repairing the file: docks.json and detached.json are written
    // independently with debouncing, so a spec can go stale after repinning a panel followed by
    // a quick exit. `respawn_all` declines to open such a panel because the dock will restore
    // it, but only startup knows the record itself should be dropped rather than kept waiting.
    let stale: Vec<(String, String)> = {
        let b = backend.read(cx);
        let docked = dock_persist::docked_panels(&b.dock_states);
        b.detached
            .iter()
            .filter(|s| docked.contains(&s.key_ref()))
            .map(|s| s.key())
            .collect()
    };
    if !stale.is_empty() {
        for (group, panel) in &stale {
            log::warn!(
                "drop detached record: панель уже в доке (протухшая запись) {} panel={panel}",
                moon_core::feed::group_label(group)
            );
        }
        backend.update(cx, |b, _| {
            b.detached.retain(|s| !stale.contains(&s.key()));
            b.detached_dirty = true;
        });
    }
    // Observation channel for the Analytics coin table, gated by env exactly like
    // the render channel (see `diag.rs`): open the window straight onto that panel so it
    // can be driven and read back without clicking through the UI by hand. Inert in every
    // build unless the variable is set — a normal run never opens this window on startup.
    if crate::analytics::probe_enabled() {
        let backend = backend.clone();
        cx.defer(move |cx| crate::analytics::open(backend, None, None, cx));
    }

    // Reopen the Profit Monitor when the last session left it open. It is an independent
    // desktop window with NO taskbar button of its own, so a launch that silently drops it
    // leaves the user nothing to notice — the window is simply gone until they remember the
    // toolbar. Deferred so the group windows exist first: `restore` takes one of them as the
    // display fallback, and it deliberately does not activate, which would steal the
    // foreground from Main on every launch.
    //
    // Gated on `persist_allowed` for the same reason that flag exists: a FireTest run drives
    // the real application, and resurrecting the developer's windows would put an unmeasured
    // one in front of its own scene.
    let restore_monitor = {
        let backend = backend.read(cx);
        backend.persist_allowed && backend.layout.profit_monitor_open
    };
    if restore_monitor {
        let backend = backend.clone();
        cx.defer(move |cx| {
            let owner = cx.active_window();
            crate::analytics::profit_monitor::restore(backend, owner, cx);
        });
    }

    // A terminal with no core shows nothing worth looking at: the connect wizard opens by itself,
    // on every launch until a core is added. Gated like the monitor above, so a FireTest or
    // fixture run is never covered by it.
    let first_run = {
        let backend = backend.read(cx);
        backend.persist_allowed && backend.config.servers.is_empty()
    };
    if first_run {
        let backend = backend.clone();
        cx.defer(move |cx| {
            let owner = cx.active_window();
            crate::connect_wizard::open_at_startup(backend, owner, cx);
        });
    }
}

/// Startup may be minimized, with no active window or a closing login
/// window. Use the first live group root and keep the message until dismissed.
fn show_startup_notice(windows: Vec<WindowHandle<Root>>, message: String, cx: &mut App) {
    for handle in windows {
        if handle
            .update(cx, |root, window, cx| {
                let note = moon_ui::MoonNotification::error(message.clone()).autohide(false);
                root.push_notification(note, window, cx);
            })
            .is_ok()
        {
            break;
        }
    }
}

/// Distinguish lost trading settings from files protected only against writes.
fn profile_notices(problems: moon_core::config::ConfigProblems) -> Vec<String> {
    use moon_core::config::SettingsReset;
    use rust_i18n::t;
    let mut notes = Vec::new();
    if let Some(reset) = problems.settings_reset {
        let reason = match reset {
            SettingsReset::Missing => "settings.missing",
            SettingsReset::Unreadable => "settings.unreadable",
            SettingsReset::Quarantined => "settings.quarantined",
        };
        notes.push(format!("{} {}", t!(reason), t!("settings.trade_reset")));
    }
    if !problems.layout_keys.is_empty() {
        notes.push(
            t!(
                "settings.layout_repaired",
                keys = problems.layout_keys.join(", ")
            )
            .to_string(),
        );
    }
    if !problems.sealed.is_empty() {
        let files = problems
            .sealed
            .iter()
            .filter_map(|p| p.file_name()?.to_str())
            .collect::<Vec<_>>();
        notes.push(t!("settings.protected", files = files.join(", ")).to_string());
    }
    notes
}

#[cfg(test)]
mod tests;
