//! Independent Station MCP service: public protocol workers, private consent and owner-thread tools.
//!
//! Two ways in, either or both: the public HTTPS listener behind Caddy (`public_url`, Claude and
//! other clients that open a URL), and the station's own OpenAI Secure MCP Tunnel client
//! (`tunnel_id`, ChatGPT), which needs no inbound port at all.

mod auth;
mod book_observation;
mod bridge;
pub(crate) use bridge::Owner;
#[cfg(target_os = "linux")]
pub(crate) use bridge::{ActionAccess, ActionIdentity};
#[cfg(target_os = "linux")]
pub(crate) use tools::{
    APPLY_UNKNOWN, ArgumentsTooLarge, bounded_receipt, local_tool_error, tool_available,
    visible_tools,
};
mod capture;
mod chart;
mod edit_view;
mod history;
mod http;
mod knowledge;
mod market_diagnostics;
mod recorded_archive;
mod site;
mod tools;
mod tunnel;

use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use moon_core::config::AppConfig;
use moon_core::session::SessionManager;
use moon_core::station_api::mcp::{
    AdminRequest, AdminState, CoreAccess, Scope, TUNNEL_KEY_MISSING, TunnelState, valid_tunnel_id,
};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::{Semaphore, oneshot};
use tokio_util::sync::CancellationToken;

/// `[mcp]` of `station.toml`: the public origin installed by the SSH helper, the OpenAI tunnel
/// the terminal set up, or both. Binding remains hardcoded to loopback.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    #[serde(default)]
    pub public_url: Option<String>,
    #[serde(default = "default_port")]
    pub port: u16,
    /// The OpenAI tunnel ChatGPT reaches the station through; its key is the credential
    /// [`crate::cores::TUNNEL_KEY_CREDENTIAL`].
    #[serde(default)]
    pub tunnel_id: Option<String>,
}

/// Dedicated loopback port, independent of the Telegram Mini App.
fn default_port() -> u16 {
    19791
}

impl Config {
    /// The public origin, when there is one. Only a canonical HTTPS origin is accepted; paths,
    /// credentials and nonstandard ports are not.
    fn origin(&self) -> Result<Option<String>> {
        let Some(public_url) = &self.public_url else {
            return Ok(None);
        };
        let url = url::Url::parse(public_url)?;
        ensure!(
            url.scheme() == "https"
                && url.host_str().is_some()
                && url.port().is_none()
                && url.path() == "/"
                && url.query().is_none()
                && url.fragment().is_none()
                && url.username().is_empty()
                && url.password().is_none(),
            "MCP public_url must be an HTTPS origin"
        );
        ensure!(self.port >= 1024, "MCP loopback port must be unprivileged");
        Ok(Some(url.origin().ascii_serialization()))
    }

    /// The tunnel ID, when there is one, in the form OpenAI issues: `tunnel_` and 32 lowercase
    /// letters or digits, optionally after a four-character namespace and `_`. It goes into a
    /// URL path, so nothing else is let through.
    fn tunnel(&self) -> Result<Option<String>> {
        let Some(id) = &self.tunnel_id else {
            return Ok(None);
        };
        ensure!(
            valid_tunnel_id(id),
            "MCP tunnel_id is not an OpenAI tunnel ID"
        );
        Ok(Some(id.clone()))
    }
}

/// The mark the tunnel puts on a request from a ChatGPT account no grant names yet. It may list
/// the tools; any call is answered with the code that pairs it, and nothing runs.
#[derive(Clone)]
pub(super) struct TunnelGuest {
    /// The account's `X-Openai-Subject`; `None` when the request carried none.
    pub subject: Option<String>,
}

/// A caller authenticated by the transport before queueing Station work.
#[derive(Clone)]
enum Caller {
    Mcp(auth::Principal),
    #[cfg(target_os = "linux")]
    Local(Arc<crate::local_agent::Binding>),
}

impl Caller {
    fn access(&self, shared: &Shared, scope: Scope, cores: &[u64]) -> Result<Vec<CoreAccess>> {
        match self {
            Self::Mcp(who) => Ok(shared
                .auth
                .lock()
                .map_err(|_| anyhow::anyhow!("authorization unavailable"))?
                .check(who, scope, cores, auth::now())?
                .access),
            #[cfg(target_os = "linux")]
            Self::Local(binding) => binding.access(scope, cores),
        }
    }

    fn check(&self, shared: &Shared, scope: Scope, cores: &[u64]) -> Result<()> {
        self.access(shared, scope, cores).map(drop)
    }

