//! The command channel of a Windows service core: the named pipe `\\.\pipe\MoonBot-<PID>` of its
//! process, open to SYSTEM and to the user who installed it.
//!
//! One connection a command. The pipe is opened only after the service manager named the core's
//! process, and nothing is written into it before the system confirmed that this very process
//! serves it: a program that took the name first never gets a key. The request is one JSON object
//! in UTF-8 in one write, and the reply is read until it is whole. Every wait has a deadline: a core
//! that hangs cannot hold the wizard's thread for ever.

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING,
    ERROR_MORE_DATA, ERROR_PIPE_BUSY, HANDLE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, ReadFile, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT, WriteFile,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
};
use windows_sys::Win32::System::Pipes::{
    GetNamedPipeServerProcessId, PIPE_READMODE_MESSAGE, SetNamedPipeHandleState,
};
use windows_sys::Win32::System::Threading::CreateEventW;
use zeroize::Zeroizing;

use super::Error;

/// How long one command may take, the wait for a starting core included.
pub(crate) const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a restart asked over the pipe is waited for to show.
pub(crate) const RESTART_SEEN: Duration = Duration::from_secs(30);
/// The most one request may hold, and the size the reply is read in.
const BUFFER: usize = 32_768;
/// The most a reply may grow to: a core's replies are a few kilobytes.
const MAX_REPLY: usize = 1024 * 1024;
/// Read and write the pipe's data and set its read mode: `FILE_GENERIC_READ | FILE_WRITE_DATA |
/// FILE_APPEND_DATA | FILE_WRITE_ATTRIBUTES`. Not `GENERIC_WRITE`, which asks for more than the
/// core grants.
const ACCESS: u32 = 0x0012_018B;
/// How long a busy or not yet created pipe is waited for before the next try.
const RETRY: Duration = Duration::from_millis(250);

/// Why one try did not get through.
enum Attempt {
    /// The core starts, or serves another command: try again until the deadline.
    Again(Error),
    /// Trying again would not help.
    Fail(Error),
}

/// Send `request` to the core whose service has MoonProto port `port` and return its reply,
/// trying again until `timeout` while the core starts or is busy.
pub(super) fn ask(
    port: u16,
    request: &[u8],
    timeout: Duration,
) -> Result<Zeroizing<Vec<u8>>, Error> {
    let deadline = Instant::now() + timeout;
    loop {
        let status = super::sys::service_status(port).map_err(super::reach_error)?;
        let attempt = match (status.up, status.pid) {
            (false, _) => Attempt::Fail(Error::Local("the core's service does not run".into())),
            // Stopping: a command it took would end with it.
            (true, _) if status.stopping => Attempt::Fail(Error::StillRunning),
            // Starting: the service manager names no process yet.
            (true, None) => Attempt::Again(Error::NotListening),
            (true, Some(pid)) => match exchange(pid, request, deadline) {
                Ok(reply) => return Ok(reply),
                Err(attempt) => attempt,
            },
        };
        match attempt {
            Attempt::Again(_) if Instant::now() + RETRY < deadline => std::thread::sleep(RETRY),
            Attempt::Again(e) | Attempt::Fail(e) => return Err(e),
        }
    }
}

/// One command over the pipe of process `pid`, which must be the one serving it.
fn exchange(pid: u32, request: &[u8], deadline: Instant) -> Result<Zeroizing<Vec<u8>>, Attempt> {
    if request.len() > BUFFER {
        return Err(Attempt::Fail(Error::Local(
            "the command is too long".into(),
        )));
    }
    let pipe = open(pid)?;
    let mut server = 0;
    // SAFETY: `pipe` is an open pipe handle; `server` is writable.
    if unsafe { GetNamedPipeServerProcessId(pipe.0, &mut server) } == 0 {
        return Err(Attempt::Fail(io::Error::last_os_error().into()));
    }
    if server != pid {
        // Another program holds the name, or the core restarted meanwhile: asked again, the
        // service manager names the process that serves the pipe now.
        let e = Error::Local(format!(
            "the core's pipe is served by process {server}, not {pid}"
        ));
        return Err(Attempt::Again(e));
    }
    // A core's pipe passes whole messages; on a byte pipe this is refused and changes nothing.
    let mode = PIPE_READMODE_MESSAGE;
    // SAFETY: as above; the mode lives through the call, the other two stay unchanged.
    unsafe { SetNamedPipeHandleState(pipe.0, &mode, std::ptr::null(), std::ptr::null()) };
    let event = Handle::event()?;
    let written = pipe.transfer(&event, deadline, |overlapped| {
        // SAFETY: `request` lives until the transfer has ended, which `transfer` waits for.
        unsafe {
            WriteFile(
                pipe.0,
                request.as_ptr(),
                request.len() as u32,
                std::ptr::null_mut(),
                overlapped,
            )
        }
    });
    match written {
        Ok(n) if n as usize == request.len() => {}
        Ok(_) => {
            return Err(Attempt::Fail(Error::Local(
                "the command was cut off".into(),
            )));
        }
        Err(stop) => return Err(Attempt::Fail(stop.into())),
    }
    let mut reply = Zeroizing::new(Vec::new());
    let mut buffer = Zeroizing::new(vec![0u8; BUFFER]);
    loop {
        let read = pipe.transfer(&event, deadline, |overlapped| {
            // SAFETY: `buffer` lives until the transfer has ended, which `transfer` waits for.
            unsafe {
                ReadFile(
                    pipe.0,
                    buffer.as_mut_ptr(),
                    buffer.len() as u32,
                    std::ptr::null_mut(),
                    overlapped,
                )
            }
        });
        let (n, more) = match read {
            Ok(n) => (n, false),
            Err(Stop::More(n)) => (n, true),
            // The core closed its end once it had answered.
            Err(Stop::Broken) if whole(&reply) => break,
            Err(stop) => return Err(Attempt::Fail(stop.into())),
        };
        reply.extend_from_slice(&buffer[..(n as usize).min(BUFFER)]);
        if reply.len() > MAX_REPLY {
            return Err(Attempt::Fail(Error::Local(
                "the core's reply is too long".into(),
            )));
        }
        if !more && whole(&reply) {
            break;
        }
    }
    Ok(reply)
}

