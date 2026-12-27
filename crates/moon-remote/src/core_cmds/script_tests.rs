use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::core_move::SCRIPT;

static NEXT_SANDBOX: AtomicU64 = AtomicU64::new(0);

const SYSTEMCTL_STUB: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$MB_TEST_ROOT/systemctl_calls"
case ${1:-} in
--version)
    cat "$MB_TEST_ROOT/systemd_version"
    ;;
list-units)
    cat "$MB_TEST_ROOT/systemctl_list_units"
    ;;
list-unit-files)
    case "$*" in
    *moonbot@*) cat "$MB_TEST_ROOT/systemctl_moonbot_units" ;;
    *) cat "$MB_TEST_ROOT/systemctl_all_units" ;;
    esac
    ;;
show)
    case "$*" in
    *Id,ExecStart,WorkingDirectory,ActiveState*)
        while test $# -gt 0; do
            if test "$1" = --; then
                shift
                break
            fi
            shift
        done
        if test $# = 0; then
            printf 'Version=stub\n'
            exit 0
        fi
        for name in "$@"; do
            printf 'ActiveState=%s\n' "$(cat "$MB_TEST_ROOT/active_state")"
            printf 'ExecStart=%s\n' "$(cat "$MB_TEST_ROOT/exec_start")"
            printf 'WorkingDirectory=%s\n' "$(cat "$MB_TEST_ROOT/working_directory")"
            printf 'Id=%s\n\n' "$name"
        done
        ;;
    *FragmentPath*) cat "$MB_TEST_ROOT/fragment_path" ;;
    *DropInPaths*) cat "$MB_TEST_ROOT/dropin_paths" ;;
    *MainPID*) cat "$MB_TEST_ROOT/main_pid" ;;
    *ActiveEnterTimestampMonotonic*) cat "$MB_TEST_ROOT/active_entered" ;;
    *MemoryCurrent*) cat "$MB_TEST_ROOT/memory_current" ;;
    *ActiveState*) cat "$MB_TEST_ROOT/active_state" ;;
    *WorkingDirectory*) cat "$MB_TEST_ROOT/working_directory" ;;
    esac
    ;;
is-active)
    test "$(cat "$MB_TEST_ROOT/active_state")" = active
    ;;
start|restart)
    if test -s "$MB_TEST_ROOT/service_action_fail"; then
        printf 'inactive\n' > "$MB_TEST_ROOT/active_state"
        : > "$MB_TEST_ROOT/ss_uan"
        exit 1
    fi
    printf 'active\n' > "$MB_TEST_ROOT/active_state"
    printf 'UNCONN 0 0 0.0.0.0:3302 0.0.0.0:*\n' > "$MB_TEST_ROOT/ss_uan"
    ;;
stop)
    if test -s "$MB_TEST_ROOT/service_action_fail"; then
        exit 1
    fi
    printf 'inactive\n' > "$MB_TEST_ROOT/active_state"
    : > "$MB_TEST_ROOT/ss_uan"
    ;;
is-enabled) cat "$MB_TEST_ROOT/unit_enabled"; exit 1 ;;
enable|disable) exit 0 ;;
esac
"#;

const SS_STUB: &str = r#"#!/bin/sh
case "$*" in
*-ulnp*) cat "$MB_TEST_ROOT/ss_ulnp" ;;
*) cat "$MB_TEST_ROOT/ss_uan" ;;
esac
"#;

const JOURNALCTL_STUB: &str = r#"#!/bin/sh
cat "$MB_TEST_ROOT/journal"
"#;

const SYSTEMD_ESCAPE_STUB: &str = r#"#!/bin/sh
case "$*" in
*--unescape*moonbot-b) cat "$MB_TEST_ROOT/unescape_b" ;;
*--unescape*) cat "$MB_TEST_ROOT/unescape" ;;
*) printf 'moonbot@root-moonbot-a.service\n' ;;
esac
"#;

const SETPRIV_STUB: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$MB_TEST_ROOT/setpriv_calls"
"#;

const UFW_STUB: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$MB_TEST_ROOT/ufw_calls"
record_order() {
    if test -s "$MB_TEST_ROOT/retarget_marker"; then
        printf '%s|marker=%s\n' "$*" "$(head -n 1 "$(cat "$MB_TEST_ROOT/retarget_marker")")" >> "$MB_TEST_ROOT/retarget_order"
    fi
}
add_allow() {
    command=$1
    position=''
    if test "$command" = prepend; then
        position=1
        shift 1
    elif test "$command" = insert; then
        position=$2
        shift 2
    fi
    if test "${2:-}" = from; then
        source=$3
        port=$7
    else
        source=any
        port=${2%/udp}
    fi
    comment=$(printf '%s\n' "$*" | sed -n 's/.* comment //p')
    if test "$source" = ::/0; then
        if ! grep -q '^IPV6=yes' "$MB_TEST_ROOT/ufw.conf"; then
            printf 'IPv6 support not enabled\n' >&2
            exit 1
        fi
        if test "$command" = insert && grep -qv '(v6)' "$MB_TEST_ROOT/ufw_rules"; then
            printf 'Invalid position\n' >&2
            exit 1
        fi
        family=6
        rule="$port/udp (v6) ALLOW IN Anywhere (v6) # $comment"
        match="$port/udp (v6) ALLOW "
    else
        family=4
        rule="$port/udp ALLOW IN Anywhere # $comment"
        match="$port/udp ALLOW "
    fi
    if grep -q -F "$match" "$MB_TEST_ROOT/ufw_rules"; then
        awk -v match="$match" -v rule="$rule" 'index($0, match) == 1 {$0 = rule} {print}' \
            "$MB_TEST_ROOT/ufw_rules" > "$MB_TEST_ROOT/ufw_rules.kept"
    elif test "$position" = 1 && test "$family" = 4; then
        printf '%s\n' "$rule" > "$MB_TEST_ROOT/ufw_rules.kept"
        cat "$MB_TEST_ROOT/ufw_rules" >> "$MB_TEST_ROOT/ufw_rules.kept"
    elif test "$position" = 1; then
        awk -v rule="$rule" '
            !inserted && index($0, "(v6)") {print rule; inserted = 1}
            {print}
            END {if (!inserted) print rule}
        ' "$MB_TEST_ROOT/ufw_rules" > "$MB_TEST_ROOT/ufw_rules.kept"
    else
        cat "$MB_TEST_ROOT/ufw_rules" > "$MB_TEST_ROOT/ufw_rules.kept"
        printf '%s\n' "$rule" >> "$MB_TEST_ROOT/ufw_rules.kept"
    fi
    cat "$MB_TEST_ROOT/ufw_rules.kept" > "$MB_TEST_ROOT/ufw_rules"
    rm -f "$MB_TEST_ROOT/ufw_rules.kept"
    record_order "$@"
}
case ${1:-} in
allow|insert|prepend)
    add_allow "$@"
    ;;
delete)
    port=$3
    grep -v "^$port " "$MB_TEST_ROOT/ufw_rules" > "$MB_TEST_ROOT/ufw_rules.kept" || true
    cat "$MB_TEST_ROOT/ufw_rules.kept" > "$MB_TEST_ROOT/ufw_rules"
    rm -f "$MB_TEST_ROOT/ufw_rules.kept"
    record_order "$@"
    ;;
--force)
    if test "${2:-}" = delete; then
        awk -v number="$3" 'NR != number' "$MB_TEST_ROOT/ufw_rules" > "$MB_TEST_ROOT/ufw_rules.kept"
        cat "$MB_TEST_ROOT/ufw_rules.kept" > "$MB_TEST_ROOT/ufw_rules"
        rm -f "$MB_TEST_ROOT/ufw_rules.kept"
        record_order "$@"
    fi
    ;;
status)
    if test "$(cat "$MB_TEST_ROOT/ufw_active")" = 1; then
        printf 'Status: active\n'
        if test "${2:-}" = numbered; then
            awk '{printf "[%3d] %s\n", NR, $0}' "$MB_TEST_ROOT/ufw_rules"
        else
            cat "$MB_TEST_ROOT/ufw_rules"
        fi
    else
        printf 'Status: inactive\n'
    fi
    ;;
