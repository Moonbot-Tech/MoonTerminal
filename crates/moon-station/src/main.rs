//! moon-station: the terminal's server-side half, headless.
//!
//! A PROBE first (`docs-internal/STATION.md`, phases 1–6): it runs the terminal's own `moon-core`
//! as it is, without moving a line, so what a server build actually needs — and what stands in
//! its way — is learned from a running binary rather than guessed. What it does:
//!
//! - replicates every core's reports into `reports.sqlite` — the same writer, the same checkpoints;
//! - backfills and keeps each closed trade's order traces (`order_traces.sqlite`);
//! - records the tape around every trade (`market::tape_recorder`, always on here) into
//!   `tape_recorder.sqlite`: the pair subscribed for the trade's lifetime, seeded once with the
//!   core's chart archive; a trade open across a restart is taken up again, what the file holds
//!   of it not recorded twice. The file keeps everything while the disk has room; short of the
//!   reserve, the oldest tape goes — and only the tape (`storage.rs`);
//! - with the `Account` profile, whose clients receive the market list, files bid, ask, mark and
//!   funding around every trade into `market_prices.sqlite` (`market::price_recorder`, the
//!   terminal's own mechanism), capped at its own ceiling and the tape's age limit.
//!
//! Public archive day files used for tape catch-up are transient, deleted after extraction,
//! and share the tape's disk reserve.
//!
//! It values every report in USDT (`db::valuation`), whatever its profile. With `[telegram]` in
//! `station.toml` it also runs the bot (`tg.rs`, over `moon-tg`), and with the Mini App on, the
//! account the Mini App shows: orders, balances, strategies and the cores' health
//! (`feed::station::Profile::Account`), and the cores' detects for its Detects feed.
//! The independent `[mcp]` service also selects Account and exposes scoped AI tools through
//! loopback HTTP behind HTTPS; its owner consent stays on the private control API.
//!
//! It never elects a market provider — the terminal does that from its open charts — so no core
//! is asked to keep every market's trades; only the pairs of trades in progress are selected.
//!
//! Usage: `moon-station --data <dir> [--config <station.toml>]`. The directory is the station's
//! whole state: the databases under `data/`, the logs under `logs/`, `cfg/diagnostics.toml`, and
//! `station.toml` (the cores) unless `--config` names it elsewhere — the service keeps it in
//! `/etc/moon-station`, read-only to the station. Core keys come as systemd credentials
//! (`cores.rs`).
//!
//! The control API (`api.rs`, STATION.md §4.5) listens on `api.sock` in the runtime directory
//! systemd gives the service (the data root outside systemd); `moon-station ctl` is its client:
//! one request from stdin, the reply on stdout — what the helper runs for the terminal.
//!
//! `moon-station release-fetch --out <path>` is what the root updater runs: the latest release's
//! station binary, found and checked against its immutable digest (`release.rs`, §4.6).
//! `moon-station capabilities` prints supported config fields without opening files or feeds,
//! so the helper can negotiate a first push even before the station has started.
//!
//! `moon-station agent` and `moon-station mcp-stdio` are the local channel's clients
//! (`moon_ai::mcp::local`): one JSON command per run, and the MCP server an AI client starts as a
//! program. The station opens the channel for the one Unix user `[local_agent]` names
//! (`local_agent.rs`).
//!
//! Signals: SIGTERM (and SIGINT) stop it cleanly — the tape recorder files what it drained before
//! the process exits; the report replica and the order traces need no such step, the replica
//! resuming from its last committed checkpoint and the traces backfilled at the next start.
//! SIGHUP re-reads `station.toml`: cores removed or switched off disconnect, the tape window moves,
//! the `[update] auto` switch follows (`auto_update.rs`).
//! A core ADDED needs its credential, which systemd hands over only at a start, so that one takes
//! a restart.
//!
//! The allocator is musl's own. `mimalloc` was measured in its place (2026-09-28): the same CPU at
//! idle, and resident memory at twice the size and growing — not worth it on a 1 GB server. It is
//! wrapped (`heap.rs`) only to say, on every resource line, which threads hold the live heap.

mod api;
mod auto_update;
#[cfg(windows)]
mod classic;
mod cores;
mod heap;
mod host;
mod linux;
#[cfg(any(target_os = "linux", windows))]
mod local_agent;
mod pull;
mod release;
mod signals;
mod storage;
mod tg;
mod uid_history;
mod wake;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use moon_ai::mcp;
use moon_core::session::SessionManager;
use moon_core::station_api::{Answer, BotStatus, ListedCore, Reply, Request, Status};

