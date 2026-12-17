//! What a local core needs of Windows: a service of its own under a virtual account, which the
//! administrator's half of this program creates, changes and deletes, and which the user who
//! installed it starts, stops and looks at; and who has which UDP port.
//!
//! # The administrator's half
//!
//! A service is the system's to create, so the install, a new key, the start with the computer and
//! the deletion run in a second copy of this program that Windows starts with an administrator's
//! rights after its prompt ([`elevated`], [`run_admin_if_asked`]). The request and the answer go
//! through a folder of the user's own in the temporary one, never the command line, which every
//! program may read. That copy acts only on the terminal's own roots of cores and the core folders
//! right under them, whatever it is asked.
//!
//! # Who may do what
//!
//! The core runs as `NT SERVICE\<name>`, an account of its own with no password and no rights
//! beyond its folder, and with only the one privilege it needs, to pass through folders: a virtual
//! account otherwise holds the right to act as whoever connects to it, which would let a program in
//! its place reach the system's own. Its folder is the administrators' and the system's, the
//! service may change it, and the user who installed it may read it (the marker says the port, and
//! the logs are the user's). Nobody else may write there, so nobody else can put a program in the
//! service's place; the roots above it are locked the same way, so no folder can be renamed in its
//! place either. The administrator's half follows no link on its way there (`safe_fs`): a folder of
//! the terminal's that another user made, or laid as a junction, is refused, never taken over. The service lets that user start, stop and query it, and lets the core do the same,
//! as its updater restarts it so (`--restart-service`). Changing its program, account or start is
//! the administrators' alone: any of those is a way to run anything under it.

use std::ffi::{OsStr, c_void};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INSUFFICIENT_BUFFER, ERROR_SERVICE_ALREADY_RUNNING,
    ERROR_SERVICE_CANNOT_ACCEPT_CTRL, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_EXISTS,
    ERROR_SERVICE_NOT_ACTIVE, ERROR_SERVICE_SPECIFIC_ERROR, ERROR_SUCCESS, HANDLE, LocalFree,
    WAIT_OBJECT_0,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedUdpTable, MIB_UDPROW_OWNER_PID, UDP_TABLE_OWNER_PID,
};
use windows_sys::Win32::Networking::WinSock::AF_INET;
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    SE_FILE_OBJECT, SetNamedSecurityInfoW,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
    GetTokenInformation, LookupAccountNameW, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SID_NAME_USE, TOKEN_QUERY,
    TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::DELETE;
use windows_sys::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW,
    QueryServiceConfigW, QueryServiceStatusEx, SC_ACTION, SC_ACTION_RESTART, SC_HANDLE,
    SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE, SC_STATUS_PROCESS_INFO, SERVICE_ALL_ACCESS,
    SERVICE_AUTO_START, SERVICE_CHANGE_CONFIG, SERVICE_CONFIG_DESCRIPTION,
    SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONFIG_PRESHUTDOWN_INFO,
    SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO, SERVICE_CONTROL_STOP, SERVICE_DEMAND_START,
    SERVICE_DESCRIPTIONW, SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONSW, SERVICE_NO_CHANGE,
    SERVICE_PRESHUTDOWN_INFO, SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS,
    SERVICE_REQUIRED_PRIVILEGES_INFOW, SERVICE_START, SERVICE_START_PENDING, SERVICE_STATUS,
    SERVICE_STATUS_PROCESS, SERVICE_STOP, SERVICE_STOP_PENDING, SERVICE_STOPPED,
    SERVICE_WIN32_OWN_PROCESS, SetServiceObjectSecurity, StartServiceW,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcessToken, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    ShellExecuteExW,
};
use zeroize::Zeroizing;

use super::{Error, Holder, LocalCore, MARKER, PROGRAM, Package, STOP_TIMEOUT, Status};

#[path = "safe_fs.rs"]
mod safe_fs;

