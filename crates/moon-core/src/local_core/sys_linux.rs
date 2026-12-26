//! What a local core needs of Linux: the install of a server, run on this computer, and who has
//! which UDP port, read from `/proc`.
//!
//! The core goes on exactly as on a server: the server's own install script
//! (`moon-remote/remote/moonbot-move.sh`, step `install-fresh`, with `local` for no firewall
//! opening, no swap and no change to the network setup) runs as root, behind one prompt for the administrator's password (`pkexec`). That
//! gives the core its system service `moonbot@<folder>.service`, the `mb` command, the core's own
//! updates and its MoonProto restart, as a server has them. The same run lets the installing user
//! start and stop that one service, and nothing more, without a password from then on (a polkit
//! rule); a new key, the end of its start with the computer (after a move to a server) and the
//! deletion ask for the password again, as each is root's.
//!
//! The core's folder is root's, so the terminal keeps a record of each core it installed (its
//! folder and port) in a folder of the user's own; [`installed`] reads those.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{Error, Holder, LocalCore, Package, Status, Unfit, free_port};
use crate::config::paths;

/// How the service manager reports a program it could not start (`EXIT_EXEC`): gone, or in a
/// folder that may not run programs.
pub(super) const EXIT_EXEC: Option<u32> = Some(203);
/// The server's install script, the one copy both crates run.
pub(super) const SCRIPT: &str = include_str!("../../../moon-remote/remote/moonbot-move.sh");
/// Where a new core goes, as a new server core does: `/root/mbcore`, or `-2`, `-3`… beside it.
const BASE: &str = "mbcore";
/// The tables of the UDP sockets of this computer, IPv4 and IPv6: a core may listen on either.
const UDP_TABLES: [&str; 2] = ["/proc/net/udp", "/proc/net/udp6"];
/// What `pkexec` answers when nobody allowed the change.
const PKEXEC_DISMISSED: i32 = 126;
/// What it answers when it could not ask at all, or the password was wrong three times.
const PKEXEC_NOT_AUTHORIZED: i32 = 127;

/// The root half of every change: run by `pkexec /bin/sh -c`, with the server's script as its
/// first argument, so that no file a user could change between the prompt and the run is ever
/// executed. One step a call, each behind its own prompt:
///
/// - `install <user> <base> <port> <url> [settings]` — the server's `check` and `install-fresh`
///   (started, and starting with the computer), MoonProto at 127.0.0.1 through the core's own
///   command line once it has initialized, as on a server, and the polkit rule; prints `LOCAL_DIRECTORY=` and the core's JSON reply with
///   its key. A failure takes the core away again.
/// - `key <dir> <port>` — the stopped core takes the key on stdin at its next start, at `port`.
/// - `autostart <dir> off` — the service no longer starts with the computer.
/// - `uninstall <dir>` — the server's `remove`, and the polkit rule.
pub(super) const ADMIN: &str = r#"set -eu
script=$1
op=$2
shift 2
step() { sh -c "$script" moonbot-move "$@"; }
marker=.moonterminal-move
rules=/etc/polkit-1/rules.d
# The folder $1 without links, refused outside root's home: the user's record names it, and root
# must not write, change or delete anything the user could have laid a link into.
inside() {
    dir=$(realpath -m -- "$1")
    home=$(realpath -m -- /root)
    case $dir in "$home"/?*) ;; *) echo "$dir is not a core of the terminal" >&2; exit 1 ;; esac
}
# Set dir, unit and rule for the core folder $1, refused unless the terminal's install made it.
ours() {
    inside "$1"
    test -f "$dir/$marker" || { echo "$dir was not installed by MoonTerminal" >&2; exit 1; }
    unit=$(systemd-escape --path --template=moonbot@.service "$dir")
    rule="$rules/50-moonterminal-$(printf '%s' "$unit" | sha256sum | cut -c1-16).rules"
}
case $op in
install)
    user=$1
    base=$2
    port=$3
    url=$4
    shift 4
    case $user in ''|-*|*[!A-Za-z0-9._-]*) echo "Not a user name: $user" >&2; exit 1 ;; esac
    id -u -- "$user" >/dev/null
    step check "$port" </dev/null >/dev/null
    out=$(step install-fresh "$base" "$port" "$url" local "$@")
    dir=$(printf '%s\n' "$out" | sed -n 's/^MOVE_DIRECTORY=//p')
    rule=''
    # From here on a failure takes the started core away again, a refusal of its folder too.
    trap 'step remove "$dir" >/dev/null 2>&1 || true; test -z "$rule" || rm -f -- "$rule"' EXIT
    ours "$dir"
    # As on a server: the core takes its MoonProto setup once it has initialized.
    deadline=$(($(date +%s) + 180))
    while :; do
        # Bounded, as on a server: one probe can hang.
        status=$(timeout 10 sh -c "$script" moonbot-move mb "$dir" --status </dev/null 2>/dev/null || true)
        case $status in *'"state"'*) case $status in *'"initializing"'*) ;; *) break ;; esac ;; esac
        test "$(date +%s)" -lt "$deadline" || { echo 'The core is still initializing after 180 s' >&2; exit 1; }
        sleep 2
    done
    # Only the reply's error is told: a reply may carry the connection key.
    reply=$(step mb "$dir" --setup-moonproto --host 127.0.0.1 --port "$port" </dev/null) || {
        said=$(printf '%s' "$reply" | sed -n 's/.*"error" *: *"\([^"]*\)".*/\1/p')
        echo "The core refused its MoonProto setup: ${said:-no reason given}" >&2
        exit 1
    }
    js_unit=$(printf '%s' "$unit" | sed 's/\\/\\\\/g')
    mkdir -p -- "$rules"
    printf '%s\n' \
        "// Written by MoonTerminal: $user may start and stop the Moonbot core in $dir." \
        'polkit.addRule(function (action, subject) {' \
        '    if (action.id == "org.freedesktop.systemd1.manage-units" &&' \
        "        action.lookup(\"unit\") == \"$js_unit\" &&" \
        "        subject.user == \"$user\") {" \
        '        var verb = action.lookup("verb");' \
        '        if (verb == "start" || verb == "stop") {' \
        '            return polkit.Result.YES;' \
        '        }' \
        '    }' \
        '});' > "$rule"
    chmod 644 -- "$rule"
    trap - EXIT
    printf 'LOCAL_DIRECTORY=%s\n%s\n' "$dir" "$reply"
    ;;