/// Telegram maintenance cadence; feed messages wake the owner independently.
const BOT_TICK_EVERY: Duration = Duration::from_millis(100);
/// How often the diagnostics file is re-read.
const DIAG_POLL_EVERY: Duration = Duration::from_secs(1);
/// How often the connection summary is checked; it is logged only when it changed.
const STATUS_EVERY: Duration = Duration::from_secs(60);
/// An unchanged connection summary is still logged this often, as a sign of life.
const STATUS_HEARTBEAT: Duration = Duration::from_secs(3600);
/// How long a stopping station waits for the tape recorder's last writes. systemd waits 90 s
/// before it kills.
const STOP_WAIT: Duration = Duration::from_secs(15);
/// A pass of the main loop longer than this is logged with where it went: the feeds' channels
/// are unbounded, and every second the loop is away they fill (#1081).
const SLOW_PASS: Duration = Duration::from_secs(2);

#[global_allocator]
static HEAP: heap::Tracking = heap::Tracking;

fn log_filter(cfg: &moon_core::diagnostics::DiagCfg) -> String {
    format!(
        "{},moon_station=info,moon_ai=info",
        moon_core::diagnostics::filter_string(cfg)
    )
}

/// Answer stateless helper queries first, then run the station with unavailable credentials visible.
fn main() -> anyhow::Result<()> {
    #[cfg(windows)]
    if let Some(command) = std::env::args().nth(1) {
        if command.starts_with("classic") {
            return classic::run(&command);
        }
    }
    if std::env::args().nth(1).as_deref() == Some("capabilities") {
        println!("core_endpoint_override=yes");
        println!("mcp_https=yes");
        // `[mcp] tunnel_id` and an `[mcp]` without `public_url`: an older binary refuses both
        // (`deny_unknown_fields`, a required `public_url`) and would not start at all.
        println!("mcp_tunnel=yes");
        // `moon-station mcp-stdio`, the server an AI client on this machine starts as a program.
        println!("mcp_stdio=yes");
        // The bot languages this binary parses. A terminal writes `[telegram] language` only
        // from this list: a code this binary does not know fails the whole config
        // (`cores::telegram`), so a newer terminal's language must not reach an older station.
        let languages = moon_core::config::Language::ALL.map(moon_core::config::Language::code);
        println!("languages={}", languages.join(","));
        return Ok(());
    }
    // The API's client: no log, no data root — one exchange with the running station.
    if std::env::args().nth(1).as_deref() == Some("ctl") {
        return api::ctl(std::env::args().skip(2));
    }
    // The local channel's clients: no log, no data root, no credentials. They are built on every
    // system; the station itself opens the channel on Linux alone, so elsewhere they need --socket.
    if std::env::args().nth(1).as_deref() == Some("agent") {
        std::process::exit(mcp::local::agent(
            &local_program(),
            std::env::args().skip(2),
        )?);
    }
    if std::env::args().nth(1).as_deref() == Some("mcp-stdio") {
        std::process::exit(mcp::local::mcp_stdio(
            &local_program(),
            std::env::args().skip(2),
        )?);
    }
    // The root updater's download: no log, no data root — one release found, fetched, checked.
    if std::env::args().nth(1).as_deref() == Some("release-fetch") {
        return release::fetch(std::env::args().skip(2));
    }
    // The station's uptime counts from here.
    let process_started = Instant::now();
    // First of all: until the handlers are in, a SIGHUP (`systemctl reload` right after a start)
    // would kill the process.
    let signals = signals::Signals::install()?;
    // The bot's dictionary, built at the base of the stack before anything can reach a `t!`.
    moon_tg::warm_locales();
    let (data_root, config) = args()?;
    anyhow::ensure!(
        moon_core::config::paths::set_data_dir_override(data_root.clone()),
        "data root already set"
    );
    let (diag_cfg, diag_err) = moon_core::diagnostics::init();
    let filter = log_filter(&diag_cfg);
    if let Err(e) = moon_core::applog::install(&filter) {
        eprintln!("logger not installed: {e}");
    }
    moon_core::applog::set_file_logging(true, 14);
    moon_core::metrics::set_heap_report(heap::report);
    if let Some(e) = diag_err {
        log::warn!("{e}");
    }
    moon_core::diagnostics::ensure_file();
    log::info!(
        "moon-station {} starting, data root {}",
        release::version(),
        data_root.display()
    );

    let config_path = config.unwrap_or_else(|| data_root.join("station.toml"));
    let station = cores::load(&config_path)?;
    // The station's window around a trade (`[tape]`), before the recorder builds its first one.
    apply_tape(&station.tape);
    // The bot's menu, as the terminal last delivered it, says whether Control is shown: that
    // needs the account's orders, strategies and run state, as the Mini App does.
    let profile = station.profile(tg::control_shown(&data_root));
    // Like the profile, chosen once: a changed `[telegram]` takes effect on the next start.
    let detects = station.reads_detects();
    let mcp_config = station.mcp.clone();
    #[cfg(target_os = "linux")]
    let local_agent_config = station.local_agent;
    let telegram = station.telegram;
    let auto_update = auto_update::AutoUpdate::start(
        station.auto_update,
        station.terminal_version,
        data_root.clone(),
    );
    let mut skipped_cores = station.skipped_cores;
    let mut listed = station.listed;
    let mut uid_floor = station.core_uid_high_water;
    let mut cfg = station.config;
    // `load` gave the cores the feed of `station.toml` alone; the menu may ask for more.
    cores::set_feed(&mut cfg, profile, detects);
    log_cores(&cfg);
    log::info!("profile: {profile:?} detects: {detects}");

    // Before any core is spawned: every feed reads it when its client is built.
    moon_core::feed::station::enable(profile);
    moon_core::market::tape_recorder::set_always_on();
    storage::init(data_root.clone());
    moon_core::market::trade_replay::archive::set_disk_guard(storage::archive_budget);
    moon_core::market::tape_recorder::catchup::enable();
    // The interprocess lease on the replica: a second station, or a terminal, on the same data
    // root is refused here rather than corrupting the file.
    let mut core_uid_high_water = u64::MAX;
    let Some(permit) = moon_core::db::report_recovery::prepare_with_lease(|| {
        core_uid_high_water = uid_history::raise(&mut uid_floor);
    }) else {
        anyhow::bail!("the report replica is held by another process on this data root");
    };
    let mut retry_history = core_uid_high_water == u64::MAX;
    let reports = moon_core::db::spawn_writer(permit)
        .ok_or_else(|| anyhow::anyhow!("report writer did not start"))?;
    // The USDT valuation of reports whose quote is not USDT, on either profile: the bot's trade
    // cards and reports read it as much as the Mini App does.
    let valuation = moon_core::db::valuation::spawn_worker(reports.tx.clone());
    let epoch = moon_core::util::now_unix_ms_i64() as f64;
    let (feed_wake, feed_wakes) = wake::feeds();
    let mut session =
        moon_core::session::SessionManager::start(&cfg, epoch, Some(&reports.tx), Some(feed_wake));
    // What the terminal gets from electing providers for its open charts — a catalog to resolve
    // a trade's market in and the core's exchange to address it by — the station gets without
    // the election, and so without any core's exchange-wide trade stream. Once now, before the
    // feeds deliver anything, and again whenever a core names its exchange.
    session.map_cores_to_themselves();
    // A saved pairing that cannot be read keeps the bot off, not the station.
    let mut bot = telegram.as_ref().and_then(|telegram| {
        let generations = (
            reports.generation.clone(),
            valuation
                .as_ref()
                .map(|valuation| valuation.generation.clone()),
        );
        match tg::StationTg::start(&mut cfg, telegram, &data_root, generations) {
            Ok(bot) => Some(bot),
            Err(e) => {
                log::error!("telegram: bot not started: {e:#}");
                None
            }
        }
    });

    // Without its API the station still runs; only the terminal's Settings cannot reach it.
    let api = match api::Api::start(api_socket(&data_root), pull::answer_directly) {
        Ok(api) => Some(api),
        Err(e) => {
            log::warn!("control API not started: {e:#}");
            None
        }
    };

    let mut groups = groups_of(&cfg);
    let mut agent_owner = mcp::Owner::default();
    let mut mcp =
        mcp_config
            .as_ref()
            .and_then(|config| match mcp::Mcp::start(config, cores::tunnel_key) {
                Ok(service) => Some(service),
                Err(e) => {
                    log::error!("MCP not started: {e:#}");
                    None
                }
            });
    #[cfg(target_os = "linux")]
    let local_agent = local_agent_config.clone().and_then(|config| {
        let runtime_socket = api_socket(&data_root);
        let runtime = runtime_socket.parent().unwrap_or(&data_root);
        let tools = mcp::LocalTools::new(mcp.as_ref());
        match local_agent::LocalAgent::start(config, runtime, tools.client()) {
            Ok(agent) => Some((agent, tools)),
            Err(e) => {
                log::error!("local agent not started: {e:#}");
                None
            }
        }
    });
    // The load `status` reports is kept from the start, whether or not anyone asks.
    let mut host = host::HostWatch::start(process_started, data_root.clone());
    let mut last_diag = Instant::now();
    let mut last_status = Instant::now();
    let mut logged_status: Option<((usize, usize, Vec<String>), Instant)> = None;
    loop {
        if signals.stop_requested() {
            log::info!("stopping");
            #[cfg(target_os = "linux")]
            drop(local_agent);
            drop(mcp.take());
            // The bot's long poll winds down while the tape recorder files its last writes; the
            // join comes after, so neither waits on the other.
            if let Some(bot) = bot.as_mut() {
                bot.request_stop();
            }
            if !moon_core::market::tape_recorder::shutdown(STOP_WAIT) {
                log::warn!("the tape recorder could not confirm its last writes");
            }
            if let Err(error) = moon_core::market::price_recorder::shutdown(STOP_WAIT) {
                log::warn!("price recorder shutdown failed: {error}");
            }
            if let Some(bot) = bot.as_mut() {
                bot.stop();
            }
            log::info!("stopped");
            return Ok(());
        }
        if signals.take_reload() {
            match reload(&config_path) {
                Ok(reloaded) => {
                    uid_floor = uid_floor.max(reloaded.core_uid_high_water);
                    core_uid_high_water = u64::MAX;
                    retry_history = true;
                    skipped_cores = reloaded.skipped_cores;
                    listed = reloaded.listed;
                    auto_update.set(reloaded.auto_update);
                    auto_update.set_terminal(reloaded.terminal_version);
                    #[cfg(target_os = "linux")]
                    if reloaded.local_agent != local_agent_config {
                        if let Some((agent, _)) = &local_agent {
                            agent.check_reload(reloaded.local_agent.as_ref());
                        }
                        log::warn!(
                            "[local_agent] changed: restart the station to apply the new binding"
                        );
                    }
                    if reloaded.mcp != mcp_config {
                        log::warn!(
                            "[mcp] changed: restart the station to apply its listener, OpenAI tunnel and feed profile"
                        );
                    }
                    if !same_bot(reloaded.telegram.as_ref(), telegram.as_ref()) {
                        log::warn!(
                            "[telegram] changed: it takes effect on the next start, not a reload"
                        );
                    }
                    let mut reloaded = reloaded.config;
                    // The process runs the profile it started with; the bot keeps its pairing
                    // and the terminal's core groups.
                    cores::set_feed(&mut reloaded, profile, detects);
                    tg::keep_across_reload(&cfg, &mut reloaded);
                    session.reconcile(&reloaded, Some(&reports.tx));
                    session.map_cores_to_themselves();
                    groups = groups_of(&reloaded);
                    // Kept for the identity respawns below, which rebuild a core from it.
                    cfg = reloaded;
                }
                // The running set stays as it was: a half-written file must not drop every core.
                Err(e) => log::error!("reload of {} failed: {e:#}", config_path.display()),
            }
        }
        let pass_started = Instant::now();
        wake::before_drain(&feed_wakes);
        if session.drain().identity {
            session.map_cores_to_themselves();
        }
        let drained = pass_started.elapsed();
        // A core whose exchange identity went stale (restart or hot exchange switch) is rebuilt on
        // a fresh client, debounced per core by the session; its new venue then re-maps above.
        for id in session.take_identity_respawn_requests(Instant::now()) {
            session.reconnect(id, &cfg, Some(&reports.tx));
        }
        let bot_started = Instant::now();
        if let Some(bot) = bot.as_mut() {
            // The Mini App's Reconnect: the same rebuild on a fresh client.
            for id in bot.tick(&mut cfg, &mut session) {
                session.reconnect(id, &cfg, Some(&reports.tx));
            }
        }
        let bot_took = bot_started.elapsed();
        if let Some(mcp) = &mut mcp {
            mcp.tick(&session, &cfg, &mut agent_owner);
        }
        #[cfg(target_os = "linux")]
        if let Some((_, tools)) = &local_agent {
            tools.tick(&session, &cfg, &mut agent_owner);
        }
        if retry_history && !moon_core::db::report_recovery::write_access_pending() {
            retry_history = false;
            core_uid_high_water = uid_history::raise(&mut uid_floor);
        }
        let station = StationNow {
            session: &session,
            groups: &groups,
            host: &host,
            data_root: &data_root,
            skipped_cores: &skipped_cores,
            listed: &listed,
            core_uid_high_water,
            auto_update: &auto_update,
        };
        if let Some(bot) = bot.as_mut() {
            // The chats' "Status" asked during the tick above.
            bot.answer_status(&cfg, |bot| station.status(Some(bot)));
        }
        if let Some(api) = &api {
            api.drain(|request| {
                if let Request::Mcp(request) = request {
                    let cores = listed
                        .iter()
                        .map(|core| moon_core::station_api::mcp::CoreInfo {
                            uid: core.uid,
                            name: core.name.clone(),
                        })
                        .collect();
                    return match &mcp {
                        Some(mcp) => mcp
                            .admin(request, cores)
                            .map(Answer::Mcp)
                            .map_err(|e| e.to_string())
                            .into(),
                        None if matches!(
                            request,
                            moon_core::station_api::mcp::AdminRequest::Status
                        ) =>
                        {
                            Reply::Ok(Answer::Mcp(Default::default()))
                        }
                        None => Reply::Err("MCP is not configured or failed to start".into()),
                    };
                }
                answer(request, bot.as_mut(), &mut cfg, &station)
            });
        }
        // A committed report page wakes the valuation, as the terminal's coordination tick does.
        let committed = reports.immediate_commit_dirty.swap(false, Ordering::AcqRel)
            | reports
                .background_commit_dirty
                .swap(false, Ordering::AcqRel);
        if committed {
            if let Some(valuation) = &valuation {
                valuation.wake();
            }
        }
        let now = Instant::now();
        host.tick(now);
        if now.duration_since(last_diag) >= DIAG_POLL_EVERY {
            last_diag = now;
            if let Some(changed) = moon_core::diagnostics::poll_with_filter(log_filter) {
                moon_core::diagnostics::announce(&changed);
            }
        }
        if now.duration_since(last_status) >= STATUS_EVERY {
            last_status = now;
            retry_history |= core_uid_high_water == u64::MAX;
            let summary = cores_summary(&session, &groups, &skipped_cores);
            let quiet = logged_status.as_ref().is_some_and(|(last, at)| {
                *last == summary && now.duration_since(*at) < STATUS_HEARTBEAT
            });
            if !quiet {
                logged_status = Some((summary.clone(), now));
                log_status(summary);
            }
        }
        let pass = pass_started.elapsed();
        if pass >= SLOW_PASS {
            log::warn!(
                "main loop pass took {:.1} s (feed drain {:.1} s, bot {:.1} s), feed queue {}",
                pass.as_secs_f64(),
                drained.as_secs_f64(),
                bot_took.as_secs_f64(),
                moon_core::feed::queued_messages()
            );
        }
        // Without a bot only diagnostics, host sampling and committed-report flags need polling.
        // Keep the bot's maintenance cadence; its work and completed reads also wake the owner.
        let cadence = if bot.is_some() {
            BOT_TICK_EVERY
        } else {
            DIAG_POLL_EVERY
        };
        // A blocking operation can consume a park permit; a retained feed token still vetoes
        // sleeping. Messages queued between this check and park retain their new park permit.
        if feed_wakes.try_recv().is_err() {
            std::thread::park_timeout(cadence);
        }
    }
}