/// Windows reports a program it could not start through the start itself, not an exit code.
pub(super) const EXIT_EXEC: Option<u32> = None;
/// The first argument the administrator's half is started with.
const ADMIN: &str = "local-core-admin";
/// The request in the folder the two halves share.
const REQUEST: &str = "request.json";
/// The answer in it.
const ANSWER: &str = "answer.json";
/// The settings archive of an install in it.
const SETTINGS: &str = "settings.zip";
/// How the administrator's half ends when it will not use the shared folder, which it then writes
/// nothing to, not even its answer: the folder is a link or is reached through one ...
const SHARED_LINK: u32 = 3;
/// ... is not there ...
const SHARED_MISSING: u32 = 4;
/// ... the system would not open it ...
const SHARED_DENIED: u32 = 5;
/// ... what it is could not be told ...
const SHARED_UNKNOWN: u32 = 6;
/// ... it is a file ...
const SHARED_NOT_FOLDER: u32 = 7;
/// ... or another program holds it open for writing.
const SHARED_BUSY: u32 = 8;
/// The half was started without its folder.
const NO_FOLDER: u32 = 2;
/// The half could not write its answer.
const NO_ANSWER: u32 = 1;
/// The terminal's folder in `ProgramData`, which holds its roots of cores.
const TERMINAL: &str = "MoonTerminal";
/// How long a stop waits for a starting core to take it.
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(60);
/// How often that is tried again.
const ACCEPT_POLL: Duration = Duration::from_millis(250);
/// The one privilege the core's account keeps: passing through folders it may not list, as on the
/// way to its own. Not `SeImpersonatePrivilege`, which a virtual account has by default.
const PRIVILEGES: &str = "SeChangeNotifyPrivilege";
/// How long Windows waits for a core to save at a shutdown: as long as a stop is waited for.
const PRESHUTDOWN: Duration = STOP_TIMEOUT;
/// After a crash the service starts again this much later, as the server's `RestartSec=5`.
const RESTART_DELAY: Duration = Duration::from_secs(5);
/// Read and run a folder's files, and list it: `FILE_GENERIC_READ | FILE_GENERIC_EXECUTE`.
const READ_RUN: &str = "0x1200a9";
/// Change a folder's files, but not its access: the rights of "Modify".
const MODIFY: &str = "0x1301bf";

/// What the administrator's half is asked to do.
#[derive(Serialize, Deserialize)]
enum Request {
    /// Install a core under `root` and create its service, for the user with the SID `user`.
    Install {
        root: PathBuf,
        package: Source,
        reserved: Vec<u16>,
        user: String,
    },
    /// Leave `key` for the stopped core in `dir`.
    Key { dir: PathBuf, key: String },
    /// Let the core in `dir` start with the computer, or not.
    StartsWithSystem { dir: PathBuf, on: bool },
    /// Delete the stopped core in `dir`, with its service.
    Uninstall { dir: PathBuf },
}

/// A [`Package`] that can be written down.
#[derive(Serialize, Deserialize)]
enum Source {
    File(PathBuf),
    Url {
        url: String,
        sha256: Option<[u8; 32]>,
    },
}

/// What an install made.
#[derive(Serialize, Deserialize)]
struct Installed {
    dir: PathBuf,
    port: u16,
    key: String,
}

/// The answer of the administrator's half.
type Answer = Result<Option<Installed>, Error>;

/// Every core installed under `root`: the folders with our marker.
pub(super) fn installed(root: &Path) -> Vec<LocalCore> {
    let entries = std::fs::read_dir(root).into_iter().flatten();
    entries
        .filter_map(|entry| super::open(&entry.ok()?.path()))
        .collect()
}

/// The folder the cores beside `core` are in.
pub(super) fn root_of(core: &LocalCore) -> Option<PathBuf> {
    core.dir.parent().map(Path::to_path_buf)
}

/// Install a core under `root` through the administrator's half. It starts with the computer.
pub(super) fn install(
    root: &Path,
    package: Package<'_>,
    settings: Option<&[u8]>,
    reserved: &[u16],
) -> Result<(LocalCore, Zeroizing<String>), Error> {
    let package = match package {
        Package::File(path) => Source::File(std::path::absolute(path)?),
        Package::Url { url, sha256 } => Source::Url {
            url: url.to_owned(),
            sha256,
        },
    };
    let request = Request::Install {
        root: root.to_path_buf(),
        package,
        reserved: reserved.to_vec(),
        user: current_user()?,
    };
    let installed = elevated(&request, settings)?
        .ok_or_else(|| Error::Local("the install answered nothing".into()))?;
    let core = LocalCore {
        dir: installed.dir,
        port: installed.port,
    };
    Ok((core, Zeroizing::new(installed.key)))
}

