//! `mcp-stdio`: the MCP server an AI client starts as a program, carried over the local channel.
//!
//! It holds no tool, schema or rule. Each JSON-RPC line of stdin goes to the host as it is, on a
//! connection of its own, and the host's answer goes to stdout as it came. Stdout carries nothing
//! else; stderr names the methods that failed and why, never their arguments.
//!
//! **The host may be away** — not started yet, restarting, closed. The client must not notice by
//! losing the server: Claude Code marks a stdio server whose `initialize` failed, or that exited,
//! as failed and does not start it again by itself (code.claude.com/docs/en/mcp, and seen on
//! 2.1.332). So while the host is away the adapter answers `initialize` and `ping` itself, with the
//! same server identity built into this program, and every other request with an error naming the
//! cause. That one `initialize` also announces `listChanged`: once the host answers, the adapter
//! says that the lists changed, and the client reads the tools without being restarted. The probe
//! Claude Code sends before it, `server/discover`, is failed like any request on purpose: the
//! client then falls back to `initialize`, the one session form in which a server may announce a
//! changed list unasked.
//!
//! **A request is sent once.** One that did not reach the host says so, and the client may repeat
//! it. One whose answer was lost may have run: an apply is answered with its operation ID and an
//! unknown outcome, exactly as the host reports one. Closing stdin ends this adapter alone; what the
//! host already took runs on.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, bail};
use axum::body::Body;
use serde_json::value::RawValue;
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::client::{Failure, exchange, without_bom};
use super::{Program, Reply, Request};
use crate::mcp::{Host, Shared, auth, http, tools};

/// Requests carried at once; the next line waits in stdin. Half of what the host answers at once,
/// so one client leaves room for another.
const IN_FLIGHT: usize = 8;
/// The longest line read: four times what the host takes, since a client may escape every
/// character that travels on as plain UTF-8.
const LINE_BYTES: usize = 4 * crate::mcp::REQUEST_ENVELOPE_BYTES;
/// How often a host that was away is looked for, while a client waits for its tools.
const WATCH: Duration = Duration::from_secs(2);
/// How long requests already read may finish after stdin closed.
const DRAIN: Duration = Duration::from_secs(30);

/// JSON-RPC's own codes.
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const INTERNAL_ERROR: i64 = -32603;

/// `mcp-stdio [--socket PATH]`: serve one AI client until it closes stdin.
///
/// Returns:
///     The process exit code. The caller exits with it at once: a read of stdin may still be
///     waiting on its own thread.
pub fn mcp_stdio(program: &Program, mut args: impl Iterator<Item = String>) -> Result<i32> {
    let mut endpoint = program.endpoint.clone();
    while let Some(arg) = args.next() {
        match (arg.as_str(), args.next()) {
            ("--socket", Some(path)) => endpoint = PathBuf::from(path),
            _ => bail!("usage: {} mcp-stdio [--socket PATH]", program.name),
        }
    }
    let adapter = Adapter::new(endpoint, program);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let served =
        runtime.block_on(adapter.serve(BufReader::new(tokio::io::stdin()), tokio::io::stdout()));
    runtime.shutdown_background();
    // A closed stdout is the client's way out as much as a closed stdin.
    if let Err(e) = served {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "mcp-stdio: {e}");
    }
    Ok(0)
}

/// One AI client's session: where its host is, and what the adapter told it on the host's behalf.
pub(super) struct Adapter {
    endpoint: PathBuf,
    absent: &'static str,
    outdated: &'static str,
    about: &'static str,
    /// `clientInfo.name`, sent with every message for the host's display.
    client: Mutex<Option<String>>,
    /// The adapter answered `initialize` itself, so the client expects `list_changed`.
    stood_in: AtomicBool,
    /// Such a client was refused something since the host was last seen.
    owed: AtomicBool,
    away: Notify,
}

impl Adapter {
    pub(super) fn new(endpoint: PathBuf, program: &Program) -> Arc<Self> {
        Arc::new(Self {
            endpoint,
            absent: program.absent,
            outdated: program.outdated,
            about: program.about,
            client: Mutex::default(),
            stood_in: AtomicBool::new(false),
            owed: AtomicBool::new(false),
            away: Notify::new(),
        })
    }