esac
"#;

/// `nft` lists the set and chain a fixture describes; every call is recorded.
const NFT_STUB: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$MB_TEST_ROOT/nft_calls"
case "$*" in
# A set of another table answers from nft_set_<table>_<set> when the fixture wrote one.
"list set"*)
    if test -f "$MB_TEST_ROOT/nft_set_$4_$5"; then
        cat "$MB_TEST_ROOT/nft_set_$4_$5"
    else
        cat "$MB_TEST_ROOT/nft_set"
    fi
    ;;
"list chain"*) cat "$MB_TEST_ROOT/nft_chain" ;;
"list ruleset") cat "$MB_TEST_ROOT/nft_ruleset" ;;
esac
"#;

/// `iptables -S INPUT` answers the rules a fixture describes.
const IPTABLES_STUB: &str = r#"#!/bin/sh
cat "$MB_TEST_ROOT/iptables_input"
"#;

/// `ip` answers the default route and the interface's addresses from the fixture.
const IP_STUB: &str = r#"#!/bin/sh
case "$*" in
*"route get"*) cat "$MB_TEST_ROOT/ip_route" ;;
*"addr show"*) cat "$MB_TEST_ROOT/ip_addr" ;;
esac
"#;

/// `networkctl` reports the interface's .network file from the fixture (none by default: networkd
/// does not manage it) and records every call in `systemctl_calls`, so the order against the core's
/// start shows. `reconfigure` takes the address's lifetime away, as networkd does, once a drop-in
/// with `KeepConfiguration=yes` is in place and the fixture says the setting takes.
const NETWORKCTL_STUB: &str = r#"#!/bin/sh
printf 'networkctl %s\n' "$*" >> "$MB_TEST_ROOT/systemctl_calls"
case ${1:-} in
status) cat "$MB_TEST_ROOT/networkctl_status" ;;
reload)
    if test -s "$MB_TEST_ROOT/networkctl_reload_fail"; then
        echo 'Failed to reload network settings: Access denied' >&2
        exit 1
    fi
    ;;
reconfigure)
    if test -s "$MB_TEST_ROOT/networkctl_takes" &&
        grep -rqx 'KeepConfiguration=yes' "$MB_NETWORKD_DIR" 2>/dev/null; then
        sed 's/ dynamic / /; s/valid_lft [0-9]*sec preferred_lft [0-9]*sec/valid_lft forever preferred_lft forever/' \
            "$MB_TEST_ROOT/ip_addr" > "$MB_TEST_ROOT/ip_addr.kept"
        mv "$MB_TEST_ROOT/ip_addr.kept" "$MB_TEST_ROOT/ip_addr"
    fi
    ;;
esac
"#;

const SUDO_STUB: &str = r#"#!/bin/sh
exit 0
"#;

/// Functions, because Git Bash puts its own tools ahead of the fake ones on `PATH`. `ls` reports the
/// owner recorded in `owners` for a path's last component, and root otherwise, so a fixture can
/// describe any account without a root shell and on every host.
const BASH_ENV: &str = r#"readlink() {
    case ${1:-} in
    */cwd) cat "$MB_TEST_ROOT/readlink_cwd" ;;
    */exe) cat "$MB_TEST_ROOT/readlink_exe" ;;
    *) return 1 ;;
    esac
}
ls() {
    for path; do :; done
    test "$path" != . || path=$PWD
    name=${path##*/}
    entry=$(awk -v name="$name" '$1 == name { print $2, 1, $3, $4; exit }' "$MB_TEST_ROOT/owners")
    printf '%s 0 Jan 1 00:00 %s\n' "${entry:-drwxr-xr-x 1 0 0}" "$path"
}
"#;

/// Find Git Bash on Windows before the WSL `bash`, which does not understand `C:/` fixture paths.
fn bash_command() -> Command {
    #[cfg(windows)]
    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        let git_bash = PathBuf::from(program_files)
            .join("Git")
            .join("bin")
            .join("bash.exe");
        if git_bash.is_file() {
            return Command::new(git_bash);
        }
    }
    Command::new("bash")
}

/// A self-contained server fixture whose fake tools and proc tree live beside the embedded script.
struct Sandbox {
    root: PathBuf,
    script: PathBuf,
    bin: PathBuf,
    proc: PathBuf,
}