/// What the service manager says of the service of `core`. A service that is not there is a
/// stopped one: its install was cut off, and only its deletion is left.
pub(super) fn status(core: &LocalCore) -> io::Result<Status> {
    service_status(&core.dir)
}

/// What the service manager says of the service of the core in `dir`.
fn service_status(dir: &Path) -> io::Result<Status> {
    let Some(service) = Service::open(dir, SERVICE_QUERY_STATUS)? else {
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

/// Start the service of `core`; one that runs already is fine.
pub(super) fn start(core: &LocalCore) -> io::Result<()> {
    let service = Service::open(&core.dir, SERVICE_START)?.ok_or_else(not_installed)?;
    // SAFETY: no arguments are passed.
    if unsafe { StartServiceW(service.0, 0, std::ptr::null()) } != 0 {
        return Ok(());
    }
    match io::Error::last_os_error() {
        e if e.raw_os_error() == Some(ERROR_SERVICE_ALREADY_RUNNING as i32) => Ok(()),
        e => Err(e),
    }
}

/// Ask the service of `core` to stop. One still starting cannot take the request yet, and is asked
/// again until it can.
pub(super) fn stop(core: &LocalCore) -> io::Result<()> {
    let Some(service) = Service::open(&core.dir, SERVICE_STOP)? else {
        return Ok(());
    };
    let deadline = Instant::now() + ACCEPT_TIMEOUT;
    loop {
        let mut seen = SERVICE_STATUS::default();
        // SAFETY: `seen` is a live SERVICE_STATUS.
        if unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut seen) } != 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error().map(|code| code as u32) {
            Some(ERROR_SERVICE_NOT_ACTIVE) => return Ok(()),
            Some(ERROR_SERVICE_CANNOT_ACCEPT_CTRL)
                if seen.dwCurrentState == SERVICE_START_PENDING && Instant::now() < deadline =>
            {
                std::thread::sleep(ACCEPT_POLL);
            }
            // Stopping already.
            Some(ERROR_SERVICE_CANNOT_ACCEPT_CTRL) => return Ok(()),
            _ => return Err(e),
        }
    }
}

