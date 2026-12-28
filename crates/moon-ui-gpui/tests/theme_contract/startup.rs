//! Static startup contracts for persistent background work in the binary-only UI crate.

use super::support::*;

/// A lock-exempt launch must never replace a real run or install a shutdown writer.
#[test]
fn primary_run_owns_the_watchdog_before_boot() {
    let startup = code_only(&read_src("startup.rs"));
    let primary = braced_body(&startup, "instance::Acquire::Primary(guard) =>");
    let exempt = braced_body(&startup, "if instance::lock_exempt(");
    assert!(primary.contains("watchdog::start()"));
    assert!(!exempt.contains("watchdog") && exempt.contains("None"));
    assert_eq!(startup.matches("watchdog::start()").count(), 1);
    assert!(
        startup.find("watchdog::start()").unwrap()
            < startup.find("crash::install_native_handler()").unwrap()
    );
    let launch = braced_body(&startup, "app.run(move |cx|");
    assert!(braced_body(launch, "if instance.is_some()").contains("register_run_shutdown(cx)"));
    assert!(
        launch.find("register_run_shutdown(cx)").unwrap()
            < launch.find("init_moon_ui(cx)").unwrap()
    );
    let quit = braced_body(&startup, "app.on_app_quit(");
    assert!(quit.find("watchdog::shutdown(false)").unwrap() < quit.find("async move").unwrap());
    assert!(quit.contains("instance::FinishRun"));
    let guard = code_only(&read_src("startup/instance.rs"));
    assert!(guard.contains("use crate::diagnostics::watchdog::FinishRun"));
    let watchdog = code_only(&read_src("diagnostics/watchdog.rs"));
    let finish = braced_body(&watchdog, "impl Drop for FinishRun");
    assert!(finish.contains("!std::thread::panicking()") && finish.contains("shutdown(true)"));
    let release = braced_body(&guard, "impl Drop for InstanceGuard");
    assert!(release.find("drop(FinishRun)").unwrap() < release.find("close_handle").unwrap());
}

/// Moving saved transport construction before station/ownership admission starts a second poller.
#[test]
fn station_handover_gates_saved_transport_before_startup() {
    let boot = code_only(&read_src("startup/boot.rs"));
    let load = boot.find("StationJobs::load()").unwrap();
    let gate = boot.find("if !station.allows_terminal_bot()").unwrap();
    let saved = boot
        .find("moon_tg::TelegramState::new(&cfg.telegram")
        .unwrap();
    assert!(load < gate && gate < saved);
    let held = braced_body(&boot, "if !station.allows_terminal_bot()");
    assert!(held.contains("TelegramConfig::default()") && held.contains("state.suspend()"));
    assert!(!held.contains("&cfg.telegram"));
    assert!(boot.contains("b.station_recover(cx)"));
}

/// Publishing after suspension or launching after write failure loses ownership when the app dies.
#[test]
fn station_handover_publishes_before_suspend_and_remote_work() {
    let station = code_only(&read_src("backend/station.rs"));
    let begin = braced_body(&station, "fn station_begin(");
    let publish = begin.find("recovery::save(").unwrap();
    let refused = begin.find(".is_err()").unwrap();
    let suspend = begin.find("self.telegram.suspend_for_handover()").unwrap();
    let start = begin
        .find("job::start(job, cores_sync::trace_cores(&self.config), retiring)")
        .unwrap();
    assert!(publish < refused && refused < suspend && suspend < start);
    assert!(braced_body(begin, ".is_err()").contains("return;"));
    let erase = braced_body(&station, "fn station_erase_local_bot(");
    assert!(
        erase.find("pending.erase_pending = true").unwrap()
            < erase.find("candidate.save_telegram()").unwrap()
    );
    assert!(
        erase.find("candidate.save_telegram()").unwrap()
            < erase.find("self.station_clear_handover()?").unwrap()
    );
    assert!(
        erase.find("self.station_clear_handover()?").unwrap()
            < erase.find("self.resume_terminal_telegram()").unwrap()
    );
}

