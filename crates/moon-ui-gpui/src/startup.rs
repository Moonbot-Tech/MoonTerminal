//! Application startup: logger and panic/SEH hooks, config loading, GPUI `App` startup,
//! shared [`Backend`] creation, background loops (feed wakes and coordination), and group windows.
//! Extracted verbatim from `main.rs` (the former `main()` body is now [`run`]).

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use gpui::*;

use moon_ui::{MoonTheme, MoonThemeConfig, ThemeMode, init as init_moon_ui};

use moon_core::config::{AppConfig, UiThemeMode, WindowLayout};

use crate::diagnostics::crash;
use crate::persistence::chart_persist;
use crate::persistence::coordinator::{
    PersistenceAck, PersistenceCoordinator, PersistenceSnapshot,
};
use crate::{Backend, diag, firetest};

/// Minimum spacing between background report-data UI revision publications.
const BACKGROUND_REVISION_INTERVAL: Duration = Duration::from_secs(60);

/// Restore dirty state for persistence classes whose background write failed.
///
/// Args:
///     backend: Shared state whose current authority must be retried after failure.
///     acknowledgement: Per-class result returned by the serial worker.
///
/// Returns:
///     Nothing; failures mark the complete affected authority dirty for a later full snapshot.
pub(crate) fn apply_persistence_ack(backend: &mut Backend, acknowledgement: PersistenceAck) {
    use moon_core::config::{is_sealed, paths};
    let failed = acknowledgement.failed();
    if acknowledgement.classes.layout {
        backend.layout_save_failed = failed.layout;
    }
    if failed.layout && !is_sealed(&paths::layout_path()) {
        backend.layout_dirty = true;
    }
    if failed.classic && !is_sealed(&paths::docks_path()) && !is_sealed(&paths::detached_path()) {
        backend.dock_dirty = true;
        backend.detached_dirty = true;
    }
    if failed.auto {
        backend.auto_dock_dirty = true;
    }
    if failed.presets && !is_sealed(&paths::presets_state_path()) {
        backend.presets_dirty = true;
    }
    if failed.detects && !is_sealed(&paths::detects_view_path()) {
        backend.detects_view_dirty = true;
    }
    if failed.charts && !is_sealed(&paths::charts_path()) {
        backend.chart_specs_dirty = true;
    }
    if failed.figures && !is_sealed(&paths::figures_path()) {
        backend.figures.borrow_mut().dirty = true;
    }
    if failed.badges && !is_sealed(&paths::tab_badges_path()) {
        backend.tab_badges_dirty = true;
    }
    if failed.updates && !is_sealed(&paths::core_updates_path()) {
        backend.core_updates_dirty = true;
    }
    if failed.config && !is_sealed(&paths::settings_path_no_create()) {
        backend.config_dirty = true;
    }
}

/// Poll the serial worker and enqueue at most one immutable live persistence snapshot.
///
/// Dirty flags are cleared when their complete authority is accepted, not when an older write
/// later succeeds. A mutation arriving while that request is in flight therefore remains dirty.
/// Failed acknowledgements restore the affected class for retry. This function only communicates
/// over channels and never performs file I/O.
///
/// Args:
///     backend: Shared state containing complete authorities and their dirty flags.
///     coordinator: Application-thread dispatch side of the serial persistence worker.
///
/// Returns:
///     Nothing; accepted work completes asynchronously and is polled on a later tick.
pub(crate) fn dispatch_live_persistence(
    backend: &mut Backend,
    coordinator: &mut PersistenceCoordinator,
) {
    if let Some(acknowledgement) = coordinator.poll() {
        apply_persistence_ack(backend, acknowledgement);
    }
    if coordinator.is_in_flight() {
        return;
    }
    // A drag dirties the layout every tick; deferring keeps the flags set for the next window.
    if !coordinator.dispatch_due(Instant::now()) {
        return;
    }

    let save_layout = backend.layout_dirty;
    let save_presets = backend.presets_dirty && backend.presets_writable;
    let save_detects = backend.detects_view_dirty;
    let save_classic = backend.dock_dirty || backend.detached_dirty;
    let auto_topology = (backend.auto_dock_dirty
        && backend.auto_dock_automatic_persistence_allowed)
        .then(|| backend.auto_dock_topology.clone())
        .flatten();
    let save_auto = auto_topology.is_some();
    let autosave_due = (backend.chart_specs_dirty
        || backend.figures.borrow().dirty
        || backend.tab_badges_dirty
        || backend.core_updates_dirty
        || backend.config_dirty)
        && coordinator.admit_autosave(Instant::now());
    let save_charts = backend.chart_specs_dirty && (autosave_due || backend.preset_switch_pending);
    let save_figures = autosave_due && backend.figures.borrow().dirty;
    let save_badges = autosave_due && backend.tab_badges_dirty;
    let save_updates = autosave_due && backend.core_updates_dirty;
    let config = if autosave_due && backend.config_dirty {
        match backend.config.persistence_snapshot() {
            Ok(config) => Some(config),
            Err(error) => {
                if moon_core::config::is_sealed(&moon_core::config::paths::settings_path_no_create())
                {
                    backend.config_dirty = false;
                }
                log::warn!("config autosave snapshot failed: {error}");
                None
            }
        }
    } else {
        None
    };
    let save_config = config.is_some();
    let mut snapshot = PersistenceSnapshot::empty();
    if save_layout {
        snapshot = snapshot.with_layout(backend.layout.clone());
    }
    if save_presets {
        snapshot = snapshot
            .with_presets(backend.presets.clone())
            .after_switch(backend.preset_switch_pending);
    }
    if save_detects {
        snapshot = snapshot.with_detects(backend.detects_view.clone());
    }
    if save_classic {
        snapshot = snapshot.with_classic(backend.dock_states.clone(), backend.detached.clone());
    }
    if let Some(topology) = auto_topology {
        snapshot = snapshot.with_auto(topology);
    }
    if save_charts {
        snapshot = snapshot.with_charts(backend.chart_specs.clone());
    }
    if save_figures {
        snapshot = snapshot.with_figures(backend.figures.borrow().snapshot());
    }
    if save_badges {
        snapshot = snapshot.with_badges(backend.tab_badges.clone());
    }
    if save_updates {
        snapshot = snapshot.with_updates(moon_core::config::CoreUpdateHistory {
            records: backend
                .session
                .core_update_history()
                .iter()
                .cloned()
                .collect(),
        });
    }
    if let Some(config) = config {
        snapshot = snapshot.with_config(config);
    }
    if !coordinator.dispatch(snapshot) {
        return;
    }

    if save_layout {
        backend.layout_dirty = false;
    }
    if save_presets {
        backend.presets_dirty = false;
        backend.preset_switch_pending = false;
    }
    if save_detects {
        backend.detects_view_dirty = false;
    }
    if save_classic {
        backend.dock_dirty = false;
        backend.detached_dirty = false;
    }
    if save_auto {
        backend.auto_dock_dirty = false;
    }
    if save_charts {
        backend.chart_specs_dirty = false;
    }
    if save_figures {
        backend.figures.borrow_mut().dirty = false;
    }
    if save_badges {
        backend.tab_badges_dirty = false;
    }
    if save_updates {
        backend.core_updates_dirty = false;
    }
    if save_config {
        backend.config_dirty = false;
    }
}