/// Whether the service of `core` starts with the computer.
pub(super) fn starts_with_system(core: &LocalCore) -> io::Result<bool> {
    let Some(service) = Service::open(&core.dir, SERVICE_QUERY_CONFIG)? else {
        return Ok(false);
    };
    let mut needed = 0;
    // SAFETY: a null buffer of size 0 asks for the size.
    unsafe { QueryServiceConfigW(service.0, std::ptr::null_mut(), 0, &mut needed) };
    // In u64, the alignment of the structure's pointers.
    let mut buffer = vec![0u64; (needed as usize).div_ceil(size_of::<u64>())];
    // SAFETY: the buffer holds `needed` bytes, aligned for QUERY_SERVICE_CONFIGW.
    let read = unsafe {
        QueryServiceConfigW(
            service.0,
            buffer.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>(),
            needed,
            &mut needed,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call filled the structure at the buffer's start.
    let config = unsafe { &*buffer.as_ptr().cast::<QUERY_SERVICE_CONFIGW>() };
    Ok(config.dwStartType == SERVICE_AUTO_START)
}

/// Let the service of `core` start with the computer, or not, through the administrator's half.
pub(super) fn set_starts_with_system(core: &LocalCore, on: bool) -> Result<(), Error> {
    let request = Request::StartsWithSystem {
        dir: core.dir.clone(),
        on,
    };
    elevated(&request, None).map(|_| ())
}

/// Leave `key` for the stopped `core`, through the administrator's half: its folder is not the
/// user's to write.
pub(super) fn give_key(core: &LocalCore, key: &str) -> Result<(), Error> {
    let request = Request::Key {
        dir: core.dir.clone(),
        key: key.to_owned(),
    };
    elevated(&request, None).map(|_| ())
}

/// Delete the stopped `core`, with its service, through the administrator's half.
pub(super) fn uninstall(core: &LocalCore) -> Result<(), Error> {
    let request = Request::Uninstall {
        dir: core.dir.clone(),
    };
    elevated(&request, None).map(|_| ())
}

/// Have the administrator's half do `request` and give its answer. Windows asks the user first;
/// a refusal is [`Error::Declined`].
fn elevated(request: &Request, settings: Option<&[u8]>) -> Result<Option<Installed>, Error> {
    let shared = Shared::new()?;
    let text = serde_json::to_vec(request).map_err(|e| Error::Local(e.to_string()))?;
    std::fs::write(shared.0.join(REQUEST), Zeroizing::new(text).as_slice())?;
    if let Some(settings) = settings {
        std::fs::write(shared.0.join(SETTINGS), settings)?;
    }
    // Made here, by the user: the administrator's half writes into it and makes nothing.
    std::fs::write(shared.0.join(ANSWER), b"")?;
    let exe = std::env::current_exe()?;
    let (verb, file) = (wide("runas"), wide(&exe));
    // The folder as the system names it: a link above it on the user's own way to the temporary
    // folder (a moved profile, SUBST) is resolved here, and any link the half meets is a new one.
    let resolved = std::fs::canonicalize(&shared.0)?;
    let parameters = wide(format!("{ADMIN} \"{}\"", resolved.display()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: parameters.as_ptr(),
        // SW_HIDE: the half opens no window anyway.
        nShow: 0,
        ..Default::default()
    };
    // SAFETY: every string is NUL-terminated and lives through the call; `info` is live.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let process = Handle(info.hProcess);
    // SAFETY: the handle is the half's process, open while `process` lives.
    if unsafe { WaitForSingleObject(process.0, INFINITE) } != WAIT_OBJECT_0 {
        return Err(io::Error::last_os_error().into());
    }
    let mut code = 0;
    // SAFETY: as above; `code` is writable.
    unsafe { GetExitCodeProcess(process.0, &mut code) };
    // The file is there from the start: an empty one is no answer.
    let answer = std::fs::read(shared.0.join(ANSWER))
        .and_then(|answer| match answer.is_empty() {
            true => Err(io::Error::new(io::ErrorKind::NotFound, "an empty answer")),
            false => Ok(answer),
        })
        .map(Zeroizing::new)
        .map_err(|e| {
            let folder = resolved.display();
            Error::Local(match code {
                SHARED_LINK => format!(
                    "the administrator's half refused {folder}: it is a link or is reached through one"
                ),
                SHARED_MISSING => format!("the administrator's half did not find {folder}"),
                SHARED_DENIED => format!("the administrator's half was not let open {folder}"),
                SHARED_UNKNOWN => format!(
                    "the administrator's half could not tell what {folder} is, so it did not use it"
                ),
                SHARED_NOT_FOLDER => format!("the administrator's half found a file at {folder}"),
                SHARED_BUSY => format!(
                    "another program holds {folder} open, so the administrator's half did not use it"
                ),
                NO_ANSWER => format!(
                    "the administrator's half could not write its answer in {folder}"
                ),
                code => format!("the administrator's half ended with {code:#x} and no answer: {e}"),
            })
        })?;
    serde_json::from_slice::<Answer>(&answer)
        .map_err(|e| Error::Local(format!("the administrator's half answered: {e}")))?
}

/// Run as the administrator's half when the command line asks for it.
pub(super) fn run_admin_if_asked() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|first| first != ADMIN) {
        return None;
    }
    let Some(shared) = args.next().map(PathBuf::from) else {
        return Some(NO_FOLDER as i32);
    };
    // Nothing is read, written or deleted in a folder that is a link or is reached through one.
    let shared = match safe_fs::SharedDir::open(&shared) {
        Ok(shared) => shared,
        Err(refusal) => {
            let code = match refusal {
                safe_fs::SharedRefusal::Link => SHARED_LINK,
                safe_fs::SharedRefusal::Missing => SHARED_MISSING,
                safe_fs::SharedRefusal::Denied => SHARED_DENIED,
                safe_fs::SharedRefusal::Unknown => SHARED_UNKNOWN,
                safe_fs::SharedRefusal::NotFolder => SHARED_NOT_FOLDER,
                safe_fs::SharedRefusal::Busy => SHARED_BUSY,
            };
            return Some(code as i32);
        }
    };
    let answer: Answer = shared
        .take(REQUEST)
        .and_then(|text| {
            text.map(Zeroizing::new)
                .ok_or(Error::Local("no request".into()))
        })
        .and_then(|text| {
            serde_json::from_slice::<Request>(&text).map_err(|e| Error::Local(e.to_string()))
        })
        .and_then(|request| serve(request, &shared));
    let written = serde_json::to_vec(&answer)
        .map(Zeroizing::new)
        .is_ok_and(|text| shared.write(ANSWER, text.as_slice()).is_ok());
    Some(if written { 0 } else { NO_ANSWER as i32 })
}

/// Do `request`, as an administrator. `shared` is the folder it came in.
fn serve(request: Request, shared: &safe_fs::SharedDir) -> Answer {
    match request {
        Request::Install {
            root,
            package,
            reserved,
            user,
        } => {
            let user = sid(&user)?;
            let root = secure_root(&root)?;
            let settings = shared.read(SETTINGS)?;
            let package = match &package {
                Source::File(path) => Package::File(path),
                Source::Url { url, sha256 } => Package::Url {
                    url,
                    sha256: *sha256,
                },
            };
            let (core, key) = super::install_files(&root, package, settings.as_deref(), &reserved)?;
            if let Err(e) = register(core.dir(), &user) {
                let _ = delete_service(core.dir());
                let _ = super::remove_files(core.dir());
                return Err(e);
            }
            Ok(Some(Installed {
                dir: core.dir,
                port: core.port,
                key: key.to_string(),
            }))
        }
        Request::Key { dir, key } => {
            let dir = core_dir(&dir)?;
            if service_status(&dir)?.up {
                return Err(Error::StillRunning);
            }
            super::write_key(&dir, &key).map(|()| None)
        }
        Request::StartsWithSystem { dir, on } => {
            let dir = core_dir(&dir)?;
            let service = Service::open(&dir, SERVICE_CHANGE_CONFIG)?.ok_or_else(not_installed)?;
            service.starts_with_system(on)?;
            Ok(None)
        }
        Request::Uninstall { dir } => {
            let dir = core_dir(&dir)?;
            if service_status(&dir)?.up {
                return Err(Error::StillRunning);
            }
            delete_service(&dir)?;
            super::remove_files(&dir).map(|()| None)
        }
    }
}

/// The terminal's roots of cores, under `ProgramData` as Windows names it: the cores of a user and
/// of a development package.
fn roots() -> Result<[PathBuf; 2], Error> {
    let terminal = safe_fs::program_data()?.join(TERMINAL);
    Ok([terminal.join("cores"), terminal.join("cores-dev")])
}

/// Make the asked `root` safe to fill, or refuse it. Only the administrators and the system may
/// change it or the folder of the terminal's above it, so nobody else can rename either or slip a
/// folder of theirs in a core's place, and neither is a link or reached through one. One already
/// there is taken only when it is the administrators': one another user made is refused, never
/// taken over. Every user may list them, to find the cores each may read.
fn secure_root(root: &Path) -> Result<PathBuf, Error> {
    let roots = roots()?;
    let root = roots
        .into_iter()
        .find(|known| same(known, root))
        .ok_or_else(|| not_ours(root))?;
    let terminal = root.parent().ok_or_else(|| not_ours(&root))?;
    let program_data = terminal.parent().ok_or_else(|| not_ours(&root))?;
    safe_fs::check_dir(program_data)?;
    let sddl = format!("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;;{READ_RUN};;;BU)");
    safe_fs::secure_dir(terminal, &sddl)?;
    safe_fs::secure_dir(&root, &sddl)?;
    Ok(root)
}

/// A core folder of the terminal's, with its marker, right under one of its roots; neither, nor
/// any folder above them, a link or another's.
fn core_dir(dir: &Path) -> Result<PathBuf, Error> {
    let roots = roots()?;
    let root = dir
        .parent()
        .and_then(|parent| roots.into_iter().find(|known| same(known, parent)));
    let (Some(root), Some(name)) = (root, dir.file_name()) else {
        return Err(not_ours(dir));
    };
    let dir = root.join(name);
    for folder in dir.ancestors().take(4) {
        safe_fs::check_dir(folder)?;
    }
    if !dir.join(MARKER).is_file() {
        return Err(Error::Local(format!("{} holds no core", dir.display())));
    }
    Ok(dir)
}

/// The refusal of a folder that is not one of the terminal's cores.
fn not_ours(path: &Path) -> Error {
    let shown = path.display();
    Error::Local(format!("{shown} is not a folder of the terminal's cores"))
}

/// Whether `a` and `b` name one folder: Windows compares names without case.
fn same(a: &Path, b: &Path) -> bool {
    let name = |path: &Path| {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        path.to_string_lossy().trim_end_matches('\\').to_lowercase()
    };
    name(a) == name(b)
}

/// Create the service of the core in `dir`, starting with the computer, and give its folder and
/// the service their access.
fn register(dir: &Path, user: &str) -> Result<(), Error> {
    let name = service_name(dir)?;
    let account = format!("NT SERVICE\\{name}");
    let program = format!("\"{}\" --service", dir.join(PROGRAM).display());
    let service = Service::create(&name, &program, &account)?;
    let mut description = wide(format!("Moonbot core of MoonTerminal in {}", dir.display()));
    service.configure(
        SERVICE_CONFIG_DESCRIPTION,
        &SERVICE_DESCRIPTIONW {
            lpDescription: description.as_mut_ptr(),
        },
    )?;
    let mut privileges: Vec<u16> = OsStr::new(PRIVILEGES).encode_wide().chain([0, 0]).collect();
    service.configure(
        SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO,
        &SERVICE_REQUIRED_PRIVILEGES_INFOW {
            pmszRequiredPrivileges: privileges.as_mut_ptr(),
        },
    )?;
    service.configure(
        SERVICE_CONFIG_PRESHUTDOWN_INFO,
        &SERVICE_PRESHUTDOWN_INFO {
            dwPreshutdownTimeout: PRESHUTDOWN.as_millis() as u32,
        },
    )?;
    // A crash restarts it; a core that stops by itself, its settings refused among them, does not.
    let mut restart = [SC_ACTION {
        Type: SC_ACTION_RESTART,
        Delay: RESTART_DELAY.as_millis() as u32,
    }; 3];
    service.configure(
        SERVICE_CONFIG_FAILURE_ACTIONS,
        &SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: 24 * 60 * 60,
            cActions: restart.len() as u32,
            lpsaActions: restart.as_mut_ptr(),
            ..Default::default()
        },
    )?;
    service.starts_with_system(true)?;
    let core = account_sid(&account)?;
    // The defaults of a new service, then the user and the core's own account: start, stop, query.
    service.secure(&format!(
        "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)\
         (A;;CCLCSWLOCRRC;;;IU)(A;;CCLCSWLOCRRC;;;SU)\
         (A;;CCLCSWRPWPLOCRRC;;;{user})(A;;LCRPWP;;;{core})"
    ))?;
    secure_folder(
        dir,
        &format!(
            "O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;{MODIFY};;;{core})\
             (A;OICI;{READ_RUN};;;{user})"
        ),
    )
}