/// How the local clients name this program and reach the running service.
fn local_program() -> mcp::local::Program {
    mcp::local::Program {
        name: "moon-station",
        endpoint: Path::new(moon_core::station_api::SERVICE_SOCKET)
            .with_file_name(moon_core::config::paths::STATION_LOCAL_AGENT_SOCKET_FILE),
        absent: "MoonStation does not answer: it is not running, or its configuration has no [local_agent] section.",
        outdated: "The running MoonStation is older than mcp-stdio: update the station and restart it.",
        about: mcp::Words::STATION.about,
    }
}

/// One connection-summary line: ready over total, and which cores are not ready and why.
fn log_status((ready, total, down): (usize, usize, Vec<String>)) {
    match down.is_empty() {
        true => log::info!("status: {ready}/{total} cores ready"),
        false => log::info!(
            "status: {ready}/{total} cores ready; not ready: {}",
            down.join("; ")
        ),
    }
}

/// How many cores are ready of how many, including cores skipped at load, and why others are not.
fn cores_summary(
    session: &SessionManager,
    groups: &[String],
    skipped_cores: &[String],
) -> (usize, usize, Vec<String>) {
    let (mut ready, mut total, mut down) = (0, skipped_cores.len(), skipped_cores.to_vec());
    for summary in groups.iter().map(|g| session.conn_summary_group(g)) {
        ready += summary.ready;
        total += summary.total;
        down.extend(summary.down.into_iter().map(|d| {
            let label = moon_core::feed::core_snapshot_label(d.id, &d.name);
            match d.fault {
                Some(fault) => format!("{label} {:?} ({fault:?})", d.status),
                None => format!("{label} {:?}", d.status),
            }
        }));
    }
    (ready, total, down)
}

