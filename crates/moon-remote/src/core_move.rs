//! Installing a moved MoonBot core on a Linux server over SSH, and taking it back out.
//!
//! The server side is one POSIX script, `remote/moonbot-move.sh`, carried in this crate so the
//! binary that runs a move is the one whose script runs on the server. Each call runs one of its
//! steps as root: [`check`] the server, [`install`] the core without starting it, [`start`] it
//! once the old core is down, [`finish`] once it runs, or [`remove`] it again as the rollback.
//!
//! [`plan`] gathers settings and strategies first, then copies the report after the stop.
//! The order is fixed by the exchange account the two cores share: the new
//! core starts only after the old one is seen to be down.

pub mod plan;

use std::time::Duration;

use anyhow::Context;

use crate::script::{self, Privilege, STEP_TIMEOUT, sh_quote};
use crate::ssh::Conn;

/// The server-side script.
pub const SCRIPT: &str = include_str!("../remote/moonbot-move.sh");
/// The full stable Linux distribution, also the default for both command-line installers.
pub const RELEASE_PACKAGE: &str = "https://api.moonbot.pro/files/linux/MoonBot.zip";
/// The stable Windows archive is never a substitute for a requested test build.
const WINDOWS_RELEASE: &str = "MoonBot.zip";

/// Which full core package to install for this attempt, independent of the terminal build.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CoreVersion {
    #[default]
    Stable,
    Test,
}

impl CoreVersion {
    /// The Linux installer follows the test channel's HTTPS redirect on the destination machine.
    pub fn linux_package(self) -> &'static str {
        match self {
            Self::Stable => RELEASE_PACKAGE,
            Self::Test => "https://api.moonbot.pro/files/latest-linux-test.php",
        }
    }

    /// Resolve the Windows ZIP file name on the install thread. Only test builds need metadata.
    pub fn windows_package(self) -> anyhow::Result<String> {
        self.windows_package_with(|url| {
            let agent = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(15)))
                .https_only(true)
                .max_redirects(0)
                .build()
                .new_agent();
            let mut response = agent.get(url).call()?;
            anyhow::ensure!(response.status().is_success(), "test package lookup failed");
            Ok(response
                .body_mut()
                .with_config()
                .limit(16384)
                .read_to_vec()?)
        })
    }

    /// A bad manifest disqualifies only its own host. Fail if no mirror names a test ZIP.
    fn windows_package_with(
        self,
        mut fetch: impl FnMut(&str) -> anyhow::Result<Vec<u8>>,
    ) -> anyhow::Result<String> {
        if self == Self::Stable {
            return Ok(WINDOWS_RELEASE.to_owned());
        }
        moon_core::local_core::from_windows_mirrors("latest-test.php", |url| {
            Self::test_package_name(&fetch(url)?)
        })
    }

    /// Reject paths, queries, escape sequences and the stable archive in a test manifest.
    fn test_package_name(body: &[u8]) -> anyhow::Result<String> {
        let manifest: serde_json::Value = serde_json::from_slice(body)?;
        let name = manifest
            .get("name")
            .and_then(serde_json::Value::as_str)
            .context("missing Windows test package name")?;
        anyhow::ensure!(
            name.ends_with(".zip")
                && !name.eq_ignore_ascii_case(WINDOWS_RELEASE)
                && !name.starts_with('.')
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
            "invalid Windows test package name"
        );
        Ok(name.to_owned())
    }
}

/// Download and unpack of the package together — and, for a fresh core, its first start.
pub(crate) const INSTALL_TIMEOUT: Duration = Duration::from_secs(1200);
/// The first start: the core takes its key (up to 60 s in the script) and listens (30 s).
const START_TIMEOUT: Duration = Duration::from_secs(180);
/// Uploading the settings archive, which may carry a large report database.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(1800);
/// The prefix every work directory of a move has on the server.
const WORK_PREFIX: &str = "/tmp/moonbot-move.";

