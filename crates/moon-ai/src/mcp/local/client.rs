//! The programs' end of the local channel: one request per connection, and the `agent` command.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::time::timeout;

use super::{
    IO, Program, REPLY_BYTES, Reply, Request, VERSION, error, platform, read_frame, uncertain,
};
use crate::mcp::REQUEST_ENVELOPE_BYTES;

/// The text Windows programs may put before UTF-8.
const BOM: &[u8] = b"\xEF\xBB\xBF";

/// Why a request got no reply.
pub(super) enum Failure {
    /// The host never received it: nothing was done, and repeating is safe.
    Unsent { code: &'static str, message: String },
    /// It was on its way, or delivered, when the connection broke: it may have run.
    Lost(anyhow::Error),
}

impl Failure {
    fn unsent(code: &'static str, message: impl ToString) -> Self {
        Self::Unsent {
            code,
            message: message.to_string(),
        }
    }
}

/// Make one authenticated request without loading the host's config, credentials or state.
///
/// A host that refuses this peer answers with its refusal in place of the greeting, and that is
/// the reply.
pub(super) async fn exchange<T: DeserializeOwned>(
    endpoint: &Path,
    request: &Request,
) -> std::result::Result<Reply<T>, Failure> {
    let body = serde_json::to_vec(request).map_err(|e| Failure::unsent("invalid_request", e))?;
    if body.len() > REQUEST_ENVELOPE_BYTES {
        return Err(Failure::unsent(
            "invalid_request",
            "request exceeds the frame budget",
        ));
    }
    let mut stream = timeout(IO, platform::connect(endpoint))
        .await
        .unwrap_or_else(|_| Err(std::io::ErrorKind::TimedOut.into()))
        .map_err(|e| Failure::unsent("transport", unopened(&e)))?;
    let greeting = timeout(IO, read_frame(&mut stream, REPLY_BYTES))
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("timed out waiting for the greeting")))
        .and_then(|frame| Ok(serde_json::from_slice::<Reply>(&frame)?))
        .map_err(|e| Failure::unsent("transport", e))?;
    match greeting {
        Reply::Ok(value) if value["protocol"] == VERSION => {}
        Reply::Ok(_) => {
            return Err(Failure::unsent(
                "protocol",
                "incompatible Station agent protocol",
            ));
        }
        Reply::Error {
            code,
            message,
            operation_id,
            retryable,
        } => {
            return Ok(Reply::Error {
                code,
                message,
                operation_id,
                retryable,
            });
        }
    }
    let reply = async {
        timeout(IO, async {
            stream.write_u32(body.len() as u32).await?;
            stream.write_all(&body).await?;
            stream.flush().await
        })
        .await??;
        let frame = match request {
            // Shared tool stages govern when the work completes.
            Request::Call { .. } | Request::Mcp { .. } => {
                read_reply(&mut stream, request.reply_limit(), IO).await?
            }
            _ => timeout(IO, read_frame(&mut stream, request.reply_limit())).await??,
        };
        anyhow::Ok(serde_json::from_slice(&frame)?)
    };
    reply.await.map_err(Failure::Lost)
}

/// Why the channel did not open. Its name holds the user's identifier on Windows and may hold a
/// folder of theirs elsewhere, and this text reaches a chat with a third party: it names neither.
fn unopened(error: &std::io::Error) -> String {
    use std::io::ErrorKind;
    let why = match (error.kind(), error.raw_os_error()) {
        (ErrorKind::NotFound | ErrorKind::ConnectionRefused, _) => "nothing listens on it".into(),
        (ErrorKind::PermissionDenied, _) => "it is not open to this user".into(),
        (ErrorKind::TimedOut, _) => "it did not answer in time".into(),
        (_, Some(code)) => format!("system error {code}"),
        // Our own words, such as a name that is no channel.
        (_, None) => error.to_string(),
    };
    format!("the local channel did not open: {why}")
}