/// The control API's socket: in the runtime directory systemd made for the service, or in the
/// data root when run by hand.
fn api_socket(data_root: &Path) -> PathBuf {
    std::env::var_os("RUNTIME_DIRECTORY")
        .map(PathBuf::from)
        .unwrap_or_else(|| data_root.to_path_buf())
        .join(moon_core::station_api::SOCKET_FILE)
}

/// What `status` reads besides the bot, including skipped cores, borrowed from the main loop.
struct StationNow<'a> {
    session: &'a SessionManager,
    groups: &'a [String],
    host: &'a host::HostWatch,
    data_root: &'a Path,
    /// Load failures remain in the total even though they have no connection session.
    skipped_cores: &'a [String],
    listed: &'a [ListedCore],
    /// Retirement floor never decreases during a running station's reloads.
    core_uid_high_water: u64,
    auto_update: &'a auto_update::AutoUpdate,
}

impl StationNow<'_> {
    /// The station now, with `bot` — what the API's `status` and the chat's "Status" answer.
    fn status(&self, bot: Option<BotStatus>) -> Status {
        let (cores_ready, cores_total, _) =
            cores_summary(self.session, self.groups, self.skipped_cores);
        Status {
            station_version: release::version(),
            cores_ready,
            cores_total,
            bot,
            tape: Some(moon_core::station_api::TapeWindow {
                margin_s: (moon_core::market::trade_replay::margin_ms() / 1_000) as u32,
                long_position_min: (moon_core::market::trade_replay::long_position_ms() / 60_000)
                    as u32,
            }),
            tape_catchup: Some(Box::new(moon_core::market::tape_recorder::catchup::status())),
            host: Some(Box::new(self.host.host())),
            last_update: release::last_update(self.data_root),
            auto_update: Some(self.auto_update.on()),
            terminal: Some(Box::new(moon_core::station_api::TerminalHold {
                version: self.auto_update.terminal_version().map(|v| v.to_string()),
                waits_for: self.auto_update.waits_for().map(|v| v.to_string()),
            })),
            cores: Some(self.listed.to_vec()),
            core_uid_high_water: Some(self.core_uid_high_water),
            prices_pull: true,
            strategies_sync: moon_core::feed::station::profile()
                .is_some_and(moon_core::feed::station::Profile::runs_account),
            linux: linux::state(self.data_root).map(Box::new),
        }
    }
}