/// Removing startup reconciliation, the setter's dirty write, or the background snapshot dispatch
/// would leave first-run and upgraded profiles on UTC after the next reboot even though detection
/// worked.
#[test]
fn startup_detects_and_persists_an_untouched_profiles_system_zone() {
    let startup = code_only(&read_startup());
    let clock = code_only(&read_src("chrome/clock.rs"));
    let backend = code_only(&read_backend());
    let reconcile = braced_body(
        &clock,
        "pub(crate) fn reconcile_clock_zone(backend: &Entity<Backend>, cx: &mut App)",
    );
    let setter = braced_body(&backend, "pub(crate) fn set_header_clock_zone(");

    assert!(
        startup.contains("crate::chrome::clock::reconcile_clock_zone(&backend, cx);")
            && reconcile.contains("iana_time_zone::get_timezone().ok()")
            && reconcile
                .contains("b.set_header_clock_zone(&target.zone_id, target.offset_min, bcx)")
            && setter.contains("self.layout.header_clock_zone = Some(zone.to_string())")
            && setter.contains("self.layout_dirty = true")
            && startup.contains("snapshot = snapshot.with_layout(backend.layout.clone())")
            && startup.contains("coordinator.dispatch(snapshot)"),
        "normal startup must detect, store, dirty, and flush the exact IANA zone for the next reboot"
    );
}

/// `startup.rs:dispatch_live_persistence` must not call any blocking layout writer; adding one restores
/// the user-visible 2-3 second GPUI freeze instead of enqueueing an immutable worker snapshot.
#[test]
fn live_layout_classic_and_auto_persistence_only_dispatch_to_the_worker() {
    let startup = code_only(&read_startup());
    let coordinator = code_only(&read_src("persistence/coordinator.rs"));
    let dispatch = braced_body(&startup, "fn dispatch_live_persistence(");
    assert!(
        dispatch.contains("coordinator.poll()")
            && dispatch.contains("coordinator.is_in_flight()")
            && dispatch.contains("backend.layout.clone()")
            && dispatch.contains("backend.dock_states.clone()")
            && dispatch.contains("backend.detached.clone()")
            && dispatch.contains("backend.auto_dock_topology.clone()")
            && dispatch.contains("snapshot = snapshot.with_auto(topology)")
            && dispatch.contains("coordinator.dispatch(snapshot)"),
        "the live path must poll one acknowledgement and enqueue complete immutable authorities"
    );
    assert!(
        !dispatch.contains(".save()")
            && !dispatch.contains("window_state_persist::save_all")
            && !dispatch.contains("auto_dock_persist::save")
            && coordinator.contains("thread::Builder::new()")
            && coordinator.contains("sink.save_layout(layout)")
            && coordinator.contains("sink.save_classic(docks, detached)")
            && coordinator.contains("sink.save_auto(topology)"),
        "layout, Classic, and Auto file I/O must execute only inside the standard-thread sink"
    );
}

/// `startup.rs:apply_persistence_ack` must re-dirty retryable failures, while
/// `startup.rs:dispatch_live_persistence` must not clear a later mutation from a stale success;
/// deleting either rule loses the latest layout or Classic authority after restart.
#[test]
fn failed_or_stale_background_persistence_keeps_dirty_state_for_retry() {
    let startup = code_only(&read_startup());
    let dispatch = braced_body(&startup, "fn dispatch_live_persistence(");
    let apply = braced_body(
        &startup,
        "fn apply_persistence_ack(backend: &mut Backend, acknowledgement: PersistenceAck)",
    );
    let layout = braced_body(
        apply,
        "if failed.layout && !is_sealed(&paths::layout_path())",
    );
    let classic = braced_body(
        apply,
        "if failed.classic && !is_sealed(&paths::docks_path()) && !is_sealed(&paths::detached_path())",
    );
    assert!(
        layout.contains("backend.layout_dirty = true;")
            && classic.contains("backend.dock_dirty = true;")
            && classic.contains("backend.detached_dirty = true;")
            && braced_body(apply, "if failed.auto {").contains("backend.auto_dock_dirty = true;"),
        "a failed acknowledgement must re-dirty every writable authority"
    );
    assert!(
        dispatch.find("coordinator.poll()").unwrap()
            < dispatch.find("coordinator.is_in_flight()").unwrap()
            && dispatch.find("coordinator.dispatch(snapshot)").unwrap()
                < dispatch.find("backend.layout_dirty = false;").unwrap()
            && braced_body(dispatch, "if !coordinator.dispatch(snapshot)").contains("return;"),
        "consume acknowledgements before dispatch; clear flags only after the worker accepts the snapshot, before returning to the event loop"
    );
    let after_poll = dispatch
        .split_once("if let Some(acknowledgement) = coordinator.poll() {")
        .unwrap()
        .1
        .split_once("if coordinator.is_in_flight() {")
        .unwrap()
        .0;
    assert!(
        !after_poll.contains("backend.layout_dirty = false;")
            && !after_poll.contains("backend.dock_dirty = false;")
            && !after_poll.contains("backend.detached_dirty = false;"),
        "a completed older request must never clear a mutation made while that request was in flight"
    );

    assert!(
        !startup.contains("crate::persistence::auto_dock_persist::save"),
        "startup must not bypass the serial worker for Auto topology writes"
    );
}