/// Delete the service of the core in `dir`; one that is not there is fine.
fn delete_service(dir: &Path) -> Result<(), Error> {
    let Some(service) = Service::open(dir, DELETE)? else {
        return Ok(());
    };
    // SAFETY: the handle is open for DELETE.
    if unsafe { DeleteService(service.0) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

/// Give `dir` and everything in it the owner and access the SDDL text `sddl` says, inherited by
/// what is in it and by nothing from above.
fn secure_folder(dir: &Path, sddl: &str) -> Result<(), Error> {
    let descriptor = Descriptor::parse(sddl)?;
    let mut owner: PSID = std::ptr::null_mut();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let (mut defaulted, mut present) = (0, 0);
    // SAFETY: the descriptor is valid while `descriptor` lives; the out pointers point into it.
    let read = unsafe {
        GetSecurityDescriptorOwner(descriptor.0, &mut owner, &mut defaulted) != 0
            && GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut dacl, &mut defaulted) != 0
    };
    if !read {
        return Err(io::Error::last_os_error().into());
    }
    let path = wide(dir);
    let what = OWNER_SECURITY_INFORMATION
        | DACL_SECURITY_INFORMATION
        | PROTECTED_DACL_SECURITY_INFORMATION;
    // SAFETY: the path is NUL-terminated; owner and DACL live in `descriptor`. The call passes the
    // inherited entries on to what the folder holds.
    let code = unsafe {
        SetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            what,
            owner,
            std::ptr::null_mut(),
            dacl,
            std::ptr::null(),
        )
    };
    if code != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(code as i32).into());
    }
    Ok(())
}

