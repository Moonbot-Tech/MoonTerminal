//! The local channel's named pipe, on Windows.
//!
//! Any program may create a pipe under any free name, so both ends check the other. The host takes
//! the name only as its first owner, lets in this computer's connections alone, names one user in
//! the pipe's access list and still asks the system who connected. The client asks the system who
//! owns the pipe it reached before it sends anything.

use std::ffi::{OsString, c_void};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use tokio::io::{copy, sink};
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use tokio::time::timeout;
use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_NO_DATA, ERROR_PIPE_BUSY, HANDLE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, RevertToSelf,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Pipes::{ImpersonateNamedPipeClient, WaitNamedPipeW};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken,
};

use super::{CLOSING, IO, Peer};

/// What every pipe on this computer is called by; a name elsewhere is a file or another computer.
const PIPES: &str = r"\\.\pipe\";
/// Pause before asking again for a pipe whose every instance is taken.
const BUSY_RETRY: Duration = Duration::from_millis(20);

/// A block the system allocated for us.
struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: the pointer came from a system call documented to be released by `LocalFree`.
        unsafe { LocalFree(self.0) };
    }
}

// SAFETY: the block is plain memory, written once by the system before we see it.
unsafe impl Send for Local {}

/// The user this process runs as.
pub(super) fn current_user() -> io::Result<Peer> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo-handle needs no closing, and `token` outlives the call.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
    // SAFETY: the call above succeeded, so the token is ours to close.
    token_user(&unsafe { OwnedHandle::from_raw_handle(token) })
}

/// The host's end: the pipe's access list and the instance the next client connects to.
pub(super) struct Listener {
    name: OsString,
    access: Local,
    next: Option<Connection>,
}

/// One instance of the pipe, cut off from its client when dropped.
///
/// The name is taken until every instance is closed, and the runtime closes one only once the
/// operations it began there have ended. Two of them wait for the client: a write it does not read,
/// and the read begun for one that connects while the instance is dropped. Cutting the client off
/// ends them all.
pub(super) struct Connection(pub NamedPipeServer);

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.0.disconnect();
    }
}

impl Connection {
    /// End a served connection: its client closes it once it has read the reply, which cutting it
    /// off earlier would destroy.
    pub async fn finish(mut self) {
        let _ = timeout(IO, copy(&mut self.0, &mut sink())).await;
    }
}

impl Listener {
    /// Take the pipe's name for `peer`, the one user who may open it. Needs a runtime in context.
    pub fn bind(path: &Path, peer: &Peer) -> Result<Self> {
        ensure_pipe(path)?;
        let Peer::Windows(sid) = peer else {
            bail!("a pipe belongs to a Windows user");
        };
        // Owned by the user and open to nobody else; `P` keeps inherited entries out.
        let sddl = wide(&format!("O:{sid}D:P(A;;GA;;;{sid})"));
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: `sddl` ends with NUL and both pointers outlive the call.
        check(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        })
        .context("describe the pipe's access")?;
        let mut listener = Self {
            name: path.into(),
            access: Local(descriptor),
            next: None,
        };
        // The first instance fails where the name is taken: whoever holds it would otherwise
        // receive part of our clients.
        listener.next = Some(
            listener
                .instance(true)
                .context("open the local agent pipe")?,
        );
        Ok(listener)
    }

    /// One more place for a client, under the same access list.
    fn instance(&self, first: bool) -> io::Result<Connection> {
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.access.0,
            bInheritHandle: 0,
        };
        // SAFETY: `attributes` and the descriptor it points to outlive the call.
        let pipe = unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(
                    &self.name,
                    (&raw mut attributes).cast::<c_void>(),
                )
        };
        pipe.map(Connection)
    }

    /// The next connection and the user behind it; `None` when the system does not say who.
    ///
    /// Safe to cancel: a client that connected meanwhile is found by the next call.
    pub async fn accept(&mut self) -> io::Result<(Connection, Option<Peer>)> {
        loop {
            let waiting = match &mut self.next {
                Some(waiting) => waiting,
                None => {
                    let waiting = self.instance(false)?;
                    self.next.insert(waiting)
                }
            };
            let connected = waiting.0.connect().await;
            // The replacement opens before this instance is handed over, so that the name never
            // goes free between two clients. Without one, the next call tries again.
            let taken = match self.instance(false) {
                Ok(waiting) => self.next.replace(waiting),
                Err(_) => self.next.take(),
            };
            match (connected, taken) {
                (Ok(()), Some(pipe)) => {
                    let peer = client_user(&pipe.0).ok();
                    return Ok((pipe, peer));
                }
                // That client has already left.
                (Err(e), _) if e.raw_os_error() == Some(ERROR_NO_DATA as i32) => {}
                (Err(e), _) => return Err(e),
                (Ok(()), None) => {}
            }
        }
    }

    /// Give the name up, once every connection is dropped: it is free on return, unless the system
    /// keeps it past [`CLOSING`].
    pub async fn close(self) {
        let name = wide(&self.name.to_string_lossy());
        drop(self);
        // The runtime closes an instance on the turn that hears its last operation has ended, and
        // one ended by a client's thread may be heard of a turn late. So the system is asked, which
        // alone knows. The end of the runtime would not do: whoever still has a handle to it keeps
        // the instances open.
        let closing = async {
            tokio::task::yield_now().await;
            while is_taken(&name) {
                tokio::task::yield_now().await;
            }
        };
        let _ = timeout(CLOSING, closing).await;
    }
}