/// Quit must retry unacknowledged writes even when dispatch cleared the dirty flag.
/// Rewriting an untouched Auto file loses its original bytes. Direct savers race the serial worker.
#[test]
fn quit_serializes_the_latest_full_snapshot_behind_live_work() {
    let startup = code_only(&read_startup());
    let coordinator = code_only(&read_src("persistence/coordinator.rs"));
    let quit = braced_body(&startup, "cx.on_app_quit(");
    let shutdown = braced_body(
        &coordinator,
        "pub(crate) fn shutdown(&mut self, snapshot: PersistenceSnapshot) -> PersistenceAck",
    );
    let compact: String = quit.split_whitespace().collect();
    let auto = braced_body(&coordinator, "pub(crate) fn with_quit_auto(");
    assert!(
        quit.contains("PersistenceSnapshot::empty()")
            && quit.contains(".with_layout(b.layout.clone())")
            && quit.contains(".with_classic(b.dock_states.clone(), b.detached.clone())")
            && compact.contains(concat!(
                "snapshot.with_quit_auto(b.auto_dock_topology.as_ref(),",
                "b.auto_dock_automatic_persistence_allowed,b.auto_dock_dirty,",
                "b.persistence.borrow().has_pending_auto(),)"
            ))
            && auto.contains("writable && (dirty || pending)")
            && auto.contains("self.with_auto(topology.clone())")
            && compact.contains(concat!(
                "ifb.presets_writable&&(b.presets_dirty||b.persistence.borrow().has_pending_presets())",
                "{snapshot=snapshot.with_presets(b.presets.clone());}"
            ))
            && quit.contains(".shutdown(final_persistence)"),
        "quit must capture and send the latest complete layout, Classic and all owed Auto and preset writes"
    );
    assert!(
        !quit.contains("b.layout.save()")
            && !quit.contains("window_state_persist::save_all")
            && !quit.contains("auto_dock_persist::save")
            && !quit.contains("b.presets.save()")
            && shutdown.contains("WorkerCommand::Shutdown(snapshot, final_ack_tx)")
            && shutdown.contains("final_ack_rx.recv()")
            && shutdown.contains("worker.join()")
            && shutdown.contains("fallback_snapshot.retain_classes(failed)"),
        "quit must serialize through the worker and retain a quit-only fallback for failed final classes"
    );
}

