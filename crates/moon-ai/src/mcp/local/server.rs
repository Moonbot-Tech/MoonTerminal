//! The host's end of the local channel: who may ask, and how each request is answered.

use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use anyhow::{Result, ensure};
use axum::body::Body;
use axum::http::{HeaderName, HeaderValue};
use base64::{Engine, engine::general_purpose::STANDARD};
use moon_core::station_api::mcp::{CoreAccess, Scope};
use rmcp::model::Tool;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::task::JoinSet;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use super::{
    CLOSING, IO, OK_WRAPPER, Peer, REPLY_BYTES, Reply, Request, VERSION, error, platform,
    uncertain, write_frame,
};
use crate::mcp::bridge::Journal;
use crate::mcp::{
    Caller, LocalAccess, LocalClient, REQUEST_ENVELOPE_BYTES, TOOL_ARGUMENT_BYTES, auth, http,
    tools,
};

/// Connections answered at once; more wait for their greeting.
const MAX_EXCHANGES: usize = 16;
/// Pause after a failed `accept`, so a persistent failure (descriptor exhaustion) cannot spin.
const ACCEPT_RETRY: Duration = Duration::from_secs(1);
/// Client names remembered, the longest unheard one leaving first.
const CLIENTS: usize = 8;
/// Characters of a client's own name kept for display.
const CLIENT_NAME: usize = 64;

/// An AI client the channel answered, under the name it gave itself.
///
/// For display alone: any program may call itself anything, and the name grants nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientSeen {
    /// `clientInfo.name`, such as `claude-code`.
    pub name: String,
    /// When it was last answered, in Unix milliseconds.
    pub seen_ms: i64,
    /// When a tool that answers from the cores last succeeded for it; `None` before the first.
    pub read_ms: Option<i64>,
}

/// The channel, open until dropped. Requests run on its own thread and reach the host's session
/// owner only through the shared tool queue.
pub struct LocalServer {
    seen: Arc<Mutex<Vec<ClientSeen>>>,
    stop: CancellationToken,
    closed: mpsc::Receiver<()>,
}