impl Sandbox {
    /// Create an isolated script fixture, or report a skipped test when Bash is unavailable.
    fn new() -> Option<Self> {
        if bash_command().arg("--version").output().is_err() {
            eprintln!("[skip] bash is not on PATH");
            return None;
        }
        let serial = NEXT_SANDBOX.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("moon-core-cmds-{}-{serial}", std::process::id()));
        let bin = root.join("fakebin");
        let proc = root.join("proc");
        fs::create_dir_all(&bin).expect("create fake tool directory");
        fs::create_dir_all(&proc).expect("create fake proc directory");
        let script = root.join("moonbot-move.sh");
        fs::write(&script, SCRIPT).expect("write embedded script");
        let sandbox = Self {
            root,
            script,
            bin,
            proc,
        };
        for (name, body) in [
            ("systemctl", SYSTEMCTL_STUB),
            ("ss", SS_STUB),
            ("journalctl", JOURNALCTL_STUB),
            ("systemd-escape", SYSTEMD_ESCAPE_STUB),
            ("ufw", UFW_STUB),
            ("sudo", SUDO_STUB),
            ("setpriv", SETPRIV_STUB),
            ("nft", NFT_STUB),
            ("iptables", IPTABLES_STUB),
            ("ip", IP_STUB),
            ("networkctl", NETWORKCTL_STUB),
        ] {
            sandbox.executable(&sandbox.bin.join(name), body);
        }
        sandbox.answer("bash_env", BASH_ENV);
        for name in [
            "systemctl_calls",
            "systemctl_list_units",
            "systemctl_moonbot_units",
            "systemctl_all_units",
            "ss_ulnp",
            "ss_uan",
            "journal",
            "unescape",
            "ufw_calls",
            "ufw_rules",
            "service_action_fail",
            "retarget_marker",
            "retarget_order",
            "working_directory",
            "exec_start",
            "active_state",
            "main_pid",
            "active_entered",
            "memory_current",
            "readlink_cwd",
            "readlink_exe",
            "owners",
            "setpriv_calls",
            "nft_calls",
            "nft_set",
            "nft_chain",
            "nft_ruleset",
            "iptables_input",
            "fragment_path",
            "dropin_paths",
            "networkctl_status",
            "networkctl_reload_fail",
            "networkctl_takes",
        ] {
            sandbox.answer(name, "");
        }
        sandbox.answer("ufw_active", "0\n");
        sandbox.answer(
            "systemd_version",
            "systemd 257 (257.9-1~deb13u1)\n+PAM +AUDIT\n",
        );
        sandbox.answer(
            "ip_route",
            "1.1.1.1 via 203.0.113.1 dev eth0 src 203.0.113.11 uid 0\n    cache\n",
        );
        sandbox.answer(
            "ip_addr",
            "2: eth0    inet 203.0.113.11/24 brd 203.0.113.255 scope global dynamic eth0\\       \
             valid_lft 86000sec preferred_lft 86000sec\n\
             2: eth0    inet 203.0.113.12/32 scope global eth0\\       \
             valid_lft forever preferred_lft forever\n",
        );
        sandbox.answer("ufw.conf", "IPV6=yes\n");
        sandbox.answer_at(&sandbox.proc.join("uptime"), "100.00 0.00\n");
        Some(sandbox)
    }

    /// Write one canned tool answer relative to the fixture root.
    fn answer(&self, name: &str, body: &str) {
        self.answer_at(&self.root.join(name), body);
    }

    /// Write a fixture file, creating its parent directories.
    fn answer_at(&self, path: &Path, body: &str) {
        fs::create_dir_all(path.parent().expect("fixture file parent"))
            .expect("create fixture parent");
        fs::write(path, body).expect("write fixture file");
    }

    /// Create an executable shell file on Unix and a shebang executable for Git Bash on Windows.
    fn executable(&self, path: &Path, body: &str) {
        self.answer_at(path, body);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755))
                .expect("make fixture executable");
        }
    }

    /// Create a neutral instance directory below the fixture's fake `/root`.
    fn instance(&self, name: &str) -> PathBuf {
        let dir = self.root.join("root").join(name);
        fs::create_dir_all(&dir).expect("create instance directory");
        dir
    }

    /// Render a fixture path as an absolute POSIX path for Bash on every host.
    fn posix(&self, path: &Path) -> String {
        let path = path.to_string_lossy().replace('\\', "/");
        #[cfg(windows)]
        if path.as_bytes().get(1) == Some(&b':') {
            if let Some(rest) = path.get(2..) {
                return format!("/{}{rest}", path[..1].to_ascii_lowercase());
            }
        }
        path
    }

    /// Install a live UDP-owner answer for PID 123 and its fake cgroup.
    fn live_owner(&self, dir: &Path, unit: &str, executable: &str) {
        let dir = self.posix(dir);
        self.answer(
            "ss_ulnp",
            "UNCONN 0 0 0.0.0.0:3302 0.0.0.0:* users:((\"MoonBot\",pid=123,fd=7))\n",
        );
        self.answer("readlink_cwd", &format!("{dir}\n"));
        self.answer("readlink_exe", &format!("{dir}/{executable}\n"));
        self.answer("main_pid", "123\n");
        self.answer_at(
            &self.proc.join("123").join("cgroup"),
            &format!("0::/system.slice/{unit}\n"),
        );
    }

    /// Run the embedded script with only the fake system tools ahead of the host's basic tools.
    fn run(&self, args: &[&str]) -> Output {
        self.run_with_input(args, std::process::Stdio::null())
    }

    fn run_with_input(&self, args: &[&str], input: impl Into<std::process::Stdio>) -> Output {
        bash_command()
            .stdin(input)
            .arg(self.posix(&self.script))
            .args(args)
            .current_dir(&self.root)
            .env("PATH", format!("{}:/usr/bin:/bin", self.posix(&self.bin)))
            .env("BASH_ENV", self.posix(&self.root.join("bash_env")))
            .env("MB_TEST_ROOT", self.posix(&self.root))
            .env("MB_PROC_ROOT", self.posix(&self.proc))
            .env("MB_UFW_CONF", self.posix(&self.root.join("ufw.conf")))
            .env("MB_SYSTEMD_DIR", self.posix(&self.systemd_dir()))
            .env("MB_BIN_DIR", self.posix(&self.root.join("usr-local-bin")))
            .env("MB_SWAP_FILE", self.posix(&self.root.join("swapfile")))
            .env("MB_FSTAB", self.posix(&self.root.join("fstab")))
            .env(
                "MB_SWAP_LOCK",
                self.posix(&self.root.join("moonbot-swap.lock")),
            )
            .env(
                "MB_EGRESS_NFT",
                self.posix(&self.root.join("moonbot-egress.nft")),
            )
            .env(
                "MB_EGRESS_LOCK",
                self.posix(&self.root.join("moonbot-egress.lock")),
            )
            .env("MB_NETWORKD_DIR", self.posix(&self.networkd_dir()))
            .env("MB_KEEPIP_WAIT_S", "1")
            .output()
            .expect("run embedded core command script")
    }

    /// Where the fixture's systemd unit files and drop-ins live.
    fn systemd_dir(&self) -> PathBuf {
        self.root.join("systemd")
    }

    /// Where the fixture's systemd-networkd drop-ins go (`/etc/systemd/network` on a server).
    fn networkd_dir(&self) -> PathBuf {
        self.root.join("networkd")
    }

    /// Read a fixture file as UTF-8.
    fn read(&self, path: &Path) -> String {
        fs::read_to_string(path).expect("read fixture file")
    }
}

impl Drop for Sandbox {
    /// Remove every script, tool, answer, proc entry, and instance created by this fixture.
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Decode a script command's standard output for wire assertions.
fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Assert that a script command succeeded, including its output when it did not.
fn assert_ok(output: &Output) {
    assert!(
        output.status.success(),
        "status={:?}\nstdout={}\nstderr={}",
        output.status.code(),
        stdout(output),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Removing the marker match must leave a MoonTerminal-installed instance undiscovered.
#[test]
fn locate_finds_ours_by_marker() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.answer_at(&dir.join(".moonterminal-move"), "3302\n");
    sandbox.executable(&dir.join("mb"), "#!/bin/sh\nexit 0\n");
    sandbox.answer(
        "systemctl_list_units",
        "moonbot@root-moonbot-a.service loaded inactive dead MoonBot\n",
    );
    let dir_text = sandbox.posix(&dir);
    sandbox.answer("unescape", &format!("{dir_text}\n"));
    sandbox.answer("active_state", "inactive\n");
    sandbox.answer(
        "systemctl_moonbot_units",
        "moonbot@root-moonbot-a.service disabled\n",
    );

    let output = sandbox.run(&["locate", "3302"]);

    assert_ok(&output);
    let text = stdout(&output);
    assert!(text.contains(&format!("LOCATE_DIRECTORY={dir_text}\n")));
    assert!(text.contains("LOCATE_SERVICE=moonbot@root-moonbot-a.service\n"));
    assert!(text.contains("LOCATE_OURS=1\nLOCATE_MB=1\n"));
}

/// Accepting a UDP owner without a MoonBot executable could send commands to a foreign process.
#[test]
fn locate_accepts_live_moonbot_and_rejects_foreign_owner() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    sandbox.executable(&dir.join("mb"), "#!/bin/sh\nexit 0\n");
    sandbox.live_owner(&dir, "UNIT_01.service", "MoonBot");

    let hand = sandbox.run(&["locate", "3302"]);

    assert_ok(&hand);
    let text = stdout(&hand);
    assert!(text.contains("LOCATE_OURS=0\nLOCATE_MB=1\n"), "{text}");

    let foreign_dir = sandbox.instance("moonbot-b");
    sandbox.live_owner(&foreign_dir, "UNIT_02.service", "other-tool");
    let foreign = sandbox.run(&["locate", "3302"]);
    assert_ok(&foreign);
    assert_eq!(stdout(&foreign), "LOCATE_NONE=1\n");
}

/// Accepting a UDP owner without a service unit would return an empty unit to service commands.
#[test]
fn locate_rejects_udp_owner_without_service_unit() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    sandbox.live_owner(&dir, "UNIT_01.service", "MoonBot");
    sandbox.answer_at(
        &sandbox.proc.join("123").join("cgroup"),
        "0::/user.slice/session-1.scope\n",
    );

    let output = sandbox.run(&["locate", "3302"]);

    assert_ok(&output);
    assert_eq!(stdout(&output), "LOCATE_NONE=1\n");
}

/// A no-name systemctl show returns manager properties, so stopped discovery must name installed units.
#[test]
fn locate_finds_stopped_hand_installed_core() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    sandbox.executable(&dir.join("mb"), "#!/bin/sh\nexit 0\n");
    let dir_text = sandbox.posix(&dir);
    sandbox.answer(
        "systemctl_all_units",
        "moonbot@.service enabled enabled\nUNIT_01.service enabled enabled\n",
    );
    sandbox.answer("working_directory", &format!("{dir_text}\n"));
    sandbox.answer(
        "exec_start",
        &format!("{{ path={dir_text}/MoonBot ; argv[]={dir_text}/MoonBot ; }}\n"),
    );
    sandbox.answer("active_state", "inactive\n");

    let output = sandbox.run(&["locate", "3302"]);

    assert_ok(&output);
    assert_eq!(
        stdout(&output),
        format!("LOCATE_CANDIDATE=UNIT_01.service|{dir_text}|1|0\n")
    );
    let calls = sandbox.read(&sandbox.root.join("systemctl_calls"));
    assert!(calls.contains("list-unit-files --type=service --no-legend --plain\n"));
    assert!(
        calls.contains("show -p Id,ExecStart,WorkingDirectory,ActiveState -- UNIT_01.service\n")
    );
    assert!(!calls.contains("show --type=service --all"));
}

