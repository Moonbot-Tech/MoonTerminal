//! The local channel: AI clients on the host's own computer, with no HTTP, OAuth or open port.
//!
//! A Unix socket on Linux and macOS, a named pipe on Windows. The host opens it for one operating
//! system user ([`Peer`]) and lends that user's [`super::LocalAccess`]; the system names the caller
//! of every connection, and the host decides nothing by what a caller says of itself.
//!
//! One connection carries one request: the host greets a verified peer with the protocol version,
//! reads one length-framed request and writes one reply. Programs use it three ways:
//!
//! - `discover`, `describe`, `call`: the command line ([`agent`]), one JSON record per run;
//! - `mcp`: one JSON-RPC message, answered by the very service that answers the HTTPS clients and
//!   the OpenAI tunnel, with this caller attached. [`mcp_stdio`] carries an AI client's stdin and
//!   stdout over it and knows nothing about the tools.

mod client;
mod server;
mod stdio;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
use windows as platform;

pub use client::agent;
pub use server::{ClientSeen, LocalServer};
pub use stdio::mcp_stdio;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::{ActionIdentity, RESPONSE_BUDGET, http, tools};

const VERSION: u32 = 1;
/// `{"ok":…}` around a result.
const OK_WRAPPER: usize = 7;
// The two transports share the structured response budget.
const REPLY_BYTES: usize = RESPONSE_BUDGET + OK_WRAPPER;
/// An MCP answer carries a tool's result twice, so it has the tunnel's bound rather than the CLI's.
const MCP_REPLY_BYTES: usize = http::MAX_ANSWER_BYTES + OK_WRAPPER;
/// How long one frame may take once its sender has started, and how long a peer may keep silent
/// where nothing but the frame is awaited.
const IO: Duration = Duration::from_secs(5);
/// How long a closed channel may take to let its name go, and hold up the thread that dropped it.
const CLOSING: Duration = Duration::from_secs(1);

/// An operating system user, as the system itself names the other end of a connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Peer {
    /// The numeric user ID on Linux and macOS.
    Unix(u32),
    /// The user's security identifier (`S-1-5-…`) on Windows.
    Windows(String),
}

impl Peer {
    /// The user this process runs as.
    pub fn current() -> std::io::Result<Self> {
        platform::current_user()
    }

    /// The namespace this user's operations live in, apart from every MCP grant.
    pub fn identity(&self) -> ActionIdentity {
        match self {
            Self::Unix(uid) => ActionIdentity::Unix(*uid),
            Self::Windows(sid) => ActionIdentity::Windows(sid.clone()),
        }
    }
}

/// How a program names and reaches its host on the command line.
pub struct Program {
    /// The executable, as the usage text spells it.
    pub name: &'static str,
    /// The channel used without `--socket`.
    pub endpoint: PathBuf,
    /// What to tell the user when nothing answers there.
    pub absent: &'static str,
    /// What to tell the user when the host is too old for `mcp-stdio`.
    pub outdated: &'static str,
    /// What the host says of itself, for `mcp-stdio` to introduce it with while it is away.
    pub about: &'static str,
}

/// The small local request protocol. Control API programs do not use this request type.
#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Discover,
    Describe {
        name: String,
    },
    Call {
        name: String,
        arguments: Value,
    },
    /// One JSON-RPC message of an AI client, and the name that client gave itself.
    Mcp {
        message: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client: Option<String>,
    },
}

impl Request {
    /// Identify applies before I/O, so a client can recover the same handle on transport loss.
    fn apply_id(&self) -> Option<String> {
        match self {
            Self::Call { name, arguments } => tools::apply_id(name, arguments),
            _ => None,
        }
    }

    /// The largest reply this request may get.
    fn reply_limit(&self) -> usize {
        match self {
            Self::Mcp { .. } => MCP_REPLY_BYTES,
            _ => REPLY_BYTES,
        }
    }
}

/// One command result or a machine-readable failure on the local wire and CLI.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Reply<T = Value> {
    Ok(T),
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

/// Do not infer the result of an apply that may already have reached the owner.
fn uncertain(operation_id: Option<String>) -> Reply {
    Reply::Error {
        code: "unknown".into(),
        message: tools::APPLY_UNKNOWN.into(),
        operation_id,
        retryable: None,
    }
}

/// Read one frame: a big-endian `u32` length, then that many bytes. A length over `limit` is
/// refused before its body is allocated.
async fn read_frame(stream: &mut (impl AsyncRead + Unpin), limit: usize) -> Result<Vec<u8>> {
    let len = stream.read_u32().await? as usize;
    ensure!(len <= limit, "a frame of {len} bytes");
    let mut body = vec![0; len];
    stream.read_exact(&mut body).await?;
    Ok(body)
}

/// Write one frame within the I/O deadline.
async fn write_frame(stream: &mut (impl AsyncWrite + Unpin), body: &[u8]) -> Result<()> {
    tokio::time::timeout(IO, async {
        stream.write_u32(body.len() as u32).await?;
        stream.write_all(body).await?;
        stream.flush().await
    })
    .await??;
    Ok(())
}

#[cfg(test)]
mod tests;