key)
    ours "$1"
    case ${2:-} in ''|*[!0-9]*) exit 2 ;; esac
    ! systemctl is-active --quiet -- "$unit" || { echo "$unit runs: stop it first" >&2; exit 1; }
    umask 077
    cat > "$dir/MoonProtoSetup.key"
    printf '%s\n' "$2" > "$dir/$marker"
    echo LOCAL_OK
    ;;
autostart)
    ours "$1"
    case ${2:-} in
    off) systemctl disable -- "$unit" >/dev/null 2>&1 ;;
    *) exit 2 ;;
    esac
    echo LOCAL_OK
    ;;
uninstall)
    # A folder removed outside the terminal leaves only its unit's start and its rule to take away.
    inside "$1"
    if test ! -e "$dir"; then
        unit=$(systemd-escape --path --template=moonbot@.service "$dir")
        systemctl disable -- "$unit" >/dev/null 2>&1 || true
        rm -f -- "$rules/50-moonterminal-$(printf '%s' "$unit" | sha256sum | cut -c1-16).rules"
        echo LOCAL_OK
        exit 0
    fi
    ours "$1"
    step remove "$dir" >/dev/null
    rm -f -- "$rule"
    echo LOCAL_OK
    ;;
*)
    echo "unknown step $op" >&2
    exit 2
    ;;
esac
"#;

/// The terminal's record of a core it installed, in a folder of the user's own.
#[derive(Serialize, Deserialize)]
struct Record {
    /// The core's folder, root's.
    dir: PathBuf,
    /// Its MoonProto port.
    port: u16,
}

/// Why this computer cannot run the core as a server's service: no systemd, or no `pkexec` to ask
/// for the password with.
pub(super) fn unfit() -> Option<Unfit> {
    if !Path::new("/run/systemd/system").is_dir() {
        return Some(Unfit::NoSystemd);
    }
    let paths = std::env::var_os("PATH").unwrap_or_default();
    if !std::env::split_paths(&paths).any(|dir| dir.join("pkexec").is_file()) {
        return Some(Unfit::NoPkexec);
    }
    None
}

/// Every core the terminal recorded in `root`.
pub(super) fn installed(root: &Path) -> Vec<LocalCore> {
    let entries = std::fs::read_dir(root).into_iter().flatten().flatten();
    let records = entries.filter_map(|entry| {
        let record: Record = serde_json::from_slice(&std::fs::read(entry.path()).ok()?).ok()?;
        Some(LocalCore {
            dir: record.dir,
            port: record.port,
        })
    });
    records.collect()
}

/// Where the terminal's records of its cores are.
pub(super) fn default_root() -> PathBuf {
    paths::local_cores_dir()
}