/// Replacing the invalid-load persistence lock with an ordinary first-run seed must fail: merely
/// opening Auto would overwrite the damaged `auto_dock.json` before the user edits the topology.
#[test]
fn invalid_auto_dock_waits_for_an_explicit_user_topology_change() {
    let persistence = code_only(&read_src("persistence/auto_dock_persist.rs"));
    let backend = code_only(&read_backend());
    let shell_init = code_only(&read_src("shell/init.rs"));
    let shell_workspace = code_only(&read_shell_workspace());
    let startup_state = braced_body(
        &persistence,
        "pub(crate) fn into_startup_state(self) -> AutoDockStartupState",
    );
    let reconcile = braced_body(&backend, "pub(crate) fn reconcile_auto_dock_topology(");
    let user_setter = braced_body(&backend, "pub(crate) fn set_auto_dock_topology(");

    assert!(
        startup_state.contains("Self::InvalidOrUnreadable => AutoDockStartupState {")
            && startup_state.contains("automatic_persistence_allowed: false"),
        "invalid or unreadable Auto data must start with automatic persistence locked"
    );
    assert!(
        reconcile.contains("if self.auto_dock_automatic_persistence_allowed {")
            && reconcile.contains("self.auto_dock_dirty = true;"),
        "programmatic seed and repair may dirty only an automatically writable startup state"
    );
    assert!(
        user_setter.contains("self.auto_dock_automatic_persistence_allowed = true;")
            && user_setter.contains("self.auto_dock_dirty = true;"),
        "a distinct user topology change must unlock and dirty the protected authority"
    );
    assert!(
        shell_init.contains(
            "auto_workspace_topology_is_persistable(\n                        auto,\n                        this.applying_auto_topology,"
        )
            && shell_workspace.contains("auto && !applying_topology")
            && shell_workspace
                .matches("backend.reconcile_auto_dock_topology(")
                .count()
                == 2,
        "programmatic topology installs must stay on the recovery-aware reconcile path"
    );
}

/// Removing the shared Classic-only helper from Auto temporary-panel construction must fail: stale
/// detached News or Alerts state would recreate a second local identity inside Auto.
#[test]
fn live_classic_panel_names_outrank_stale_detached_records_in_auto() {
    let workspace = code_only(&read_shell_workspace());
    let names = braced_body(&workspace, "fn auto_only_detached_panel_names(");
    let apply = braced_body(&workspace, "pub(super) fn apply_workspace_mode(");

    assert!(
        names.contains("classic_panel_names.iter().cloned().collect::<HashSet<_>>()")
            && names.contains("spec.group == group")
            && names.contains("!auto_classic_only_panel_names().contains(&spec.panel.as_str())")
            && names.contains("accounted.insert(spec.panel.clone())"),
        "temporary Auto panels must exclude both shared Classic-only names and live dock names"
    );
    assert!(
        apply.contains("let classic_panel_names = classic.panel_names();")
            && apply.contains("auto_only_detached_panel_names("),
        "Auto entry must derive temporary panels from the live captured layout, not persisted Rc state"
    );
}

/// Removing the FireTest guard would let a diagnostic run create and prune durable settings or
/// strategy backups even though its other persistence paths are gated.
///
/// The two halves live in different files since the login window split startup: configuration is
/// loaded in `unlock` (which passes the schema-migration backup permission) and the daily scheduler
/// starts in `boot`. Both are checked, because either one alone lets a diagnostic run write.
#[test]
fn firetest_does_not_start_the_daily_backup_scheduler() {
    let unlock = code_only(&read_src("startup/unlock.rs"));
    assert!(
        unlock.contains("let backups_allowed = input.firetest.is_none();"),
        "the schema-migration backup permission must be derived from the FireTest flag"
    );
    assert_eq!(
        unlock
            .matches("AppConfig::load(uid_floor, backups_allowed)")
            .count(),
        unlock.matches("AppConfig::load(").count(),
        "every configuration load must pass the FireTest-derived backup permission"
    );

    let boot = code_only(&read_src("startup/boot.rs"));
    let gate = boot
        .split_once("if firetest_config.is_none() {")
        .expect("normal startup must explicitly exclude FireTest from persistent backup work")
        .1
        .split_once('}')
        .map(|(body, _)| body)
        .expect("the FireTest exclusion must have a bounded body");

    assert!(
        gate.contains("moon_core::backups::start_daily();"),
        "the daily backup scheduler must start only inside the FireTest exclusion"
    );
    assert_eq!(
        boot.matches("moon_core::backups::start_daily();").count(),
        1,
        "an unguarded second scheduler start would let FireTest create backups"
    );
}