impl LocalServer {
    /// Open the channel before returning, so a name already taken is the caller's error to report.
    ///
    /// Args:
    ///     path: The socket in a directory only its owner writes, or the pipe's full name.
    ///     peer: The one user who may connect.
    ///     access: What that user may do; asked again at every request.
    ///     client: The way into the shared tools.
    pub fn start(
        path: &Path,
        peer: Peer,
        access: Arc<dyn LocalAccess>,
        client: LocalClient,
    ) -> Result<Self> {
        let path = path.to_owned();
        let stop = CancellationToken::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let host = Arc::new(Host {
            peer,
            access,
            service: http::in_process_service(client.0.clone(), stop.clone()),
            client,
            seen: seen.clone(),
        });
        let caller = host.clone();
        let stopping = stop.clone();
        let (opening, opened) = mpsc::channel();
        let (closing, closed) = mpsc::channel();
        // The thread builds the runtime and ends it, whatever fails: a caller may stand in a
        // runtime of its own, where dropping another one panics.
        std::thread::Builder::new()
            .name("local-agent".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(e) => {
                        let _ = opening.send(Err(e.into()));
                        return;
                    }
                };
                runtime.block_on(async {
                    match platform::Listener::bind(&path, &host.peer) {
                        Ok(listener) => {
                            let _ = opening.send(Ok(()));
                            serve(listener, host, stopping).await;
                        }
                        Err(e) => {
                            let _ = opening.send(Err(e));
                        }
                    }
                });
                drop(closing);
                runtime.shutdown_timeout(IO);
            })?;
        opened.recv()??;
        // The orders this caller placed before the host restarted are followed on from its journal.
        if let Ok(mut journals) = caller.client.0.journals.lock() {
            journals.push(Journal::Caller(caller.access.clone()));
        }
        Ok(Self { seen, stop, closed })
    }

    /// The AI clients answered since the channel opened, the latest first.
    pub fn clients(&self) -> Vec<ClientSeen> {
        self.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl Drop for LocalServer {
    /// Close the endpoint and cut the exchanges under way, on Windows with what a client has not yet
    /// read of its reply; on return the name is free for the next start.
    ///
    /// Waits for no client and no answer, only for the channel's thread to run, and not past
    /// [`CLOSING`]: a window's thread may drop this. Past that the thread closes the endpoint by
    /// itself, and a start before it did finds the name taken.
    fn drop(&mut self) {
        self.stop.cancel();
        let _ = self.closed.recv_timeout(CLOSING);
    }
}

/// What every connection is answered with.
struct Host {
    peer: Peer,
    access: Arc<dyn LocalAccess>,
    client: LocalClient,
    service: http::InProcessService,
    seen: Arc<Mutex<Vec<ClientSeen>>>,
}

/// Bound concurrent exchanges. The session owner still serializes tool admission.
async fn serve(mut listener: platform::Listener, host: Arc<Host>, stop: CancellationToken) {
    let mut exchanges = JoinSet::new();
    loop {
        tokio::select! {
            () = stop.cancelled() => break,
            _ = exchanges.join_next(), if !exchanges.is_empty() => {},
            incoming = listener.accept(), if exchanges.len() < MAX_EXCHANGES => match incoming {
                Ok((mut stream, peer)) => {
                    let host = host.clone();
                    exchanges.spawn(async move {
                        let _ = exchange(&mut stream.0, peer, &host).await;
                        stream.finish().await;
                    });
                }
                // One failed accept is about that connection or a passing shortage, not the
                // channel: ending here would retire the agent until the host restarts.
                Err(e) => {
                    log::warn!("local agent accept failed: {e}");
                    tokio::select! {
                        () = stop.cancelled() => break,
                        () = tokio::time::sleep(ACCEPT_RETRY) => {}
                    }
                }
            },
        }
    }
    exchanges.shutdown().await;
    listener.close().await;
}

/// Authenticate before reading a frame, then dispatch once or return a bounded refusal.
async fn exchange(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    peer: Option<Peer>,
    host: &Host,
) -> Result<()> {
    if peer.as_ref() != Some(&host.peer) || host.readable().is_err() {
        let refusal = error("permission_denied", host.client.0.host.words.refused);
        return write_reply(stream, refusal, Delivery::Read).await;
    }
    let greeting = Reply::Ok(json!({"protocol":VERSION}));
    write_reply(stream, greeting, Delivery::Read).await?;
    let request = match timeout(IO, read_request(stream)).await {
        Ok(Ok(request)) => request,
        Ok(Err(e)) => {
            return write_reply(stream, error("invalid_request", e), Delivery::Read).await;
        }
        Err(_) => {
            let late = error("timeout", "timed out reading the request");
            return write_reply(stream, late, Delivery::Read).await;
        }
    };
    let access = match host.readable() {
        Ok(access) => access,
        Err(e) => {
            return write_reply(stream, error("permission_denied", e), Delivery::Read).await;
        }
    };
    let delivery = Delivery::of(&request);
    let reply = match request {
        Request::Discover => Reply::Ok(discovery(&access, host.client.0.host.sets.is_some())),
        Request::Describe { name } => match lookup(&name, tools::can_act(&access)) {
            Ok(tool) => Reply::Ok(
                json!({"name":tool.name,"description":tool.description,"arguments":tool.input_schema}),
            ),
            Err(reply) => reply,
        },
        Request::Call { name, arguments } => {
            host.execute(name, arguments, tools::can_act(&access)).await
        }
        Request::Mcp { message, client } => {
            let answer = host.answer(&message, client.as_deref()).await;
            return write_frame(stream, &answer).await;
        }
    };
    write_reply(stream, reply, delivery).await
}

/// The caller's cores and scopes. The single-core fields are kept for existing clients.
fn discovery(access: &[CoreAccess], has_sets: bool) -> Value {
    let cores: Vec<_> = access
        .iter()
        .map(|entry| json!({"core":entry.core.to_string(),"scopes":entry.scopes}))
        .collect();
    let mut result = json!({
        "access":cores,
        "request_bytes":REQUEST_ENVELOPE_BYTES, "arguments_bytes":TOOL_ARGUMENT_BYTES,
        "reply_bytes":REPLY_BYTES,
        "operations":tools::visible_tools(has_sets, tools::can_act(access))
            .map(|tool| tool.name.as_ref()).collect::<Vec<_>>(),
    });
    if let [entry] = cores.as_slice() {
        result["core"] = entry["core"].clone();
        result["scopes"] = entry["scopes"].clone();
    }
    result
}

/// Return schema only for named operations available to this caller.
fn lookup(name: &str, can_act: bool) -> std::result::Result<&'static Tool, Reply> {
    if !tools::tool_available(name, can_act) {
        return Err(error(
            "permission_denied",
            "action requires a scope absent from this authorization",
        ));
    }
    // A tool this host has nothing for says so itself when it is called.
    tools::visible_tools(true, can_act)
        .find(|tool| tool.name == name)
        .ok_or_else(|| error("unknown_operation", "use discover for available operations"))
}

