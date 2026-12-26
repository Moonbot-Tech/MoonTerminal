//! The helper's Linux commands run for real under `sh`, against a temporary directory: the
//! commands that touch the system (`apt-get`, `systemctl`, `date`, `install`, `flock`) are
//! replaced by recorders, everything else is the shipped script. The state they leave is read
//! back the way the terminal and the bot read it, through `LinuxUpdate::parse`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use moon_core::station_api::linux::{
    LinuxEventKind, LinuxOwner, LinuxPhase, LinuxRequester, LinuxUpdate,
};

/// An upgrade simulation with three packages, one from the security pocket — and one whose NAME
/// says security while it comes from the ordinary updates, which is not critical.
const SIM_THREE_ONE_SECURITY: &str = "\
NOTE: This is only a simulation!\n\
Inst libssl3 [3.0.13-0ubuntu3.4] (3.0.13-0ubuntu3.5 Ubuntu:24.04/noble-updates, Ubuntu:24.04/noble-security [amd64])\n\
Inst curl [8.5.0-2ubuntu10.5] (8.5.0-2ubuntu10.6 Ubuntu:24.04/noble-updates [amd64])\n\
Inst debian-security-support [1:12+2025.01.01] (1:12+2025.06.01 Ubuntu:24.04/noble-updates [all])\n\
Conf libssl3 (3.0.13-0ubuntu3.5 Ubuntu:24.04/noble-updates, Ubuntu:24.04/noble-security [amd64])\n";

/// The `apt-get` recorder: a simulation prints `$ROOT/sim`; the list refresh finds the lists' lock
/// held by another apt-get for as many calls as `$ROOT/lock-held` says, and fails while
/// `$ROOT/update-fails` exists (an unreachable mirror); an upgrade sets up two packages and fails
/// like dpkg when `$ROOT/upgrade-fails` exists.
const APT_GET: &str = r#"#!/bin/sh
case " $* " in
*" -s "*) cat "$ROOT/sim" ;;
*" update "*)
    echo update >>"$ROOT/apt.log"
    held=$(cat "$ROOT/lock-held" 2>/dev/null || echo 0)
    if [ "$held" -gt 0 ]; then
        echo $((held - 1)) >"$ROOT/lock-held"
        echo "E: Could not get lock /var/lib/apt/lists/lock. It is held by process 812 (apt-get)" >&2
        exit 100
    fi
    if [ -f "$ROOT/update-fails" ]; then
        echo "E: Failed to fetch http://archive.ubuntu.com/ubuntu/dists/noble/InRelease" >&2
        exit 100
    fi
    ;;
*" upgrade "*)
    echo "Setting up libssl3 (3.0.13-0ubuntu3.5) ..."
    echo "Setting up curl (8.5.0-2ubuntu10.6) ..."
    if [ -f "$ROOT/upgrade-fails" ]; then
        echo "E: Sub-process /usr/bin/dpkg returned an error code (1)"
        exit 100
    fi
    ;;
esac
"#;

/// One temporary server: the script's paths, the recorders' inputs and their logs.
struct Server {
    dir: PathBuf,
}

impl Server {
    /// A fresh server named `name`: nothing checked, the clock at 1000 s and 12:xx, boot `a`.
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("moon-remote-linux-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::create_dir_all(dir.join("etc")).unwrap();
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let server = Self { dir };
        // A POSIX shell takes no hyphen in a function name: `apt-get` is a script on the PATH.
        server.set("bin/apt-get", APT_GET);
        server.set("now", "1000");
        server.set("hour", "12");
        server.set("boot_id", "boot-a");
        server.set("sim", "");
        server
    }

    /// Write one of the recorders' inputs.
    fn set(&self, file: &str, text: &str) {
        std::fs::write(self.dir.join(file), text).unwrap();
    }

    /// Remove one of them.
    fn unset(&self, file: &str) {
        let _ = std::fs::remove_file(self.dir.join(file));
    }