/// One step of a move, for the caller to show. Language-free: a UI words it itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MoveStep {
    /// The source service is inactive and disabled.
    AutoStartOff,
    /// The settings snapshot is still arriving from the old core: `bytes` so far. Said when the
    /// count grew, at most once a second; the total is not known until [`MoveStep::SnapshotTaken`].
    SnapshotReceiving { bytes: u64 },
    /// The settings snapshot was taken from the old core: its size, and the exchange the core
    /// reported.
    SnapshotTaken {
        bytes: usize,
        exchange: Option<String>,
    },
    /// The settings archive is composed for `exchange`.
    Composed {
        exchange: String,
        /// The report database entry it carries, if any.
        report_db: Option<String>,
        /// Whether it added the first-start INI switch.
        ini_flag_added: bool,
    },
    /// The report database was rebuilt from the replica.
    ReportDb {
        rows: u64,
        open_rows: u64,
        /// The epoch terminals resume by; `None` makes them download the history again.
        epoch: Option<i32>,
    },
    /// The report database was asked for, but this terminal holds no report row of the core, so
    /// there is nothing to rebuild it from. Whether the archive still carries one — the snapshot's
    /// own — is told by [`MoveStep::Composed`].
    ReportDbSkipped,
    /// The old core's strategy set was read.
    OldStrategies { strategies: usize, folders: usize },
    /// The server can run MoonBot and the UDP port is free.
    Checked,
    /// The settings archive and the connection packet are on the server.
    Uploaded,
    /// The core is installed, not started.
    Installed,
    /// The old core was asked to stop.
    StopRequested,
    /// The old core is down.
    OldStopped,
    /// The old core keeps running, with `open_deals` unfinished deals (`None`: not read).
    OldRefused { open_deals: Option<usize> },
    /// The new core runs and listens for MoonProto.
    Started,
    /// The old core's strategies are on the new core, `deleted` of its own removed.
    StrategiesWritten { written: usize, deleted: usize },
    /// The first-start INI switch is gone again.
    Finished,
    /// The instance is stopped and deleted.
    Removed,
    /// Something the move went on without; the text is English detail for a log.
    Warning(MoveWarning, String),
}

/// What a [`MoveStep::Warning`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveWarning {
    /// No matching source service could be verified.
    CheckStartup,
    /// The old core's exchange could not be asked; the strategy files decide it.
    ExchangeNotAsked,
    /// The old core's strategy set could not be read; the snapshot's strategy file stands in.
    StrategiesNotRead,
    /// The old core's strategy set could not be read again before its stop; the set read with the
    /// plan is carried.
    StrategiesNotRefreshed,
    /// The strategies on the new core are not confirmed as the old core's.
    StrategiesNotConfirmed,
}

/// What [`install`] puts on the server.
pub struct Install<'a> {
    /// The instance directory: absolute, or relative to `/root`. A taken name gets `-2`, `-3`…
    pub dir: &'a str,
    /// The UDP port the core's MoonProto server listens on.
    pub proto_port: u16,
    /// The MoonBot Linux package to download on the server.
    pub package_url: &'a str,
    /// The settings archive (`moon_core::core_move::archive::compose`).
    pub archive: &'a [u8],
    /// The connection packet the core takes its MoonProto key and port from.
    pub key_packet: &'a str,
    /// Whether the archive added the first-start INI switch, which [`finish`] then removes.
    pub ini_flag_added: bool,
    /// A later command is expected to bring the report from the terminal.
    pub report_pending: bool,
    /// The server address the core's outgoing connections leave from; `None`: the primary one.
    /// Bound at install, so [`start`] fails if the started core is not bound.
    pub egress: Option<std::net::Ipv4Addr>,
}

/// Where [`install`] put the core.
#[derive(Debug, Clone)]
pub struct Installed {
    /// The instance directory actually used.
    pub dir: String,
    /// Its systemd unit.
    pub unit: String,
    /// What the install did about swap before the core's first start.
    pub swap: Swap,
    /// What the install did to keep the server's DHCP address through a DHCP outage.
    pub keep_ip: KeepIp,
}