/// Side effects selected for one report/valuation coordination tick.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct ReportRevisionDecision {
    /// Whether report-data observers must receive a revision notification.
    notify: bool,
    /// Whether any committed report change must wake the valuation worker.
    wake_valuation: bool,
}

/// The report-data, valuation-data, and health edges observed in one coordination tick.
///
/// Named fields rather than positional `bool`s: they share a type but have different publication
/// and wake semantics. Swapping a health edge with a report-commit edge would compile while making
/// a UI-only health transition unpark the valuation worker.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct TickEdges {
    /// Live report data committed this tick.
    immediate_report: bool,
    /// A late exit observation refreshes charts without restarting valuation.
    exit_archive: bool,
    /// Historical catch-up report data committed this tick.
    background_report: bool,
    /// The valuation worker published historical values, coverage, or a current-rate snapshot this
    /// tick.
    valuation: bool,
    /// Published valuation health changed shape this tick.
    valuation_status: bool,
    /// Startup recovery or integrity-check guidance appeared, changed, or went away, even if no
    /// writer exists.
    recovery_notice: bool,
}

/// Whether the reports recovery notice differs from the one the UI was last told about.
///
/// A change in either direction counts. The still-running-check notice appears minutes after the
/// start and goes away with the verdict; a once-only "a notice exists" latch published the first
/// and then left the panel holding it — the writer's own start is a background commit, which may
/// reach the UI a minute later — or never showed the notice that replaced it.
///
/// Args:
///     shown: The notice published last; updated to `now`.
///     now: The notice in force this tick.
///
/// Returns:
///     `true` when the two differ. Compared by identity: every notice is a process-lifetime
///     value, so the same address is the same notice and no text is compared on the tick.
fn recovery_notice_changed(
    shown: &mut Option<&'static moon_core::db::report_recovery::RecoveryNotice>,
    now: Option<&'static moon_core::db::report_recovery::RecoveryNotice>,
) -> bool {
    let same = match (*shown, now) {
        (None, None) => true,
        (Some(before), Some(after)) => std::ptr::eq(before, after),
        _ => false,
    };
    *shown = now;
    !same
}

/// Coalesce background report data without delaying live report commits or valuation work.
struct ReportRevisionGate {
    /// Whether a catch-up or valuation change still needs a UI revision publication.
    background_pending: bool,
    /// Time of the latest revision publication, including report-driven publications.
    last_published_at: Instant,
}

impl ReportRevisionGate {
    /// Create a clean gate aligned with application startup.
    ///
    /// Args:
    ///     now: Initial publication baseline.
    ///
    /// Returns:
    ///     A gate with no pending background revision.
    fn new(now: Instant) -> Self {
        Self {
            background_pending: false,
            last_published_at: now,
        }
    }

