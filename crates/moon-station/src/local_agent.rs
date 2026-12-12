//! A scoped Linux Unix socket and CLI for the Station's existing semantic operations.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener as StdListener, UnixStream as StdStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use moon_core::config::paths;
use moon_core::station_api::mcp::{AuditEntry, CoreAccess, Scope, TracedOrder};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::task::JoinSet;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use crate::mcp::{
    self, ActionAccess, ActionIdentity, LocalClient, REQUEST_ENVELOPE_BYTES, TOOL_ARGUMENT_BYTES,
};

const VERSION: u32 = 1;
// The two transports share the structured response budget. The native `ok` wrapper adds 7 bytes.
const REPLY_BYTES: usize = mcp::RESPONSE_BUDGET + 7;
const IO: Duration = Duration::from_secs(5);
const MAX_EXCHANGES: usize = 16;
/// Pause after a failed `accept`, so a persistent failure (descriptor exhaustion) cannot spin.
const ACCEPT_RETRY: Duration = Duration::from_secs(1);

/// Owner-supplied identity and per-core scopes. The local agent starts only with this section.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(from = "ConfigFile")]
pub(crate) struct Config {
    peer_uid: u32,
    access: Vec<CoreGrant>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct CoreGrant {
    core: u64,
    scopes: Vec<Scope>,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum ConfigFile {
    PerCore {
        peer_uid: u32,
        access: Vec<CoreGrant>,
    },
    Legacy {
        peer_uid: u32,
        core: u64,
        scopes: Vec<Scope>,
    },
}

impl From<ConfigFile> for Config {
    fn from(file: ConfigFile) -> Self {
        match file {
            ConfigFile::PerCore { peer_uid, access } => Self { peer_uid, access },
            ConfigFile::Legacy {
                peer_uid,
                core,
                scopes,
            } => Self {
                peer_uid,
                access: vec![CoreGrant { core, scopes }],
            },
        }
    }
}

impl Config {
    /// Require at least one explicit core grant with read access.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.peer_uid != 0,
            "local agent requires a non-root peer UID"
        );
        ensure!(
            !self.access.is_empty(),
            "local agent requires at least one core"
        );
        let mut seen = std::collections::BTreeSet::new();
        for entry in &self.access {
            ensure!(entry.core != 0, "local agent requires a stable core UID");
            ensure!(
                seen.insert(entry.core),
                "local agent core UID {} is listed twice",
                entry.core
            );
            ensure!(
                entry.scopes.contains(&Scope::Read),
                "local agent core UID {} requires read scope",
                entry.core
            );
        }
        Ok(())
    }

    /// The configured core UIDs must exist in the enclosing Station file.
    pub fn cores(&self) -> impl Iterator<Item = u64> + '_ {
        self.access.iter().map(|entry| entry.core)
    }

    fn scopes_on(&self, core: u64) -> Option<&[Scope]> {
        self.access
            .iter()
            .find(|entry| entry.core == core)
            .map(|entry| entry.scopes.as_slice())
    }

    /// Whether the binding can prepare any action through the shared owner.
    fn can_act(&self) -> bool {
        self.access
            .iter()
            .any(|entry| entry.scopes.iter().any(|scope| *scope != Scope::Read))
    }
}

/// A denied local binding; useful separately from a core or validation error.
#[derive(Debug)]
pub(crate) struct Denied(&'static str);

impl std::fmt::Display for Denied {
    /// A compact reason for a read or action denied by the live binding.
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(self.0)
    }
}

impl std::error::Error for Denied {}

/// The binding comes from the owner's config, and belongs only to the verified Unix peer.
pub(crate) struct Binding {
    config: Config,
    active: AtomicBool,
    audit: Option<Mutex<Journal>>,
}

impl ActionAccess for Binding {
    /// Keep Unix operation ownership separate from MCP grants.
    fn identity(&self) -> ActionIdentity {
        ActionIdentity::Unix(self.config.peer_uid)
    }

    /// Reject a disabled binding, another core or an action outside the configured scopes.
    fn check(&self, scope: Scope, core: u64) -> Result<()> {
        self.ensure_active()?;
        let scopes = self
            .config
            .scopes_on(core)
            .context(Denied("core is outside the authorization"))?;
        ensure!(
            scopes.contains(&scope),
            Denied("action requires a scope absent from this core's binding")
        );
        Ok(())
    }

