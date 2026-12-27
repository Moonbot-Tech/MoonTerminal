//! What a local core needs of Windows: the service `MoonBotCore-<port>` that Moonbot's own signed
//! installer makes, the system's own tools behind one administrator's prompt for each change of
//! it, and who has which UDP port.
//!
//! # The install
//!
//! The terminal downloads the core's package, computes its SHA-256, takes `CoreSetup.exe` out of it
//! and runs it only when its Authenticode signature is valid and Moonbot's (`trust.rs`). It runs it
//! as the user, with absolute paths, and the installer asks Windows for the administrator itself;
//! running as one, it checks the package by that SHA-256 again, so a package changed in between is
//! refused. The service it makes starts with the computer, runs as the system, lives in
//! `%ProgramFiles%\MoonBotCore-<port>`, where only administrators may write, and opens its command
//! channel (`pipe.rs`) to the user who ran the installer.
//!
//! # The changes after it
//!
//! Its status is everybody's to read. A start, a stop, the end of its start with the computer and
//! its deletion are the administrators': each runs one system tool (`sc.exe`, and PowerShell for
//! the deletion, which waits for the stop) through the system's prompt, and nothing of the
//! terminal ever runs elevated. The only text of the terminal's in those command lines is the
//! port, a number.

use std::ffi::OsStr;
use std::io::{self, Read as _};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INSUFFICIENT_BUFFER, ERROR_SERVICE_DOES_NOT_EXIST,
    ERROR_SERVICE_SPECIFIC_ERROR, ERROR_SUCCESS, WAIT_OBJECT_0,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedUdpTable, MIB_UDPROW_OWNER_PID, UDP_TABLE_OWNER_PID,
};
use windows_sys::Win32::Networking::WinSock::AF_INET;
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx, SC_HANDLE,
    SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_QUERY_STATUS, SERVICE_STATUS_PROCESS,
    SERVICE_STOP_PENDING, SERVICE_STOPPED,
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use zeroize::Zeroizing;

use super::{Error, Holder, LocalCore, Package, Status, free_port};
use crate::moonbot_windows;

/// Windows reports a program it could not start through the start itself, not an exit code.
pub(super) const EXIT_EXEC: Option<u32> = None;
/// The start of every core service's name and folder; its port follows.
const SERVICE: &str = "MoonBotCore-";
/// Moonbot's installer inside the core's package.
const SETUP: &str = "CoreSetup.exe";
/// The installer is tens of kilobytes; anything far past that is not it.
const SETUP_MAX: u64 = 16 * 1024 * 1024;
/// `CREATE_NO_WINDOW`: the installer's console stays hidden.
const NO_WINDOW: u32 = 0x0800_0000;
/// What `sc.exe start` answers for a service that runs already.
const ALREADY_RUNNING: u32 = 1056;
/// What `sc.exe stop` answers for a service that does not run.
const NOT_ACTIVE: u32 = 1062;
/// What the deletion ends with when the core's folder is still there.
const FOLDER_LEFT: u32 = 145;

/// The name of the service, and of the folder, of the core at `port`.
fn service_name(port: u16) -> String {
    format!("{SERVICE}{port}")
}

/// The port a service or folder named `name` is the core of, when it is one: `MoonBotCore-` and
/// the port as the installer writes it.
pub(super) fn port_of(name: &OsStr) -> Option<u16> {
    let port: u16 = name.to_str()?.strip_prefix(SERVICE)?.parse().ok()?;
    (port != 0 && name.to_str()? == service_name(port)).then_some(port)
}

/// The folder of programs, where every core's folder is.
pub(super) fn default_root() -> PathBuf {
    std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// Every core installed in `root`: a folder named as a core's whose service is there.
pub(super) fn installed(root: &Path) -> Vec<LocalCore> {
    let entries = std::fs::read_dir(root).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| {
            let port = port_of(&entry.file_name())?;
            let exists = Service::open(port).ok()?.is_some();
            exists.then(|| LocalCore {
                dir: entry.path(),
                port,
            })
        })
        .collect()
}