/// An unrelated INI entry cannot identify or exclude a stopped service.
#[test]
fn locate_never_infers_a_stopped_core_port_from_ini() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    sandbox.answer_at(&dir.join("MoonBot.ini"), "MoonProtoPort=3302\r\n");
    let dir_text = sandbox.posix(&dir);
    sandbox.answer("systemctl_all_units", "UNIT_01.service enabled enabled\n");
    sandbox.answer("working_directory", &format!("{dir_text}\n"));
    sandbox.answer("active_state", "inactive\n");

    let output = sandbox.run(&["locate", "3302"]);

    assert_ok(&output);
    assert_eq!(
        stdout(&output),
        format!("LOCATE_CANDIDATE=UNIT_01.service|{dir_text}|0|0\n")
    );
    sandbox.answer_at(&dir.join("MoonBot.ini"), "MoonProtoPort=4402\n");
    let other = sandbox.run(&["locate", "3302"]);
    assert_ok(&other);
    assert_eq!(stdout(&other), stdout(&output));
}

/// A marker for another port must not make that stopped core a candidate for this port.
#[test]
fn locate_rejects_stopped_core_on_another_port() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    sandbox.answer_at(&dir.join(".moonterminal-move"), "4402\n");
    let dir_text = sandbox.posix(&dir);
    sandbox.answer("systemctl_all_units", "UNIT_01.service enabled enabled\n");
    sandbox.answer("working_directory", &format!("{dir_text}\n"));
    sandbox.answer("exec_start", &format!("{dir_text}/MoonBot\n"));
    sandbox.answer("active_state", "inactive\n");

    let output = sandbox.run(&["locate", "3302"]);

    assert_ok(&output);
    assert_eq!(stdout(&output), "LOCATE_NONE=1\n");
}

/// A missing UDP owner and no installed MoonBot service must produce the frozen no-core reply.
#[test]
fn locate_reports_none() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };

    let output = sandbox.run(&["locate", "3302"]);

    assert_ok(&output);
    assert_eq!(stdout(&output), "LOCATE_NONE=1\n");
}

/// A core MoonBot's own installer put on the server has no marker and must take the terminal's
/// management commands; anything else — a key rotation that would cut off its other terminals, a
/// command with extra words — stays refused.
#[test]
fn unmarked_core_takes_the_terminals_commands_and_nothing_else() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("mb"), "#!/bin/sh\nexit 0\n");
    let dir = sandbox.posix(&dir);

    for allowed in [
        &["--status"][..],
        &["--retry-login"],
        &["--moonProtoKey"],
        &["--exchanges"],
        &["--exchange", "binance-futures"],
        &["--set-api-keys"],
        &[
            "--setup-moonproto",
            "--host",
            "203.0.113.11",
            "--port",
            "3305",
        ],
    ] {
        let mut args = vec!["mb", dir.as_str()];
        args.extend_from_slice(allowed);
        assert_ok(&sandbox.run(&args));
    }
    for refused in [
        &["--moonProtoKey", "--rotate-key"][..],
        &[
            "--setup-moonproto",
            "--host",
            "203.0.113.11",
            "--port",
            "3305",
            "--rotate-key",
        ],
        &["--setup-moonproto", "--rotate-key"],
        &["--exchange"],
        &["--exchange", "a", "b"],
        &["--set-api-keys", "--file", "/etc/shadow"],
        &["--unknown"],
    ] {
        let mut args = vec!["mb", dir.as_str()];
        args.extend_from_slice(refused);
        assert!(!sandbox.run(&args).status.success(), "{refused:?}");
    }
}

/// A port change of a core the script did not install admits the new port and leaves the
/// firewall's existing rules alone; writing a marker there would make remove delete the folder.
#[test]
fn retarget_of_an_unmarked_core_opens_the_new_port_and_deletes_nothing() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    let dir_text = sandbox.posix(&dir);
    sandbox.answer("ufw_active", "1\n");
    let user_rules = [
        "3302/udp ALLOW IN Anywhere\n",
        "3302/udp (v6) ALLOW IN Anywhere (v6)\n",
    ];
    sandbox.answer("ufw_rules", &user_rules.concat());

    let output = sandbox.run(&["retarget", &dir_text, "3305"]);

    assert_ok(&output);
    assert_eq!(stdout(&output), "RETARGET_OK=3305\n");
    assert!(!dir.join(".moonterminal-move").exists());
    let rules = sandbox.read(&sandbox.root.join("ufw_rules"));
    for rule in user_rules {
        assert!(rules.contains(rule), "{rules}");
    }
    assert!(rules.contains(&format!("3305/udp ALLOW IN Anywhere # MoonBot {dir_text}")));
    assert!(rules.contains(&format!(
        "3305/udp (v6) ALLOW IN Anywhere (v6) # MoonBot {dir_text}"
    )));
    assert!(
        !sandbox
            .read(&sandbox.root.join("ufw_calls"))
            .contains("delete"),
        "no rule may be deleted"
    );

    // A folder that holds no core is refused before the firewall is touched.
    let empty = sandbox.posix(&sandbox.instance("not-a-core"));
    let calls = sandbox.read(&sandbox.root.join("ufw_calls"));
    assert!(!sandbox.run(&["retarget", &empty, "3306"]).status.success());
    assert_eq!(sandbox.read(&sandbox.root.join("ufw_calls")), calls);
}

/// An instance whose wrapper leaves a trace when it runs, which here means running as root.
fn instance_with_wrapper(sandbox: &Sandbox, name: &str) -> String {
    let dir = sandbox.instance(name);
    sandbox.executable(
        &dir.join("mb"),
        "#!/bin/sh\n: > \"$MB_TEST_ROOT/wrapper_ran\"\n",
    );
    sandbox.posix(&dir)
}

/// Record a process running the program of `dir` under the given account.
fn running_core(sandbox: &Sandbox, dir: &str, uid: u32, gid: u32) {
    let process = sandbox.proc.join("123");
    sandbox.answer_at(&process.join("exe"), "");
    sandbox.answer_at(
        &process.join("status"),
        &format!(
            "Name:\tMoonBot\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\nGid:\t{gid}\t{gid}\t{gid}\t{gid}\n"
        ),
    );
    sandbox.answer("readlink_exe", &format!("{dir}/MoonBot\n"));
}

/// Accept an active custom unit with spaces in its path, but never a child of another service.
#[test]
fn running_instances_finds_only_the_service_main_process() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("manual core");
    let path = sandbox.posix(&dir);
    running_core(&sandbox, &path, 1000, 1000);
    sandbox.live_owner(&dir, "custom.service", "MoonBot");
    let found = sandbox.run(&["running-instances"]);
    assert!(found.status.success());
    assert_eq!(found.stdout, format!("{path}\0").as_bytes());
    sandbox.answer("main_pid", "124\n");
    let skipped = sandbox.run(&["running-instances"]);
    assert!(skipped.status.success());
    assert!(skipped.stdout.is_empty());
}

/// Assert the command went through `setpriv` under this account and the root-run wrapper stayed out.
fn assert_ran_as(sandbox: &Sandbox, uid: u32, gid: u32, command: &str) {
    assert!(
        !sandbox.root.join("wrapper_ran").exists(),
        "the wrapper ran as root"
    );
    let calls = sandbox.read(&sandbox.root.join("setpriv_calls"));
    let drop_to = format!("--reuid={uid} --regid={gid} --clear-groups --no-new-privs -- env -i ");
    assert!(
        calls.starts_with(&drop_to) && calls.ends_with(&format!(" ./MoonBot {command}\n")),
        "{calls}"
    );
}

/// Assert the command went through the root-run wrapper and `setpriv` stayed out.
fn assert_ran_as_root(sandbox: &Sandbox) {
    assert!(sandbox.root.join("wrapper_ran").exists());
    assert_eq!(sandbox.read(&sandbox.root.join("setpriv_calls")), "");
}