    /// Persist admission under the verified Unix identity before the feed sees the action.
    fn audit(&self, mut entry: AuditEntry) -> Result<()> {
        entry.grant_id = format!("unix:{}", self.config.peer_uid);
        self.journal()?.change(|entries| {
            entries.push_back(entry);
            while entries.len() > 256 {
                entries.pop_front();
            }
            true
        })
    }

    /// Look up a historical receipt only for the same Unix identity and currently readable cores.
    fn operation_receipt(&self, id: &str) -> Result<Option<AuditEntry>> {
        self.ensure_active()?;
        if self.audit.is_none() {
            return Ok(None);
        }
        let identity = format!("unix:{}", self.config.peer_uid);
        Ok(self
            .journal()?
            .entries
            .iter()
            .rev()
            .find(|entry| {
                !id.is_empty()
                    && entry.operation == id
                    && entry.grant_id == identity
                    && !entry.cores.is_empty()
                    && entry
                        .cores
                        .iter()
                        .all(|core| self.check(Scope::Read, *core).is_ok())
            })
            .cloned())
    }

    /// Update the admitted record with the shared owner’s latest outcome.
    fn audit_outcome(&self, operation: &str, outcome: &str) -> Result<()> {
        let identity = format!("unix:{}", self.config.peer_uid);
        self.journal()?.change(|entries| {
            let Some(entry) = entries
                .iter_mut()
                .rev()
                .find(|e| e.operation == operation && e.grant_id == identity)
            else {
                return false;
            };
            entry.outcome = outcome.into();
            true
        })
    }

    /// Store the matched order on the admitted record, so a later restart can still find it.
    fn audit_order(&self, operation: &str, order: &TracedOrder) -> Result<()> {
        let identity = format!("unix:{}", self.config.peer_uid);
        self.journal()?.change(|entries| {
            let Some(entry) = entries
                .iter_mut()
                .rev()
                .find(|e| e.operation == operation && e.grant_id == identity)
            else {
                return false;
            };
            entry.order = Some(order.clone());
            true
        })
    }
}

impl Binding {
    #[cfg(test)]
    pub(crate) fn read_fixture(core: u64, peer_uid: u32) -> Arc<Self> {
        Arc::new(Self {
            config: Config {
                peer_uid,
                access: vec![CoreGrant {
                    core,
                    scopes: vec![Scope::Read],
                }],
            },
            active: AtomicBool::new(true),
            audit: None,
        })
    }

    pub fn access(&self, scope: Scope, cores: &[u64]) -> Result<Vec<CoreAccess>> {
        self.ensure_active()?;
        for &core in cores {
            self.check(scope, core)?;
        }
        ensure!(
            !cores.is_empty()
                || self
                    .config
                    .access
                    .iter()
                    .any(|entry| entry.scopes.contains(&scope)),
            Denied("action requires a scope absent from this binding")
        );
        Ok(self
            .config
            .access
            .iter()
            .map(|entry| CoreAccess {
                core: entry.core,
                scopes: entry.scopes.clone(),
            })
            .collect())
    }

    fn ensure_active(&self) -> Result<()> {
        ensure!(
            self.active.load(Ordering::Acquire),
            Denied("local agent access disabled")
        );
        Ok(())
    }

    /// Keep the single-core discovery fields for existing clients.
    fn discovery(&self) -> Value {
        let access: Vec<_> = self
            .config
            .access
            .iter()
            .map(|entry| json!({"core":entry.core.to_string(),"scopes":entry.scopes}))
            .collect();
        let mut result = json!({
            "access":access,
            "request_bytes":REQUEST_ENVELOPE_BYTES, "arguments_bytes":TOOL_ARGUMENT_BYTES,
            "reply_bytes":REPLY_BYTES,
            "operations":mcp::visible_tools(self.config.can_act())
                .map(|tool| tool.name.as_ref()).collect::<Vec<_>>(),
        });
        if let [entry] = access.as_slice() {
            result["core"] = entry["core"].clone();
            result["scopes"] = entry["scopes"].clone();
        }
        result
    }

    /// Keep the admission and outcome writes serialized in the private agent journal.
    fn journal(&self) -> Result<std::sync::MutexGuard<'_, Journal>> {
        self.audit
            .as_ref()
            .context("local action audit is disabled")?
            .lock()
            .map_err(|_| anyhow::anyhow!("local action audit unavailable"))
    }
}