/// What an install step did about swap, from its `SWAP_*` line: a server with 1 GiB of memory or
/// less and no swap on gets a swap file before the core's first start. Whatever the outcome, the
/// install itself went on — the wizard only says it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Swap {
    /// The server needs none: more memory, or swap of its own already on.
    #[default]
    NotNeeded,
    /// A swap file of `mb` MiB was made, turned on and recorded for the next boot.
    Made { mb: u64 },
    /// None was made: the disk would be left too full; `free_mb` MiB are free on it.
    NoRoom { free_mb: u64 },
    /// It could not be made, for this reason (the server tool's own words); nothing of it stays.
    Failed(String),
}

impl Swap {
    /// Read the install step's output. No `SWAP_*` line is [`Swap::NotNeeded`], which is also what
    /// the script prints nothing for. A number that does not parse is a failure with the raw line,
    /// never a made swap: the wizard must not claim swap it cannot vouch for.
    pub fn parse(text: &str) -> Self {
        if let Some(mb) = script::value(text, "SWAP_MADE") {
            return mb
                .parse()
                .map(|mb| Self::Made { mb })
                .unwrap_or_else(|_| Self::Failed(format!("SWAP_MADE={mb}")));
        }
        if let Some(free) = script::value(text, "SWAP_NO_ROOM") {
            return free
                .parse()
                .map(|free_mb| Self::NoRoom { free_mb })
                .unwrap_or_else(|_| Self::Failed(format!("SWAP_NO_ROOM={free}")));
        }
        match script::value(text, "SWAP_FAILED") {
            Some(reason) => Self::Failed(reason.to_owned()),
            None => Self::NotNeeded,
        }
    }
}

/// What an install step did to keep the server's address, from its `KEEPIP_*` line. A cloud
/// server's primary address comes by DHCP: when the provider's DHCP server stops renewing, the
/// lease runs out, the system takes the address off and every core on the server is cut off. The
/// script keeps the address past the lease (systemd-networkd's `KeepConfiguration=`) where it can.
/// Whatever the outcome, the install itself went on — the wizard only says it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum KeepIp {
    /// Nothing to do: the primary address does not expire (static, or already kept).
    #[default]
    NotNeeded,
    /// The address is kept now: it no longer expires with its lease.
    Made,
    /// The address comes by DHCP but systemd-networkd does not manage it (ifupdown,
    /// NetworkManager): left as it is, and still lost if the provider's DHCP server goes quiet.
    Unmanaged,
    /// The setting did not take, for this reason (the server tool's own words); it is removed.
    Failed(String),
}

impl KeepIp {
    /// Read the install step's output. No `KEEPIP_*` line is [`KeepIp::NotNeeded`], which is also
    /// what the script prints nothing for.
    pub fn parse(text: &str) -> Self {
        if script::value(text, "KEEPIP_MADE").is_some() {
            return Self::Made;
        }
        if script::value(text, "KEEPIP_UNMANAGED").is_some() {
            return Self::Unmanaged;
        }
        match script::value(text, "KEEPIP_FAILED") {
            Some(reason) => Self::Failed(reason.to_owned()),
            None => Self::NotNeeded,
        }
    }
}

/// The command line running `step` of the script with `args`.
pub(crate) fn command(step: &str, args: &[&str]) -> String {
    let mut line = format!("sh -c {} moonbot-move {step}", sh_quote(SCRIPT));
    for arg in args {
        line.push(' ');
        line.push_str(&sh_quote(arg));
    }
    line
}

/// What [`check`] found on a server that can run MoonBot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerCheck {
    /// The distribution's own name (`PRETTY_NAME`), empty when it has none.
    pub os: String,
    /// The glibc version, e.g. `2.41`.
    pub glibc: String,
    pub mem_total_mb: u64,
    /// What the kernel reckons can be taken without swapping (`MemAvailable`).
    pub mem_available_mb: u64,
    /// ufw is installed and active: the install opens the core's UDP port in it.
    pub ufw_active: bool,
    /// What the core's outgoing address can be chosen from.
    pub egress: crate::egress::EgressOptions,
    /// The machine is a Vultr instance: a new install can pin its address statically
    /// ([`crate::vultr_ipv4`]).
    pub vultr: bool,
}