    /// Persistent across requests from the same grant or verified Unix peer.
    fn identity(&self) -> bridge::ActionIdentity {
        match self {
            Self::Mcp(who) => bridge::ActionIdentity::Mcp(who.grant_id.clone()),
            #[cfg(target_os = "linux")]
            Self::Local(binding) => bridge::ActionAccess::identity(binding.as_ref()),
        }
    }
}

/// Limit the decoded arguments identically on every tool transport.
pub(crate) const TOOL_ARGUMENT_BYTES: usize = 64 * 1024;
/// Bound raw requests separately, with room for JSON formatting and protocol metadata.
pub(crate) const REQUEST_ENVELOPE_BYTES: usize = 2 * TOOL_ARGUMENT_BYTES;
/// Largest structured answer one tool call may return.
pub(crate) const RESPONSE_BUDGET: usize = 512 * 1024;

/// One tool invocation, bounded in time and queue depth before the Station owner sees it.
struct Call {
    who: Caller,
    name: String,
    arguments: Value,
    expires: Instant,
    read_only: bool,
    runtime: tokio::runtime::Handle,
    reply: oneshot::Sender<Result<OwnerReply>>,
}

impl Call {
    /// Drop abandoned calls and answer expired ones before their tool can run.
    fn admit(self, now: Instant) -> Option<Self> {
        if self.reply.is_closed() {
            return None;
        }
        if now >= self.expires {
            let _ = self.reply.send(Err(tools::owner_timeout(self.read_only)));
            return None;
        }
        Some(self)
    }
}

/// Start the admitted ticket on the HTTP runtime before handing off its result. Its slot
/// survives even if the caller disconnects during handoff.
enum OwnerReply {
    ScopedValue {
        cores: Vec<u64>,
        value: Value,
    },
    ScopedRead {
        core: u64,
        result: tokio::task::JoinHandle<Result<Value>>,
    },
}

impl OwnerReply {
    fn for_core(core: u64, value: Value) -> Self {
        Self::ScopedValue {
            cores: vec![core],
            value,
        }
    }
}

/// Shared protocol state; the network worker never owns or locks SessionManager.
struct Shared {
    /// The public HTTPS origin; empty on a station reached only through the tunnel, which starts
    /// no HTTPS listener and so never reads it.
    origin: String,
    auth: Arc<Mutex<auth::Auth>>,
    calls: mpsc::SyncSender<Call>,
    owner: std::thread::Thread,
    knowledge: knowledge::SharedKnowledge,
    http_slots: Arc<Semaphore>,
    report_slots: Arc<Semaphore>,
    /// Core-held reads in flight at once (`report_chart`, `strategy_edit_history`). Apart from
    /// `report_slots` on purpose: a ticket waits on a core's round trip — moonproto's pending
    /// window, page after page — not on local SQLite, so sharing the bound let two slow cores
    /// refuse every local report read. Bounded rather than released while waiting, so the
    /// requests outstanding on cores stay capped.
    ticket_slots: Arc<Semaphore>,
    /// The MoonTerminal site's search API, asked off the owner thread.
    site: Arc<site::Client>,
    /// Site requests in flight at once: each holds a blocking worker for up to two timeouts.
    site_slots: Arc<Semaphore>,
    /// `market_candles` calls in flight at once: each holds a blocking worker while it waits for
    /// the exchange. Two, like the report readers: the venue pages go through one fill worker
    /// anyway, so more callers would only wait longer, not fetch faster.
    candle_slots: Arc<Semaphore>,
}

/// The station's candle copy (`klines.sqlite`), opened on first use and kept for the process.
///
/// The file's ONE handle: the station's market source keeps none (`SessionManager::start`), and
/// both readers take it from here — the AI tool `market_candles` and the Telegram Mini App tick
/// chart's minute history (`TgHost::candle_cache`). A second `KlineCache::open` on the same file
/// would be a second connection and a second worker merging the same day chunks. A station whose
/// AI and Mini App never ask for candles keeps no such file. Still `None` after a failed open, so
/// the next call tries again rather than candles staying off until a restart; held under the lock
/// while it opens, so two first calls cannot open it twice.
pub(crate) fn candle_cache() -> Option<moon_core::market::kline_cache::KlineCache> {
    static SLOT: Mutex<Option<moon_core::market::kline_cache::KlineCache>> = Mutex::new(None);
    let mut slot = SLOT.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        *slot = moon_core::market::kline_cache::KlineCache::open(
            moon_core::config::paths::klines_db_path(),
        );
    }
    slot.clone()
}

