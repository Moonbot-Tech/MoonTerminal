//! The terminal as the host of the AI access service (`moon_ai::mcp`) for AI clients on this
//! computer.
//!
//! The service answers on its own threads; what a tool reads of the cores, the Backend answers on
//! the UI thread, where the sessions live. Nothing here touches the window: no function takes a
//! GPUI context, so a call cannot repaint anything. While access is off there is no thread, no
//! channel and no work on any tick.
//!
//! This release grants reading alone, whatever the settings file says ([`Grant`]).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use anyhow::{Context as _, Result, bail, ensure};
use moon_ai::mcp::local::{ClientSeen, LocalServer, Peer, Program};
use moon_ai::mcp::{
    ActionAccess, ActionIdentity, Calculated, Denied, Host, LocalAccess, LocalTools, Owner, Shelf,
    Words,
};
use moon_backtest::library::Installer;
use moon_core::ai_clients::{self, ServerCommand};
use moon_core::config::{AiAccessConfig, AppConfig, paths};
use moon_core::diagnostics::AI_ACCESS_TARGET;
use moon_core::feed::FeedWakeTx;
use moon_core::market::tape_download::{self, TapeDownload};
use moon_core::market::tape_weights::Cleaned;
use moon_core::session::SessionManager;
use moon_core::station_api::mcp::{AuditEntry, CoreAccess, Scope};

use super::ai_switch::AiSwitch;
use crate::Backend;

/// What the terminal tells its AI clients about itself. The tools are shared with MoonStation and
/// their texts name a station, so the first thing said is what that word means here.
const WORDS: Words = Words {
    about: "This server is MoonTerminal, the user's own trading terminal on the user's computer. Wherever a tool's name, description or answer says Station, MoonStation or station, it means \
this running MoonTerminal and the data it keeps: there is no separate station behind it, so never \
tell the user to open, configure or restart one. It answers only while MoonTerminal is open with AI \
access switched on. Nothing here reaches the bots: the user changes strategies, settings and \
orders in MoonTerminal. What can be changed is the Backtest page's own sets of tapes and downloads. For the bots themselves, start with station_overview. Core IDs are this \
MoonTerminal's own; do not guess them, and never carry one over from a separate MoonStation server, \
which numbers the same cores differently.",
    refused: "no core of this MoonTerminal is open to AI clients. The user chooses the cores in \
MoonTerminal's settings, where AI access is switched on",
    station_tape: "A span MoonTerminal copied from the user's separate MoonStation server. Upstream \
donor or route is unavailable per row.",
};

/// How this executable, started as a client, names itself and reaches the running terminal.
pub(crate) fn program() -> Result<Program> {
    let peer = Peer::current().context("who runs this program")?;
    Ok(Program {
        name: "moonterminal",
        endpoint: endpoint(&peer),
        absent: "MoonTerminal does not answer: it is closed, or AI access is switched off in it. \
Ask the user to open MoonTerminal and switch AI access on in its settings.",
        outdated: "The running MoonTerminal is older than this program. Ask the user to restart \
MoonTerminal.",
        about: WORDS.about,
    })
}

/// The channel of this data folder's terminal for `peer`.
fn endpoint(peer: &Peer) -> PathBuf {
    match peer {
        Peer::Windows(sid) => paths::local_ai_endpoint(sid),
        Peer::Unix(uid) => paths::local_ai_endpoint(&uid.to_string()),
    }
}

/// What the local user's AI clients may do now. The service asks it from its own threads at every
/// call, and again before an answer leaves.
struct Grant {
    who: ActionIdentity,
    /// The cores that may be read; empty once access is switched off.
    cores: RwLock<Vec<u64>>,
}

impl Grant {
    fn new(peer: &Peer, config: &AppConfig) -> Arc<Self> {
        let grant = Self {
            who: peer.identity(),
            cores: RwLock::default(),
        };
        grant.follow(config);
        Arc::new(grant)
    }

    /// Open exactly the configured cores the user lets AI clients read. A core that left the
    /// configuration is closed with it, whatever the settings still say of its ID.
    fn follow(&self, config: &AppConfig) {
        let open = || {
            let cores = config.servers.iter().map(|server| server.id);
            cores.filter(|&core| config.ai_access.allows(core, Scope::Read))
        };
        if !open().eq(self.readable().iter().copied()) {
            *self.cores.write().unwrap_or_else(|e| e.into_inner()) = open().collect();
        }
    }