/// The launch password must never stop a FireTest run at a prompt nothing can answer, and the
/// skip must be visible in the log rather than silent — it is a latch over a screen, not over the
/// data, so skipping it changes no persistence behaviour but must still be auditable.
#[test]
fn firetest_skips_the_launch_password_gate_out_loud() {
    let unlock = code_only(&read_src("startup/unlock.rs"));
    let gate = braced_body(&unlock, "fn launch_gate(");
    let firetest_branch = gate
        .split_once("if input.firetest.is_some() {")
        .expect("the launch gate must special-case a diagnostic run")
        .1;
    assert!(
        firetest_branch.contains("log::warn!")
            && firetest_branch.contains("boot::boot(cfg, input, cx);"),
        "a diagnostic run must log the skipped launch password and boot anyway"
    );
}

/// Each way of failing to open `servers.enc` must reach its own prompt, and a file that failed to
/// open must never reach `boot`.
///
/// The two failures look alike in a `match` and mean opposite things: `NeedsPassword` is
/// recoverable by typing, `NoKey` is not, and the window offers to set the file aside for exactly
/// one of them. Collapsing them into a single arm — the natural "simplification" — either asks for
/// a password nothing can accept or offers to discard a file the user could still have opened.
#[test]
fn every_unlock_failure_reaches_its_own_prompt() {
    let unlock = code_only(&read_src("startup/unlock.rs"));

    assert!(
        unlock.contains("Some(AccessError::NeedsPassword) => ask_for_file_password(")
            && unlock.contains("Some(AccessError::NoKey | AccessError::Damaged(_)) =>")
            && unlock.contains("login::open(LoginStep::Locked,"),
        "a recoverable file must prompt for its password and an unopenable one must say so"
    );
    assert!(
        unlock.contains("moon_core::config::crypto::forget_sealed_file();"),
        "starting over must clear the seal, or the empty config it starts from cannot be written"
    );
    assert!(
        unlock.contains("_ => fail_to_start(error, cx),"),
        "any other load failure must stop startup rather than fall through to a prompt"
    );

    // `boot` is reachable only from an opened configuration: once behind the launch gate, and once
    // from the file-password callback after a successful reload. Any third call site would be a
    // path that boots without one of the two gates.
    assert_eq!(
        unlock.matches("boot::boot(cfg, input, cx)").count(),
        3,
        "booting must stay confined to the gated paths in `launch_gate` and the unlock callback"
    );
}

/// Reintroducing any backup call in the Settings Save handler would violate daily-only settings
/// retention and recreate snapshots on every click.
#[test]
fn settings_save_does_not_create_a_backup() {
    let source = read_src("settings/apply.rs");
    let save = code_only(braced_body(&source, "pub(super) fn save("));
    for forbidden in ["backup_due", "backup_now", "snapshot", "save_with_snapshot"] {
        assert!(
            !save.contains(forbidden),
            "Settings Save must not call backup creation path {forbidden}"
        );
    }
    assert!(save.contains("candidate.save();"));
}

/// Calling the station prefetch from a render, a tick or a page brings back per-frame station
/// polling; the startup read belongs to boot, right after ownership recovery, and nowhere else.
#[test]
fn station_prefetch_runs_once_from_boot_only() {
    let boot = code_only(&read_src("startup/boot.rs"));
    let recover = boot.find("b.station_recover(cx)").unwrap();
    let prefetch = boot.find("b.station_prefetch(cx)").unwrap();
    assert!(recover < prefetch);
    let mut files = Vec::new();
    rust_sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    let callers: Vec<_> = files
        .iter()
        .filter(|f| {
            fs::read_to_string(f)
                .unwrap()
                .contains(".station_prefetch(")
        })
        .collect();
    assert_eq!(callers.len(), 1, "station_prefetch callers: {callers:?}");
}

/// An AI client starts this executable as its MCP server beside a running terminal. Anything before
/// that answer runs in every such process: the updater, the instance lock, a window.
#[test]
fn ai_client_modes_are_answered_before_anything_else_in_main() {
    let main = code_only(&read_src("main.rs"));
    let body = braced_body(&main, "fn main() -> anyhow::Result<()>");
    let first = body.split_once('{').unwrap().1.trim_start();
    assert!(
        first.starts_with("if let Some(code) = startup::ai_client::run_if_asked()"),
        "{first:.120}"
    );
}