impl ServerCheck {
    /// Read the `CHECK_*` lines of the script's `check` step. Absent lines leave their defaults:
    /// the facts are shown to the user, the step's success alone decides.
    pub fn parse(text: &str) -> Self {
        let number = |key| {
            script::value(text, key)
                .and_then(|v| v.parse().ok())
                .unwrap_or(0)
        };
        Self {
            os: script::value(text, "CHECK_OS")
                .unwrap_or_default()
                .to_owned(),
            glibc: script::value(text, "CHECK_GLIBC")
                .unwrap_or_default()
                .to_owned(),
            mem_total_mb: number("CHECK_MEM_TOTAL_MB"),
            mem_available_mb: number("CHECK_MEM_AVAILABLE_MB"),
            ufw_active: script::value(text, "CHECK_UFW") == Some("active"),
            egress: crate::egress::EgressOptions::parse(text),
            vultr: script::value(text, "CHECK_VULTR") == Some("1"),
        }
    }
}

/// Check that the server can run MoonBot (x86_64, glibc 2.38+, systemd) and that `port` is free;
/// missing `curl`/`unzip`/`ss` are installed through apt.
pub fn check(
    conn: &Conn,
    privilege: &Privilege,
    port: u16,
    say: &mut dyn FnMut(MoveStep),
) -> anyhow::Result<ServerCheck> {
    let out = privilege.run(
        conn,
        &command("check", &[&port.to_string()]),
        &[],
        script::APT_TIMEOUT,
    )?;
    let text = out.stdout_text();
    anyhow::ensure!(
        text.contains("CHECK_OK"),
        "the server check did not finish: {}",
        text.trim()
    );
    say(MoveStep::Checked);
    Ok(ServerCheck::parse(&text))
}

/// Upload the settings and the connection packet and install the package and the service,
/// without starting the core: [`start`] does that once the old core is down. A server of 1 GiB or
/// less without swap gets a swap file first; [`Installed::swap`] says how that went. A primary
/// address that comes by DHCP is kept through a provider's DHCP outage where systemd-networkd
/// manages it; [`Installed::keep_ip`] says how that went.
///
/// A failure leaves no instance and no work directory behind, with three exceptions: the package's
/// `moonbot@.service` template is shared by every instance and stays installed, so do a swap
/// file and the networkd drop-in that keeps the address, made before the failure (they serve the
/// server, not this core), and a connection
/// that drops or times out mid-install may leave the script to finish on its own. The script then
/// removes its work directory itself, and [`remove`] takes out an instance it completed.
pub fn install(
    conn: &Conn,
    privilege: &Privilege,
    install: &Install<'_>,
    say: &mut dyn FnMut(MoveStep),
    cancelled: &dyn Fn() -> bool,
) -> anyhow::Result<Installed> {
    let work = privilege
        .run(
            conn,
            "mktemp -d /tmp/moonbot-move.XXXXXXXX",
            &[],
            STEP_TIMEOUT,
        )?
        .stdout_text()
        .trim()
        .to_owned();
    anyhow::ensure!(
        work.starts_with(WORK_PREFIX) && !work.contains(['\n', '\'', ' ']),
        "unexpected work directory {work:?}"
    );
    // The work directory holds the exchange API keys: best effort to drop it on every failure.
    // The script drops it as well; this covers a failure before or around the script's own trap.
    let drop_work = || {
        let _ = privilege.run_raw(
            conn,
            &format!("rm -rf -- {}", sh_quote(&work)),
            &[],
            STEP_TIMEOUT,
        );
    };
    if let Err(e) = stage(conn, privilege, &work, install) {
        drop_work();
        return Err(e);
    }
    say(MoveStep::Uploaded);
    if cancelled() {
        drop_work();
        anyhow::bail!("move cancelled");
    }
    let port = install.proto_port.to_string();
    let egress = crate::egress::install_option(install.egress);
    let mut args = vec![work.as_str(), install.dir, &port, install.package_url];
    args.extend(egress.as_deref());
    if install.report_pending {
        args.push("report");
    }
    let out = match privilege.run(conn, &command("install", &args), &[], INSTALL_TIMEOUT) {
        Ok(out) => out,
        Err(e) => {
            drop_work();
            return Err(e.context("install the core"));
        }
    };
    let text = out.stdout_text();
    let dir = script::value(&text, "MOVE_DIRECTORY")
        .ok_or_else(|| anyhow::anyhow!("the install did not report its directory: {text}"))?;
    let unit = script::value(&text, "MOVE_SERVICE")
        .ok_or_else(|| anyhow::anyhow!("the install did not report its service: {text}"))?;
    say(MoveStep::Installed);
    Ok(Installed {
        dir: dir.to_owned(),
        unit: unit.to_owned(),
        swap: Swap::parse(&text),
        keep_ip: KeepIp::parse(&text),
    })
}

