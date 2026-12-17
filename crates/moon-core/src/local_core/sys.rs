//! What a local core needs of Windows: its process, its console and its ports.

use std::ffi::{OsStr, c_void};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, ERROR_SHARING_VIOLATION, ERROR_SUCCESS,
    WAIT_FAILED, WAIT_OBJECT_0,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedUdpTable, MIB_UDPROW_OWNER_PID, UDP_TABLE_OWNER_PID,
};
use windows_sys::Win32::Networking::WinSock::AF_INET;
use windows_sys::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, CTRL_BREAK_EVENT, FreeConsole, GenerateConsoleCtrlEvent,
    SetConsoleCtrlHandler,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessW, GetExitCodeProcess, OpenProcess, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, STARTUPINFOW, WaitForSingleObject,
};

/// How long our own copy of a Ctrl+Break is waited for; it takes a few milliseconds.
const ECHO_TIMEOUT: Duration = Duration::from_secs(2);

/// A process held open, so its id cannot pass to another one.
pub(super) struct Process {
    pid: u32,
    handle: OwnedHandle,
}

impl Process {
    /// Open the running process `pid` for waiting.
    pub(super) fn open(pid: u32) -> io::Result<Self> {
        let access = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
        // SAFETY: no pointer is passed; a non-null result is a handle we own.
        let handle = unsafe { OpenProcess(access, 0, pid) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: checked above, and owned by nothing else.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        Ok(Self { pid, handle })
    }

    /// The process id.
    pub(super) fn pid(&self) -> u32 {
        self.pid
    }

    /// Wait up to `timeout` for the process to end; its exit code if it did.
    pub(super) fn wait(&self, timeout: Duration) -> io::Result<Option<u32>> {
        let handle = self.handle.as_raw_handle();
        // SAFETY: the handle is open for SYNCHRONIZE while `self` lives.
        match unsafe { WaitForSingleObject(handle, timeout.as_millis() as u32) } {
            WAIT_OBJECT_0 => {
                let mut code = 0;
                // SAFETY: the handle is open for QUERY_LIMITED_INFORMATION, `code` is writable.
                if unsafe { GetExitCodeProcess(handle, &mut code) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(Some(code))
            }
            WAIT_FAILED => Err(io::Error::last_os_error()),
            _ => Ok(None),
        }
    }
}

/// The id of the process that runs `exe`: that very file, not another of its name.
pub(super) fn running(exe: &Path) -> Option<u32> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let name = exe.file_name()?;
    let wanted = std::fs::canonicalize(exe).ok()?;
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
    );
    system
        .processes()
        .values()
        .find(|process| {
            process.exe().is_some_and(|image| {
                image
                    .file_name()
                    .is_some_and(|image| image.eq_ignore_ascii_case(name))
                    && std::fs::canonicalize(image).is_ok_and(|image| image == wanted)
            })
        })
        .map(|process| process.pid().as_u32())
}

/// Whether another process has `path` open and shares it with nobody.
pub(super) fn held(path: &Path) -> bool {
    let refusal = std::fs::File::open(path).err();
    refusal.and_then(|e| e.raw_os_error()) == Some(ERROR_SHARING_VIOLATION as i32)
}

/// Start the console program `exe` in its own folder, with a console that has no window.
///
/// Not `std::process::Command`: that one lets a child inherit every inheritable handle of this
/// process, and the core would hold them for as long as it lives.
pub(super) fn spawn(exe: &Path) -> io::Result<Process> {
    let dir = exe
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let program = wide(exe);
    let mut command = wide(format!("\"{}\"", exe.display()));
    let dir = wide(dir);
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: the strings are NUL-terminated and live through the call, the command line is
    // writable as the call demands, and `startup` and `info` are live.
    let made = unsafe {
        CreateProcessW(
            program.as_ptr(),
            command.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            CREATE_NO_WINDOW,
            std::ptr::null(),
            dir.as_ptr(),
            &startup,
            &mut info,
        )
    };
    if made == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call succeeded, so both are handles we own.
    let (handle, _thread) = unsafe {
        (
            OwnedHandle::from_raw_handle(info.hProcess),
            OwnedHandle::from_raw_handle(info.hThread),
        )
    };
    Ok(Process {
        pid: info.dwProcessId,
        handle,
    })
}

/// Our own copy of the Ctrl+Break of [`ask_to_stop`] has arrived.
static ECHOED: AtomicBool = AtomicBool::new(false);