/// A mirror can return headers and then stall, or serve an error page with HTTP 200.
/// Finish choosing the archive before touching the disk or asking Windows to run anything.
fn download_release() -> Result<(Vec<u8>, Vec<u8>), Error> {
    let [first, mirrors @ ..] = [
        "https://api.moonbot.pro/files/win-core/MoonBot.zip",
        "https://api.moonbot.eu/files/win-core/MoonBot.zip",
        "https://api.moonbot.tech/files/win-core/MoonBot.zip",
        "https://api.moon-bot.com/files/win-core/MoonBot.zip",
    ];
    let agent = crate::update::download_agent(true);
    let fetch = |url: &str| {
        log::info!("local core install: downloading {url}");
        let mut response = agent
            .get(url)
            .call()
            .map_err(|e| Error::Download(format!("download {url}: {e}")))?;
        let status = response.status();
        if status != 200 {
            return Err(Error::Download(format!("download {url}: HTTP {status}")));
        }
        moonbot_windows::read_zip(url, response.body_mut())
            .map_err(|e| Error::Download(format!("{e:#}")))
            .and_then(with_setup)
    };
    let mut package = fetch(first);
    for url in mirrors {
        let Err(e) = package else { break };
        log::warn!("local core install: {e}");
        package = fetch(url);
    }
    package
}

fn with_setup(bytes: Vec<u8>) -> Result<(Vec<u8>, Vec<u8>), Error> {
    let installer = setup_of(&bytes)?;
    Ok((bytes, installer))
}

/// Install a core in `root` with Moonbot's installer, which asks for the administrator itself.
pub(super) fn install(
    root: &Path,
    package: Package<'_>,
    settings: Option<&[u8]>,
    reserved: &[u16],
) -> Result<(LocalCore, Option<Zeroizing<String>>), Error> {
    let (bytes, installer) = match package {
        Package::WindowsRelease => download_release()?,
        Package::File(path) => {
            log::info!(
                "local core install: the package is the file {}",
                path.display()
            );
            let what = "read the package file";
            let size = step(what, path, std::fs::metadata(path))?.len();
            if size > moonbot_windows::MAX_BYTES {
                return Err(Error::BadPackage(format!("{size} bytes")));
            }
            with_setup(step(what, path, std::fs::read(path))?)?
        }
        Package::Url(url) => {
            log::info!("local core install: downloading {url}");
            moonbot_windows::download(url)
                .map_err(|e| Error::Download(format!("{e:#}")))
                .and_then(with_setup)?
        }
    };
    let digest: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    log::info!(
        "local core install: the package has {} bytes, SHA-256 {digest}",
        bytes.len()
    );
    let work = Work::new()?;
    let archive = work.0.join("MoonBot.zip");
    step(
        "write the package",
        &archive,
        std::fs::write(&archive, &bytes),
    )?;
    let setup = work.0.join(SETUP);
    step(
        "write the installer",
        &setup,
        std::fs::write(&setup, installer),
    )?;
    drop(bytes);
    if !super::trust::signed_by_moonbot(&setup) {
        // The signer found, or none: a missing or broken signature, or a file taken away.
        let found = super::trust::signer(&setup);
        log::warn!(
            "local core install: {} is not signed by Moonbot (signer: {found:?})",
            setup.display()
        );
        return Err(Error::Unsigned);
    }
    // A folder left by a core whose service is gone takes its port too: the installer refuses it.
    let mut taken = reserved.to_vec();
    let folders = std::fs::read_dir(root).into_iter().flatten().flatten();
    taken.extend(folders.filter_map(|entry| port_of(&entry.file_name())));
    let port = free_port(Some(root), &taken).map_err(|e| {
        log::warn!("local core install: choose a free port: {e}");
        match e {
            Error::Local(text) => Error::Local(format!("choose a free port: {text}")),
            named => named,
        }
    })?;
    let mut command = std::process::Command::new(&setup);
    command
        .arg("--install")
        .arg(port.to_string())
        .arg(&archive)
        .arg(&digest);
    if let Some(settings) = settings {
        let path = work.0.join("demo-settings.zip");
        step(
            "write the demo settings",
            &path,
            std::fs::write(&path, settings),
        )?;
        command.arg(path);
    }
    log::info!(
        "local core install: running {} for port {port}",
        setup.display()
    );
    let run = command.creation_flags(NO_WINDOW).status();
    let code = step("run the installer", &setup, run)?
        .code()
        .map_or(1, |code| code as u32);
    log::info!("local core install: the installer ended with code {code}");
    match code {
        0 => Ok((
            LocalCore {
                dir: root.join(service_name(port)),
                port,
            },
            None,
        )),
        // ERROR_CANCELLED: the prompt was refused.
        1223 => Err(Error::Declined),
        code => Err(Error::Setup(code)),
    }
}