/// Install a core as on a server, behind the administrator's password, and record it in `root`.
/// It runs, and starts with the computer.
pub(super) fn install(
    root: &Path,
    package: Package<'_>,
    settings: Option<&[u8]>,
    reserved: &[u16],
) -> Result<(LocalCore, Option<Zeroizing<String>>), Error> {
    let Package::Url(url) = package else {
        return Err(Error::BadPackage(
            "a Linux core is installed from its published package".into(),
        ));
    };
    let port = free_port(Some(root), reserved)?;
    let (user, port_text) = (user_name()?, port.to_string());
    let mut args = vec!["install", &user, BASE, &port_text, url];
    if settings.is_some() {
        args.push("settings");
    }
    let said = admin(&args, settings.unwrap_or_default())?;
    let dir = said
        .lines()
        .find_map(|line| line.strip_prefix("LOCAL_DIRECTORY="))
        .map(PathBuf::from)
        .ok_or_else(|| Error::Local("the install did not say where the core is".into()))?;
    let core = LocalCore { dir, port };
    let finished = finish_install(root, &core, &said);
    if finished.is_err() {
        // The core runs and starts with the computer: unknown to the terminal, nobody would stop
        // or remove it. Taken away again, behind one more prompt.
        let dir = path_text(&core.dir)?;
        if let Err(e) = admin(&["uninstall", dir], &[]) {
            log::warn!("local core in {dir}: not removed after a failed install: {e}");
        }
    }
    finished.map(|key| (core, Some(key)))
}

/// The key the installed `core` handed back in `said`, once the core is recorded in `root`.
fn finish_install(root: &Path, core: &LocalCore, said: &str) -> Result<Zeroizing<String>, Error> {
    let key = said
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| line.starts_with('{'))
        .and_then(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .and_then(|reply| {
            Some(Zeroizing::new(
                reply.get("key")?.as_str()?.trim().to_owned(),
            ))
        })
        .filter(|key| !key.is_empty())
        .ok_or_else(|| Error::Local("the core did not hand back a connection key".into()))?;
    record(root, core)?;
    Ok(key)
}

/// What the service manager says of the service of `core`.
pub(super) fn status(core: &LocalCore) -> io::Result<Status> {
    let unit = unit(&core.dir)?;
    let shown = systemctl(&[
        "show",
        "--property=ActiveState,SubState,MainPID,ExecMainStatus",
        "--",
        &unit,
    ])?;
    let mut status = Status::default();
    let (mut active, mut sub, mut code) = ("", "", None);
    for line in shown.lines() {
        match line.split_once('=') {
            Some(("ActiveState", value)) => active = value,
            Some(("SubState", value)) => sub = value,
            Some(("MainPID", value)) => status.pid = value.parse().ok().filter(|pid| *pid != 0),
            Some(("ExecMainStatus", value)) => code = value.parse::<u32>().ok(),
            _ => {}
        }
    }
    match active {
        "inactive" | "" => {}
        "failed" => status.failed = code.filter(|code| *code != 0).or(Some(1)),
        "deactivating" => (status.up, status.stopping) = (true, true),
        _ => {
            status.up = true;
            // Between two runs after a failure, as `Restart=on-failure` leaves it.
            if sub == "auto-restart" {
                status.failed = code.filter(|code| *code != 0);
            }
        }
    }
    Ok(status)
}

/// Start the service of `core`, which the install let this user do. A program that does not run is
/// told by [`status`] afterwards; one that is gone is [`Error::Blocked`].
pub(super) fn start(core: &LocalCore) -> Result<(), Error> {
    start_unit(core).map_err(|e| match e.kind() {
        // It was there when the core was installed.
        io::ErrorKind::NotFound => Error::Blocked(e.to_string()),
        _ => super::reach_error(e),
    })
}