    /// Carry messages until stdin closes and what was read is answered, or stdout closes.
    pub(super) async fn serve(
        self: &Arc<Self>,
        input: impl AsyncBufRead + Unpin,
        mut output: impl AsyncWrite + Unpin,
    ) -> std::io::Result<()> {
        let (answers, mut outgoing) = mpsc::channel::<String>(IN_FLIGHT);
        // One writer, so that lines never mix. It ends when every sender is gone.
        let writing = async move {
            while let Some(mut line) = outgoing.recv().await {
                line.push('\n');
                output.write_all(line.as_bytes()).await?;
                output.flush().await?;
            }
            Ok(())
        };
        tokio::pin!(writing);
        tokio::select! {
            // Only a closed stdout ends it while requests are still read: nobody is left to answer.
            written = &mut writing => written,
            read = self.read(input, answers) => writing.await.and(read),
        }
    }

    /// Read lines and carry each on a task of its own, so a slow answer holds up no other.
    async fn read(
        self: &Arc<Self>,
        mut input: impl AsyncBufRead + Unpin,
        answers: mpsc::Sender<String>,
    ) -> std::io::Result<()> {
        let mut watch = JoinSet::new();
        watch.spawn(self.clone().watch(answers.clone()));
        let mut work = JoinSet::new();
        let mut line = Vec::new();
        loop {
            while work.try_join_next().is_some() {}
            while work.len() >= IN_FLIGHT {
                work.join_next().await;
            }
            let message = match next_line(&mut input, &mut line).await? {
                Line::End => break,
                Line::TooLong => Err((INVALID_REQUEST, "the line is longer than any request")),
                Line::Whole => match parse(&line) {
                    None => continue,
                    Some(message) => message,
                },
            };
            match message {
                Ok(message) => {
                    self.remember_client(&message);
                    let (adapter, answers) = (self.clone(), answers.clone());
                    work.spawn(async move {
                        if let Some(answer) = adapter.carry(message).await {
                            let _ = answers.send(answer).await;
                        }
                    });
                }
                Err((code, text)) => {
                    let _ = answers.send(failed(&Value::Null, code, text)).await;
                }
            }
        }
        let finishing = async { while work.join_next().await.is_some() {} };
        let _ = tokio::time::timeout(DRAIN, finishing).await;
        Ok(())
    }

    /// Keep the name the client gives itself: in `initialize`, or on every request of the protocol
    /// versions that have none.
    fn remember_client(&self, message: &Value) {
        let params = &message["params"];
        let info = match &params["clientInfo"] {
            Value::Null => &params["_meta"]["io.modelcontextprotocol/clientInfo"],
            info => info,
        };
        if let Some(name) = info["name"].as_str() {
            *self.client.lock().unwrap_or_else(|e| e.into_inner()) = Some(name.to_owned());
        }
    }

    /// Carry one message and return the line to write; `None` where no answer is due.
    async fn carry(&self, message: Value) -> Option<String> {
        let client = self
            .client
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let request = Request::Mcp { message, client };
        let reply = exchange::<Box<RawValue>>(&self.endpoint, &request).await;
        let Request::Mcp { message, .. } = request else {
            return None;
        };
        let due = !message["id"].is_null();
        let (code, text) = match reply {
            Ok(Reply::Ok(answer)) => {
                if message["method"] == "initialize" {
                    self.stood_in.store(false, Ordering::Release);
                }
                return due.then(|| answer.get().to_owned());
            }
            Ok(Reply::Error { code, message, .. }) => (
                INTERNAL_ERROR,
                // What a host from before this operation says about its name.
                if code == "invalid_request" && message.starts_with("unknown variant") {
                    self.outdated.to_owned()
                } else {
                    format!("The request was refused and did not run: {message}.")
                },
            ),
            Err(Failure::Unsent { code, message }) => match code {
                "invalid_request" => (INVALID_REQUEST, format!("Nothing was sent: {message}.")),
                "protocol" => (INTERNAL_ERROR, self.outdated.to_owned()),
                _ => (
                    INTERNAL_ERROR,
                    format!(
                        "{} Nothing was sent; the next request tries again. ({message})",
                        self.absent
                    ),
                ),
            },
            Err(Failure::Lost(e)) => {
                if let Some(answer) = tools::lost_answer(&message) {
                    complain(&message, &format!("the answer was lost: {e:#}"));
                    return Some(answer.to_string());
                }
                (
                    INTERNAL_ERROR,
                    format!(
                        "The connection broke before the answer came, so the request may have run. Check its effect before repeating it. ({e:#})"
                    ),
                )
            }
        };
        complain(&message, &text);
        if let Some(answer) = self.stand_in(&message).await {
            return due.then(|| answer.to_string());
        }
        if self.stood_in.load(Ordering::Acquire) {
            self.owe();
        }
        due.then(|| failed(&message["id"], code, &text))
    }