    /// Select the report-revision side effects for one coordination tick.
    ///
    /// A live commit or startup recovery notice publishes at once and covers every background
    /// generation visible in that notification. Catch-up pages, valuation work, and health changes
    /// remain pending until the one-minute boundary, while every report commit still wakes
    /// valuation processing at once. A stall is minutes old before it is reportable, so deferring
    /// its publication by up to a minute costs nothing the user can perceive.
    ///
    /// Args:
    ///     edges: Commit and health edges consumed this tick.
    ///     now: Current coordination time.
    ///
    /// Returns:
    ///     The notification and valuation-wake side effects for this tick.
    fn observe(&mut self, edges: TickEdges, now: Instant) -> ReportRevisionDecision {
        let report_committed = edges.immediate_report || edges.background_report;
        // A health change carries no rows, so it never counts as a report commit and never wakes
        // the worker; it only has to reach the next revision publication, which is what makes a
        // stall visible to surfaces that would otherwise poll the data generation forever.
        self.background_pending |=
            edges.background_report || edges.valuation || edges.valuation_status;
        if edges.immediate_report || edges.recovery_notice || edges.exit_archive {
            self.background_pending = false;
            self.last_published_at = now;
            return ReportRevisionDecision {
                notify: true,
                wake_valuation: report_committed,
            };
        }

        if self.background_pending
            && now.saturating_duration_since(self.last_published_at) >= BACKGROUND_REVISION_INTERVAL
        {
            self.background_pending = false;
            self.last_published_at = now;
            return ReportRevisionDecision {
                notify: true,
                wake_valuation: report_committed,
            };
        }

        ReportRevisionDecision {
            notify: false,
            wake_valuation: report_committed,
        }
    }
}

/// Consume one coalesced post-commit edge and notify report-data observers.
///
/// Args:
///     dirty: Optional writer edge; absent when report storage failed to initialize.
///     on_commit: Notification emitted exactly once for a set edge.
fn consume_report_commit(dirty: Option<&std::sync::atomic::AtomicBool>, on_commit: impl FnOnce()) {
    if dirty.is_some_and(|dirty| dirty.swap(false, Ordering::AcqRel)) {
        on_commit();
    }
}

/// The MoonUI theme for one interface mode, with `ThemeMode` already set on it.
///
/// The ONE place our modes map onto MoonUI's bundled themes. It is a separate function
/// because there are two callers that cannot share a `&AppConfig`: the shell below, and the login
/// window, which is drawn before any configuration has been loaded. Each used to carry its own
/// copy of this match, and a copy is exactly what silently keeps two arms while the other grows a
/// third.
///
/// Args:
///     mode: Interface theme the user chose.
///
/// Returns:
///     The bundled MoonUI config for that mode. Font delta and UI scale are the caller's to
///     apply — they come from different sources on the two paths.
pub(crate) fn moon_theme_config_for_mode(mode: UiThemeMode) -> MoonThemeConfig {
    let mut theme = match mode {
        UiThemeMode::Dark => MoonThemeConfig::moon_terminal(),
        UiThemeMode::Graphite => MoonThemeConfig::moon_graphite(),
        UiThemeMode::Obsidian => MoonThemeConfig::moon_obsidian(),
        UiThemeMode::Light => MoonThemeConfig::moon_light(),
        // One config carries both colour modes, dark roles on the dark side and light roles on
        // the light side; `theme.mode` below picks the side.
        UiThemeMode::DarkExperimental | UiThemeMode::LightExperimental => {
            MoonThemeConfig::moon_color_modes()
        }
    };
    // Graphite is a dark theme, just a softer one, so it takes MoonUI's dark side, and Obsidian
    // is dark outright. Everything downstream that asks "is this light?" measures the palette
    // rather than reading this field.
    theme.mode = match mode {
        UiThemeMode::Dark | UiThemeMode::Graphite => ThemeMode::Dark,
        UiThemeMode::Obsidian => ThemeMode::Dark,
        UiThemeMode::Light => ThemeMode::Light,
        UiThemeMode::DarkExperimental => ThemeMode::Dark,
        UiThemeMode::LightExperimental => ThemeMode::Light,
    };
    theme
}

/// Map the persisted presentation onto MoonUI's theme: the palette by `mode`, the design's own
/// tier and text delta fixed, and `ui_scale` installed as the window content zoom.
///
/// The zoom scales every window as a whole — text, geometry, images, hit areas — so both token
/// multipliers stay at 1.0 and every design value reaches MoonUI unscaled; see
/// [`crate::design::CONTROL_TIER`]. MoonUI replaces an impossible zoom with 1.0 itself. The login
/// window and the shell share this mapping.
///
/// Args:
///     mode: Interface palette to use.
///     ui_scale: Window content zoom; non-finite or non-positive values fall back to 1.0.
///
/// Returns:
///     A theme carrying the zoom on both palettes.
pub(crate) fn moon_theme_config_for_presentation(
    mode: UiThemeMode,
    ui_scale: f32,
) -> MoonThemeConfig {
    moon_theme_config_for_mode(mode)
        .with_tier(crate::design::CONTROL_TIER)
        .with_font_delta(crate::design::DESIGN_FONT_DELTA)
        .with_zoom(ui_scale)
}

/// Return the theme for the full configuration, including the UI scale.
pub(crate) fn moon_theme_config_for(cfg: &AppConfig) -> MoonThemeConfig {
    moon_theme_config_for_presentation(cfg.ui_theme_mode, cfg.ui_scale)
}

/// Install the configured palette and UI scale into the active MoonUI theme.
pub(crate) fn install_moon_theme_for_config(cfg: &AppConfig, cx: &mut App) {
    MoonTheme::install_config(moon_theme_config_for(cfg), cx);
}

/// Fold one store's read into the uid floor, keeping an absent store quiet and a broken one loud.
fn store_floor(label: &str, read: moon_core::db::ReadResult<Option<u64>>) -> Option<u64> {
    match read {
        Ok(max) => max,
        // An absent store is the ordinary fresh-install state, not a failure.
        Err(moon_core::db::ReadFail::NotReady) => None,
        Err(e) => {
            log::warn!("uid floor: {label} не прочитаны ({e}) — счётчик uid не поднят по ним");
            None
        }
    }
}