/// Why an overlapped transfer did not simply end.
enum Stop {
    /// A message longer than the buffer, of which this many bytes came: the rest follows.
    More(u32),
    /// The core closed its end of the pipe.
    Broken,
    /// The deadline passed; the transfer was cancelled.
    Late,
    /// Anything else the system said.
    Io(io::Error),
}

impl From<Stop> for Error {
    /// What the caller is told of a transfer that did not end well.
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::More(_) | Stop::Broken => {
                Error::Local("the core closed its pipe before its answer was whole".into())
            }
            Stop::Late => Error::NotListening,
            Stop::Io(e) => e.into(),
        }
    }
}

/// Whether `reply` is one whole JSON value: on a byte pipe a read may end anywhere.
fn whole(reply: &[u8]) -> bool {
    !reply.is_empty() && serde_json::from_slice::<serde::de::IgnoredAny>(reply).is_ok()
}

/// Open the pipe of process `pid` for one command, as a client that only lets the core identify
/// it, never act as it.
fn open(pid: u32) -> Result<Handle, Attempt> {
    let name: Vec<u16> = std::ffi::OsStr::new(&format!(r"\\.\pipe\MoonBot-{pid}"))
        .encode_wide()
        .chain(Some(0))
        .collect();
    // SAFETY: the name is NUL-terminated and lives through the call.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            ACCESS,
            0,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            std::ptr::null_mut(),
        )
    };
    if handle != INVALID_HANDLE_VALUE {
        return Ok(Handle(handle));
    }
    let e = io::Error::last_os_error();
    Err(match e.raw_os_error().map(|code| code as u32) {
        // Not created yet, or serving another command.
        Some(ERROR_FILE_NOT_FOUND | ERROR_PIPE_BUSY) => Attempt::Again(Error::NotListening),
        // The core opens its pipe to the user who installed it alone.
        Some(ERROR_ACCESS_DENIED) => Attempt::Fail(Error::OutOfReach),
        _ => Attempt::Fail(e.into()),
    })
}

/// A kernel handle, closed on drop.
struct Handle(HANDLE);

impl Handle {
    /// A new manual-reset event for one overlapped transfer at a time.
    fn event() -> Result<Self, Attempt> {
        // SAFETY: no attributes, no name.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if event.is_null() {
            return Err(Attempt::Fail(io::Error::last_os_error().into()));
        }
        Ok(Self(event))
    }

    /// Run the overlapped transfer `start` begins on this handle and wait for it until `deadline`;
    /// the bytes it moved. A transfer still going at the deadline is cancelled, and waited out so
    /// its buffer is free again.
    fn transfer(
        &self,
        event: &Handle,
        deadline: Instant,
        start: impl FnOnce(*mut OVERLAPPED) -> windows_sys::core::BOOL,
    ) -> Result<u32, Stop> {
        let mut overlapped = OVERLAPPED {
            hEvent: event.0,
            ..Default::default()
        };
        let mut moved = 0;
        if start(&mut overlapped) == 0 {
            let e = io::Error::last_os_error();
            match e.raw_os_error().map(|code| code as u32) {
                Some(ERROR_IO_PENDING) => {}
                Some(ERROR_MORE_DATA) => {
                    // SAFETY: the transfer has ended; this only reads its count.
                    unsafe { GetOverlappedResult(self.0, &overlapped, &mut moved, 0) };
                    return Err(Stop::More(moved));
                }
                _ => return Err(stop(e)),
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let wait = u32::try_from(left.as_millis()).unwrap_or(u32::MAX).max(1);
        // SAFETY: `overlapped` is the live structure the transfer runs on.
        if unsafe { GetOverlappedResultEx(self.0, &overlapped, &mut moved, wait, 0) } != 0 {
            return Ok(moved);
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error().map(|code| code as u32) {
            Some(ERROR_MORE_DATA) => Err(Stop::More(moved)),
            Some(WAIT_TIMEOUT) => {
                // SAFETY: as above; the cancelled transfer is waited out before `overlapped` goes.
                unsafe {
                    CancelIoEx(self.0, &overlapped);
                    GetOverlappedResult(self.0, &overlapped, &mut moved, 1);
                }
                Err(Stop::Late)
            }
            _ => Err(stop(e)),
        }
    }
}

/// The end of a transfer the system reported as `e`.
fn stop(e: io::Error) -> Stop {
    match e.raw_os_error().map(|code| code as u32) {
        Some(ERROR_BROKEN_PIPE) => Stop::Broken,
        _ => Stop::Io(e),
    }
}

impl Drop for Handle {
    /// Close the handle.
    fn drop(&mut self) {
        // SAFETY: a handle this owns.
        unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests;