/// `done`, an io step of the install, with the step and its path named in the log and, for a
/// refusal without a name of its own, in the error the user is told: the next failure points at
/// the call that failed by itself.
fn step<T>(what: &str, path: &Path, done: io::Result<T>) -> Result<T, Error> {
    done.map_err(|e| {
        let shown = path.display();
        log::warn!("local core install: {what} {shown}: {e}");
        match Error::from(e) {
            Error::Local(text) => Error::Local(format!("{what} {shown}: {text}")),
            named => named,
        }
    })
}

/// The installer out of the package `zip`.
pub(super) fn setup_of(zip: &[u8]) -> Result<Vec<u8>, Error> {
    let bad = |e: zip::result::ZipError| Error::BadPackage(e.to_string());
    let mut archive = zip::ZipArchive::new(io::Cursor::new(zip)).map_err(bad)?;
    let mut entry = archive.by_name(SETUP).map_err(bad)?;
    if entry.size() > SETUP_MAX {
        return Err(Error::BadPackage(format!(
            "{SETUP}: {} bytes",
            entry.size()
        )));
    }
    let mut setup = Vec::with_capacity(entry.size() as usize);
    entry
        .by_ref()
        .take(SETUP_MAX)
        .read_to_end(&mut setup)
        .map_err(|e| Error::BadPackage(format!("{SETUP}: {e}")))?;
    Ok(setup)
}

/// What the service manager says of the service of `core`. A service that is not there is a
/// stopped one: it was deleted outside the terminal.
pub(super) fn status(core: &LocalCore) -> io::Result<Status> {
    service_status(core.port)
}

/// What the service manager says of the service of the core at `port`.
pub(super) fn service_status(port: u16) -> io::Result<Status> {
    let Some(service) = Service::open(port)? else {
        return Ok(Status::default());
    };
    let mut seen = SERVICE_STATUS_PROCESS::default();
    let mut needed = 0;
    // SAFETY: the buffer is a live SERVICE_STATUS_PROCESS of the size given.
    let read = unsafe {
        QueryServiceStatusEx(
            service.0,
            SC_STATUS_PROCESS_INFO,
            (&raw mut seen).cast::<u8>(),
            size_of::<SERVICE_STATUS_PROCESS>() as u32,
            &mut needed,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(match seen.dwCurrentState {
        SERVICE_STOPPED => {
            let code = match seen.dwWin32ExitCode {
                ERROR_SERVICE_SPECIFIC_ERROR => seen.dwServiceSpecificExitCode,
                code => code,
            };
            Status {
                failed: (code != 0).then_some(code),
                ..Status::default()
            }
        }
        state => Status {
            up: true,
            pid: (seen.dwProcessId != 0).then_some(seen.dwProcessId),
            stopping: state == SERVICE_STOP_PENDING,
            failed: None,
        },
    })
}

/// Start the service of `core`, as an administrator; one that runs already is fine.
pub(super) fn start(core: &LocalCore) -> Result<(), Error> {
    let name = service_name(core.port);
    match elevated(&system_tool("sc.exe")?, &format!("start {name}"))? {
        0 | ALREADY_RUNNING => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32).into()),
    }
}