/// A core on this computer is a service that lives on without the terminal: no way out of the
/// terminal stops it — the user's close, the tray's quit, an update's restart, the end of the
/// session. A bench and a scripted run have no such cores. Mutation: stop the cores from the quit
/// question or from `on_app_quit`.
#[test]
fn no_way_out_of_the_terminal_stops_a_core_of_this_computer() {
    let update = code_only(&read_src("update.rs"));
    assert!(update.contains("cx.quit()") && !update.contains("quit_confirm"));
    let quit = code_only(&read_src("window/quit_confirm.rs"));
    assert!(!quit.contains("local_core"), "{quit}");
    let boot = code_only(&read_src("startup/boot.rs"));
    let on_quit = boot.split_once("cx.on_app_quit(").unwrap().1;
    let on_quit = on_quit.split_once(".detach()").unwrap().0;
    assert!(!on_quit.contains("local_core"), "{on_quit}");
    let gate = boot.split_once(".local_cores_open(").unwrap().0;
    let gate = gate.rsplit_once("if ").unwrap().1;
    for mode in ["fixture::active()", "firetest::scripted()", "cfg!(uidoc)"] {
        assert!(
            gate.contains(mode),
            "{mode} is not kept away from local cores: {gate}"
        );
    }
}

/// A GPUI context in the AI host is the way an AI call comes to repaint the window.
#[test]
fn ai_calls_have_no_way_to_notify_the_window() {
    let host = code_only(&read_src("backend/ai_access.rs"));
    assert!(!host.contains("gpui") && !host.contains("Context<"));
}

/// Every change of the rows goes through one place before the sessions follow it, the one that
/// tells the tray which rows lead to which core on this computer; the change of a key alone dials
/// anew and leaves the rows as they are.
#[test]
fn sessions_follow_the_settings_through_one_door() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    rust_sources(&root, &mut sources);
    let mut direct: Vec<_> = sources
        .into_iter()
        // A test drives its own sessions, which are nobody's rows.
        .filter(|path| !path.ends_with("tests.rs"))
        .filter(|path| {
            let text = fs::read_to_string(path).unwrap();
            let code: String = code_only(&text).split_whitespace().collect();
            code.contains("session.reconcile(")
        })
        .collect();
    direct.sort();
    let backend = root.join("backend");
    assert_eq!(
        direct,
        ["key_change.rs", "local_core.rs"].map(|file| backend.join(file))
    );
}

/// The newcomer tour starts after the wizard that opened BY ITSELF at startup and never after one
/// an established trader opens from Settings, a move or a login. The decision is a pure predicate
/// (`tour::starts_after_wizard`, unit-tested); what no unit test reaches is the wiring around it.
///
/// Mutation: boot opening the wizard through the plain `connect_wizard::open` (the origin is lost
/// and the newcomer never sees the tour), or the close passing a fixed origin instead of the one
/// the window opened with.
#[test]
fn startup_wizard_carries_its_origin_to_the_tour() {
    let boot = code_only(&read_src("startup/boot.rs"));
    assert!(boot.contains("crate::connect_wizard::open_at_startup(backend, owner, cx)"));
    assert!(!boot.contains("crate::connect_wizard::open("));
    let wizard = code_only(&read_src("connect_wizard/mod.rs"));
    let open = braced_body(&wizard, "pub(crate) fn open(");
    assert!(open.contains("WizardOrigin::User"));
    // The startup opening is a newcomer's only while the profile never had a core, read at open.
    let at_startup = braced_body(&wizard, "pub(crate) fn open_at_startup(");
    assert!(
        at_startup
            .contains("WizardOrigin::at_startup(backend.read(cx).config.newcomer_exit_pending)")
    );
    let open_from = braced_body(&wizard, "fn open_from(");
    assert!(open_from.contains("view.origin = origin;"));
    assert!(open_from.contains("let origin = view.origin;"));
    assert!(open_from.contains("crate::tour::auto_start(release, owner, origin, cx)"));
}