/// Connect to a host that this process's own user runs.
pub(super) async fn connect(path: &Path) -> io::Result<NamedPipeClient> {
    ensure_pipe(path).map_err(io::Error::other)?;
    let pipe = loop {
        // Opened for identification only: the host may read who we are and not act as us.
        match ClientOptions::new().open(path) {
            Ok(pipe) => break pipe,
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                tokio::time::sleep(BUSY_RETRY).await;
            }
            Err(e) => return Err(e),
        }
    };
    if owner(&pipe)? != current_user()? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the pipe belongs to another user",
        ));
    }
    Ok(pipe)
}

/// Whether any instance of the pipe `name`, ended by NUL, is still there. Connects to none.
fn is_taken(name: &[u16]) -> bool {
    // SAFETY: `name` ends with NUL and outlives the call, which waits one tick of the clock at most.
    let listening = unsafe { WaitNamedPipeW(name.as_ptr(), 1) };
    // Said of a name without instances, whatever the wait.
    listening != 0 || io::Error::last_os_error().raw_os_error() != Some(ERROR_FILE_NOT_FOUND as i32)
}

/// Refuse a path the system would open as a file or on another computer.
fn ensure_pipe(path: &Path) -> Result<()> {
    let text = path.to_string_lossy();
    ensure!(
        text.len() > PIPES.len() && text.to_ascii_lowercase().starts_with(PIPES),
        "not a pipe on this computer (expected {PIPES}NAME)"
    );
    Ok(())
}

/// The user who opened the other end of a connected instance.
fn client_user(pipe: &NamedPipeServer) -> io::Result<Peer> {
    /// Puts the thread back under its own identity before anything else can run on it.
    struct Revert;
    impl Drop for Revert {
        fn drop(&mut self) {
            // SAFETY: no arguments. A thread stuck under a client's identity must not go on.
            if unsafe { RevertToSelf() } == 0 {
                std::process::abort();
            }
        }
    }
    let mut token: HANDLE = std::ptr::null_mut();
    {
        // SAFETY: the handle is a connected server end, open for the whole call.
        check(unsafe { ImpersonateNamedPipeClient(pipe.as_raw_handle()) })?;
        let _revert = Revert;
        // SAFETY: the pseudo-handle needs no closing, and `token` outlives the call. The access
        // check is made as the process: the client's identity may open nothing.
        check(unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) })?;
    }
    // SAFETY: the call above succeeded, so the token is ours to close.
    token_user(&unsafe { OwnedHandle::from_raw_handle(token) })
}

/// The user who owns the pipe a client reached.
fn owner(pipe: &NamedPipeClient) -> io::Result<Peer> {
    let mut sid: PSID = std::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: the handle is open for the whole call, the outputs outlive it, and the lists not
    // asked for may be null.
    let status = unsafe {
        GetSecurityInfo(
            pipe.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut sid,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    // `sid` points into the descriptor.
    let _descriptor = Local(descriptor);
    sid_text(sid)
}

/// The user a token stands for.
fn token_user(token: &OwnedHandle) -> io::Result<Peer> {
    // A `TOKEN_USER` and the longest SID (68 bytes) it points to, aligned for both.
    let mut buffer = [0_usize; 32];
    let mut written = 0;
    // SAFETY: the buffer's true size is passed, and everything outlives the call.
    check(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut written,
        )
    })?;
    // SAFETY: the call above filled the buffer with a `TOKEN_USER`, whose SID lies in it too.
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    sid_text(user.User.Sid)
}

/// A security identifier in its textual form, the one form both ends compare.
fn sid_text(sid: PSID) -> io::Result<Peer> {
    let mut text = std::ptr::null_mut();
    // SAFETY: callers pass a valid SID, and `text` outlives the call.
    check(unsafe { ConvertSidToStringSidW(sid, &mut text) })?;
    let _text = Local(text.cast());
    // SAFETY: the system returned a NUL-terminated string, read up to its NUL.
    let units = unsafe {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        std::slice::from_raw_parts(text, len)
    };
    Ok(Peer::Windows(String::from_utf16_lossy(units)))
}

/// A system call's `BOOL`, with the error it left.
fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Text as a system call takes it.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