/// The service name of the core in `dir`, from its root and its folder: `MoonTerminal-cores-core-1`.
fn service_name(dir: &Path) -> Result<String, Error> {
    let part = |path: Option<&Path>| {
        let name = path.and_then(Path::file_name).and_then(OsStr::to_str)?;
        let safe = |c: char| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        };
        Some(name.chars().map(safe).collect::<String>())
    };
    match (part(dir.parent()), part(Some(dir))) {
        (Some(root), Some(core)) => Ok(format!("MoonTerminal-{root}-{core}")),
        _ => Err(Error::Local(format!("{} names no core", dir.display()))),
    }
}

/// The SID of this process's user, as text.
fn current_user() -> Result<String, Error> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo-handle of this process; `token` is writable.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let token = Handle(token);
    let mut needed = 0;
    // SAFETY: a null buffer of size 0 asks for the size.
    unsafe { GetTokenInformation(token.0, TokenUser, std::ptr::null_mut(), 0, &mut needed) };
    let mut buffer = vec![0u64; (needed as usize).div_ceil(size_of::<u64>())];
    // SAFETY: the buffer holds `needed` bytes, aligned for TOKEN_USER.
    let read = unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: the call filled a TOKEN_USER at the buffer's start, its SID inside the buffer.
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    sid_text(user.User.Sid)
}