/// One control API request, answered on the main loop's thread.
fn answer(
    request: Request,
    bot: Option<&mut tg::StationTg>,
    cfg: &mut moon_core::config::AppConfig,
    station: &StationNow<'_>,
) -> Reply {
    const NO_BOT: &str = "the station runs no bot";
    let answer = match request {
        Request::Mcp(_) => Err("MCP administration is answered by its independent service".into()),
        Request::Status => Ok(Answer::Status(Box::new(
            station.status(bot.map(|bot| bot.status(cfg))),
        ))),
        Request::PairIssue => match bot {
            None => Err(NO_BOT.to_owned()),
            Some(bot) => bot
                .issue_pairing()
                .map(Answer::Pairing)
                .ok_or_else(|| "the bot is not up yet: try again in a moment".to_owned()),
        },
        Request::AccessGet => match bot {
            None => Err(NO_BOT.to_owned()),
            Some(bot) => Ok(Answer::Access(bot.access(cfg))),
        },
        Request::AccessSet { base, access } => match bot {
            None => Err(NO_BOT.to_owned()),
            Some(bot) => bot.set_access(cfg, &base, *access).map(Answer::Access),
        },
        // Answered on the API's thread (`pull::answer_directly`); never sent here.
        Request::TapeFetch { .. }
        | Request::TracesFetch { .. }
        | Request::PricesIndex { .. }
        | Request::PricesFetch { .. }
        | Request::StrategiesIndex { .. }
        | Request::StrategiesFetch { .. }
        | Request::StrategiesPut { .. } => Err("the pull is answered off the main loop".to_owned()),
    };
    Reply::from(answer)
}