    /// The answer an absent host's adapter gives by itself: who the server is, and that the
    /// connection lives. `None` for every other method.
    async fn stand_in(&self, message: &Value) -> Option<Value> {
        let initialize = message["method"] == "initialize";
        if !initialize && message["method"] != "ping" {
            return None;
        }
        // The host's own service with no caller attached: it can say nothing about any core.
        let mut host = Host::station();
        host.words.about = self.about;
        let (shared, _calls) = Shared::hosted(
            String::new(),
            auth::Auth::inactive(),
            Default::default(),
            host,
        );
        let service = http::in_process_service(shared, CancellationToken::new());
        let request = http::in_process_request(message, []).ok()?;
        let body = Body::new(service.handle(request).await.into_body());
        let body = axum::body::to_bytes(body, http::MAX_ANSWER_BYTES)
            .await
            .ok()?;
        let mut answer: Value = serde_json::from_slice(&body).ok()?;
        if let (true, Some(result)) = (initialize, answer.get_mut("result")) {
            for list in LISTS {
                result["capabilities"][list]["listChanged"] = json!(true);
            }
            self.stood_in.store(true, Ordering::Release);
            self.owe();
        }
        Some(answer)
    }

    /// The client was told something else than the host would have said: look for the host.
    fn owe(&self) {
        self.owed.store(true, Ordering::Release);
        self.away.notify_one();
    }

    /// Wait for an absent host to answer, then tell the client to read the lists it missed.
    async fn watch(self: Arc<Self>, answers: mpsc::Sender<String>) {
        loop {
            self.away.notified().await;
            while self.owed.load(Ordering::Acquire) {
                tokio::time::sleep(WATCH).await;
                // A whole message rather than a connection: a host too old for this operation, or
                // one that refuses this user, has nothing to list either.
                let ping = Request::Mcp {
                    message: json!({"jsonrpc":"2.0","id":0,"method":"ping"}),
                    client: None,
                };
                // Cleared before asking: what the client is refused meanwhile is owed anew.
                self.owed.store(false, Ordering::Release);
                let reply = exchange::<Box<RawValue>>(&self.endpoint, &ping).await;
                if !matches!(reply, Ok(Reply::Ok(_))) {
                    self.owed.store(true, Ordering::Release);
                    continue;
                }
                for list in LISTS {
                    let changed = format!("notifications/{list}/list_changed");
                    let note = json!({"jsonrpc":"2.0","method":changed}).to_string();
                    let _ = answers.send(note).await;
                }
            }
        }
    }
}

/// The lists the server offers, by their capability names.
const LISTS: [&str; 2] = ["tools", "resources"];

/// What one read of stdin came to.
enum Line {
    Whole,
    TooLong,
    End,
}

/// Read one line into `line`, its end dropped. One over [`LINE_BYTES`] is read to its end and not
/// kept.
async fn next_line(
    input: &mut (impl AsyncBufRead + Unpin),
    line: &mut Vec<u8>,
) -> std::io::Result<Line> {
    line.clear();
    let mut too_long = false;
    loop {
        let chunk = input.fill_buf().await?;
        if chunk.is_empty() {
            return Ok(match (too_long, line.is_empty()) {
                (true, _) => Line::TooLong,
                (false, true) => Line::End,
                (false, false) => Line::Whole,
            });
        }
        let end = chunk.iter().position(|byte| *byte == b'\n');
        let part = &chunk[..end.unwrap_or(chunk.len())];
        too_long |= line.len() + part.len() > LINE_BYTES;
        if !too_long {
            line.extend_from_slice(part);
        }
        let used = end.map_or(chunk.len(), |at| at + 1);
        input.consume(used);
        if end.is_some() {
            return Ok(if too_long { Line::TooLong } else { Line::Whole });
        }
    }
}

/// One line as a JSON-RPC message; `None` for an empty one.
fn parse(line: &[u8]) -> Option<std::result::Result<Value, (i64, &'static str)>> {
    let line = without_bom(line).trim_ascii();
    if line.is_empty() {
        return None;
    }
    Some(match serde_json::from_slice::<Value>(line) {
        Ok(message) if message.is_object() => Ok(message),
        Ok(_) => Err((INVALID_REQUEST, "one JSON-RPC message per line, no batches")),
        Err(_) => Err((PARSE_ERROR, "the line is not UTF-8 JSON")),
    })
}

/// A JSON-RPC failure of the adapter's own.
fn failed(id: &Value, code: i64, text: &str) -> String {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":text}}).to_string()
}

/// One line on stderr: the protocol method and why it failed. A client may have closed stderr.
fn complain(message: &Value, text: &str) {
    use std::io::Write;
    let method: String = message["method"]
        .as_str()
        .unwrap_or("a message without a method")
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    let _ = writeln!(std::io::stderr(), "mcp-stdio: {method}: {text}");
}