impl Host {
    /// The caller's live access, while it may still read anything at all.
    fn readable(&self) -> Result<Vec<CoreAccess>> {
        self.access.access(Scope::Read, &[])
    }

    /// The transport imposes its reply deadline and recovers the original handle on apply loss.
    async fn execute(&self, name: String, arguments: Value, can_act: bool) -> Reply {
        if let Err(reply) = lookup(&name, can_act) {
            return reply;
        }
        let operation = tools::apply_id(&name, &arguments);
        let response = self
            .client
            .invoke(self.access.clone(), name, arguments)
            .await;
        // A size refusal occurs before queue admission, even if the access changed meanwhile.
        let rejected_for_size = response
            .as_ref()
            .is_err_and(|error| error.is::<tools::ArgumentsTooLarge>());
        if let (Err(e), false) = (self.readable(), rejected_for_size) {
            return if operation.is_some() {
                uncertain(operation)
            } else {
                error("permission_denied", e)
            };
        }
        match response {
            Ok(value) => Reply::Ok(value),
            Err(e) => {
                let (code, retryable) = tools::local_tool_error(&e);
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

    /// One JSON-RPC message through the service every other MCP client is answered by.
    ///
    /// Returns:
    ///     The whole reply frame: the service's own bytes in the `ok` wrapper, `null` for a
    ///     notification.
    async fn answer(&self, message: &Value, client: Option<&str>) -> Vec<u8> {
        let mut request = match http::in_process_request(message, protocol_headers(message)) {
            Ok(request) => request,
            Err(e) => return gateway_error(message, &e.to_string()),
        };
        request
            .extensions_mut()
            .insert(Caller::Local(self.access.clone()));
        let response = self.service.handle(request).await;
        let body =
            match axum::body::to_bytes(Body::new(response.into_body()), http::MAX_ANSWER_BYTES)
                .await
            {
                Ok(body) => body,
                Err(_) => return lost(message),
            };
        if let Some(client) = client {
            self.note(client, reads_core(message, &body));
        }
        if message["id"].is_null() {
            return b"{\"ok\":null}".to_vec();
        }
        // What the service takes for a notification, though the message carries an id of some sort.
        if body.is_empty() {
            return gateway_error(message, "the message is no JSON-RPC request");
        }
        // The service explains a message it cannot read at all in plain text, as HTTP does.
        if body.first() != Some(&b'{') {
            return gateway_error(message, &String::from_utf8_lossy(&body));
        }
        let mut frame = Vec::with_capacity(body.len() + OK_WRAPPER);
        frame.extend_from_slice(b"{\"ok\":");
        frame.extend_from_slice(&body);
        frame.push(b'}');
        frame
    }

    /// Remember who was answered, under a name cut to what a page can show.
    fn note(&self, client: &str, read: bool) {
        let name: String = client
            .chars()
            .filter(|c| !c.is_control())
            .take(CLIENT_NAME)
            .collect();
        let now = auth::now();
        let mut seen = self
            .seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let known = seen.iter().position(|entry| entry.name == name);
        let read_ms = known.and_then(|at| seen.remove(at).read_ms);
        seen.insert(
            0,
            ClientSeen {
                name,
                seen_ms: now,
                read_ms: if read { Some(now) } else { read_ms },
            },
        );
        seen.truncate(CLIENTS);
    }
}

/// The headers an HTTP client derives from its own message when the message names its protocol
/// version. Over stdio there are none, and the service checks them against the message.
fn protocol_headers(message: &Value) -> Vec<(HeaderName, HeaderValue)> {
    let params = &message["params"];
    let version = &params["_meta"]["io.modelcontextprotocol/protocolVersion"];
    let (Some(version), Some(method)) = (version.as_str(), message["method"].as_str()) else {
        return Vec::new();
    };
    let mut headers = vec![
        ("mcp-protocol-version", version.to_owned()),
        ("mcp-method", method.to_owned()),
    ];
    let subject = ["name", "uri", "taskId"]
        .iter()
        .find_map(|key| params[*key].as_str());
    if let Some(subject) = subject {
        // Encoded whatever it holds, so a name that no header may carry still matches.
        headers.push((
            "mcp-name",
            format!("=?base64?{}?=", STANDARD.encode(subject)),
        ));
    }
    headers
        .into_iter()
        .filter_map(|(name, value)| {
            Some((
                HeaderName::from_static(name),
                HeaderValue::from_str(&value).ok()?,
            ))
        })
        .collect()
}

/// Whether `body` is a tool's successful answer from the cores.
fn reads_core(message: &Value, body: &[u8]) -> bool {
    #[derive(Deserialize)]
    struct Answer {
        result: Option<Outcome>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Outcome {
        is_error: Option<bool>,
    }
    message["method"] == "tools/call"
        && message["params"]["name"]
            .as_str()
            .is_some_and(tools::reads_core)
        && serde_json::from_slice::<Answer>(body)
            .ok()
            .and_then(|answer| answer.result)
            .is_some_and(|outcome| outcome.is_error != Some(true))
}

/// The frame for an answer that could not be read back in full.
fn lost(message: &Value) -> Vec<u8> {
    match tools::lost_answer(message) {
        Some(answer) => json!({"ok":answer}).to_string().into_bytes(),
        None => gateway_error(message, "the answer could not be read in full"),
    }
}

/// The frame for a message the service gave no JSON-RPC answer to.
fn gateway_error(message: &Value, text: &str) -> Vec<u8> {
    let id = &message["id"];
    let answer = if id.is_null() {
        Value::Null
    } else {
        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32600,"message":text}})
    };
    json!({"ok":answer}).to_string().into_bytes()
}

/// Delivery context needed when the full response cannot fit the local frame.
pub(super) enum Delivery {
    Read,
    Apply(String),
    Observe,
}

impl Delivery {
    /// Keep a receipt's known status even when its details exceed the reply limit.
    fn of(request: &Request) -> Self {
        if let Some(id) = request.apply_id() {
            return Self::Apply(id);
        }
        if matches!(request, Request::Call { name, .. } if name == "operation_get") {
            return Self::Observe;
        }
        Self::Read
    }
}

/// Refuse a request above the cap before allocating its body.
async fn read_request(stream: &mut (impl AsyncRead + Unpin)) -> Result<Request> {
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
pub(super) fn reply_bytes(reply: Reply, delivery: Delivery) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(&reply)?;
    if bytes.len() <= REPLY_BYTES {
        return Ok(bytes);
    }
    let failure = match (delivery, reply) {
        (Delivery::Apply(id), _) => uncertain(Some(id)),
        (Delivery::Observe, Reply::Ok(operation)) => Reply::Ok(tools::bounded_receipt(operation)?),
        _ => error(
            "response_too_large",
            "response exceeds the budget; narrow the query",
        ),
    };
    Ok(serde_json::to_vec(&failure)?)
}

/// Write one framed local reply within the I/O deadline.
async fn write_reply(
    stream: &mut (impl AsyncWrite + Unpin),
    reply: Reply,
    delivery: Delivery,
) -> Result<()> {
    write_frame(stream, &reply_bytes(reply, delivery)?).await
}