/// Root's commands reach no other account's core, and root would run what that account can replace.
#[test]
fn mb_runs_under_the_account_of_a_running_core() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = instance_with_wrapper(&sandbox, "moonbot-a");
    running_core(&sandbox, &dir, 54321, 54322);

    assert_ok(&sandbox.run(&["mb", &dir, "--status"]));

    assert_ran_as(&sandbox, 54321, 54322, "--status");
}

/// A core running as root answers root alone, wherever it lives and whoever owns the path to it.
#[test]
fn mb_keeps_root_for_a_core_running_as_root() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = instance_with_wrapper(&sandbox, "moonbot-a");
    running_core(&sandbox, &dir, 0, 0);
    sandbox.answer("owners", "moonbot-a drwx------ 54321 54321\n");

    assert_ok(&sandbox.run(&["mb", &dir, "--status"]));

    assert_ran_as_root(&sandbox);
}

/// Stopping a core must not turn the files its account can replace into a root-run command.
#[test]
fn mb_without_a_running_core_runs_under_the_owner_of_the_program() {
    for owners in [
        "moonbot-a drwx------ 54321 54321\n",
        "mb -rwxr-xr-x 54321 0\n",
    ] {
        let Some(sandbox) = Sandbox::new() else {
            return;
        };
        let dir = instance_with_wrapper(&sandbox, "moonbot-a");
        sandbox.answer("owners", owners);

        assert_ok(&sandbox.run(&["mb", &dir, "--status"]));

        // The group comes from the account, or falls back to its uid, not from the file's column.
        assert_ran_as(&sandbox, 54321, 54321, "--status");
    }
}

/// A root-owned core below a user's home or a group-writable /usr/local worked and must go on.
#[test]
fn mb_without_a_running_core_keeps_root_for_root_owned_files() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = instance_with_wrapper(&sandbox, "moonbot-a");
    sandbox.answer("owners", "root drwxrwsr-x 54321 54321\n");

    assert_ok(&sandbox.run(&["mb", &dir, "--status"]));

    assert_ran_as_root(&sandbox);
}

/// Treating an unreadable owner as "nobody" would run the wrapper as root on a failed check.
#[test]
fn mb_runs_nothing_when_the_owner_cannot_be_read() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = instance_with_wrapper(&sandbox, "moonbot-a");
    sandbox.answer("owners", "moonbot-a drwx------ unreadable 0\n");

    let refused = sandbox.run(&["mb", &dir, "--status"]);

    assert!(!refused.status.success());
    assert!(!sandbox.root.join("wrapper_ran").exists());
    assert_eq!(sandbox.read(&sandbox.root.join("setpriv_calls")), "");
}

/// The directory's owner can write the marker too, so a marker must not buy a root-run command.
#[test]
fn mb_marker_does_not_keep_root_for_another_accounts_directory() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.answer_at(&dir.join(".moonterminal-move"), "3302\n");
    let dir = sandbox.posix(&dir);
    sandbox.answer("owners", "moonbot-a drwx------ 54321 54321\n");

    assert_ok(&sandbox.run(&["mb", &dir, "--exchange", "X"]));

    assert_ran_as(&sandbox, 54321, 54321, "--exchange X");
}

/// Accepting a systemd action outside the frozen whitelist could run an unintended operation.
#[test]
fn service_refuses_reload() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };

    let output = sandbox.run(&["service", "reload", "3302"]);

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(sandbox.read(&sandbox.root.join("systemctl_calls")), "");
}

/// Admitting an arbitrary log count would remove the bounded-output contract.
#[test]
fn log_refuses_unsupported_line_count() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };

    let output = sandbox.run(&["log", "3302", "300"]);

    assert_eq!(output.status.code(), Some(2));
}

/// Reading the whole file or ignoring the selected count would make log transfers unbounded.
#[test]
fn log_returns_exactly_the_selected_tail_from_a_stopped_core() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    let lines = (1..=501)
        .map(|line| format!("line-{line}\n"))
        .collect::<String>();
    sandbox.answer_at(&dir.join("logs").join("LOG_2026-01-02.log"), &lines);
    let dir_text = sandbox.posix(&dir);

    for (count, first) in [(200, 302), (500, 2)] {
        let output = sandbox.run(&["log", "3302", &count.to_string(), &dir_text]);
        assert_ok(&output);
        let expected = format!(
            "LOG_BEGIN\n{}",
            (first..=501)
                .map(|line| format!("line-{line}\n"))
                .collect::<String>()
        );
        assert_eq!(stdout(&output), expected);
    }
    let relative = sandbox.run(&["log", "3302", "200", "root/moonbot-a"]);
    assert!(!relative.status.success());
    assert!(stdout(&relative).is_empty());
}

/// Listing the sibling `LOG_ADD_` / `LOG_NET_` files, or a wrong size, would offer days that are not
/// the trading log.
#[test]
fn logdays_lists_only_the_daily_trading_logs_with_their_sizes() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    let logs = dir.join("logs");
    sandbox.answer_at(&logs.join("LOG_2026-01-02.log"), "12345\n");
    sandbox.answer_at(&logs.join("LOG_2026-01-03.log"), "");
    sandbox.answer_at(
        &logs.join("LOG_ADD_2026-01-02.log"),
        "not the trading log\n",
    );
    sandbox.answer_at(
        &logs.join("LOG_NET_2026-01-02.log"),
        "not the trading log\n",
    );
    let dir_text = sandbox.posix(&dir);

    let output = sandbox.run(&["logdays", "3302", &dir_text]);

    assert_ok(&output);
    assert_eq!(
        stdout(&output),
        "LOGDAYS_BEGIN\nLOGDAY=2026-01-02 6\nLOGDAY=2026-01-03 0\n"
    );
    let empty = sandbox.instance("moonbot-b");
    sandbox.executable(&empty.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    let output = sandbox.run(&["logdays", "3302", &sandbox.posix(&empty)]);
    assert_ok(&output);
    assert_eq!(stdout(&output), "LOGDAYS_BEGIN\n");
}

/// Sending the newest file, the journal, or a tail instead of the asked day would save the wrong
/// text under that day's name.
#[test]
fn logday_returns_the_whole_asked_day_gzipped() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    let asked = (1..=1500)
        .map(|line| format!("00:00:01  asked-{line}\n"))
        .collect::<String>();
    sandbox.answer_at(&dir.join("logs").join("LOG_2026-01-02.log"), &asked);
    sandbox.answer_at(
        &dir.join("logs").join("LOG_2026-01-03.log"),
        "00:00:01  the newest day\n",
    );
    sandbox.answer("journal", "the service journal\n");
    let dir_text = sandbox.posix(&dir);

    let output = sandbox.run(&["logday", "3302", "2026-01-02", "1000000", &dir_text]);

    assert_ok(&output);
    let Some(crate::core_cmds::LogDayReply::Gzip(gzip)) =
        crate::core_cmds::split_log_day(&output.stdout)
    else {
        panic!("the reply must carry the day: {}", stdout(&output));
    };
    assert_eq!(
        crate::core_cmds::gunzip_log_day(gzip).unwrap(),
        asked.as_bytes()
    );
}

/// Falling through to the journal, or accepting a path as the day, would return another file.
#[test]
fn logday_reports_a_missing_day_and_refuses_anything_but_a_date() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    sandbox.answer_at(
        &dir.join("logs").join("LOG_2026-01-02.log"),
        "00:00:01  x\n",
    );
    sandbox.answer_at(&dir.join("secret.log"), "outside the log folder\n");
    sandbox.answer("journal", "the service journal\n");
    let dir_text = sandbox.posix(&dir);

    let missing = sandbox.run(&["logday", "3302", "2026-01-05", "1000000", &dir_text]);
    assert_ok(&missing);
    assert_eq!(stdout(&missing), "LOGDAY_NONE=1\n");

    for day in ["../secret", "2026-01-02/../../secret", "2026-1-2", ""] {
        let refused = sandbox.run(&["logday", "3302", day, "1000000", &dir_text]);
        assert_eq!(refused.status.code(), Some(2), "day {day:?}");
        assert!(stdout(&refused).is_empty(), "day {day:?}");
    }
    let relative = sandbox.run(&["logday", "3302", "2026-01-02", "1000000", "root/moonbot-a"]);
    assert!(!relative.status.success());
    assert!(stdout(&relative).is_empty());
}

