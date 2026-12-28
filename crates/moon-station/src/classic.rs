//! One local Classic process owns the connection. Closing its private input pipe revokes access.
//! The AI client's separate stdio process never sees a MoonProto key.
use std::io::{self, BufRead, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use moon_ai::mcp::{
    self,
    local::{Peer, Program},
};
use moon_core::ai_clients::{self, AiApp, Next, ServerCommand};
use moon_core::config::{AppConfig, CoreHost, Secret, ServerConfig, paths, target_from_key};
use moon_core::feed::station::Profile;
use moon_core::session::SessionManager;
use moon_core::station_api::mcp::Scope;
use serde::Deserialize;
use zeroize::Zeroizing;

use crate::{cores, local_agent::LocalAgent, wake};

/// A single line from Classic. Neither the key nor a parse error containing it is logged.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Launch {
    key: String,
    scopes: Vec<Scope>,
    account: String,
    #[serde(default)]
    app: String,
}

/// Only a local endpoint and the current instance's account partition may be used.
fn settings(launch: &mut Launch) -> Result<AppConfig> {
    ensure!(
        launch.scopes.contains(&Scope::Read),
        "read access is required"
    );
    ensure!(
        launch.account.len() == 64 && launch.account.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid account partition"
    );
    let target = target_from_key(&launch.key, None).context("invalid Classic key")?;
    ensure!(
        !target.localhost_fallback && matches!(target.host, CoreHost::Ip(ip) if ip.is_loopback()),
        "Classic must be local"
    );
    let mut server: ServerConfig = moon_core::config::parse_toml("id = 0")?;
    server.uid = 1;
    server.name = "Moonbot Classic".into();
    server.key = Secret::new(std::mem::take(&mut launch.key));
    let mut cfg = AppConfig::headless(vec![server]);
    cores::set_feed(&mut cfg, Profile::Account, true);
    Ok(cfg)
}

/// The client and host derive the same endpoint from the installation, independent of the CWD.
fn program(peer: &Peer) -> Result<Program> {
    let Peer::Windows(sid) = peer else {
        bail!("expected a Windows user")
    };
    Ok(Program {
        name: "MoonBotAI",
        endpoint: paths::classic_ai_endpoint(sid),
        absent: "Open Moonbot Classic and enable AI access.",
        outdated: "Update MoonBotAI and restart Moonbot Classic.",
        about: "Moonbot Classic on this computer. Station refers to this bot. Only one core is attached. Check its state and granted permissions before acting.",
    })
}

/// The wizard consumes small status lines, never diagnostic text or credentials.
fn status(line: &str) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{line}")?;
    out.flush()?;
    Ok(())
}

/// Only the explicit setup action may change an AI client's registration.
fn connect(app: &str) -> Result<()> {
    let client = AiApp::ALL
        .into_iter()
        .find(|a| a.id() == app && *a != AiApp::Other)
        .and_then(AiApp::find)
        .context("client unavailable")?;
    let server = ServerCommand::classic(&std::env::current_exe()?)?;
    status(match client.connect(&server)? {
        Next::Confirm => "confirm",
        Next::Restart => "restart",
        Next::Nothing => "registered",
        Next::Paste => bail!("manual setup required"),
    })
}

/// Run only the local station paths. The regular service and its configuration are untouched.
pub(crate) fn run(command: &str) -> Result<()> {
    let root = paths::classic_ai_root().context("Windows user profile unavailable")?;
    match command {
        "classic-apps" => {
            for client in ai_clients::installed() {
                let app = client.app();
                if app != AiApp::Other {
                    status(&format!("{}={}", app.id(), app.name()))?;
                }
            }
            Ok(())
        }
        "classic-stdio" => {
            let program = program(&Peer::current()?)?;
            std::process::exit(mcp::local::mcp_stdio(&program, std::iter::empty())?);
        }
        "classic" => {
            let mut line = Zeroizing::new(String::new());
            io::stdin().lock().take(16384).read_line(&mut line)?;
            ensure!(line.ends_with('\n'), "expected Classic setup line");
            let mut launch: Launch = serde_json::from_str(&line)
                .map_err(|_| anyhow::anyhow!("invalid Classic setup"))?;
            drop(line);
            let cfg = settings(&mut launch)?;
            ensure!(
                paths::set_data_dir_override(root.join(&launch.account)),
                "data folder already selected"
            );
            serve(cfg, launch)
        }
        _ => bail!("unknown Classic command"),
    }
}

/// Each invocation owns one account feed, one report writer, and one Windows user grant.
fn serve(cfg: AppConfig, launch: Launch) -> Result<()> {
    let peer = Peer::current()?;
    let program = program(&peer)?;
    let stopped = Arc::new(AtomicBool::new(false));
    let stop = stopped.clone();
    let owner = std::thread::current();
    std::thread::spawn(move || {
        let _ = io::stdin().read(&mut [0; 1]);
        stop.store(true, Ordering::Release);
        owner.unpark();
    });
    moon_core::feed::station::enable(Profile::Account);
    let permit =
        moon_core::db::report_recovery::prepare().context("Classic reports already open")?;
    let reports = moon_core::db::spawn_writer(permit).context("report writer unavailable")?;
    let valuation = moon_core::db::valuation::spawn_worker(reports.tx.clone());
    let (tx, wakes) = wake::feeds();
    let mut session = SessionManager::start(
        &cfg,
        moon_core::util::now_unix_ms_i64() as f64,
        Some(&reports.tx),
        Some(tx),
    );
    session.map_cores_to_themselves();
    let mut owner = mcp::Owner::default();
    let tools = mcp::LocalTools::hosted(mcp::Host {
        words: mcp::Words {
            about: program.about,
            ..mcp::Words::STATION
        },
        ..mcp::Host::station()
    })?;
    let agent = LocalAgent::classic(peer, program.endpoint, launch.scopes, tools.client())?;
    let mut online = false;
    let mut read = false;
    let mut next_status = Instant::now();
    let mut app = launch.app;
    while !stopped.load(Ordering::Acquire) {
        wake::before_drain(&wakes);
        if session.drain().identity {
            session.map_cores_to_themselves();
        }
        for id in session.take_identity_respawn_requests(Instant::now()) {
            session.reconnect(id, &cfg, Some(&reports.tx));
        }
        tools.tick(&session, &cfg, &mut owner);
        if let Some(valuation) = &valuation {
            if reports.immediate_commit_dirty.swap(false, Ordering::AcqRel)
                | reports
                    .background_commit_dirty
                    .swap(false, Ordering::AcqRel)
            {
                valuation.wake();
            }
        }
        let now = Instant::now();
        if now >= next_status {
            next_status = now + Duration::from_secs(1);
            let ready = session.conn_summary_group(&cfg.servers[0].group).ready == 1;
            if ready != online {
                online = ready;
                status(if online { "online" } else { "offline" })?;
                if online && !app.is_empty() {
                    let selected = std::mem::take(&mut app);
                    std::thread::spawn(move || {
                        if connect(&selected).is_err() {
                            let _ = status("registration_failed");
                        }
                    });
                }
            }
            if !read && agent.has_read() {
                status("read")?;
                read = true;
            }
        }
        if wakes.try_recv().is_err() {
            std::thread::park_timeout(Duration::from_secs(1));
        }
    }
    drop(agent);
    Ok(())
}

#[cfg(test)]
mod tests;