/// Bounded action evidence; operation admission and receipts still belong to the shared owner.
struct Journal {
    path: PathBuf,
    entries: VecDeque<AuditEntry>,
}

impl Journal {
    /// Recover existing receipts with read scope. Only an action-capable binding writes recovery.
    fn open(path: PathBuf, writable: bool) -> Result<Option<Self>> {
        let dir = path.parent().context("local agent audit directory")?;
        if writable {
            match std::fs::DirBuilder::new().mode(0o700).create(dir) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        let metadata = match std::fs::symlink_metadata(dir) {
            Ok(metadata) => metadata,
            Err(e) if !writable && e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        ensure!(
            metadata.is_dir() && metadata.permissions().mode() & 0o077 == 0,
            "local agent audit directory must be private"
        );
        let entries = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).context("read local action audit")?,
            Err(e) if !writable && e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) if e.kind() == io::ErrorKind::NotFound => VecDeque::new(),
            Err(e) => return Err(e.into()),
        };
        let mut journal = Self { path, entries };
        let recover = |entries: &mut VecDeque<AuditEntry>| {
            let mut changed = false;
            for entry in entries {
                if matches!(
                    entry.outcome.as_str(),
                    "admitted" | "queued_in_runtime" | "submitted"
                ) {
                    entry.outcome = "unknown".into();
                    changed = true;
                }
            }
            changed
        };
        if writable {
            journal.change(recover)?;
        } else {
            recover(&mut journal.entries);
        }
        Ok(Some(journal))
    }

    /// Publish a journal update only after the existing atomic file writer succeeds.
    fn change(&mut self, update: impl FnOnce(&mut VecDeque<AuditEntry>) -> bool) -> Result<()> {
        let mut next = self.entries.clone();
        if update(&mut next) {
            moon_core::config::write_file_atomic(
                &self.path,
                &serde_json::to_vec(&next)?,
                "local agent audit",
            )?;
            self.entries = next;
        }
        Ok(())
    }
}

/// The small local request protocol. Control API programs do not use this request type.
#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Discover,
    Describe { name: String },
    Call { name: String, arguments: Value },
}

/// One command result or a machine-readable failure on the local wire and CLI.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Reply {
    Ok(Value),
    Error {
        code: String,
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        operation_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        retryable: Option<bool>,
    },
}

/// Build an ordinary failure. A possibly admitted action also needs its handle.
fn error(code: &str, message: impl ToString) -> Reply {
    Reply::Error {
        code: code.into(),
        message: message.to_string(),
        operation_id: None,
        retryable: None,
    }
}

/// The original operation handle, available before apply contacts the owner.
fn apply_id(name: &str, arguments: &Value) -> Option<String> {
    if name == "action_apply" {
        return arguments["preview_id"].as_str().map(str::to_owned);
    }
    None
}

/// Delivery context needed when the full response cannot fit the local frame.
enum Delivery {
    Read,
    Apply(String),
    Observe,
}

impl Request {
    /// Identify applies before I/O, so a client can recover the same handle on transport loss.
    fn apply_id(&self) -> Option<String> {
        match self {
            Self::Call { name, arguments } => apply_id(name, arguments),
            _ => None,
        }
    }

    /// Keep a receipt's known status even when its details exceed the reply limit.
    fn delivery(&self) -> Delivery {
        if let Some(id) = self.apply_id() {
            return Delivery::Apply(id);
        }
        if matches!(self, Self::Call { name, .. } if name == "operation_get") {
            return Delivery::Observe;
        }
        Delivery::Read
    }
}

/// An independent local socket using the existing Station owner and report replica.
pub(crate) struct LocalAgent {
    path: PathBuf,
    binding: Arc<Binding>,
    stop: CancellationToken,
}