impl Shared {
    /// One queue and one set of semantic read limits for each running Station.
    fn channel(
        origin: String,
        auth: auth::Auth,
        knowledge: knowledge::SharedKnowledge,
    ) -> (Arc<Self>, mpsc::Receiver<Call>) {
        let (send, calls) = mpsc::sync_channel(64);
        let shared = Arc::new(Self {
            origin,
            auth: Arc::new(Mutex::new(auth)),
            calls: send,
            owner: std::thread::current(),
            knowledge,
            http_slots: Arc::new(Semaphore::new(32)),
            report_slots: Arc::new(Semaphore::new(2)),
            ticket_slots: Arc::new(Semaphore::new(2)),
            site: Arc::new(site::Client::new()),
            site_slots: Arc::new(Semaphore::new(4)),
            candle_slots: Arc::new(Semaphore::new(2)),
        });
        (shared, calls)
    }

    /// Exact token audience and URL the user copies into their AI client.
    fn resource(&self) -> String {
        format!("{}/mcp", self.origin)
    }
}

/// Drain Station work on the existing session owner regardless of the incoming transport.
fn drain_calls(
    calls: &mpsc::Receiver<Call>,
    shared: &Arc<Shared>,
    session: &SessionManager,
    cfg: &AppConfig,
    bridge: &mut Owner,
) {
    bridge.tick(session, cfg, shared);
    bridge.books.tick(session, shared);
    for _ in 0..16 {
        let Ok(call) = calls.try_recv() else {
            break;
        };
        let Some(call) = call.admit(Instant::now()) else {
            continue;
        };
        let result = if call.name == book_observation::TOOL {
            bridge
                .books
                .call(session, shared, &call.who, &call.arguments, &call.runtime)
        } else if call.name == chart::TOOL {
            chart::request(session, shared, &call.who, call.arguments).map(|read| {
                OwnerReply::ScopedRead {
                    core: read.core,
                    result: call.runtime.spawn(read.finish()),
                }
            })
        } else if call.name == history::TOOL {
            history::request(session, shared, &call.who, call.arguments).map(|read| {
                OwnerReply::ScopedRead {
                    core: read.core,
                    result: call.runtime.spawn(read.finish()),
                }
            })
        } else {
            bridge.call(
                session,
                cfg,
                shared,
                &call.who,
                &call.name,
                call.arguments,
                &call.runtime,
            )
        };
        let _ = call.reply.send(result);
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone)]
pub(crate) struct LocalClient(Arc<Shared>);

#[cfg(target_os = "linux")]
impl LocalClient {
    /// Enter the same dispatch and validation path as MCP under a Unix-verified binding.
    pub async fn invoke(
        &self,
        binding: Arc<crate::local_agent::Binding>,
        name: String,
        arguments: Value,
    ) -> Result<Value> {
        tools::Server(self.0.clone())
            .invoke(Caller::Local(binding), name, arguments)
            .await
            .map(|(value, _)| value)
    }
}

/// The local adapter shares the MCP queue when enabled. Otherwise it owns only the in-process
/// queue, without an MCP transport, persistent OAuth state or a documentation refresh worker.
#[cfg(target_os = "linux")]
pub(crate) struct LocalTools {
    client: LocalClient,
    calls: Option<mpsc::Receiver<Call>>,
}

#[cfg(target_os = "linux")]
impl LocalTools {
    pub fn new(mcp: Option<&Mcp>) -> Self {
        if let Some(mcp) = mcp {
            return Self {
                client: LocalClient(mcp.shared.clone()),
                calls: None,
            };
        }
        let (shared, calls) = Shared::channel(
            String::new(),
            auth::Auth::inactive(),
            knowledge::load_saved(),
        );
        Self {
            client: LocalClient(shared),
            calls: Some(calls),
        }
    }

    pub fn client(&self) -> LocalClient {
        self.client.clone()
    }

    pub fn tick(&self, session: &SessionManager, cfg: &AppConfig, bridge: &mut Owner) {
        if let Some(calls) = &self.calls {
            drain_calls(calls, &self.client.0, session, cfg, bridge);
        }
    }
}

/// Owns the MCP service lifetime and transport queue.
pub(crate) struct Mcp {
    shared: Arc<Shared>,
    calls: mpsc::Receiver<Call>,
    /// The tunnel as the owner's page shows it; `None` without `tunnel_id`.
    tunnel: Option<Arc<Mutex<TunnelState>>>,
    stop: CancellationToken,
    thread: Option<std::thread::JoinHandle<()>>,
    _knowledge_worker: knowledge::Worker,
}