/// Wait for a reply to start for as long as it takes, then bound the rest of its frame.
pub(super) async fn read_reply(
    stream: &mut (impl AsyncRead + Unpin),
    limit: usize,
    frame: Duration,
) -> Result<Vec<u8>> {
    let first = [stream.read_u8().await?];
    let mut whole = AsyncReadExt::chain(first.as_slice(), stream);
    timeout(frame, read_frame(&mut whole, limit))
        .await
        .context("the reply stopped halfway")?
}

/// `agent [--socket PATH] …`: one command, its result envelope on stdout for both success and
/// failure.
///
/// Returns:
///     The process exit code.
pub fn agent(program: &Program, mut args: impl Iterator<Item = String>) -> Result<i32> {
    let reply = match run(program, &mut args, std::io::stdin()) {
        Ok(reply) | Err(reply) => reply,
    };
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, &reply)?;
    writeln!(out)?;
    Ok(if matches!(reply, Reply::Ok(_)) { 0 } else { 1 })
}

/// Parse the command line and make its one request.
fn run(
    program: &Program,
    args: &mut impl Iterator<Item = String>,
    stdin: impl Read,
) -> std::result::Result<Reply, Reply> {
    let usage_text = format!(
        "usage: {} agent [--socket PATH] discover | describe NAME | call NAME JSON | call NAME - < arguments.json",
        program.name
    );
    let usage = || error("usage", &usage_text);
    let mut socket = program.endpoint.clone();
    let mut command = args.next().ok_or_else(usage)?;
    if command == "--socket" {
        socket = args.next().map(PathBuf::from).ok_or_else(usage)?;
        command = args.next().ok_or_else(usage)?;
    }
    let request = match command.as_str() {
        "--help" | "-h" if args.next().is_none() => {
            return Ok(Reply::Ok(json!({"usage":usage_text,
            "start":"Run discover for the bound core, scopes and available operations; run describe NAME for arguments."})));
        }
        "discover" => Request::Discover,
        "describe" => Request::Describe {
            name: args.next().ok_or_else(usage)?,
        },
        "call" => {
            let name = args.next().ok_or_else(usage)?;
            let raw = args.next().ok_or_else(usage)?;
            if args.next().is_some() {
                return Err(usage());
            }
            let arguments = if raw == "-" {
                stdin_arguments(stdin).map_err(|e| error("invalid_arguments", format!("{e:#}")))?
            } else {
                if raw.len() > REQUEST_ENVELOPE_BYTES {
                    return Err(error("invalid_request", "request exceeds the frame budget"));
                }
                serde_json::from_str(&raw).map_err(|e| error("invalid_arguments", e))?
            };
            Request::Call { name, arguments }
        }
        _ => return Err(usage()),
    };
    if args.next().is_some() {
        return Err(usage());
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| error("transport", e))?;
    runtime
        .block_on(exchange(&socket, &request))
        .map_err(|failure| match failure {
            Failure::Unsent { code, message } => error(code, message),
            Failure::Lost(e) => match request.apply_id() {
                Some(id) => uncertain(Some(id)),
                None => error("transport", e),
            },
        })
}

/// Arguments from stdin, for a shell that does not pass JSON whole: Windows PowerShell 5.1 strips
/// the quotes of an argument, and may put a byte order mark before text it pipes.
pub(super) fn stdin_arguments(stdin: impl Read) -> Result<Value> {
    let mut raw = Vec::new();
    stdin
        .take((REQUEST_ENVELOPE_BYTES + 2 * BOM.len() + 1) as u64)
        .read_to_end(&mut raw)?;
    let json = without_bom(&raw);
    ensure!(
        json.len() <= REQUEST_ENVELOPE_BYTES,
        "request exceeds the frame budget"
    );
    serde_json::from_slice(json).context("the arguments on stdin are not UTF-8 JSON")
}

/// The text after its UTF-8 byte order marks. Windows PowerShell 5.1 pipes one by itself and a
/// second one when its `$OutputEncoding` writes one too.
pub(super) fn without_bom(mut raw: &[u8]) -> &[u8] {
    while let Some(rest) = raw.strip_prefix(BOM) {
        raw = rest;
    }
    raw
}