impl LocalAgent {
    /// Bind the protected local endpoint and wake the Station owner only for work it owns.
    pub fn start(config: Config, runtime: &Path, client: LocalClient) -> Result<Self> {
        let path = runtime.join(paths::STATION_LOCAL_AGENT_SOCKET_FILE);
        let can_act = config.can_act();
        let audit = match Journal::open(paths::station_local_agent_audit(), can_act) {
            Ok(journal) => journal.map(Mutex::new),
            Err(error) if !can_act => {
                log::warn!("local agent retained receipts unavailable: {error:#}");
                None
            }
            Err(error) => return Err(error),
        };
        let binding = Arc::new(Binding {
            config,
            active: AtomicBool::new(true),
            audit,
        });
        let stop = CancellationToken::new();
        let listener = bind(&path)?;
        let server = Self {
            path,
            binding,
            stop,
        };
        listener.set_nonblocking(true)?;
        // A peer may reach this socket without membership in the control socket's group.
        // SO_PEERCRED below, rather than the file's group, decides who may make a request.
        std::fs::set_permissions(&server.path, std::fs::Permissions::from_mode(0o666))?;
        let binding = Arc::clone(&server.binding);
        let stop = server.stop.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        std::thread::Builder::new()
            .name("local-agent".into())
            .spawn(move || {
                runtime.block_on(serve(listener, binding, client, stop));
                runtime.shutdown_timeout(IO);
            })?;
        Ok(server)
    }

    /// The binding is immutable. A changed operator config revokes the running binding until restart.
    pub fn check_reload(&self, config: Option<&Config>) {
        if config != Some(&self.binding.config) {
            self.binding.active.store(false, Ordering::Release);
        }
    }
}

