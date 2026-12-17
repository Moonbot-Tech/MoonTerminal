//! What a local core needs of Linux: its process, its stop signal and its ports, read from `/proc`.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The tables of the UDP sockets of this computer, IPv4 and IPv6: a core may listen on either.
const UDP_TABLES: [&str; 2] = ["/proc/net/udp", "/proc/net/udp6"];

/// A process held open, so its end is seen whoever its parent is.
pub(super) struct Process {
    pid: u32,
    /// Readable once the process has ended.
    pidfd: OwnedFd,
    /// The exit code of a process this one started, sent by the thread that reaps it; only a
    /// parent learns it.
    code: Option<mpsc::Receiver<u32>>,
    /// The exit code once received.
    ended: OnceCell<u32>,
}

impl Process {
    /// Open the running process `pid` for waiting.
    pub(super) fn open(pid: u32) -> io::Result<Self> {
        Ok(Self {
            pid,
            pidfd: pidfd_open(pid)?,
            code: None,
            ended: OnceCell::new(),
        })
    }

    /// The process id.
    pub(super) fn pid(&self) -> u32 {
        self.pid
    }

    /// Wait up to `timeout` for the process to end; its exit code if it did. A process another one
    /// started, a core left by an earlier run of the terminal, ends with 0 here: its code goes to
    /// its own parent.
    pub(super) fn wait(&self, timeout: Duration) -> io::Result<Option<u32>> {
        if let Some(code) = self.ended.get() {
            return Ok(Some(*code));
        }
        if !readable(&self.pidfd, timeout)? {
            return Ok(None);
        }
        let code = match &self.code {
            // The reaping thread sends the code right after the end the descriptor reported.
            Some(code) => code
                .recv()
                .map_err(|_| io::Error::other("the core's reaping thread is gone"))?,
            None => 0,
        };
        Ok(Some(*self.ended.get_or_init(|| code)))
    }
}

/// The id of the process that runs `exe`: that very file, not another of its name. A program file
/// replaced since the process started, as an update in place leaves it, still counts.
pub(super) fn running(exe: &Path) -> Option<u32> {
    let wanted = std::fs::canonicalize(exe).ok()?;
    processes().into_iter().find(|pid| {
        let Ok(image) = std::fs::read_link(format!("/proc/{pid}/exe")) else {
            // Another user's process, a kernel thread or a zombie.
            return false;
        };
        let image = image.as_os_str().as_bytes();
        let image = image.strip_suffix(b" (deleted)").unwrap_or(image);
        Path::new(OsStr::from_bytes(image)) == wanted
    })
}

/// Whether another process holds `path` locked, as a running core holds its lock file with
/// `flock`. A file this user may not open is taken as held: a core of another user has it.
pub(super) fn held(path: &Path) -> bool {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) => return e.kind() == io::ErrorKind::PermissionDenied,
    };
    // SAFETY: the descriptor is open while `file` lives; the lock goes with it.
    let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    !locked && io::Error::last_os_error().raw_os_error() == Some(libc::EWOULDBLOCK)
}