/// Ask systemd to start the service of `core`.
fn start_unit(core: &LocalCore) -> io::Result<()> {
    match systemctl(&["start", "--no-ask-password", "--", &unit(&core.dir)?]) {
        Ok(_) => Ok(()),
        Err(e) if status(core).is_ok_and(|status| status.failed.is_some()) => {
            log::info!("local core in {}: {e}", core.dir.display());
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// Ask the service of `core` to stop, without waiting for it.
pub(super) fn stop(core: &LocalCore) -> Result<(), Error> {
    let stop = || -> io::Result<()> {
        let unit = unit(&core.dir)?;
        systemctl(&["stop", "--no-block", "--no-ask-password", "--", &unit]).map(|_| ())
    };
    stop().map_err(super::reach_error)
}

pub(super) fn auto_start_enabled(core: &LocalCore) -> bool {
    unit(&core.dir).is_ok_and(|unit| {
        systemctl(&["is-enabled", "--", &unit]).is_ok_and(|state| state.trim() == "enabled")
    })
}

/// Let the service of `core` no longer start with the computer, behind the password.
pub(super) fn keep_down(core: &LocalCore) -> Result<(), Error> {
    let dir = path_text(&core.dir)?;
    admin(&["autostart", dir, "off"], &[]).map(|_| ())
}

/// Leave `key` for the stopped `core`, behind the password, and record its port.
pub(super) fn give_key(core: &LocalCore, key: &str) -> Result<(), Error> {
    let packet = crate::core_move::key_packet::ConnectionPacket::parse(key).ok_or(Error::BadKey)?;
    let port = packet.port.to_string();
    admin(&["key", path_text(&core.dir)?, &port], key.as_bytes())?;
    let moved = LocalCore {
        dir: core.dir.clone(),
        port: packet.port,
    };
    record(&paths::local_cores_dir(), &moved)
}

/// Delete the stopped `core` as a server's core is removed, behind the password, and its record.
/// A core whose folder was removed outside the terminal loses its unit's start, rule and record.
pub(super) fn uninstall(core: &LocalCore) -> Result<(), Error> {
    admin(&["uninstall", path_text(&core.dir)?], &[])?;
    match std::fs::remove_file(record_path(&paths::local_cores_dir(), &core.dir)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Run the root half with `args` and `stdin`, behind the administrator's password; what it printed.
fn admin(args: &[&str], stdin: &[u8]) -> Result<Zeroizing<String>, Error> {
    let mut child = Command::new("pkexec")
        .args(["/bin/sh", "-c", ADMIN, "moonterminal-core", SCRIPT])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let input = child.stdin.take();
    let written = std::thread::scope(|scope| {
        let writer = scope.spawn(move || {
            // Closed when done: a step that reads stdin reads it to the end.
            input.map_or(Ok(()), |mut input| input.write_all(stdin))
        });
        let output = child.wait_with_output();
        (writer.join(), output)
    });
    let output = written.1?;
    let said = Zeroizing::new(String::from_utf8_lossy(&output.stdout).into_owned());
    if output.status.success() {
        return Ok(said);
    }
    let complaint = String::from_utf8_lossy(&output.stderr);
    let complaint = complaint.trim();
    match output.status.code() {
        Some(PKEXEC_DISMISSED) => Err(Error::Declined),
        Some(PKEXEC_NOT_AUTHORIZED) if complaint.contains("authentication agent") => {
            Err(Error::NoAdminPrompt)
        }
        Some(PKEXEC_NOT_AUTHORIZED) => Err(Error::Declined),
        _ => Err(Error::Local(last_lines(complaint))),
    }
}

/// The last few lines of `text`: what a failed step says last is why.
fn last_lines(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(5)..].join("\n")
}

/// Record `core` in `root`.
pub(super) fn record(root: &Path, core: &LocalCore) -> Result<(), Error> {
    std::fs::create_dir_all(root)?;
    let record = Record {
        dir: core.dir.clone(),
        port: core.port,
    };
    let text = serde_json::to_vec(&record).map_err(|e| Error::Local(e.to_string()))?;
    Ok(std::fs::write(record_path(root, &core.dir), text)?)
}

/// The record of the core in `dir`, in `root`.
fn record_path(root: &Path, dir: &Path) -> PathBuf {
    let digest = Sha256::digest(dir.as_os_str().as_encoded_bytes());
    let short: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    root.join(format!("core-{short}.json"))
}

/// The service unit of the core in `dir`, as `systemd-escape --path --template=moonbot@.service`
/// names it: the path without its outer slashes, `/` as `-`, and every byte but letters, digits,
/// `:`, `_` and a `.` that does not lead as `\xNN`.
pub(super) fn unit(dir: &Path) -> io::Result<String> {
    let path = path_text(dir).map_err(|e| io::Error::other(e.to_string()))?;
    let trimmed = path.trim_matches('/');
    let mut instance = String::new();
    for (i, byte) in trimmed.bytes().enumerate() {
        match byte {
            b'/' => instance.push('-'),
            b'.' if i > 0 => instance.push('.'),
            b if b.is_ascii_alphanumeric() || b == b':' || b == b'_' => instance.push(b as char),
            b => instance.push_str(&format!("\\x{b:02x}")),
        }
    }
    if instance.is_empty() {
        instance.push('-');
    }
    Ok(format!("moonbot@{instance}.service"))
}

/// `dir` as text: every path the root half takes is.
fn path_text(dir: &Path) -> Result<&str, Error> {
    dir.to_str()
        .ok_or_else(|| Error::Local(format!("{} is not a Unicode path", dir.display())))
}

/// The name of the user this process runs as.
fn user_name() -> Result<String, Error> {
    // SAFETY: no pointer.
    let uid = unsafe { libc::getuid() };
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buffer = vec![0 as libc::c_char; 4096];
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: every pointer is live and the buffer's length is given.
    let code = unsafe {
        libc::getpwuid_r(
            uid,
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        )
    };
    if code != 0 || found.is_null() {
        return Err(Error::Local(format!("no name for user {uid}")));
    }
    // SAFETY: the call set the name to a NUL-terminated string in the buffer.
    let name = unsafe { std::ffi::CStr::from_ptr(entry.pw_name) };
    Ok(name.to_string_lossy().into_owned())
}

/// `systemctl` with `args`.
fn command(args: &[&str]) -> Command {
    let mut command = Command::new("systemctl");
    command.args(args).stdin(Stdio::null());
    command
}

/// Run `systemctl` with `args`; what it printed, or what it said when it failed. A refusal of
/// polkit is `PermissionDenied`.
fn systemctl(args: &[&str]) -> io::Result<String> {
    let output = command(args).output()?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        let said = format!("systemctl {}: {}", args.join(" "), said.trim());
        let refused = said.contains("Access denied") || said.contains("authentication required");
        let kind = if refused {
            io::ErrorKind::PermissionDenied
        } else {
            io::ErrorKind::Other
        };
        return Err(io::Error::new(kind, said));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Every open UDP port, IPv4 and IPv6.
pub(super) fn udp_ports() -> io::Result<Vec<u16>> {
    Ok(udp_sockets()?
        .into_iter()
        .map(|socket| socket.port)
        .collect())
}

/// Who has UDP port `port`: the process `core`, as the only one, or another.
///
/// The core's own descriptors say which sockets are its. A core of root's, as every one installed
/// here is, keeps them from this user: then a socket of root's on the port is taken for the core's,
/// as the port was free of everybody when the core was given it.
pub(super) fn port_holder(port: u16, core: Option<u32>) -> io::Result<Holder> {
    let sockets: Vec<UdpSocket> = udp_sockets()?
        .into_iter()
        .filter(|socket| socket.port == port)
        .collect();
    if sockets.is_empty() {
        return Ok(Holder::Free);
    }
    let Some(core) = core else {
        return Ok(Holder::Other);
    };
    let owned = match std::fs::read_dir(format!("/proc/{core}/fd")) {
        Ok(fds) => {
            let links = fds
                .flatten()
                .filter_map(|fd| std::fs::read_link(fd.path()).ok());
            let inodes: Vec<u64> = links.filter_map(|link| socket(&link)).collect();
            sockets.iter().all(|socket| inodes.contains(&socket.inode))
        }
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            let uid = process_uid(core);
            sockets.iter().all(|socket| Some(socket.uid) == uid)
        }
        // The process has ended since it was named.
        Err(_) => false,
    };
    Ok(if owned { Holder::Core } else { Holder::Other })
}

/// One UDP socket of this computer with a local port.
struct UdpSocket {
    port: u16,
    /// The user it belongs to.
    uid: u32,
    inode: u64,
}

/// The real user id of process `pid`, which `/proc` shows everybody.
fn process_uid(pid: u32) -> Option<u32> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let line = status.lines().find_map(|line| line.strip_prefix("Uid:"))?;
    line.split_whitespace().next()?.parse().ok()
}

/// The inode of the socket a descriptor link such as `socket:[12345]` names.
fn socket(link: &Path) -> Option<u64> {
    let link = link.to_str()?;
    link.strip_prefix("socket:[")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

/// Every UDP socket of this computer with a local port.
fn udp_sockets() -> io::Result<Vec<UdpSocket>> {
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

/// One row of a UDP table: `sl local rem st queues tr retrnsmt uid timeout inode …`, the local
/// address as `hex-address:hex-port`.
fn udp_row(row: &str) -> Option<UdpSocket> {
    let fields: Vec<&str> = row.split_whitespace().collect();
    let (_, port) = fields.get(1)?.rsplit_once(':')?;
    Some(UdpSocket {
        port: u16::from_str_radix(port, 16).ok()?,
        uid: fields.get(7)?.parse().ok()?,
        inode: fields.get(9)?.parse().ok()?,
    })
}