/// Sending a file over the caller's limit would buffer it whole in the terminal's memory before
/// anything could refuse it; a limit that is not a number must not be read as "no limit".
#[test]
fn logday_refuses_a_file_over_the_limit_before_sending_it() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    let day = "00:00:01  one line of the day\n";
    sandbox.answer_at(&dir.join("logs").join("LOG_2026-01-02.log"), day);
    let dir_text = sandbox.posix(&dir);
    let size = day.len();

    let below = (size - 1).to_string();
    let over = sandbox.run(&["logday", "3302", "2026-01-02", &below, &dir_text]);
    assert_ok(&over);
    assert_eq!(stdout(&over), format!("LOGDAY_TOO_BIG={size}\n"));

    let exact = sandbox.run(&["logday", "3302", "2026-01-02", &size.to_string(), &dir_text]);
    assert_ok(&exact);
    assert!(stdout(&exact).starts_with("LOGDAY_BEGIN\n"));

    for limit in ["", "lots", "-1"] {
        let refused = sandbox.run(&["logday", "3302", "2026-01-02", limit, &dir_text]);
        assert_eq!(refused.status.code(), Some(2), "limit {limit:?}");
        assert!(stdout(&refused).is_empty(), "limit {limit:?}");
    }
}

/// Opening the new rule after deleting the old one or marking first could strand the changed endpoint.
#[test]
fn retarget_rewrites_only_the_port_and_moves_the_firewall_rule() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    let marker = dir.join(".moonterminal-move");
    sandbox.answer_at(&marker, "3302\nufw\nkept\n");
    sandbox.answer("ufw_active", "1\n");
    sandbox.answer("retarget_marker", &format!("{}\n", sandbox.posix(&marker)));
    let dir_text = sandbox.posix(&dir);

    let output = sandbox.run(&["retarget", &dir_text, "3305"]);

    assert_ok(&output);
    assert_eq!(stdout(&output), "RETARGET_OK=3305\n");
    assert_eq!(sandbox.read(&marker), "3305\nkept\nufw4\nufw6\n");
    assert_eq!(
        sandbox.read(&sandbox.root.join("retarget_order")),
        format!(
            "allow from 0.0.0.0/0 to any port 3305 proto udp comment MoonBot {dir_text}|marker=3302\n\
             allow from ::/0 to any port 3305 proto udp comment MoonBot {dir_text}|marker=3302\n\
             delete allow 3302/udp|marker=3302\n"
        )
    );
}

/// Deleting and re-adding the same firewall rule could leave a working core unreachable.
#[test]
fn retarget_to_same_port_keeps_marker_and_firewall_rule() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    let marker = dir.join(".moonterminal-move");
    sandbox.answer_at(&marker, "3302\nufw\nkept\n");
    sandbox.answer("ufw_active", "1\n");
    let dir_text = sandbox.posix(&dir);

    let output = sandbox.run(&["retarget", &dir_text, "3302"]);

    assert_ok(&output);
    assert_eq!(stdout(&output), "RETARGET_OK=3302\n");
    assert_eq!(sandbox.read(&marker), "3302\nufw\nkept\n");
    assert_eq!(sandbox.read(&sandbox.root.join("ufw_calls")), "");
}

/// Passing a leading-dash unit hint to systemctl could turn it into an option instead of a unit.
#[test]
fn service_refuses_option_like_unit_hint_without_an_action() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };

    let output = sandbox.run(&["service", "start", "3302", "--root=x.service"]);

    assert!(!output.status.success());
    let calls = sandbox.read(&sandbox.root.join("systemctl_calls"));
    assert!(!calls.contains("start --"));
    assert!(!calls.contains("--root=x.service"));
}

/// Computing uptime for an inactive unit would show a stale active-enter timestamp as current uptime.
#[test]
fn info_leaves_stopped_unit_uptime_empty() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    sandbox.live_owner(&dir, "UNIT_01.service", "MoonBot");
    sandbox.answer("active_state", "inactive\n");
    sandbox.answer("active_entered", "42000000\n");

    let output = sandbox.run(&["info", "3302"]);

    assert_ok(&output);
    let text = stdout(&output);
    assert!(
        text.contains("INFO_ACTIVE=inactive\nINFO_UPTIME=\n"),
        "{text}"
    );
}

/// Rejecting a valid cached unit or requiring an unused wrapper would make Stop one-way.
#[test]
fn service_start_accepts_a_cached_unit_without_mb() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    sandbox.answer("working_directory", &format!("{}\n", sandbox.posix(&dir)));
    sandbox.answer("active_state", "inactive\n");

    let output = sandbox.run(&["service", "start", "3302", "UNIT_01.service"]);

    assert_ok(&output);
    assert_eq!(stdout(&output), "SERVICE_OK=active\n");
    assert!(
        sandbox
            .read(&sandbox.root.join("systemctl_calls"))
            .contains("start -- UNIT_01.service\n")
    );
}

/// Systemd's escaped hyphen is part of a valid unit name, not shell syntax.
#[test]
fn service_start_accepts_a_systemd_escaped_unit() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    sandbox.executable(&dir.join("mb"), "#!/bin/sh\nexit 0\n");
    sandbox.answer("working_directory", &format!("{}\n", sandbox.posix(&dir)));
    sandbox.answer("active_state", "inactive\n");
    let unit = r"moonbot@opt-CORE\x2dA.service";

    let output = sandbox.run(&["service", "start", "3302", unit]);

    assert_ok(&output);
    assert!(
        sandbox
            .read(&sandbox.root.join("systemctl_calls"))
            .contains(&format!("start -- {unit}\n"))
    );
}

/// A successful systemctl action must report the resulting service state.
#[test]
fn service_stop_reaches_systemctl_and_reports_inactive() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    sandbox.live_owner(&dir, "UNIT_01.service", "MoonBot");
    sandbox.answer("active_state", "active\n");

    let output = sandbox.run(&["service", "stop", "3302"]);

    assert_ok(&output);
    assert_eq!(stdout(&output), "SERVICE_OK=inactive\n");
    assert!(
        sandbox
            .read(&sandbox.root.join("systemctl_calls"))
            .contains("stop -- UNIT_01.service\n")
    );
}

/// Ignoring systemctl's exit status would report a failed restart as a success.
#[test]
fn service_restart_returns_the_journal_on_action_failure() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    sandbox.live_owner(&dir, "UNIT_01.service", "MoonBot");
    sandbox.answer("active_state", "active\n");
    sandbox.answer("service_action_fail", "1\n");
    sandbox.answer("journal", "restart failed\n");

    let output = sandbox.run(&["service", "restart", "3302"]);

    assert!(!output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stderr), "restart failed\n");
    assert!(
        sandbox
            .read(&sandbox.root.join("systemctl_calls"))
            .contains("restart -- UNIT_01.service\n")
    );
}

/// Old-rule ownership must not decide whether the new endpoint is opened.
#[test]
fn retarget_opens_a_closed_new_port_without_owned_old_rule() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    let marker = dir.join(".moonterminal-move");
    sandbox.answer_at(&marker, "3302\nkept\n");
    sandbox.answer("ufw_active", "1\n");
    let dir_text = sandbox.posix(&dir);

    let output = sandbox.run(&["retarget", &dir_text, "3305"]);

    assert_ok(&output);
    assert_eq!(sandbox.read(&marker), "3305\nkept\nufw4\nufw6\n");
    assert!(
        sandbox
            .read(&sandbox.root.join("ufw_calls"))
            .contains(&format!(
                "prepend allow from 0.0.0.0/0 to any port 3305 proto udp comment MoonBot {dir_text}\n"
            ))
    );
    assert!(
        !sandbox
            .read(&sandbox.root.join("ufw_calls"))
            .contains("delete allow 3302/udp")
    );
}