/// Take the Ctrl+Break of [`ask_to_stop`] that reaches this process too; unhandled, it would end
/// the terminal.
unsafe extern "system" fn swallow_break(event: u32) -> i32 {
    if event != CTRL_BREAK_EVENT {
        return 0;
    }
    ECHOED.store(true, Ordering::Release);
    1
}

/// Press Ctrl+Break in the console of process `pid`.
///
/// A process can signal only the console it is attached to, and has one at most, so this one joins
/// the core's for a moment. The signal goes to everybody there: the core may have restarted itself
/// since we started it, and only a process made as the head of a group can be named alone.
pub(super) fn ask_to_stop(pid: u32) -> io::Result<()> {
    /// The console belongs to the whole process.
    static CONSOLE: Mutex<()> = Mutex::new(());
    let _console = CONSOLE.lock().unwrap_or_else(|e| e.into_inner());

    let had_console = join_console(pid)?;
    ECHOED.store(false, Ordering::Release);
    // SAFETY: the handler is a static function, and the calls take no other pointer.
    let sent = unsafe {
        SetConsoleCtrlHandler(Some(swallow_break), 1) != 0
            && GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, 0) != 0
    };
    let result = if sent {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    };
    // Leaving earlier could meet the signal with the default handler, which exits.
    let deadline = Instant::now() + ECHO_TIMEOUT;
    while sent && !ECHOED.load(Ordering::Acquire) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    // SAFETY: as above.
    unsafe {
        SetConsoleCtrlHandler(Some(swallow_break), 0);
        FreeConsole();
        if had_console {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
    result
}

/// Attach this process to the console of process `pid`. `true` when it had to leave one of its own
/// for that. Only a console program has one, a debug build of the terminal among them, and what it
/// prints there afterwards is lost; the released terminal has none.
fn join_console(pid: u32) -> io::Result<bool> {
    // SAFETY: console calls that take no pointer.
    unsafe {
        if AttachConsole(pid) != 0 {
            return Ok(false);
        }
        let error = io::Error::last_os_error();
        // The answer to a process that already has a console.
        if error.raw_os_error() != Some(ERROR_ACCESS_DENIED as i32) {
            return Err(error);
        }
        FreeConsole();
        if AttachConsole(pid) != 0 {
            return Ok(true);
        }
        let error = io::Error::last_os_error();
        AttachConsole(ATTACH_PARENT_PROCESS);
        Err(error)
    }
}

/// Every open IPv4 UDP port.
pub(super) fn udp_ports() -> io::Result<Vec<u16>> {
    Ok(udp_table()?.into_iter().map(|(port, _)| port).collect())
}

/// The ids of the processes that have UDP port `port` open.
pub(super) fn udp_owners(port: u16) -> io::Result<Vec<u32>> {
    let table = udp_table()?.into_iter();
    Ok(table
        .filter(|(used, _)| *used == port)
        .map(|(_, pid)| pid)
        .collect())
}

/// Every open IPv4 UDP port with the id of the process that has it.
fn udp_table() -> io::Result<Vec<(u16, u32)>> {
    let mut size = 0;
    // In u32, the alignment of the table.
    let mut table: Vec<u32> = Vec::new();
    loop {
        // SAFETY: `table` holds at least `size` bytes; the call writes no more than that and puts
        // the size it needs into `size`.
        let result = unsafe {
            GetExtendedUdpTable(
                table.as_mut_ptr().cast::<c_void>(),
                &mut size,
                0,
                u32::from(AF_INET),
                UDP_TABLE_OWNER_PID,
                0,
            )
        };
        match result {
            ERROR_SUCCESS => break,
            ERROR_INSUFFICIENT_BUFFER => {
                table.resize((size as usize).div_ceil(size_of::<u32>()), 0);
            }
            code => return Err(io::Error::from_raw_os_error(code as i32)),
        }
    }
    let Some((&count, rows)) = table.split_first() else {
        return Ok(Vec::new());
    };
    const ROW: usize = size_of::<MIB_UDPROW_OWNER_PID>() / size_of::<u32>();
    // A row is the address, the port in network byte order and the process id.
    Ok(rows
        .chunks_exact(ROW)
        .take(count as usize)
        .map(|row| (u16::from_be(row[1] as u16), row[2]))
        .collect())
}

/// `text` as Windows takes it: UTF-16 with a NUL at the end.
fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}