/// Only a fresh installation may accept a report. A stopped installation
/// that already consumed its key may have traded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    Fresh,
    ReportPending,
    Stopped,
    Running,
}

/// Resolve a lost start response against this installation's service, marker and port.
pub fn destination(
    conn: &Conn,
    privilege: &Privilege,
    dir: &str,
    port: Option<u16>,
) -> anyhow::Result<Destination> {
    let response = privilege.run(
        conn,
        &command(
            "move-status",
            &[dir, &port.map(|p| p.to_string()).unwrap_or_default()],
        ),
        &[],
        STEP_TIMEOUT,
    )?;
    match script::value(&response.stdout_text(), "MOVE_STATE") {
        Some("fresh") => Ok(Destination::Fresh),
        Some("pending") => Ok(Destination::ReportPending),
        Some("stopped") => Ok(Destination::Stopped),
        Some("running") => Ok(Destination::Running),
        _ => anyhow::bail!("the new service did not confirm its state"),
    }
}

/// Start an installed core and wait until it took its key and listens for MoonProto. Call it only
/// once the old core is down. A failed start stops the core again and keeps the instance, for a
/// retry or [`remove`].
pub fn start(
    conn: &Conn,
    privilege: &Privilege,
    dir: &str,
    say: &mut dyn FnMut(MoveStep),
) -> anyhow::Result<()> {
    let out = privilege
        .run(conn, &command("start", &[dir]), &[], START_TIMEOUT)
        .context("start the core")?;
    anyhow::ensure!(
        out.stdout_text().contains("START_OK"),
        "the start did not finish: {}",
        out.stdout_text().trim()
    );
    say(MoveStep::Started);
    Ok(())
}

/// Put the archive, the packet and the INI-switch note into the work directory.
fn stage(
    conn: &Conn,
    privilege: &Privilege,
    work: &str,
    install: &Install<'_>,
) -> anyhow::Result<()> {
    let upload = |name: &str, data: &[u8], timeout: Duration| -> anyhow::Result<()> {
        let path = format!("{work}/{name}");
        privilege
            .run(
                conn,
                &format!("sh -c 'umask 077; cat > \"$1\"' upload {}", sh_quote(&path)),
                data,
                timeout,
            )
            .with_context(|| format!("upload {name}"))?;
        Ok(())
    };
    upload("state.zip", install.archive, UPLOAD_TIMEOUT)?;
    upload("key", install.key_packet.trim().as_bytes(), STEP_TIMEOUT)?;
    if install.ini_flag_added {
        upload("ini-flag", b"", STEP_TIMEOUT)?;
    }
    Ok(())
}

/// Drop the first-start INI switch the move added, once the core is confirmed working.
pub fn finish(
    conn: &Conn,
    privilege: &Privilege,
    dir: &str,
    say: &mut dyn FnMut(MoveStep),
) -> anyhow::Result<()> {
    privilege.run(conn, &command("finish", &[dir]), &[], STEP_TIMEOUT)?;
    say(MoveStep::Finished);
    Ok(())
}

/// The rollback: stop and delete an instance a move installed, with the firewall rule it opened.
/// An instance this module did not install is refused.
pub fn remove(
    conn: &Conn,
    privilege: &Privilege,
    dir: &str,
    say: &mut dyn FnMut(MoveStep),
) -> anyhow::Result<()> {
    privilege.run(conn, &command("remove", &[dir]), &[], STEP_TIMEOUT)?;
    say(MoveStep::Removed);
    Ok(())
}

#[cfg(test)]
mod tests;