/// Highest core uid observed across the durable stores loaded during startup.
///
/// The uid counter in `settings.toml` only arrived in `SCHEMA_VERSION` 15 and is seeded from the
/// servers that still exist, but nothing purges a deleted server's rows from the report replica,
/// the strategy history, or the persisted UI state. Feeding this floor into `AppConfig::load`
/// stops a new core from taking a deleted one's identity and inheriting its trades, P&L,
/// strategy versions and figures.
///
/// A store that cannot be read contributes nothing. That is a best-effort repair, not a
/// guarantee: the mark may only ever rise, so a missing contribution leaves the previous
/// behaviour intact rather than making it worse, and the next boot retries. The reports probe
/// distinguishes absence from metadata, open, and query failures. The strategies probe preserves
/// open and query failures after a lossy existence check. The three file loaders collapse absent,
/// unreadable, and empty states into empty values, although parse failures are logged first.
fn observed_uid_floor(
    layout: &WindowLayout,
    chart_specs: &[chart_persist::ChartTabSpec],
    figures: &moon_core::figures::FigureStore,
) -> Option<u64> {
    // NOT `db::open_reader`: that opens read-write, and this probe runs before `spawn_writer`,
    // so it would be the file's only connection — closing it would checkpoint the whole WAL
    // inline, before the first window.
    let reports = store_floor(
        "отчёты",
        moon_core::db::open_readonly().and_then(|conn| moon_core::db::max_core_uid(&conn)),
    );
    let strategies = store_floor("история стратегий", moon_core::strat_db::max_core_uid());
    let traces = store_floor("архив трасс", moon_core::db::order_traces::max_core_uid());
    [
        reports,
        strategies,
        traces,
        store_floor("exit fills", moon_core::db::exit_fills::max_core_uid()),
        layout.max_core_uid(),
        figures.max_core_uid(),
        chart_persist::max_core_uid(chart_specs),
    ]
    .into_iter()
    .flatten()
    .max()
}

/// Seed the tuner tail floor from a loaded layout before station jobs can read it.
///
/// Args:
///     layout: The layout loaded at startup. A saved `analytics_ticks.min_tail_s` is installed;
///         `None` installs the axis default.
///
/// Returns:
///     Nothing.
pub(crate) fn seed_tuner_floor(layout: &WindowLayout) {
    crate::analytics::AnalyticsView::seed_tape_min_tail_s(
        layout
            .analytics_ticks
            .as_ref()
            .and_then(|saved| saved.min_tail_s),
    );
}