/// The SID of `account`, as text.
fn account_sid(account: &str) -> Result<String, Error> {
    let name = wide(account);
    let (mut size, mut domain_size) = (0u32, 0u32);
    let mut kind: SID_NAME_USE = 0;
    // SAFETY: null buffers of size 0 ask for the sizes.
    unsafe {
        LookupAccountNameW(
            std::ptr::null(),
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            &mut domain_size,
            &mut kind,
        )
    };
    let mut sid = vec![0u64; (size as usize).div_ceil(size_of::<u64>())];
    let mut domain = vec![0u16; domain_size as usize];
    // SAFETY: both buffers hold the sizes asked for.
    let found = unsafe {
        LookupAccountNameW(
            std::ptr::null(),
            name.as_ptr(),
            sid.as_mut_ptr().cast(),
            &mut size,
            domain.as_mut_ptr(),
            &mut domain_size,
            &mut kind,
        )
    };
    if found == 0 {
        return Err(io::Error::last_os_error().into());
    }
    sid_text(sid.as_mut_ptr().cast())
}

/// `sid` as text, `S-1-5-…`.
fn sid_text(sid: PSID) -> Result<String, Error> {
    let mut text: *mut u16 = std::ptr::null_mut();
    // SAFETY: `sid` is valid; the system allocates `text`, freed below.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: a NUL-terminated string the call made.
    let length = (0..).take_while(|&i| unsafe { *text.add(i) } != 0).count();
    // SAFETY: as above, `length` characters long.
    let value = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) });
    // SAFETY: allocated by the call with LocalAlloc.
    unsafe { LocalFree(text.cast()) };
    Ok(value)
}

/// `text` when it is a SID as text: it goes into SDDL, where anything else could add an entry.
fn sid(text: &str) -> Result<String, Error> {
    let digits = text.strip_prefix("S-1-");
    if !digits.is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit() || c == '-')) {
        return Err(Error::Local(format!("not a SID: {text:?}")));
    }
    Ok(text.to_owned())
}

/// The error of a core whose service is not there.
fn not_installed() -> io::Error {
    io::Error::other("the core's service is not installed: remove the core and install it again")
}

/// A service handle, closed on drop.
struct Service(SC_HANDLE);