impl Mcp {
    /// Bind before returning, so setup cannot report a URL for an HTTP listener that failed. A
    /// tunnel key that cannot be read leaves the tunnel off and says so on the owner's page; it
    /// does not take the HTTPS listener down with it.
    ///
    /// Args:
    ///     config: `[mcp]`.
    ///     tunnel_key: The credential holding the tunnel key, read only when `config` names a
    ///         tunnel.
    pub fn start(
        config: &Config,
        tunnel_key: impl FnOnce() -> Result<moon_core::config::Secret>,
    ) -> Result<Self> {
        let origin = config.origin()?;
        let tunnel_id = config.tunnel()?;
        ensure!(
            origin.is_some() || tunnel_id.is_some(),
            "[mcp] needs public_url, tunnel_id or both"
        );
        let tunnel = tunnel_id.map(|id| {
            let key = tunnel_key()
                .inspect_err(|e| log::error!("mcp tunnel: no key, not polling: {e:#}"))
                .ok();
            (id, key)
        });
        let mut auth = auth::Auth::open(moon_core::config::paths::station_mcp_auth())?;
        // Only the public endpoint is a token audience, and moving it keeps tunnel grants
        // (`Auth::bind_resource`): neither way in revokes the other's clients.
        if let Some(origin) = &origin {
            auth.bind_resource(&format!("{origin}/mcp"))?;
        }
        let listener = origin
            .as_ref()
            .map(|_| -> Result<std::net::TcpListener> {
                let listener =
                    std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, config.port))
                        .context("bind MCP loopback listener")?;
                listener.set_nonblocking(true)?;
                Ok(listener)
            })
            .transpose()?;
        let (worker, knowledge) = knowledge::Worker::start()?;
        let (shared, calls) = Shared::channel(origin.unwrap_or_default(), auth, knowledge);
        let (tunnel_state, polling) = match tunnel {
            Some((id, key)) => {
                let state = Arc::new(Mutex::new(TunnelState {
                    tunnel_id: id.clone(),
                    problem: key.is_none().then(|| TUNNEL_KEY_MISSING.to_owned()),
                    ..TunnelState::default()
                }));
                let polling = key.map(|key| (shared.clone(), id, key, state.clone()));
                (Some(state), polling)
            }
            None => (None, None),
        };
        let serving = shared.clone();
        let stop = CancellationToken::new();
        let stopping = stop.clone();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("mcp-http")
            .build()?;
        let thread = std::thread::Builder::new()
            .name("mcp-service".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let listening = async {
                        let Some(listener) = listener else {
                            return;
                        };
                        let result = async {
                            let listener = tokio::net::TcpListener::from_std(listener)?;
                            axum::serve(listener, http::router(serving, stopping.clone()))
                                .with_graceful_shutdown(stopping.clone().cancelled_owned())
                                .await
                        }
                        .await;
                        if let Err(e) = result {
                            log::error!("MCP listener stopped: {e}");
                        }
                    };
                    let tunneling = async {
                        if let Some((shared, id, key, state)) = polling {
                            tunnel::run(shared, id, key, state, stopping.clone()).await;
                        }
                    };
                    tokio::join!(listening, tunneling);
                });
                runtime.shutdown_timeout(Duration::from_secs(2));
            })?;
        Ok(Self {
            shared,
            calls,
            tunnel: tunnel_state,
            stop,
            thread: Some(thread),
            _knowledge_worker: worker,
        })
    }

    /// Run only on the existing station owner: ingest diagnostic events and drain a bounded batch.
    pub fn tick(&mut self, session: &SessionManager, cfg: &AppConfig, bridge: &mut Owner) {
        drain_calls(&self.calls, &self.shared, session, cfg, bridge);
    }

    /// Owner controls arrive through the pre-existing authenticated SSH/Unix-socket path.
    pub fn admin(
        &self,
        request: AdminRequest,
        cores: Vec<moon_core::station_api::mcp::CoreInfo>,
    ) -> Result<AdminState> {
        let ids: Vec<_> = cores.iter().map(|core| core.uid).collect();
        let mut state = self
            .shared
            .auth
            .lock()
            .map_err(|_| anyhow::anyhow!("MCP authorization unavailable"))?
            .admin(request, &ids, auth::now())?;
        state.cores = cores;
        state.configured = true;
        state.endpoint = (!self.shared.origin.is_empty()).then(|| self.shared.resource());
        state.tunnel = self
            .tunnel
            .as_ref()
            .and_then(|tunnel| tunnel.lock().ok().map(|state| Box::new(state.clone())));
        if let Ok(knowledge) = self.shared.knowledge.read() {
            state.knowledge_revision =
                (!knowledge.revision.is_empty()).then(|| knowledge.revision.clone());
            state.knowledge_checked_ms = (knowledge.checked_ms > 0).then_some(knowledge.checked_ms);
        }
        Ok(state)
    }
}

impl Drop for Mcp {
    /// Cancel transport before joining; a lost AI connection never prolongs a log subscription.
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests;