/// A pre-existing IPv4 user allow must stay user-owned while the missing IPv6 allow is opened.
#[test]
fn retarget_does_not_claim_a_preexisting_user_rule() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    let marker = dir.join(".moonterminal-move");
    sandbox.answer_at(&marker, "3302\nufw\nkept\n");
    sandbox.answer("ufw_active", "1\n");
    sandbox.answer("ufw_rules", "3305/udp ALLOW IN Anywhere # user\n");
    let dir_text = sandbox.posix(&dir);

    let output = sandbox.run(&["retarget", &dir_text, "3305"]);

    assert_ok(&output);
    assert_eq!(sandbox.read(&marker), "3305\nkept\nufw6\n");
    assert_eq!(
        sandbox.read(&sandbox.root.join("ufw_rules")),
        format!(
            "3305/udp ALLOW IN Anywhere # user\n\
             3305/udp (v6) ALLOW IN Anywhere (v6) # MoonBot {dir_text}\n"
        )
    );
    let calls = sandbox.read(&sandbox.root.join("ufw_calls"));
    assert!(!calls.contains("from 0.0.0.0/0 to any port 3305"));
    assert!(calls.contains("delete allow 3302/udp"));
}

/// A generic allow must not claim or later delete a user's pre-existing IPv6-only rule.
#[test]
fn retarget_preserves_a_preexisting_ipv6_rule_through_remove() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    let marker = dir.join(".moonterminal-move");
    sandbox.answer_at(&marker, "3302\nufw\nkept\n");
    sandbox.answer("ufw_active", "1\n");
    sandbox.answer("ufw_rules", "3305/udp (v6) ALLOW IN Anywhere (v6) # user\n");
    let dir_text = sandbox.posix(&dir);

    let output = sandbox.run(&["retarget", &dir_text, "3305"]);

    assert_ok(&output);
    assert_eq!(sandbox.read(&marker), "3305\nkept\nufw4\n");
    assert_eq!(
        sandbox.read(&sandbox.root.join("ufw_rules")),
        format!(
            "3305/udp ALLOW IN Anywhere # MoonBot {dir_text}\n\
             3305/udp (v6) ALLOW IN Anywhere (v6) # user\n"
        )
    );
    assert_ok(&sandbox.run(&["remove", &dir_text]));
    assert_eq!(
        sandbox.read(&sandbox.root.join("ufw_rules")),
        "3305/udp (v6) ALLOW IN Anywhere (v6) # user\n"
    );
}

/// Appending after a broader deny would report success while the new endpoint remained blocked.
#[test]
fn retarget_inserts_new_allows_ahead_of_a_broader_deny() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    let marker = dir.join(".moonterminal-move");
    sandbox.answer_at(&marker, "3302\nkept\n");
    sandbox.answer("ufw_active", "1\n");
    sandbox.answer("ufw_rules", "3300:3399/udp DENY IN Anywhere\n");
    let dir_text = sandbox.posix(&dir);

    let output = sandbox.run(&["retarget", &dir_text, "3305"]);

    assert_ok(&output);
    assert_eq!(
        sandbox.read(&sandbox.root.join("ufw_rules")),
        format!(
            "3305/udp ALLOW IN Anywhere # MoonBot {dir_text}\n\
             3300:3399/udp DENY IN Anywhere\n\
             3305/udp (v6) ALLOW IN Anywhere (v6) # MoonBot {dir_text}\n"
        )
    );
}

/// A failed marker rewrite must not orphan the terminal-created allows when retarget is retried.
#[test]
fn retarget_retry_recovers_interrupted_firewall_ownership() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    let marker = dir.join(".moonterminal-move");
    let interrupted = dir.join(".moonterminal-move.retarget");
    sandbox.answer_at(&marker, "3302\nkept\n");
    sandbox.answer("ufw_active", "1\n");
    fs::create_dir(&interrupted).expect("block the first temporary marker write");
    let dir_text = sandbox.posix(&dir);

    let first = sandbox.run(&["retarget", &dir_text, "3305"]);
    assert!(!first.status.success());
    fs::remove_dir(&interrupted).expect("restore marker writes");
    assert_ok(&sandbox.run(&["retarget", &dir_text, "3305"]));
    assert_eq!(sandbox.read(&marker), "3305\nkept\nufw4\nufw6\n");

    assert_ok(&sandbox.run(&["retarget", &dir_text, "3306"]));
    let rules = sandbox.read(&sandbox.root.join("ufw_rules"));
    assert!(!rules.contains("3305/udp"), "{rules}");
    assert!(rules.contains("3306/udp"), "{rules}");
}

/// Recovery in one family must not transfer ownership of the other family's user rule.
#[test]
fn retarget_recovers_only_the_interrupted_terminal_family() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    let marker = dir.join(".moonterminal-move");
    sandbox.answer_at(&marker, "3302\nkept\n");
    sandbox.answer("ufw_active", "1\n");
    let dir_text = sandbox.posix(&dir);
    sandbox.answer(
        "ufw_rules",
        &format!(
            "3305/udp ALLOW IN Anywhere # user\n\
             3305/udp (v6) ALLOW IN Anywhere (v6) # MoonBot {dir_text}\n"
        ),
    );

    let output = sandbox.run(&["retarget", &dir_text, "3305"]);

    assert_ok(&output);
    assert_eq!(sandbox.read(&marker), "3305\nkept\nufw6\n");
    assert_ok(&sandbox.run(&["remove", &dir_text]));
    assert_eq!(
        sandbox.read(&sandbox.root.join("ufw_rules")),
        "3305/udp ALLOW IN Anywhere # user\n"
    );
}

/// Deleting an old port must not suffix-match and delete the newly opened endpoint.
#[test]
fn retarget_does_not_delete_a_new_port_with_the_old_port_suffix() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    let marker = dir.join(".moonterminal-move");
    sandbox.answer_at(&marker, "3302\nufw4\nufw6\n");
    sandbox.answer("ufw_active", "1\n");
    let dir_text = sandbox.posix(&dir);
    sandbox.answer(
        "ufw_rules",
        &format!(
            "3302/udp ALLOW IN Anywhere # MoonBot {dir_text}\n\
             3302/udp (v6) ALLOW IN Anywhere (v6) # MoonBot {dir_text}\n"
        ),
    );

    let output = sandbox.run(&["retarget", &dir_text, "13302"]);

    assert_ok(&output);
    let rules = sandbox.read(&sandbox.root.join("ufw_rules"));
    let lines = rules.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 2, "{rules}");
    assert!(lines.iter().all(|line| line.starts_with("13302/udp")));
    assert_eq!(sandbox.read(&marker), "13302\nufw4\nufw6\n");
}

/// An instance directory prefix must not transfer another instance's firewall ownership.
#[test]
fn retarget_does_not_claim_a_sibling_instances_rules() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    let marker = dir.join(".moonterminal-move");
    sandbox.answer_at(&marker, "3302\nufw4\nufw6\n");
    sandbox.answer("ufw_active", "1\n");
    let dir_text = sandbox.posix(&dir);
    let initial = format!(
        "3305/udp ALLOW IN Anywhere # MoonBot {dir_text}b\n\
         3305/udp (v6) ALLOW IN Anywhere (v6) # MoonBot {dir_text}b\n"
    );
    sandbox.answer("ufw_rules", &initial);

    let output = sandbox.run(&["retarget", &dir_text, "3305"]);

    assert_ok(&output);
    assert_eq!(sandbox.read(&marker), "3305\n");
    assert_eq!(sandbox.read(&sandbox.root.join("ufw_rules")), initial);
}

/// An IPv4-only UFW setup must open IPv4 without issuing a rejected IPv6 command.
#[test]
fn retarget_skips_ipv6_when_ufw_disables_it() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moonbot-a");
    let marker = dir.join(".moonterminal-move");
    sandbox.answer_at(&marker, "3302\nkept\n");
    sandbox.answer("ufw_active", "1\n");
    sandbox.answer("ufw.conf", "IPV6=no\n");
    let dir_text = sandbox.posix(&dir);

    let output = sandbox.run(&["retarget", &dir_text, "3305"]);

    assert_ok(&output);
    assert_eq!(sandbox.read(&marker), "3305\nkept\nufw4\n");
    assert_eq!(
        sandbox.read(&sandbox.root.join("ufw_rules")),
        format!("3305/udp ALLOW IN Anywhere # MoonBot {dir_text}\n")
    );
    assert!(
        !sandbox
            .read(&sandbox.root.join("ufw_calls"))
            .contains("::/0")
    );
}