/// Ask the service of `core` to stop, as an administrator, without waiting for it.
pub(super) fn stop(core: &LocalCore) -> Result<(), Error> {
    let name = service_name(core.port);
    match elevated(&system_tool("sc.exe")?, &format!("stop {name}"))? {
        0 | NOT_ACTIVE => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32).into()),
    }
}

/// Let the service of `core` start only when it is started, as an administrator.
pub(super) fn keep_down(core: &LocalCore) -> Result<(), Error> {
    let name = service_name(core.port);
    match elevated(
        &system_tool("sc.exe")?,
        &format!("config {name} start= demand"),
    )? {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32).into()),
    }
}

/// Stop the service of `core`, wait for it, delete it and its folder: one step as an
/// administrator. A service or folder already gone is fine.
pub(super) fn uninstall(core: &LocalCore) -> Result<(), Error> {
    let script = removal_script(core.port);
    let encoded: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let parameters = format!(
        "-NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {}",
        base64(&encoded)
    );
    let shell = system_tool(r"WindowsPowerShell\v1.0\powershell.exe")?;
    match elevated(&shell, &parameters)? {
        0 => Ok(()),
        FOLDER_LEFT => Err(Error::Local(format!(
            "the folder {} was not deleted",
            core.dir.display()
        ))),
        code => Err(io::Error::from_raw_os_error(code as i32).into()),
    }
}

/// The PowerShell that deletes the core at `port`: stop and wait up to the core's own two minutes,
/// delete the service, then the folder, with `rd`, which removes a link rather than follow it.
/// The system's and the programs' folders are asked of the system, not read from the environment,
/// which the user's own settings shape. Ends with the Win32 code of what failed.
pub(super) fn removal_script(port: u16) -> String {
    let name = service_name(port);
    let wait = super::STOP_TIMEOUT.as_secs();
    format!(
        "$ErrorActionPreference = 'Stop'\n\
         $name = '{name}'\n\
         $sys = [Environment]::SystemDirectory\n\
         $service = Get-Service -Name $name -ErrorAction SilentlyContinue\n\
         if ($service) {{\n\
             if ($service.Status -ne 'Stopped') {{\n\
                 try {{\n\
                     if ($service.Status -ne 'StopPending') {{ $service.Stop() }}\n\
                     $service.WaitForStatus('Stopped', [TimeSpan]::FromSeconds({wait}))\n\
                 }} catch {{ exit 1053 }}\n\
             }}\n\
             & (Join-Path $sys 'sc.exe') delete $name | Out-Null\n\
             if (@(0, 1060, 1072) -notcontains $LASTEXITCODE) {{ exit $LASTEXITCODE }}\n\
         }}\n\
         $folder = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) $name\n\
         if (Test-Path -LiteralPath $folder) {{\n\
             & (Join-Path $sys 'cmd.exe') /d /c rd /s /q \"$folder\"\n\
             if (Test-Path -LiteralPath $folder) {{ exit {FOLDER_LEFT} }}\n\
         }}\n\
         exit 0\n"
    )
}

