//! The local channel's Unix socket, on Linux and macOS.

use std::io;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener as StdListener, UnixStream as StdStream};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use tokio::net::{UnixListener, UnixStream};

use super::Peer;

/// The user this process runs as.
pub(super) fn current_user() -> io::Result<Peer> {
    // SAFETY: `geteuid` takes no argument, touches no memory and cannot fail.
    Ok(Peer::Unix(unsafe { libc::geteuid() }))
}

/// The host's end: the socket, removed from its directory when the host lets go of it.
pub(super) struct Listener {
    listener: UnixListener,
    path: PathBuf,
}

/// One client's connection. The system keeps what was written to it readable after it is closed.
pub(super) struct Connection(pub UnixStream);

impl Connection {
    /// End a served connection.
    pub async fn finish(self) {}
}

impl Listener {
    /// Bind the socket in a directory only its owner writes. Needs a runtime in context.
    ///
    /// A peer may reach this socket without membership in the directory's group: the kernel's
    /// credentials, rather than the file's mode, decide who may make a request.
    pub fn bind(path: &Path, _peer: &Peer) -> Result<Self> {
        let listener = bind(path)?;
        listener.set_nonblocking(true)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))?;
        Ok(Self {
            listener: UnixListener::from_std(listener)?,
            path: path.to_owned(),
        })
    }

    /// The next connection and the user behind it; `None` when the kernel does not say who.
    pub async fn accept(&mut self) -> io::Result<(Connection, Option<Peer>)> {
        let (stream, _) = self.listener.accept().await?;
        let peer = stream.peer_cred().ok().map(|peer| Peer::Unix(peer.uid()));
        Ok((Connection(stream), peer))
    }

    /// Give the path up: its socket leaves the directory as this is dropped.
    pub async fn close(self) {}
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Replace only a stale socket in a protected directory.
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

/// Connect to a host. Whose socket it is follows from its path: the directory holding it is
/// writable by its owner alone.
pub(super) async fn connect(path: &Path) -> io::Result<UnixStream> {
    UnixStream::connect(path).await
}