mod egress;
mod keep_ip;
mod open_udp;
mod swap;

#[test]
fn only_an_unstarted_install_accepts_a_complete_replacement_report() {
    use std::io::Write;
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("target");
    let db = dir.join("data").join("Test Exchange.db");
    let key = dir.join("MoonProtoSetup.key");
    sandbox.answer_at(&dir.join(".moonterminal-move"), "3302");
    sandbox.answer_at(&key, "fixture");
    let pending = dir.join(".moonterminal-move.report-pending");
    sandbox.answer_at(&pending, "");
    sandbox.answer_at(&db, "initial");
    let archive = sandbox.root.join("report.gz");
    let mut writer = flate2::write::GzEncoder::new(
        fs::File::create(&archive).unwrap(),
        flate2::Compression::fast(),
    );
    writer.write_all(b"final").unwrap();
    drop(writer.finish().unwrap());
    let upload = |size| {
        sandbox.run_with_input(
            &["report", &sandbox.posix(&dir), "Test Exchange", size],
            fs::File::open(&archive).unwrap(),
        )
    };
    sandbox.answer("active_state", "active");
    assert!(!upload("5").status.success());
    sandbox.answer("active_state", "inactive");
    assert!(!upload("6").status.success());
    assert_eq!(sandbox.read(&db), "initial");
    assert!(pending.exists());
    assert_ok(&upload("5"));
    assert!(!pending.exists());
    assert_eq!(sandbox.read(&db), "final");
    fs::remove_file(key).unwrap();
    sandbox.answer_at(&db, "new trading");
    assert!(!upload("5").status.success());
    assert_eq!(sandbox.read(&db), "new trading");
}

#[test]
fn retiring_a_move_source_does_not_stop_or_disable_a_neighbour() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("original");
    sandbox.executable(&dir.join("MoonBot"), "#!/bin/sh\nexit 0\n");
    sandbox.executable(&dir.join("mb"), "#!/bin/sh\nexit 0\n");
    let retire = || sandbox.run(&["retire", &sandbox.posix(&dir), "src.service", "3302"]);
    sandbox.answer("working_directory", "/another\n");
    sandbox.answer("active_state", "inactive\n");
    assert!(!retire().status.success());
    sandbox.answer("working_directory", &format!("{}\n", sandbox.posix(&dir)));
    sandbox.answer("active_state", "active\n");
    // Git Bash puts its own sleep before PATH stubs. Only a stopping service goes idle.
    sandbox.answer(
        "bash_env",
        &format!(
            r#"{BASH_ENV}
sleep() {{
    test "$(cat "$MB_TEST_ROOT/active_state")" = deactivating || return 1
    echo inactive > "$MB_TEST_ROOT/active_state"
}}
"#
        ),
    );
    assert!(!retire().status.success());
    assert!(
        !sandbox
            .read(&sandbox.root.join("systemctl_calls"))
            .contains("disable")
    );
    sandbox.answer("active_state", "inactive\n");
    sandbox.answer("unit_enabled", "enabled\n");
    assert!(!retire().status.success());
    sandbox.answer("unit_enabled", "disabled\n");
    sandbox.answer("active_state", "deactivating\n");
    assert_ok(&retire());
    fs::create_dir_all(dir.join("data")).unwrap();
    sandbox.answer_at(&dir.join("data/Demo.db"), "fixture");
    sandbox.executable(
        &sandbox.bin.join("sqlite3"),
        "#!/bin/sh\ntest \"$1\" = -readonly || exit 1\necho '7|83|0|83'\n",
    );
    let result = sandbox.run(&[
        "retire",
        &sandbox.posix(&dir),
        "src.service",
        "3302",
        "Demo",
    ]);
    assert_ok(&result);
    assert!(String::from_utf8_lossy(&result.stdout).contains("SOURCE_REPORT=7|83|0|83"));
    let calls = sandbox.read(&sandbox.root.join("systemctl_calls"));
    assert!(calls.contains("disable -- src.service"));
    assert!(!calls.contains("--now"));

    // A delayed retry checks both service state and auto-start without
    // changing the service a second time.
    let recheck = || sandbox.run(&["source-status", &sandbox.posix(&dir), "src.service", "3302"]);
    assert_ok(&recheck());
    sandbox.answer("active_state", "active");
    assert!(!recheck().status.success());
    sandbox.answer("active_state", "inactive");
    sandbox.answer("unit_enabled", "enabled");
    assert!(!recheck().status.success());
    let again = sandbox.read(&sandbox.root.join("systemctl_calls"));
    assert!(!again[calls.len()..].contains("disable --"));
}

#[test]
fn a_lost_start_reply_is_resolved_without_starting_or_overwriting_the_destination() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let dir = sandbox.instance("moved");
    sandbox.answer_at(&dir.join(".moonterminal-move"), "3302\n");
    let key = dir.join("MoonProtoSetup.key");
    sandbox.answer_at(&key, "fixture");
    sandbox.answer("working_directory", &sandbox.posix(&dir));
    let state = || sandbox.run(&["move-status", &sandbox.posix(&dir), "3302"]);
    let check = |expected: &str| {
        let result = state();
        assert_ok(&result);
        assert!(String::from_utf8_lossy(&result.stdout).contains(expected));
    };
    sandbox.answer("active_state", "inactive");
    sandbox.answer("ss_uan", "");
    check("MOVE_STATE=fresh");
    sandbox.answer_at(&dir.join(".moonterminal-move.report-pending"), "");
    check("MOVE_STATE=pending");
    let recovery = sandbox.run(&["move-status", &sandbox.posix(&dir)]);
    assert_ok(&recovery);
    assert!(stdout(&recovery).contains("MOVE_STATE=pending"));
    sandbox.answer("active_state", "active");
    assert!(!state().status.success());
    fs::remove_file(&key).unwrap();
    assert!(!state().status.success());
    sandbox.answer("ss_uan", "bound");
    check("MOVE_STATE=running");
    sandbox.answer("active_state", "inactive");
    assert!(!state().status.success());
    sandbox.answer("ss_uan", "");
    check("MOVE_STATE=stopped");
    sandbox.answer("working_directory", "/other");
    assert!(!state().status.success());
    assert!(
        !sandbox
            .read(&sandbox.root.join("systemctl_calls"))
            .contains("enable")
    );
}

#[test]
fn a_live_owner_wins_over_stale_markers_and_two_stopped_owners_are_ambiguous() {
    let Some(sandbox) = Sandbox::new() else {
        return;
    };
    let a = sandbox.instance("moonbot-a");
    let b = sandbox.instance("moonbot-b");
    for dir in [&a, &b] {
        sandbox.answer_at(&dir.join(".moonterminal-move"), "3302\n");
    }
    sandbox.answer("unescape", &sandbox.posix(&a));
    sandbox.answer("unescape_b", &sandbox.posix(&b));
    sandbox.answer("active_state", "inactive\n");
    sandbox.answer(
        "systemctl_list_units",
        "moonbot@root-moonbot-a.service loaded inactive dead\n",
    );
    sandbox.answer(
        "systemctl_moonbot_units",
        "moonbot@root-moonbot-a.service disabled\nmoonbot@root-moonbot-b.service disabled\n",
    );
    assert!(!sandbox.run(&["locate", "3302"]).status.success());
    sandbox.live_owner(&b, "moonbot@root-moonbot-b.service", "MoonBot");
    let reply = sandbox.run(&["locate", "3302"]);
    assert_ok(&reply);
    assert!(stdout(&reply).contains("LOCATE_SERVICE=moonbot@root-moonbot-b.service"));
    sandbox.answer("ss_ulnp", "");
    sandbox.answer("systemctl_moonbot_units", "");
    sandbox.answer("active_state", "active\n");
    assert!(!sandbox.run(&["locate", "3302"]).status.success());
}