    /// Refuse every call from now on, and every answer still under way.
    fn close(&self) {
        self.cores
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    fn readable(&self) -> std::sync::RwLockReadGuard<'_, Vec<u64>> {
        self.cores.read().unwrap_or_else(|e| e.into_inner())
    }
}

impl ActionAccess for Grant {
    fn identity(&self) -> ActionIdentity {
        self.who.clone()
    }

    /// Reading, on an open core, and nothing else.
    fn check(&self, scope: Scope, core: u64) -> Result<()> {
        ensure!(
            scope == Scope::Read,
            Denied("MoonTerminal lets AI clients read only".into())
        );
        ensure!(
            self.readable().contains(&core),
            Denied("the user has not opened this core to AI clients".into())
        );
        Ok(())
    }

    /// No action is admitted, so there is none to record.
    fn audit(&self, _entry: AuditEntry) -> Result<()> {
        bail!("MoonTerminal lets AI clients read only")
    }

    /// No admitted action, so no outcome either.
    fn audit_outcome(&self, _operation: &str, _outcome: &str) -> Result<()> {
        bail!("MoonTerminal lets AI clients read only")
    }
}

impl LocalAccess for Grant {
    /// Every open core, once `scope` is held on each of `cores`.
    fn access(&self, scope: Scope, cores: &[u64]) -> Result<Vec<CoreAccess>> {
        for &core in cores {
            self.check(scope, core)?;
        }
        ensure!(
            scope == Scope::Read,
            Denied("MoonTerminal lets AI clients read only".into())
        );
        let readable = self.readable();
        ensure!(!readable.is_empty(), Denied(WORDS.refused.into()));
        Ok(readable
            .iter()
            .map(|&core| CoreAccess {
                core,
                scopes: vec![Scope::Read],
            })
            .collect())
    }
}

/// The running service. Fields drop in this order: the channel closes first, and nothing it took
/// in outlives the queue it waits on.
struct Service {
    server: LocalServer,
    grant: Arc<Grant>,
    tools: LocalTools,
    owner: Owner,
}

impl Service {
    /// Open the channel. Reads no file on the calling thread, which has to be the one that ticks.
    fn start(ai: &AiAccess, session: &SessionManager, config: &AppConfig) -> Result<Self> {
        let peer = Peer::current()?;
        let path = endpoint(&peer);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(paths::local_ai_dir())?;
        }
        let candles = session.market_source().kline_cache();
        let (asked, wake) = (ai.asked.clone(), ai.wake.clone());
        let tools = LocalTools::hosted(Host {
            wake: Box::new(move || {
                asked.store(true, Ordering::Release);
                wake.notify();
            }),
            candles: Box::new(move || candles.clone()),
            tape: paths::trades_db_path_no_create(),
            // The Backtest page's library: one is loaded per process, whoever asks first.
            backtest: Calculated::Here(Box::new(|| {
                Installer::new(paths::backtest_library_dir()).open()
            })),
            sets: Some(ai.sets.clone()),
            replay: Box::new(crate::analytics::replay_rules),
            words: WORDS,
        })?;
        let grant = Grant::new(&peer, config);
        let server = LocalServer::start(&path, peer, grant.clone(), tools.client())?;
        // Without the channel's name: it holds the user's SID, and logs are sent to support.
        log::info!(target: AI_ACCESS_TARGET, "AI access: on");
        Ok(Self {
            server,
            grant,
            tools,
            owner: Owner::default(),
        })
    }
}

/// The Backend's side of AI access: the running service, or why there is none.
pub(crate) struct AiAccess {
    /// Runs `Backend::drain_ai_calls` soon, from any thread: the feed loop's own wake.
    wake: FeedWakeTx,
    /// A call was queued since the last pass.
    asked: Arc<AtomicBool>,
    service: Option<Service>,
    /// Access is switched on and could not be started.
    failed: bool,
    /// The Backtest page's sets as AI clients change them.
    sets: Arc<Shelf>,
    /// Going over from the station or back to it.
    pub(super) switch: AiSwitch,
}

/// AI access as the settings page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AiAccessState {
    Off,
    /// The channel is open.
    On,
    /// Switched on, but the channel could not be opened; the log says why. Switching off and on
    /// tries again.
    Failed,
}

impl AiAccess {
    /// Access with no service yet; `wake` is the feed loop's.
    pub(crate) fn new(wake: FeedWakeTx) -> Self {
        Self {
            wake,
            asked: Arc::default(),
            service: None,
            failed: false,
            sets: Arc::default(),
            switch: AiSwitch::default(),
        }
    }
}