/// Initialize persistence, configuration, application services, and the GPUI event loop.
///
/// Core-keyed durable state is loaded before configuration because config loading may assign and
/// persist missing uids; observing the floor afterwards would be too late to prevent reuse.
///
/// Returns:
///     `Ok(())` after the application event loop exits normally.
///
/// Errors:
///     Returns startup argument or configuration-loading failures before the event loop begins.
///
/// Args:
///     startup_update: Validated resume or recovery receipt dispatched before GPUI startup.
pub(crate) fn run(startup_update: Option<crate::update::StartupUpdate>) -> anyhow::Result<()> {
    // The fixture bench BEFORE everything else, including diagnostics: it replaces the data root,
    // and the very next line resolves a path under it. Preparing it any later would open — and,
    // through the report writer, WRITE TO — the developer's real databases first.
    // `args_os`: a non-UTF-8 argument makes `std::env::args` panic, and this call sits before the
    // panic hook. It is not the only such call — `update::dispatch_process_mode` collects `args()`
    // in `main` before startup is entered at all — but there is no reason to add a second one.
    let fixture =
        fixture::bootstrap(std::env::args_os().map(|arg| arg.to_string_lossy().into_owned()))?;

    // Right after the fixture and still before anything reads a setting: a capture build resets
    // the configuration to the state every scene run starts from. A scene run clicks, clicks change
    // dock layout and active tabs, and the terminal persists those — so without this, every run
    // would begin from wherever the previous one stopped and compare against a window that no
    // longer exists.
    #[cfg(uidoc)]
    crate::uidoc::prepare_baseline(std::env::args());

    // Diagnostics BEFORE the logger: the `[log]` areas in `cfg/diagnostics.toml` decide the
    // logger's filter, so they have to be known before it is built. Reading that file this early is
    // safe precisely because it neither creates directories nor logs — a missing file yields
    // all-off defaults, which is the right state for a first launch. The file itself is created
    // further down, after the config directory has settled.
    let (diag_cfg, diag_err) = moon_core::diagnostics::init();
    // The wrapper duplicates emitted records into the in-memory ring shown by the Log tab (ported
    // from egui main) and owns the filter, which is what makes the areas switchable while running.
    if let Err(e) = moon_core::applog::install(&moon_core::diagnostics::filter_string(&diag_cfg)) {
        eprintln!("не удалось установить логгер: {e}");
    }
    if let Some(e) = diag_err {
        log::warn!("{e}");
    }
    // Before any rayon use, and after the logger so a refusal is recorded: a parallel section
    // that ever escapes the tuner's own pools lands in a global pool held to the same CPU budget.
    moon_core::db::tuner::threshold_search::cap_global_pool();
    log::info!(
        "build: moonterminal={} release_base={} moonui={}",
        option_env!("MOONTERMINAL_GIT_REV").unwrap_or("unknown"),
        option_env!("MOONTERMINAL_RELEASE_BASE").unwrap_or("unknown"),
        option_env!("MOONUI_GIT_REV").unwrap_or("unknown")
    );
    // GUI processes on macOS inherit a 256-file soft limit. Raise it to the hard
    // limit before any database or window work so the Log tab records before/hard/after
    // and later opens inherit the wider budget. A failed raise is not fatal.
    #[cfg(unix)]
    open_file_limit::raise_to_hard_limit();
    // A resumed update becomes accepted before any portable storage migration or open. Rolling
    // the executable back after a newer schema touched cfg/data would be unsafe for the old build.
    crate::update::acknowledge_healthy(startup_update.as_ref())?;
    let update_recovered = startup_update
        .as_ref()
        .is_some_and(crate::update::StartupUpdate::recovered);
    // The first start of a newly installed release: the station is asked to follow it at once.
    if startup_update.is_some() && !update_recovered {
        crate::backend::station::mark_terminal_just_updated();
    }
    if let Some(fixture) = fixture {
        // Announced HERE, not in `prepare`: that runs before `applog::install`, so its line would
        // go nowhere.
        fixture.announce();
    }
    let firetest_config = firetest::Config::from_args(std::env::args())?;
    if firetest_config.is_some() {
        diag::force_enable();
    }

    // After the fixture (it can replace the data root) and still before any window: a second
    // launch of this same install directory must activate the live process and exit 0, never open
    // another UI. FireTest, `--fixture`, and the UI atlas skip the lock so those tools stay
    // runnable. Updater helper modes never reach here.
    let instance = if instance::lock_exempt(firetest_config.is_some()) {
        log::info!("instance lock skipped for this launch");
        None
    } else {
        match instance::acquire()? {
            instance::Acquire::Primary(guard) => {
                crate::update::sweep_finished_transactions();
                Some(guard)
            }
            // GPU options cannot reach a renderer that already runs. `acquire` has already
            // brought the running window forward; the options are not applied to it, and this
            // launch says so and fails with the same code as every other refused GPU option.
            instance::Acquire::AlreadyRunning if crate::gpu_cli::args().explicit() => {
                log::warn!("{}", crate::gpu_cli::ALREADY_RUNNING);
                eprintln!("moonterminal: {}", crate::gpu_cli::ALREADY_RUNNING);
                std::process::exit(2);
            }
            instance::Acquire::AlreadyRunning => {
                log::info!("MoonTerminal is already running for this install; activating it");
                return Ok(());
            }
        }
    };

    // Native crashes (an access violation in DirectX/the GPUI fork, such as presenting through a
    // stale window handle during reconnect) bypass Rust's panic hook: the process exits silently
    // and leaves `panic.log` empty. Install a top-level SEH filter so these crashes also reach
    // `panic.log` with their code, address, and backtrace. Do this first, before creating windows.
    crash::install_native_handler();
    // The report names the window message in flight only if the ring was recording; the hooks
    // bind to THIS thread, which is why they go in here, before GPUI's message loop exists. A
    // failed hook costs the ring, not the run.
    #[cfg(windows)]
    {
        if let Err(e) = crate::diagnostics::msg_ring::install() {
            log::warn!("window-message ring not installed: {e}");
        }
        // Old dumps go now, not in the handler: the folder is settled here and a crash must not
        // spend its last moments on housekeeping.
        crash::minidump::prune(
            &moon_core::config::paths::logs_dir_no_create(),
            crash::minidump::KEEP,
        );
    }

    // Panic hook: a GUI application has no console, so panic messages written to stderr disappear
    // (and with panic=abort this looks like native crash 0xc0000409 in ucrtbase). Write the panic
    // location and message to `panic.log` (in the cwd) and the shared log BEFORE aborting so the
    // exact source location remains visible.
    {
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let loc = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "?".into());
            let payload = info
                .payload()
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| info.payload().downcast_ref::<String>().map(|s| s.as_str()))
                .unwrap_or("<non-string>");
            // WHAT panicked, written before anything else is attempted. Capturing a backtrace
            // means symbolizing through `dbghelp`, which is not thread-safe and can fault on its
            // own — and when it does, the process dies inside the handler with an access violation
            // in `dbghelp.dll` and NOTHING is recorded: no location, no message, an empty log. This
            // ordering means the worst such a failure can cost is the backtrace.
            //
            // Both sinks redact on their own: `panic_log` owns the file, `TeeLogger` the log.
            // A panic message can quote foreign text carrying an endpoint.
            moon_core::applog::panic_log(&format!("PANIC at {loc}: {payload}"));
            log::error!("PANIC at {loc}: {payload}");
            // Forced rather than left to RUST_BACKTRACE: clamp panics report a location inside
            // core, while we need the CALLING frame in our code.
            let bt = std::backtrace::Backtrace::force_capture();
            moon_core::applog::panic_log(&format!("--- backtrace ---\n{bt}\n--- end ---"));
            default_hook(info);
        }));
    }

    // Settle the storage layout FIRST. `AppConfig::load` runs these itself, but `layout.toml`
    // and `charts.json` are among the files `migrate_flat_to_cfg` moves into `cfg/`, and both
    // are read just below through their post-move paths — reading before the move would see
    // nothing on exactly the old installs the uid floor exists to repair. Both migrations are
    // idempotent, so the call inside `AppConfig::load` stays a no-op.
    moon_core::config::paths::migrate_bundle_data();
    moon_core::config::paths::migrate_flat_to_cfg();
    // After the logger, so a failed write can be reported, and after the migrations purely so the
    // `cfg/` directory is settled before anything is added to it. `diagnostics.toml` is in neither
    // migration's file list, so no move could reach it either way.
    moon_core::diagnostics::ensure_file();
    // Announced only now, and from the ACTIVE state rather than the one `init` returned:
    // `ensure_file` may have found a file that appeared in between and re-applied it, and a
    // warning naming the switches has to name the ones actually in force.
    moon_core::diagnostics::announce(&moon_core::diagnostics::active());

    // Read the core-keyed stores BEFORE the config: `AppConfig::load` assigns uids to entries
    // that carry none and persists them, so the floor has to be known by then. These loads are
    // config-independent and their values are reused below rather than read twice.
    // The age is asked here, before the chart-theme carry below and before `unlock::start` reaches
    // `AppConfig::load` -> `ChartThemeSet::load`, which WRITES `theme.toml` when it finds none. It
    // is memoized process-wide, so every later first-run default answers from the disk as it was at
    // launch rather than as startup has since left it.
    let mut layout = WindowLayout::load(moon_core::config::profile_age());
    seed_tuner_floor(&layout);
    let mut saved_chart_specs = chart_persist::load_all();

    // Carry the trade-mark and bottom-volume settings out of `theme.toml` into the per-tab chart
    // graphics config. This has to happen HERE, before `unlock::start` below leads to
    // `AppConfig::load` -> `ChartThemeSet::load`, whose legacy-flat branch re-saves the file at
    // once and whose deserialize no longer knows those keys. After that point the values are gone.
    //
    // The write order is load-bearing and is the reverse of the read order: `charts.json` first and
    // only then the marker, because the marker says "the tabs have been repaired". Committing it
    // before a `charts.json` write that then fails would skip those tabs on every future launch,
    // permanently. Repeating the pass costs nothing by comparison — `theme.toml` is untouched, so a
    // second run resolves the same values.
    // Whether `charts.json` holds anything at all. Read ONCE, before either migration: both have to
    // tell "no saved tabs" from "the file did not parse" — `chart_persist::load_all` reports the
    // two the same way — and the answer cannot change between them.
    let charts_file_has_content = std::fs::metadata(moon_core::config::paths::charts_path())
        .map(|m| m.len() > 0)
        .unwrap_or(false);
    if graphics_migration::migrate_chart_graphics_from_theme(&mut layout, &mut saved_chart_specs) {
        // An EMPTY spec list is ambiguous: `chart_persist::load_all` maps a parse failure to an
        // empty vec, so it means EITHER "no saved tabs" OR "charts.json is malformed". The two need
        // opposite handling and the list alone cannot tell them apart, so ask the file.
        //
        // Genuinely empty -> nothing to stamp, so skip the write (writing `[]` over a
        // malformed-but-recoverable file would destroy every saved tab) and commit the marker.
        // Malformed -> defer everything, marker included: those tabs DO have `chart_graphics`
        // overrides that never got stamped, and a marker claiming otherwise would deny them the
        // migration forever if the file is later recovered.
        // ...but never defer without a source for the retry to read. `unlock::start` below reaches
        // `ChartThemeSet::load`, which strips the six keys from `theme.toml` in this same launch, so
        // a deferral is only recoverable while the pre-migration copy exists. With no copy, taking
        // the partial migration beats losing the values outright.
        let can_retry = moon_core::config::theme_legacy::backup_path().exists();
        let specs_ok = if saved_chart_specs.is_empty() {
            if charts_file_has_content && can_retry {
                log::warn!(
                    "перенос настроек графики чарта отложен: charts.json не разобран, \
                     вкладки не обновлены; повторю при следующем запуске"
                );
                false
            } else {
                true
            }
        } else {
            chart_persist::save_all(&saved_chart_specs)
        };
        if specs_ok {
            layout.chart_graphics_from_theme_migrated = true;
            if !layout.save() {
                // The values are in `charts.json` but the marker is not durable, so the next launch
                // migrates again. That is safe rather than merely tolerable: the reader falls back
                // to the `.bak` copy, so a retry resolves the same values even after `theme.toml`
                // has been rewritten without the legacy keys.
                log::warn!(
                    "перенос настроек графики чарта записан в charts.json, но метка в layout.toml \
                     не сохранена; повторю при следующем запуске"
                );
            }
        } else {
            log::warn!(
                "перенос настроек графики чарта не зафиксирован: charts.json не записан, \
                 повторю при следующем запуске"
            );
        }
    }
    // The market buttons became captions, so the per-tab positions that used to place them have
    // nowhere to be read from. Carried across right here, after the graphics pass and before
    // anything reads a caption set.
    if let Some(carried) =
        action_buttons_migration::migrate_action_buttons(&mut layout, &mut saved_chart_specs)
    {
        // Same ambiguity the pass above resolves, for the same reason: `chart_persist::load_all`
        // maps a parse failure to an empty list, so an empty one means EITHER "no saved tabs" OR
        // "charts.json is malformed". Only the file itself can tell them apart, and the second case
        // must DEFER — those tabs do carry positions this pass never saw, and a marker claiming
        // otherwise would deny them the migration forever if the file is later recovered.
        let specs_ok = if saved_chart_specs.is_empty() {
            !charts_file_has_content
        } else if carried.specs_changed {
            chart_persist::save_all(&saved_chart_specs)
        } else {
            // Nothing in any tab to record — a fresh profile, or one whose buttons all sat where
            // the shipped pair already draws them. The marker still commits; the file is not
            // rewritten to say nothing changed.
            true
        };
        if specs_ok {
            layout.chart_action_buttons_migrated = true;
            if !layout.save() {
                // The rows are in `charts.json` but the marker is not durable. A repeat pass is
                // harmless rather than merely survivable: every caption set it touched now HOLDS a
                // button, and the pass refuses to add a second one to a set that does.
                log::warn!("кнопки чарта перенесены, но метка не сохранена; повторю при запуске");
            }
        } else {
            log::warn!("кнопки чарта: charts.json не разобран; повторю при следующем запуске");
        }
    }
    // The skip-reason overlay became a caption, so a profile written before that module existed
    // would keep drawing none of it. Inserted here, after the button pass and before anything
    // reads a caption set.
    if let Some(carried) =
        strategy_filters_migration::migrate_strategy_filters(&mut layout, &mut saved_chart_specs)
    {
        let specs_ok = if !saved_chart_specs.is_empty() {
            if carried.specs_changed {
                chart_persist::save_all(&saved_chart_specs)
            } else {
                true
            }
        } else if !charts_file_has_content {
            true
        } else {
            match std::fs::read_to_string(moon_core::config::paths::charts_path()) {
                Ok(text) => {
                    !chart_persist::empty_load_is_unreadable(true, &saved_chart_specs, &text)
                }
                Err(_) => false,
            }
        };
        if specs_ok {
            layout.chart_strategy_filters_migrated = true;
            if !layout.save() {
                log::warn!(
                    "фильтры стратегий перенесены, но метка не сохранена; повторю при запуске"
                );
            }
        } else {
            log::warn!("фильтры стратегий: charts.json не разобран; повторю при следующем запуске");
        }
    }
    // The global "show path" toggle of `orders.toml` is retired (#612): a user who had the
    // repricing history off keeps it off through the per-tab flag, on every default and override.
    // Same write protocol as the passes above: `charts.json` first, the marker only once the tabs
    // are on disk. `orders.toml` is read here, ahead of `AppConfig::load`, because the marker
    // gates the pass and the file it reads is left untouched — a retry finds the same value.
    if !layout.chart_path_visibility_migrated {
        let orders = moon_core::config::OrdersStyleSet::load();
        if let Some(carried) = path_visibility_migration::migrate_path_visibility(
            &mut layout,
            &mut saved_chart_specs,
            &orders,
        ) {
            let specs_ok = if !saved_chart_specs.is_empty() {
                if carried.specs_changed {
                    chart_persist::save_all(&saved_chart_specs)
                } else {
                    true
                }
            } else if !charts_file_has_content {
                true
            } else {
                match std::fs::read_to_string(moon_core::config::paths::charts_path()) {
                    Ok(text) => {
                        !chart_persist::empty_load_is_unreadable(true, &saved_chart_specs, &text)
                    }
                    Err(_) => false,
                }
            };
            if specs_ok {
                layout.chart_path_visibility_migrated = true;
                if !layout.save() {
                    log::warn!(
                        "видимость пути ордера перенесена во вкладки, но метка не сохранена; повторю при запуске"
                    );
                }
            } else {
                log::warn!(
                    "видимость пути ордера: charts.json не разобран; повторю при следующем запуске"
                );
            }
        }
    }
    // The app-wide book width of `settings.toml` moved into the per-tab chart graphics: a user who
    // widened the book keeps that width on every default and override. `settings.toml` is read raw
    // here, ahead of `AppConfig::load`, which no longer knows the key.
    //
    // Unlike the passes above, this one never defers once it has read the width: its source does
    // NOT stay on disk — the config's next save drops the key — so a retry could find nothing and
    // lose the width for good. The marker is set together with the stamp, in memory, so no later
    // layout save can persist one without the other. What it cannot reach — the overrides of a
    // `charts.json` that did not parse — keeps the shipped width. A `settings.toml` that exists but
    // cannot be read leaves the pass undone and the profile untouched (`LegacyWidth::Unreadable`).
    if !layout.chart_book_width_migrated {
        use moon_core::config::book_width::{LegacyWidth, legacy_global_width};
        let legacy = match legacy_global_width() {
            LegacyWidth::Unreadable => None,
            LegacyWidth::Absent => Some(None),
            LegacyWidth::Stored(width) => Some(Some(width)),
        };
        if let Some(legacy) = legacy
            && let Some(carried) = book_width_migration::migrate_book_width(
                &mut layout,
                &mut saved_chart_specs,
                legacy,
            )
        {
            layout.chart_book_width_migrated = true;
            let specs_unreadable = saved_chart_specs.is_empty()
                && charts_file_has_content
                && std::fs::read_to_string(moon_core::config::paths::charts_path())
                    .map(|text| {
                        chart_persist::empty_load_is_unreadable(true, &saved_chart_specs, &text)
                    })
                    .unwrap_or(true);
            if specs_unreadable {
                log::warn!(
                    "order book width: charts.json was not parsed; its tabs keep the default width"
                );
            } else if carried.specs_changed && !chart_persist::save_all(&saved_chart_specs) {
                log::warn!(
                    "order book width: charts.json was not saved; its tabs keep the old width"
                );
            }
            if !layout.save() {
                log::warn!(
                    "order book width carried into the layout, but layout.toml was not saved"
                );
            }
        }
    }
    // The four switches that moved into `ChartGraphicsCfg` — three price-line/corridor flags out
    // of `candle_view`, the liquidations switch out of the tab spec — are carried over from
    // wherever an old profile still names them. No marker: both sources are consumed, and written
    // back only while carried (`lines_migration`). The kinds' old switches are read BEFORE the
    // layout pass takes them, because a tab with graphics of its own drew its kind's candle lines.
    {
        let kinds = lines_migration::KindCarried::snapshot(&layout);
        let unconsumed = layout.clone();
        let layout_changed = layout.carry_lines_into_graphics();
        let specs_changed = lines_migration::carry_specs(&layout, &kinds, &mut saved_chart_specs);
        // An EMPTY spec list is ambiguous, as the passes above note: `load_all` maps a parse
        // failure to an empty vec. Tabs that did not load were not carried, and they may hold
        // graphics of their own that need the kinds' old switches — which the layout pass has
        // just consumed. So the file is asked, the way the sibling passes ask it.
        let specs_unreadable = saved_chart_specs.is_empty()
            && charts_file_has_content
            && std::fs::read_to_string(moon_core::config::paths::charts_path())
                .map(|text| {
                    chart_persist::empty_load_is_unreadable(true, &saved_chart_specs, &text)
                })
                .unwrap_or(true);
        // `charts.json` first, as the passes above do. The specs pass reads the kinds' old
        // switches, which the layout pass has just consumed — so if the specs cannot be written
        // (or could not be read), the layout must not be committed either, or the next launch's
        // specs pass would find no kind carrying anything: the layout goes back to the copy that
        // still carries its keys, and both are carried again next launch. The tabs in memory keep
        // what they were given.
        if specs_unreadable {
            log::warn!(
                "переключатели линий: charts.json не разобран, вкладки не перенесены; \
                 повторю при следующем запуске"
            );
            layout = unconsumed;
        } else if specs_changed && !chart_persist::save_all(&saved_chart_specs) {
            log::warn!(
                "переключатели линий перенесены во вкладки, но charts.json не сохранён; \
                 повторю при следующем запуске"
            );
            layout = unconsumed;
        } else if layout_changed && !layout.save() {
            // The specs are on disk and consumed; the layout alone is carried again next launch.
            log::warn!(
                "переключатели линий перенесены в графику чарта, но layout.toml не сохранён; \
                 повторю при следующем запуске"
            );
        }
    }
    let layout = layout;
    let saved_chart_specs = saved_chart_specs;
    let figures = moon_core::figures::FigureStore::load();
    let uid_floor = observed_uid_floor(&layout, &saved_chart_specs, &figures);

    // Preserve the old reports replica only after its core uids have contributed to `uid_floor`,
    // but before any writer exists. The private permit also proves this process owns the
    // interprocess lease; `spawn_writer` cannot be called without it.
    let report_write_permit = moon_core::db::report_recovery::prepare();

    // Use one time origin for sessions and chart views, equivalent to epoch_ms in egui.
    let epoch = crate::chartdx::now_unix_ms();

    // Before the platform opens a window: the renderer reads the GPU options when it builds one.
    crate::gpu_cli::install();
    // Register MoonUI's embedded SVG icons as the AssetSource; otherwise `IconName::*` values
    // (such as the `cleanable` clear icon, CircleX) cannot find their SVGs and render empty.
    let app = gpui_platform::application().with_assets(moon_ui::MoonAssets);
    app.run(move |cx| {
        // Also registers every font the terminal draws with: MoonUI's static Inter and Geist Mono
        // cuts at Regular, Medium, SemiBold and Bold, the families `design::ui_font` and
        // `design::mono` name. Register no copy of either here: macOS maps a shaped run back to its
        // font by PostScript name, so a second file under an existing name draws one cut's glyph
        // ids from the other's outlines (#558).
        init_moon_ui(cx);
        // Right after the components, never before: `init_moon_ui` installs an inspector renderer
        // of its own, and both that renderer and the per-state registration are last-one-wins.
        // No-op unless `--ui-scenes` was passed to a capture build; the run it arms waits for the
        // window on its own clock.
        #[cfg(uidoc)]
        crate::uidoc::start_if_requested(cx);
        // Say it out loud rather than relying on the default: on macOS this switch decides whether
        // a Control+left press is delivered as a right click with Control erased. Moonbot's
        // default move gesture for a sell line IS Ctrl+Left, so the terminal needs the raw press;
        // Control-click stops opening context menus on a Mac in exchange, which is the trade the
        // reference makes too.
        gpui::set_macos_control_click_as_secondary(false);
        // Inert without `MOON_CRASH_PROBE` in the environment.
        crash::arm_probe_if_requested(cx);
        // The configuration is loaded HERE rather than before the event loop, because opening it
        // may require asking the user for a password, and asking requires a window. `unlock` runs
        // whatever prompts are due and calls `boot` once the terminal is actually unlocked.
        unlock::start(
            uid_floor,
            boot::BootInput {
                layout,
                chart_specs: saved_chart_specs,
                figures,
                epoch,
                firetest: firetest_config,
                report_write_permit,
                update_recovered,
                instance,
            },
            cx,
        );
    });
    Ok(())
}

mod action_buttons_migration;
pub(crate) mod ai_client;
mod book_width_migration;
pub(crate) mod boot;
mod fixture;
mod graphics_migration;
mod instance;
mod lines_migration;
#[cfg(any(unix, test))]
mod open_file_limit;
mod path_visibility_migration;
mod strategy_filters_migration;
mod unlock;

#[cfg(test)]
mod tests;