    /// A path in the server, as `sh` takes it.
    fn path(&self, file: &str) -> String {
        crate::script::sh_quote(&self.dir.join(file).to_string_lossy().replace('\\', "/"))
    }

    /// Run `body` after the script's Linux section, with the recorders in place.
    fn run(&self, body: &str) -> Output {
        // From the line after the section's heading to the command dispatch.
        let section = crate::script::HELPER
            .split("# --- The server's Linux packages")
            .nth(1)
            .and_then(|rest| rest.split_once('\n'))
            .map(|(_, rest)| rest)
            .unwrap()
            .split("\ncmd=${1:-}")
            .next()
            .unwrap();
        let code = format!(
            r#"
set -eu
ROOT={root}
LINUX_DIR={linux}
LINUX_STATE={linux_state}
LINUX_JOURNAL={linux_journal}
LINUX_CONF={conf}
LINUX_PUBLISHED={published}
LINUX_REQUEST={request}
LINUX_LOCK={lock}
LINUX_WORK=moon-station-linux.service
LINUX_POLICY={policy}
MOONBOT_LINUX={moonbot}
LINUX_REBOOT_REQUIRED={reboot}
LINUX_BOOT_ID={boot}
LINUX_DEFAULT_HOUR=4
LINUX_JOURNAL_KEEP=200
LINUX_EVENTS_SHOWN=20
LINUX_CHECK_EVERY_S=72000
LINUX_REBOOT_WAIT_S=1800
APT_LOCK_WAIT_S=600
LOCK={admin_lock}
die() {{ echo "error: $*" >&2; exit 1; }}
flock() {{ return 0; }}
sleep() {{ :; }}
install() {{
    dir=
    while [ "$#" -gt 0 ]; do
        case "$1" in
        -d) dir=yes; shift ;;
        -m | -o | -g) shift 2 ;;
        *) break ;;
        esac
    done
    if [ -n "$dir" ]; then mkdir -p "$@"; else cp "$1" "$2"; fi
}}
systemctl() {{
    echo "$*" >>"$ROOT/systemctl.log"
    case "$1" in
    is-active) echo inactive; return 3 ;;
    esac
}}
export ROOT
# The shell's own spelling of the directory: a Windows `C:/` would split PATH at its colon.
PATH="$(cd "$ROOT/bin" && pwd):$PATH"
chmod +x "$ROOT/bin/apt-get"
dpkg() {{ return 1; }}
date() {{
    case "$1" in
    +%s) cat "$ROOT/now" ;;
    +%H) cat "$ROOT/hour" ;;
    +%F) echo 2026-12-10 ;;
    +%Z) echo UTC ;;
    +%z) echo +0000 ;;
    esac
}}
{section}
{body}
"#,
            root = self.path(""),
            linux = self.path("linux"),
            linux_state = self.path("linux/state"),
            linux_journal = self.path("linux/journal"),
            conf = self.path("etc/linux.conf"),
            published = self.path("data/linux-update.state"),
            request = self.path("data/linux-update.request"),
            lock = self.path("linux.lock"),
            policy = self.path("policy"),
            moonbot = self.path("moonbot.json"),
            reboot = self.path("reboot-required"),
            boot = self.path("boot_id"),
            admin_lock = self.path("admin.lock"),
        );
        let mut child = Command::new("sh")
            .env_remove("MSYS_NO_PATHCONV")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("POSIX sh is required for the helper fixtures");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(code.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    /// Run `body` and require it to succeed.
    fn ok(&self, body: &str) -> String {
        let out = self.run(body);
        assert!(
            out.status.success(),
            "{body} failed: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// The state as the bot reads it: the published copy.
    fn published(&self) -> LinuxUpdate {
        let text = std::fs::read_to_string(self.dir.join("data/linux-update.state"))
            .expect("the helper published its state");
        LinuxUpdate::parse(&text).expect("an owner")
    }

    /// What `systemctl` was asked, one call a line.
    fn systemctl(&self) -> String {
        std::fs::read_to_string(self.dir.join("systemctl.log")).unwrap_or_default()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The daily look counts what an upgrade would install and what of it is a security fix, and
/// the same result an hour later is not checked again nor journaled twice.
#[test]
fn the_tick_counts_updates_and_security_fixes_once_a_day() {
    let server = Server::new("check");
    server.set("sim", SIM_THREE_ONE_SECURITY);
    server.ok("cmd_linux_tick");
    let state = server.published();
    assert_eq!(state.owner, LinuxOwner::Station);
    assert_eq!((state.count, state.critical), (Some(3), 1));
    assert_eq!(state.checked, Some(1000));
    assert_eq!(
        state.events.last().map(|e| e.kind.clone()),
        Some(LinuxEventKind::Checked {
            count: 3,
            critical: 1
        })
    );
    // An hour later: the check is fresh, nothing new is journaled.
    server.set("now", "4600");
    server.ok("cmd_linux_tick");
    let again = server.published();
    assert_eq!(again.checked, Some(1000));
    assert_eq!(again.events.len(), state.events.len());
    // `status` prints the same state the bot reads.
    let status = server.ok("linux_lines");
    assert_eq!(LinuxUpdate::parse(&status), Some(again));
}

/// "Update Linux" pressed on a state that has moved on is refused with `stale`, and nothing is
/// started; on the state shown, the installation begins and its unit is started.
#[test]
fn a_start_on_another_revision_is_refused() {
    let server = Server::new("start");
    server.set("sim", SIM_THREE_ONE_SECURITY);
    server.ok("cmd_linux_tick");
    let revision = server.published().revision;
    let stale = server.run(&format!("cmd_linux_update {}", revision - 1));
    assert!(!stale.status.success());
    assert_eq!(String::from_utf8_lossy(&stale.stdout).trim(), "linux=stale");
    assert!(!server.systemctl().contains("start --no-block"));
    let started = server.ok(&format!("cmd_linux_update {revision}"));
    assert_eq!(started.trim(), "linux=started");
    let state = server.published();
    assert_eq!(state.phase, LinuxPhase::Installing);
    assert_eq!(
        state.events.last().map(|e| e.kind.clone()),
        Some(LinuxEventKind::Install(LinuxRequester::Terminal))
    );
    assert!(
        server
            .systemctl()
            .contains("start --no-block moon-station-linux.service")
    );
    // A second press while it installs is busy, not a second installation.
    let busy = server.run(&format!("cmd_linux_update {}", state.revision));
    assert_eq!(String::from_utf8_lossy(&busy.stdout).trim(), "linux=busy");
}

/// An installation that leaves a reboot pending reboots the server, and the look after the boot
/// (another boot id) closes it as done and checks again.
#[test]
fn an_installation_that_needs_a_reboot_finishes_after_the_boot() {
    let server = Server::new("reboot");
    server.set("sim", SIM_THREE_ONE_SECURITY);
    server.ok("cmd_linux_tick");
    let revision = server.published().revision;
    server.ok(&format!("cmd_linux_update {revision}"));
    server.set("reboot-required", "*** System restart required ***\n");
    server.ok("cmd_linux_work");
    let state = server.published();
    assert_eq!(state.phase, LinuxPhase::Rebooting);
    assert!(server.systemctl().contains("reboot --no-block"));
    let kinds: Vec<_> = state.events.iter().map(|e| e.kind.clone()).collect();
    assert!(kinds.contains(&LinuxEventKind::Installed(2)), "{kinds:?}");
    // The same boot: still rebooting, not done.
    server.ok("cmd_linux_tick");
    assert_eq!(server.published().phase, LinuxPhase::Rebooting);
    // The server came back.
    server.set("boot_id", "boot-b");
    server.unset("reboot-required");
    server.set("sim", "");
    server.ok("cmd_linux_tick");
    let after = server.published();
    assert_eq!(after.phase, LinuxPhase::Done);
    assert_eq!(after.count, Some(0));
    assert!(
        after
            .events
            .iter()
            .any(|e| e.kind == LinuxEventKind::Rebooted)
    );
}

/// At the user's hour, with the switch on (its default) and a security fix waiting, the night
/// look begins the installation — and only once that night.
#[test]
fn the_night_switch_installs_critical_updates_once_a_night() {
    let server = Server::new("night");
    server.set("sim", SIM_THREE_ONE_SECURITY);
    server.set("hour", "04");
    server.ok("cmd_linux_tick");
    let state = server.published();
    assert_eq!(state.phase, LinuxPhase::Installing);
    assert_eq!(
        state.events.last().map(|e| e.kind.clone()),
        Some(LinuxEventKind::Install(LinuxRequester::Auto))
    );
    // Installed without a reboot, but the fix is still listed (it failed to apply): the next
    // look within the same night must not begin another installation.
    server.ok("cmd_linux_work");
    assert_eq!(server.published().phase, LinuxPhase::Done);
    server.ok("cmd_linux_tick");
    assert_eq!(server.published().phase, LinuxPhase::Done);
    assert_eq!(
        server
            .systemctl()
            .matches("start --no-block moon-station-linux.service")
            .count(),
        1
    );
}

/// With the switch off, the night look only checks; the switch is written where the tick reads it.
#[test]
fn the_switch_off_leaves_the_night_alone() {
    let server = Server::new("off");
    server.ok("cmd_linux_auto no 4");
    server.set("sim", SIM_THREE_ONE_SECURITY);
    server.set("hour", "04");
    server.ok("cmd_linux_tick");
    let state = server.published();
    assert!(!state.auto);
    assert_eq!(state.phase, LinuxPhase::Idle);
    assert_eq!(state.critical, 1);
    assert!(!server.systemctl().contains("start --no-block"));
}

/// A failed upgrade keeps the package manager's last words for the user, and is not left as
/// "installing" forever.
#[test]
fn a_failed_upgrade_keeps_its_words() {
    let server = Server::new("failed");
    server.set("sim", SIM_THREE_ONE_SECURITY);
    server.ok("cmd_linux_tick");
    let revision = server.published().revision;
    server.ok(&format!("cmd_linux_update {revision}"));
    server.set("upgrade-fails", "");
    let out = server.run("cmd_linux_work");
    assert!(!out.status.success());
    let state = server.published();
    assert_eq!(state.phase, LinuxPhase::Failed);
    assert!(state.detail.contains("dpkg returned an error"), "{state:?}");
    assert!(
        state.startable(),
        "a failed installation can be tried again"
    );
}

/// On a server where a MoonBot core keeps the packages, the station reports only that and
/// refuses to install.
#[test]
fn a_moonbot_server_is_left_to_its_core() {
    let server = Server::new("moonbot");
    server.set("moonbot.json", "{}");
    server.ok("cmd_linux_tick");
    assert_eq!(server.published().owner, LinuxOwner::Moonbot);
    let refused = server.run("cmd_linux_update 0");
    assert!(!refused.status.success());
    assert_eq!(
        String::from_utf8_lossy(&refused.stdout).trim(),
        "linux=not-owner"
    );
}

/// The bot's request is read once and removed; a stale one is refused into the journal the bot
/// tells its chat from.
#[test]
fn a_stale_request_from_the_bot_is_journaled() {
    let server = Server::new("request");
    server.set("sim", SIM_THREE_ONE_SECURITY);
    server.ok("cmd_linux_tick");
    server.set("data/linux-update.request", "0");
    let out = server.run("cmd_linux_request");
    assert!(!out.status.success());
    assert!(!Path::new(&server.dir.join("data/linux-update.request")).exists());
    assert_eq!(
        server.published().events.last().map(|e| e.kind.clone()),
        Some(LinuxEventKind::Refused("stale".into()))
    );
}

/// A helper from before the Linux commands is replaced on the terminal's next look, which is what
/// installs their units and the APT policy on a station set up before them.
#[test]
fn a_helper_without_the_linux_commands_is_replaced() {
    let current = "helper_version=1\nlinux_update=yes\nbot_return=yes\nremove_station=yes\nremoval_guard=yes\n\
bot_settings_merge=yes\ntunnel_key_store=yes\ncore_endpoint_override=no\nmcp_tunnel=no\n\
languages=none\n";
    assert!(super::super::helper_is_current(current));
    let older = current.replace("linux_update=yes\n", "");
    assert!(!super::super::helper_is_current(&older));
}

/// A failed installation fixed by hand (nothing left to install) goes back to idle at the next
/// check: the red "last update failed" must not outlive its cause.
#[test]
fn a_failure_fixed_by_hand_clears_at_the_next_check() {
    let server = Server::new("fixed");
    server.set("sim", SIM_THREE_ONE_SECURITY);
    server.ok("cmd_linux_tick");
    let revision = server.published().revision;
    server.ok(&format!("cmd_linux_update {revision}"));
    server.set("upgrade-fails", "");
    let _ = server.run("cmd_linux_work");
    assert_eq!(server.published().phase, LinuxPhase::Failed);
    server.set("sim", "");
    server.ok("linux_check");
    let state = server.published();
    assert_eq!(state.phase, LinuxPhase::Idle);
    assert_eq!(state.count, Some(0));
}

/// An unreachable mirror every hour is one journal line and one revision, not one an hour: the
/// shown journal keeps the installs, and a button pressed on the earlier state stays valid.
#[test]
fn the_same_failed_check_is_journaled_once() {
    let server = Server::new("offline");
    server.set("update-fails", "");
    server.ok("cmd_linux_tick");
    let first = server.published();
    assert!(first.check_error.contains("Failed to fetch"), "{first:?}");
    server.set("now", "4600");
    server.ok("cmd_linux_tick");
    let again = server.published();
    assert_eq!(again.revision, first.revision);
    assert_eq!(again.events.len(), first.events.len());
}

/// The night's check failing (a mirror down at 04:00) does not cancel the night: what the last
/// good check found critical is installed.
#[test]
fn a_failed_night_check_installs_what_was_known_critical() {
    let server = Server::new("night-offline");
    server.set("sim", SIM_THREE_ONE_SECURITY);
    server.ok("cmd_linux_tick");
    server.set("update-fails", "");
    server.set("hour", "04");
    server.set("now", "4600");
    server.ok("cmd_linux_tick");
    assert_eq!(server.published().phase, LinuxPhase::Installing);
}

/// The hourly look on a fresh server meets the image's first-boot apt-get holding the package
/// lists: it waits that out and checks, instead of recording "Could not get lock" as the server's
/// check error until the next hour.
#[test]
fn the_check_waits_out_another_apt_get_holding_the_lists_lock() {
    let server = Server::new("check-lock");
    server.set("sim", SIM_THREE_ONE_SECURITY);
    server.set("lock-held", "2");
    server.ok("cmd_linux_tick");
    let state = server.published();
    assert_eq!((state.count, state.critical), (Some(3), 1));
    assert_eq!(state.check_error, "");
    let tries = std::fs::read_to_string(server.dir.join("apt.log")).unwrap();
    assert_eq!(tries.lines().filter(|l| *l == "update").count(), 3);
}

/// The installation's own list refresh waits the same way, and its upgrade still runs.
#[test]
fn the_installation_waits_out_another_apt_get_holding_the_lists_lock() {
    let server = Server::new("work-lock");
    server.set("sim", SIM_THREE_ONE_SECURITY);
    server.ok("cmd_linux_tick");
    let revision = server.published().revision;
    server.ok(&format!("cmd_linux_update {revision}"));
    server.set("lock-held", "1");
    server.set("sim", "");
    server.ok("cmd_linux_work");
    let state = server.published();
    assert_eq!(state.phase, LinuxPhase::Done);
    assert!(
        state
            .events
            .iter()
            .any(|e| e.kind == LinuxEventKind::Installed(2)),
        "{:?}",
        state.events
    );
}