impl Backend {
    /// Bring the running service in line with the saved setting. Called once at startup and by
    /// every change of the setting; the cores themselves are followed on the tick.
    pub(crate) fn reconcile_ai_access(&mut self) {
        let on = self.config.ai_access.enabled;
        if !on {
            self.ai.failed = false;
        }
        match &self.ai.service {
            Some(service) if on => service.grant.follow(&self.config),
            Some(_) => {
                let service = self.ai.service.take();
                if let Some(service) = &service {
                    service.grant.close();
                }
                drop(service);
                self.session.set_ai_access(false);
                log::info!(target: AI_ACCESS_TARGET, "AI access: off");
            }
            None if on => match Service::start(&self.ai, &self.session, &self.config) {
                Ok(service) => {
                    self.ai.service = Some(service);
                    self.ai.failed = false;
                    self.session.set_ai_access(true);
                }
                Err(e) => {
                    log::error!(target: AI_ACCESS_TARGET, "AI access could not start: {e:#}");
                    self.ai.failed = true;
                }
            },
            None => {}
        }
    }

    /// Answer the calls that woke the feed loop, if any did. Every other wake costs one flag read.
    pub(crate) fn drain_ai_calls(&mut self) {
        if self.ai.asked.swap(false, Ordering::AcqRel) {
            self.tick_ai_access();
        }
    }

    /// Let AI clients work with the tape downloads, which have just been started.
    pub(crate) fn lend_downloads(&self, work: &TapeDownload, host: &tape_download::Host) {
        self.ai.sets.lend(work, host);
    }

    /// Take what AI clients did to the Backtest page's sets since this was asked last.
    pub(crate) fn take_sets_change(&self) -> Option<moon_ai::mcp::SetsChange> {
        self.ai.sets.take_change()
    }

    /// The cleaning an AI client asked for is over.
    pub(crate) fn tell_cleaned(&self, cleaned: Result<Cleaned>) {
        self.ai.sets.cleaned(cleaned);
    }

    /// One pass of the service: follow the configured cores, keep its timed observations, answer
    /// what is queued. Does nothing while access is off.
    pub(crate) fn tick_ai_access(&mut self) {
        let Some(service) = &mut self.ai.service else {
            return;
        };
        let _stall = crate::diag::stall::span(crate::diag::stall::StallKind::Tick, "ai_access");
        service.grant.follow(&self.config);
        service
            .tools
            .tick(&self.session, &self.config, &mut service.owner);
    }

    /// Change the saved setting and act on it at once. An open Settings draft learns it too, so its
    /// Save does not bring the old one back.
    ///
    /// Errors:
    ///     The setting could not be written. It is in force all the same, for the user switched
    ///     something off or on and must get it; the next autosave tries the file again.
    pub(crate) fn change_ai_access(
        &mut self,
        change: impl FnOnce(&mut AiAccessConfig),
    ) -> Result<()> {
        self.finish_pending_persistence();
        let mut candidate = self.config.clone();
        change(&mut candidate.ai_access);
        if candidate.ai_access == self.config.ai_access {
            return Ok(());
        }
        if let Some(draft) = self.preview.as_mut() {
            draft.ai_access = candidate.ai_access.clone();
        }
        let saved = candidate.save();
        if saved.is_ok() {
            self.config = candidate;
        } else {
            self.config.ai_access = candidate.ai_access;
            self.config_dirty = true;
        }
        self.reconcile_ai_access();
        saved.context("save the AI access setting")
    }

    /// Whether AI clients can reach this terminal now.
    pub(crate) fn ai_access_state(&self) -> AiAccessState {
        match &self.ai.service {
            Some(_) => AiAccessState::On,
            None if self.ai.failed => AiAccessState::Failed,
            None => AiAccessState::Off,
        }
    }

    /// The AI clients answered since access was switched on, the latest first. Nothing announces a
    /// change; a page that shows this reads it again on its own clock.
    pub(crate) fn ai_clients_seen(&self) -> Vec<ClientSeen> {
        self.ai
            .service
            .as_ref()
            .map(|service| service.server.clients())
            .unwrap_or_default()
    }
}

/// What an AI application has to start to reach this terminal: what every
/// `moon_core::ai_clients::Client` is asked with, and what the user copies into any other application
/// (`mcp_servers_json`).
pub(crate) fn server_command() -> std::result::Result<ServerCommand, ai_clients::Error> {
    let program = paths::executable_path().map_err(|e| ai_clients::Error::Local(e.to_string()))?;
    ServerCommand::new(&program, &[crate::startup::ai_client::MCP_STDIO])
}

#[cfg(test)]
mod tests;