impl Drop for LocalAgent {
    /// Revoke queued admission checks before closing the endpoint.
    fn drop(&mut self) {
        self.binding.active.store(false, Ordering::Release);
        self.stop.cancel();
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Replace only a stale socket in the Station runtime directory.
fn bind(path: &Path) -> Result<StdListener> {
    let parent = path
        .parent()
        .context("local agent socket needs a parent directory")?;
    let directory = std::fs::metadata(parent)?;
    ensure!(
        directory.is_dir() && directory.permissions().mode() & 0o022 == 0,
        "local agent socket directory must be protected from group and other writes"
    );
    if let Ok(metadata) = std::fs::symlink_metadata(path) {
        ensure!(
            metadata.file_type().is_socket(),
            "local agent socket path is occupied"
        );
        match StdStream::connect(path) {
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => std::fs::remove_file(path)?,
            _ => anyhow::bail!("local agent socket path is in use"),
        }
    }
    StdListener::bind(path).context("bind local agent socket")
}

/// Bound concurrent socket exchanges. The Station owner still serializes tool admission.
async fn serve(
    listener: StdListener,
    binding: Arc<Binding>,
    client: LocalClient,
    stop: CancellationToken,
) {
    let result: Result<()> = async {
        let listener = UnixListener::from_std(listener)?;
        let mut exchanges = JoinSet::new();
        loop {
            tokio::select! {
                () = stop.cancelled() => return Ok(()),
                _ = exchanges.join_next(), if !exchanges.is_empty() => {},
                incoming = listener.accept(), if exchanges.len() < MAX_EXCHANGES => match incoming {
                    Ok((mut stream, _)) => {
                        let (binding, client) = (binding.clone(), client.clone());
                        exchanges.spawn(async move { exchange(&mut stream, &binding, &client).await });
                    }
                    // One failed accept is about that connection or a passing shortage, not the
                    // socket: ending here would retire the agent until the Station restarts.
                    Err(e) => {
                        log::warn!("local agent accept failed: {e}");
                        tokio::select! {
                            () = stop.cancelled() => return Ok(()),
                            () = tokio::time::sleep(ACCEPT_RETRY) => {}
                        }
                    }
                },
            }
        }
    }
    .await;
    if let Err(e) = result {
        binding.active.store(false, Ordering::Release);
        log::error!("local agent socket stopped: {e}");
    }
}

/// Authenticate before reading a frame, then dispatch once or return a bounded refusal.
async fn exchange(
    stream: &mut UnixStream,
    binding: &Arc<Binding>,
    client: &LocalClient,
) -> Result<()> {
    if stream
        .peer_cred()
        .ok()
        .is_none_or(|peer| peer.uid() != binding.config.peer_uid)
        || binding.ensure_active().is_err()
    {
        return write_reply(
            stream,
            error(
                "permission_denied",
                "local peer has no Station agent access",
            ),
            Delivery::Read,
        )
        .await;
    }
    write_reply(
        stream,
        Reply::Ok(json!({"protocol":VERSION})),
        Delivery::Read,
    )
    .await?;
    let request = match timeout(IO, read_request(stream)).await {
        Ok(Ok(request)) => request,
        Ok(Err(e)) => {
            return write_reply(stream, error("invalid_request", e), Delivery::Read).await;
        }
        Err(_) => {
            return write_reply(
                stream,
                error("timeout", "timed out reading the request"),
                Delivery::Read,
            )
            .await;
        }
    };
    if let Err(e) = binding.ensure_active() {
        return write_reply(stream, error("permission_denied", e), Delivery::Read).await;
    }
    let delivery = request.delivery();
    let reply = match request {
        Request::Discover => Reply::Ok(binding.discovery()),
        Request::Describe { name } => match lookup(&name, binding) {
            Ok(tool) => Reply::Ok(
                json!({"name":tool.name,"description":tool.description,"arguments":tool.input_schema}),
            ),
            Err(reply) => reply,
        },
        Request::Call { name, arguments } => execute(name, arguments, binding, client).await,
    };
    write_reply(stream, reply, delivery).await
}

/// Return schema only for named operations available to this binding.
fn lookup(name: &str, binding: &Binding) -> std::result::Result<&'static rmcp::model::Tool, Reply> {
    let can_act = binding.config.can_act();
    if !mcp::tool_available(name, can_act) {
        return Err(error(
            "permission_denied",
            "action requires a scope absent from this authorization",
        ));
    }
    mcp::visible_tools(can_act)
        .find(|tool| tool.name == name)
        .ok_or_else(|| error("unknown_operation", "use discover for available operations"))
}

/// The transport imposes its reply deadline and recovers the original handle on apply loss.
async fn execute(
    name: String,
    arguments: Value,
    binding: &Arc<Binding>,
    client: &LocalClient,
) -> Reply {
    if let Err(reply) = lookup(&name, binding) {
        return reply;
    }
    let operation = apply_id(&name, &arguments);
    let response = client.invoke(binding.clone(), name, arguments).await;
    // A size refusal occurs before queue admission, even if the binding changed meanwhile.
    let rejected_for_size = response
        .as_ref()
        .is_err_and(|error| error.is::<mcp::ArgumentsTooLarge>());
    if let (Err(e), false) = (binding.ensure_active(), rejected_for_size) {
        return if operation.is_some() {
            uncertain(operation)
        } else {
            error("permission_denied", e)
        };
    }
    match response {
        Ok(value) => Reply::Ok(value),
        Err(e) => {
            let (code, retryable) = mcp::local_tool_error(&e);
            if matches!(code, "unknown" | "response_too_large") && operation.is_some() {
                uncertain(operation)
            } else {
                Reply::Error {
                    code: code.into(),
                    message: e.to_string(),
                    operation_id: None,
                    retryable,
                }
            }
        }
    }
}

/// Do not infer the result of an apply that may already have reached the owner.
fn uncertain(operation_id: Option<String>) -> Reply {
    Reply::Error {
        code: "unknown".into(),
        message: mcp::APPLY_UNKNOWN.into(),
        operation_id,
        retryable: None,
    }
}

/// Refuse a request above the cap before allocating its body.
async fn read_request(stream: &mut UnixStream) -> Result<Request> {
    let len = stream.read_u32().await? as usize;
    ensure!(
        len <= REQUEST_ENVELOPE_BYTES,
        "request exceeds the frame budget"
    );
    let mut body = vec![0; len];
    stream.read_exact(&mut body).await?;
    Ok(serde_json::from_slice(&body)?)
}

/// Produce one bounded reply without replacing an ambiguous apply with a read error.
fn reply_bytes(reply: Reply, delivery: Delivery) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(&reply)?;
    if bytes.len() <= REPLY_BYTES {
        return Ok(bytes);
    }
    let failure = match (delivery, reply) {
        (Delivery::Apply(id), _) => uncertain(Some(id)),
        (Delivery::Observe, Reply::Ok(operation)) => Reply::Ok(mcp::bounded_receipt(operation)?),
        _ => error(
            "response_too_large",
            "response exceeds the budget; narrow the query",
        ),
    };
    Ok(serde_json::to_vec(&failure)?)
}

/// Write one framed local reply within the I/O deadline.
async fn write_reply(stream: &mut UnixStream, reply: Reply, delivery: Delivery) -> Result<()> {
    let bytes = reply_bytes(reply, delivery)?;
    timeout(IO, async {
        stream.write_u32(bytes.len() as u32).await?;
        stream.write_all(&bytes).await
    })
    .await??;
    Ok(())
}