impl Service {
    /// The service of the core in `dir`, opened for `access`; `None` when there is none.
    fn open(dir: &Path, access: u32) -> io::Result<Option<Self>> {
        let name = service_name(dir).map_err(|e| io::Error::other(e.to_string()))?;
        let manager = Manager::open(SC_MANAGER_CONNECT)?;
        let name = wide(name);
        // SAFETY: the name is NUL-terminated.
        let handle = unsafe { OpenServiceW(manager.0, name.as_ptr(), access) };
        if !handle.is_null() {
            return Ok(Some(Self(handle)));
        }
        match io::Error::last_os_error() {
            e if e.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) => Ok(None),
            e => Err(e),
        }
    }

    /// Create the service `name` running `program` as `account`; an existing one of that name,
    /// left by an install that was cut off, is set to the same.
    fn create(name: &str, program: &str, account: &str) -> Result<Self, Error> {
        let manager = Manager::open(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
        let (display, name) = (wide(format!("Moonbot core ({name})")), wide(name));
        let (program, account) = (wide(program), wide(account));
        // SAFETY: every string is NUL-terminated and lives through the call.
        let handle = unsafe {
            CreateServiceW(
                manager.0,
                name.as_ptr(),
                display.as_ptr(),
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_DEMAND_START,
                SERVICE_ERROR_NORMAL,
                program.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                account.as_ptr(),
                std::ptr::null(),
            )
        };
        if !handle.is_null() {
            return Ok(Self(handle));
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(ERROR_SERVICE_EXISTS as i32) {
            return Err(e.into());
        }
        // SAFETY: the name is NUL-terminated.
        let handle = unsafe { OpenServiceW(manager.0, name.as_ptr(), SERVICE_ALL_ACCESS) };
        if handle.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let service = Self(handle);
        // SAFETY: as for the creation.
        let changed = unsafe {
            ChangeServiceConfigW(
                service.0,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_DEMAND_START,
                SERVICE_ERROR_NORMAL,
                program.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                account.as_ptr(),
                std::ptr::null(),
                display.as_ptr(),
            )
        };
        if changed == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(service)
    }

    /// Let the service start with the computer, or only when it is started.
    fn starts_with_system(&self, on: bool) -> io::Result<()> {
        let start = if on {
            SERVICE_AUTO_START
        } else {
            SERVICE_DEMAND_START
        };
        // SAFETY: null strings change nothing.
        let changed = unsafe {
            ChangeServiceConfigW(
                self.0,
                SERVICE_NO_CHANGE,
                start,
                SERVICE_NO_CHANGE,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if changed == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Set the optional configuration `level` to `info`.
    fn configure<T>(&self, level: u32, info: &T) -> io::Result<()> {
        let info = (info as *const T).cast::<c_void>();
        // SAFETY: `info` is the structure `level` names, live through the call.
        if unsafe { ChangeServiceConfig2W(self.0, level, info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Give the service the access the SDDL text `sddl` says.
    fn secure(&self, sddl: &str) -> Result<(), Error> {
        let descriptor = Descriptor::parse(sddl)?;
        // SAFETY: a valid descriptor, live through the call.
        let set =
            unsafe { SetServiceObjectSecurity(self.0, DACL_SECURITY_INFORMATION, descriptor.0) };
        if set == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }
}

impl Drop for Service {
    /// Close the handle.
    fn drop(&mut self) {
        // SAFETY: a handle this owns.
        unsafe { CloseServiceHandle(self.0) };
    }
}

/// The service control manager, closed on drop.
struct Manager(SC_HANDLE);

impl Manager {
    /// Connect to it for `access`.
    fn open(access: u32) -> io::Result<Self> {
        // SAFETY: the local computer's active database.
        let handle = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), access) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }
}

impl Drop for Manager {
    /// Close the handle.
    fn drop(&mut self) {
        // SAFETY: a handle this owns.
        unsafe { CloseServiceHandle(self.0) };
    }
}

/// A security descriptor made from SDDL text, freed on drop.
struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    /// Parse `sddl`.
    fn parse(sddl: &str) -> Result<Self, Error> {
        let text = wide(sddl);
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: the text is NUL-terminated; the system allocates the descriptor.
        let made = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        };
        if made == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(Self(descriptor))
    }
}

impl Drop for Descriptor {
    /// Free the descriptor.
    fn drop(&mut self) {
        // SAFETY: allocated by the parse with LocalAlloc.
        unsafe { LocalFree(self.0.cast()) };
    }
}

/// A kernel handle, closed on drop.
struct Handle(HANDLE);

impl Drop for Handle {
    /// Close the handle.
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: a handle this owns.
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// The folder the two halves share, in the user's temporary folder, deleted on drop.
struct Shared(PathBuf);

impl Shared {
    /// Make a new one.
    fn new() -> Result<Self, Error> {
        let mut random = [0u8; 8];
        getrandom::getrandom(&mut random).map_err(|e| Error::Local(e.to_string()))?;
        let name: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let dir = std::env::temp_dir().join(format!("moonterminal-core-{name}"));
        std::fs::create_dir(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Shared {
    /// Delete the folder with what is left in it.
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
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