/// Start `exe` in its own folder, as the core's service on a server starts it, in a session of its
/// own and with nothing to read or write to. A thread waits for its end so that it never stays a
/// zombie, which would still look alive.
pub(super) fn spawn(exe: &Path) -> io::Result<Process> {
    let dir = exe
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut command = Command::new(exe);
    command
        .current_dir(dir)
        // The fonts the package brings, for the pictures a core draws.
        .env("FONTCONFIG_FILE", dir.join("lib").join("fonts.conf"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: between fork and exec the closure calls only functions safe there, and touches no
    // memory of this process.
    unsafe {
        command.pre_exec(|| {
            // Away from the terminal's session: a Ctrl+C or a hang-up meant for the terminal, or a
            // signal to its process group, must not stop the core.
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            // The core's files hold exchange keys, as the service's `UMask=0077` keeps them.
            libc::umask(0o077);
            // A descriptor of the terminal opened without close-on-exec would stay open for as long
            // as the core lives. Linux before 5.11 does not know the flag and leaves them be.
            libc::syscall(
                libc::SYS_close_range,
                3,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            );
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    let pid = child.id();
    // Not reaped yet, so the id is still this child's.
    let pidfd = pidfd_open(pid)?;
    let (send, code) = mpsc::channel();
    std::thread::Builder::new()
        .name(format!("local-core-{pid}"))
        .spawn(move || {
            let code = child.wait().map(exit_code).unwrap_or_else(|e| {
                log::warn!("local core {pid}: not waited for: {e}");
                0
            });
            let _ = send.send(code);
        })?;
    Ok(Process {
        pid,
        pidfd,
        code: Some(code),
        ended: OnceCell::new(),
    })
}

/// Ask process `pid` to close with SIGTERM, which the core takes as the user closing Moonbot. A
/// process that has ended already is fine.
pub(super) fn ask_to_stop(pid: u32) -> io::Result<()> {
    let pid =
        libc::pid_t::try_from(pid).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: a signal to a process, no pointer.
    if unsafe { libc::kill(pid, libc::SIGTERM) } == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ESRCH) => Ok(()),
        _ => Err(error),
    }
}

/// Every open UDP port, IPv4 and IPv6.
pub(super) fn udp_ports() -> io::Result<Vec<u16>> {
    Ok(udp_sockets()?.into_iter().map(|(port, _)| port).collect())
}

/// The ids of the processes that have UDP port `port` open. A socket this user cannot see the
/// owner of, one of another user's process, is owned by process 0 here.
pub(super) fn udp_owners(port: u16) -> io::Result<Vec<u32>> {
    let mut owners: HashMap<u64, u32> = udp_sockets()?
        .into_iter()
        .filter(|(used, _)| *used == port)
        .map(|(_, inode)| (inode, 0))
        .collect();
    let mut left = owners.len();
    // The newest first: a core is younger than most of the desktop, and the search ends once every
    // socket has its owner.
    let mut pids = processes();
    pids.sort_unstable_by(|a, b| b.cmp(a));
    for pid in pids {
        if left == 0 {
            break;
        }
        let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            let Some(inode) = std::fs::read_link(fd.path())
                .ok()
                .and_then(|link| socket(&link))
            else {
                continue;
            };
            match owners.get_mut(&inode) {
                Some(owner) if *owner == 0 => {
                    *owner = pid;
                    left -= 1;
                }
                _ => {}
            }
        }
    }
    Ok(owners.into_values().collect())
}

/// The inode of the socket a descriptor link such as `socket:[12345]` names.
fn socket(link: &Path) -> Option<u64> {
    let link = link.to_str()?;
    link.strip_prefix("socket:[")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

/// Every UDP socket of this computer with a local port, by port and inode.
fn udp_sockets() -> io::Result<Vec<(u16, u64)>> {
    let mut sockets = Vec::new();
    for table in UDP_TABLES {
        let text = match std::fs::read_to_string(table) {
            // A kernel without IPv6.
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            read => read?,
        };
        sockets.extend(text.lines().skip(1).filter_map(udp_row));
    }
    Ok(sockets)
}

/// The local port and the inode of one row of a UDP table: `sl local rem st queues tr retrnsmt uid
/// timeout inode …`, the local address as `hex-address:hex-port`.
fn udp_row(row: &str) -> Option<(u16, u64)> {
    let fields: Vec<&str> = row.split_whitespace().collect();
    let (_, port) = fields.get(1)?.rsplit_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let inode = fields.get(9)?.parse().ok()?;
    Some((port, inode))
}

/// The ids of every process this computer runs.
fn processes() -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let ids = entries.flatten();
    ids.filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .collect()
}

/// A descriptor of process `pid` that becomes readable when it ends. An ended process is refused
/// with `InvalidInput`, as Windows refuses one.
fn pidfd_open(pid: u32) -> io::Result<OwnedFd> {
    // SAFETY: the call takes no pointer.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        let error = io::Error::last_os_error();
        return Err(match error.raw_os_error() {
            Some(libc::ESRCH) => io::Error::new(io::ErrorKind::InvalidInput, error),
            _ => error,
        });
    }
    let fd = i32::try_from(fd).map_err(io::Error::other)?;
    // SAFETY: a new descriptor nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Wait up to `timeout` for `fd` to become readable.
fn readable(fd: &OwnedFd, timeout: Duration) -> io::Result<bool> {
    let deadline = Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let mut poll = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let millis = i32::try_from(left.as_millis()).unwrap_or(i32::MAX);
        // SAFETY: one live `pollfd`.
        match unsafe { libc::poll(&mut poll, 1, millis) } {
            -1 => {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
            0 => return Ok(false),
            _ => return Ok(true),
        }
    }
}

/// The exit code of an ended process; a signal that ended it as a shell reports it, 128 + its number.
fn exit_code(status: std::process::ExitStatus) -> u32 {
    let code = status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal));
    code.and_then(|code| u32::try_from(code).ok()).unwrap_or(0)
}