/// Re-read the configured cores. The main loop refreshes uid history before answering status.
fn reload(path: &Path) -> anyhow::Result<cores::Station> {
    let station = cores::load(path)?;
    log::info!("reloaded {}", path.display());
    apply_tape(&station.tape);
    log_cores(&station.config);
    Ok(station)
}

/// Whether two `[telegram]` sections run the same bot the same way.
fn same_bot(a: Option<&cores::Telegram>, b: Option<&cores::Telegram>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.same_as(b),
        _ => false,
    }
}

/// Apply the tape window, recovery switches and retention defaults on startup or reload.
fn apply_tape(tape: &cores::Tape) {
    moon_core::market::tape_recorder::catchup::set_switches(
        tape.auto_catchup.unwrap_or(true),
        tape.archive_catchup.unwrap_or(true),
    );
    moon_core::market::tape_recorder::catchup::set_keep(
        tape.max_age_days
            .unwrap_or(moon_core::station_api::DEFAULT_MAX_AGE_DAYS),
        tape.record_emulator.unwrap_or(true),
    );
    moon_core::market::tape_recorder::catchup::set_tuner_only(tape.tuner_only.unwrap_or(false));
    moon_core::market::trade_replay::set_min_tail_s(
        tape.min_tail_s
            .unwrap_or(moon_core::db::tuner::ticks::tail::DEFAULT_MIN_TAIL_S),
    );
    if let Some(margin_s) = tape.margin_s {
        moon_core::market::trade_replay::set_margin_s(margin_s);
    }
    if let Some(long_position_min) = tape.long_position_min {
        moon_core::market::trade_replay::set_long_position_min(long_position_min);
    }
    log::info!(
        "tape window: margin {} s, long position from {} min, max age {} days, record emulator {}, tuner-usable trades only {}, minimum tail {} s",
        moon_core::market::trade_replay::margin_ms() / 1_000,
        moon_core::market::trade_replay::long_position_ms() / 60_000,
        moon_core::market::tape_recorder::catchup::max_age_days(),
        moon_core::market::tape_recorder::catchup::record_emulator(),
        moon_core::market::tape_recorder::catchup::tuner_only(),
        moon_core::market::trade_replay::min_tail_s()
    );
}