/// Print the same result envelope on stdout for both success and failure.
pub(crate) fn cli(mut args: impl Iterator<Item = String>) -> Result<i32> {
    let reply = match client(&mut args) {
        Ok(reply) => reply,
        Err(reply) => reply,
    };
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &reply)?;
    writeln!(out)?;
    Ok(if matches!(reply, Reply::Ok(_)) { 0 } else { 1 })
}

/// Make one authenticated request without loading Station config, credentials or runtime state.
fn client(args: &mut impl Iterator<Item = String>) -> std::result::Result<Reply, Reply> {
    const USAGE: &str =
        "usage: moon-station agent [--socket PATH] discover | describe NAME | call NAME JSON";
    let usage = || error("usage", USAGE);
    let mut socket = Path::new(moon_core::station_api::SERVICE_SOCKET)
        .with_file_name(paths::STATION_LOCAL_AGENT_SOCKET_FILE);
    let mut command = args.next().ok_or_else(usage)?;
    if command == "--socket" {
        socket = args.next().map(PathBuf::from).ok_or_else(usage)?;
        command = args.next().ok_or_else(usage)?;
    }
    let request = match command.as_str() {
        "--help" | "-h" if args.next().is_none() => {
            return Ok(Reply::Ok(json!({"usage":USAGE,
            "start":"Run discover for the bound core, scopes and available operations; run describe NAME for arguments."})));
        }
        "discover" => Request::Discover,
        "describe" => Request::Describe {
            name: args.next().ok_or_else(usage)?,
        },
        "call" => {
            let name = args.next().ok_or_else(usage)?;
            let raw = args.next().ok_or_else(usage)?;
            if raw.len() > REQUEST_ENVELOPE_BYTES {
                return Err(error("invalid_request", "request exceeds the frame budget"));
            }
            let arguments =
                serde_json::from_str(&raw).map_err(|e| error("invalid_arguments", e))?;
            Request::Call { name, arguments }
        }
        _ => return Err(usage()),
    };
    if args.next().is_some() {
        return Err(usage());
    }
    let bytes = serde_json::to_vec(&request).map_err(|e| error("invalid_request", e))?;
    if bytes.len() > REQUEST_ENVELOPE_BYTES {
        return Err(error("invalid_request", "request exceeds the frame budget"));
    }
    let mut stream = StdStream::connect(&socket)
        .map_err(|e| error("transport", format!("connect {}: {e}", socket.display())))?;
    let io_error = |e: anyhow::Error| error("transport", e);
    stream
        .set_read_timeout(Some(IO))
        .map_err(|e| io_error(e.into()))?;
    stream
        .set_write_timeout(Some(IO))
        .map_err(|e| io_error(e.into()))?;
    match crate::api::read_frame_with_limit::<Reply>(&mut stream, REPLY_BYTES).map_err(io_error)? {
        Reply::Ok(value) if value["protocol"] == VERSION => {}
        Reply::Ok(_) => return Err(error("protocol", "incompatible Station agent protocol")),
        decline @ Reply::Error { .. } => return Ok(decline),
    }
    let result = stream
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .and_then(|()| stream.write_all(&bytes))
        .map_err(anyhow::Error::from)
        .and_then(|()| match &request {
            Request::Call { .. } => read_call_reply(&mut stream, IO),
            _ => crate::api::read_frame_with_limit(&mut stream, REPLY_BYTES),
        });
    match result {
        Ok(reply) => Ok(reply),
        Err(e) => Err(match request.apply_id() {
            Some(id) => uncertain(Some(id)),
            None => io_error(e),
        }),
    }
}

/// Shared tool stages govern when work completes. Once the reply starts, bound frame I/O.
fn read_call_reply(stream: &mut StdStream, frame_timeout: Duration) -> Result<Reply> {
    stream.set_read_timeout(None)?;
    let mut first = [0];
    stream.read_exact(&mut first)?;
    let tail = ReplyFrame {
        stream,
        deadline: Instant::now() + frame_timeout,
    };
    crate::api::read_frame_with_limit(&mut Read::chain(first.as_slice(), tail), REPLY_BYTES)
}

struct ReplyFrame<'a> {
    stream: &'a mut StdStream,
    deadline: Instant,
}

impl Read for ReplyFrame<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Station reply frame timed out",
            ));
        }
        self.stream.set_read_timeout(Some(remaining))?;
        self.stream.read(bytes)
    }
}

#[cfg(test)]
mod tests;