/// `bytes` as standard base64, the form `-EncodedCommand` takes.
pub(super) fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let triple = chunk.iter().enumerate().fold(0u32, |all, (i, byte)| {
            all | (u32::from(*byte) << (16 - 8 * i))
        });
        for i in 0..4 {
            if i <= chunk.len() {
                text.push(ALPHABET[(triple >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                text.push('=');
            }
        }
    }
    text
}

/// The system's own program `name` in its folder, as Windows names that folder.
fn system_tool(name: &str) -> Result<PathBuf, Error> {
    let mut buffer = [0u16; 260];
    // SAFETY: the buffer and its length are given.
    let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if length == 0 || length >= buffer.len() {
        return Err(io::Error::last_os_error().into());
    }
    Ok(PathBuf::from(String::from_utf16_lossy(&buffer[..length])).join(name))
}

/// Run `program` with `parameters` as an administrator, through the system's prompt, and wait for
/// it; its exit code. A refused prompt is [`Error::Declined`].
fn elevated(program: &Path, parameters: &str) -> Result<u32, Error> {
    let (verb, file, parameters) = (wide("runas"), wide(program), wide(parameters));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: parameters.as_ptr(),
        // SW_HIDE: the tools' consoles stay hidden; the prompt is the system's own.
        nShow: 0,
        ..Default::default()
    };
    // SAFETY: every string is NUL-terminated and lives through the call; `info` is live.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    if info.hProcess.is_null() {
        return Err(Error::Local(format!("{} did not start", program.display())));
    }
    let process = info.hProcess;
    // SAFETY: the handle is the started process's, closed below.
    let waited = unsafe { WaitForSingleObject(process, INFINITE) };
    let mut code = 0;
    // SAFETY: as above; `code` is writable.
    let read = unsafe { GetExitCodeProcess(process, &mut code) };
    // SAFETY: the handle ShellExecuteExW gave this call.
    unsafe { CloseHandle(process) };
    if waited != WAIT_OBJECT_0 || read == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(code)
}

/// A folder of the user's own for the package and the installer, deleted on drop.
struct Work(PathBuf);

impl Work {
    /// Make a new one in the temporary folder, with a name nobody can guess.
    fn new() -> Result<Self, Error> {
        let mut random = [0u8; 8];
        getrandom::getrandom(&mut random).map_err(|e| Error::Local(e.to_string()))?;
        let name: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let temp = std::env::temp_dir().join(format!("moonterminal-core-{name}"));
        let what = "make the install's temporary folder";
        let dir = step(what, &temp, std::path::absolute(&temp))?;
        step(what, &dir, std::fs::create_dir(&dir))?;
        Ok(Self(dir))
    }
}

impl Drop for Work {
    /// Delete the folder with what is left in it.
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A service handle, closed on drop.
struct Service(SC_HANDLE);

impl Service {
    /// The service of the core at `port`, opened to read its status; `None` when there is none.
    fn open(port: u16) -> io::Result<Option<Self>> {
        // SAFETY: the local computer's active database.
        let manager =
            unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT) };
        if manager.is_null() {
            return Err(io::Error::last_os_error());
        }
        let manager = Service(manager);
        let name = wide(service_name(port));
        // SAFETY: the name is NUL-terminated.
        let handle = unsafe { OpenServiceW(manager.0, name.as_ptr(), SERVICE_QUERY_STATUS) };
        if !handle.is_null() {
            return Ok(Some(Self(handle)));
        }
        match io::Error::last_os_error() {
            e if e.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) => Ok(None),
            e => Err(e),
        }
    }
}

impl Drop for Service {
    /// Close the handle.
    fn drop(&mut self) {
        // SAFETY: a handle this owns.
        unsafe { CloseServiceHandle(self.0) };
    }
}

/// Every open IPv4 UDP port.
pub(super) fn udp_ports() -> io::Result<Vec<u16>> {
    Ok(udp_table()?.into_iter().map(|(port, _)| port).collect())
}

/// Who has UDP port `port`: the process `core`, as the only one, or another.
pub(super) fn port_holder(port: u16, core: Option<u32>) -> io::Result<Holder> {
    let table = udp_table()?;
    let mut owners = table.iter().filter(|(used, _)| *used == port).peekable();
    if owners.peek().is_none() {
        return Ok(Holder::Free);
    }
    match core {
        Some(core) if owners.all(|(_, pid)| *pid == core) => Ok(Holder::Core),
        _ => Ok(Holder::Other),
    }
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
                table.as_mut_ptr().cast::<core::ffi::c_void>(),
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