fn log_cores(cfg: &moon_core::config::AppConfig) {
    log::info!(
        "cores: {} configured, {} active",
        cfg.servers.len(),
        cfg.servers.iter().filter(|s| s.active).count()
    );
}

/// The core groups the status line sums over.
fn groups_of(cfg: &moon_core::config::AppConfig) -> Vec<String> {
    let mut groups: Vec<String> = cfg.servers.iter().map(|s| s.group.clone()).collect();
    groups.sort();
    groups.dedup();
    groups
}

/// `--data <dir>`, required: the station never guesses where its state lives. `--config <file>`,
/// optional: `station.toml` somewhere else.
fn args() -> anyhow::Result<(PathBuf, Option<PathBuf>)> {
    const USAGE: &str = "usage: moon-station --data <dir> [--config <station.toml>]";
    let (mut data, mut config) = (None, None);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let slot = match arg.as_str() {
            "--data" => &mut data,
            "--config" => &mut config,
            other => anyhow::bail!("unknown argument {other:?}; {USAGE}"),
        };
        let value = args
            .next()
            .ok_or_else(|| anyhow::anyhow!("{arg} needs a path; {USAGE}"))?;
        *slot = Some(PathBuf::from(value));
    }
    let data = data.ok_or_else(|| anyhow::anyhow!(USAGE))?;
    std::fs::create_dir_all(&data)?;
    Ok((data, config))
}
