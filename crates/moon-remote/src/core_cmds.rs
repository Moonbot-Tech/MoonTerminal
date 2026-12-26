//! Locate and operate an installed MoonBot core through its MoonProto UDP port.

use std::net::Ipv4Addr;

use zeroize::Zeroizing;

use crate::core_move::command;
use crate::script::{self, Privilege, STEP_TIMEOUT};
use crate::ssh::{Conn, Output};

mod access;
mod wire;

pub use crate::core_new::{
    exchanges, moonproto_after_switch, retry_login, select_exchange, set_api_keys, setup_moonproto,
    status, wait_settled,
};
pub use access::{Login, open};
pub use wire::{
    Cmd, LOG_DAY_MAX_BYTES, LocateResult, Located, LogDay, LogDayReply, LogDayUnusable, LogLines,
    LogTail, PortAdmission, Refusal, ServiceAction, ServiceFailed, ServiceInfo, gate,
    gunzip_log_day, is_log_date, parse_info, parse_locate, parse_log, parse_log_days,
    parse_port_admission, parse_service, split_log_day,
};

/// How long one day's log may take to arrive. A step's two minutes are not enough for tens of
/// megabytes over a slow link, and a cut transfer is refused rather than saved.
const LOG_DAY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

/// Resolve the instance directory and service unit that own `port` on the server.
pub fn locate(conn: &Conn, privilege: &Privilege, port: u16) -> anyhow::Result<LocateResult> {
    let out = privilege.run(
        conn,
        &command("locate", &[&port.to_string()]),
        &[],
        STEP_TIMEOUT,
    )?;
    Ok(locate_reply(&out.stdout_text(), port, |dir| {
        let key = moonproto_key(conn, privilege, dir).ok()?;
        Some(moon_core::core_move::key_packet::ConnectionPacket::parse(&key)?.port)
    }))
}

/// Only a wrapper-equipped core can safely answer while stopped. Older
/// executables may treat an unknown argument as an ordinary start.
fn locate_reply(
    text: &str,
    port: u16,
    mut configured: impl FnMut(&str) -> Option<u16>,
) -> LocateResult {
    let result = parse_locate(text);
    let LocateResult::Candidates(mut candidates) = result else {
        return result;
    };
    for item in &mut candidates {
        if !item.port_known && item.has_mb {
            item.port_known = configured(&item.dir) == Some(port);
        }
    }
    let mut matches = candidates.iter().filter(|candidate| candidate.port_known);
    if let (Some(found), None) = (matches.next(), matches.next()) {
        return LocateResult::Found(found.clone());
    }
    LocateResult::Candidates(candidates)
}

/// Resolve `port` and read its service state, uptime and current memory use.
pub fn info(conn: &Conn, privilege: &Privilege, port: u16) -> anyhow::Result<Option<ServiceInfo>> {
    let port = port.to_string();
    let out = privilege.run(conn, &command("info", &[&port]), &[], STEP_TIMEOUT)?;
    Ok(parse_info(&out.stdout_text()))
}

/// Change the located service state, optionally using a validated unit hint to start a stopped core.
pub fn service(
    conn: &Conn,
    privilege: &Privilege,
    action: ServiceAction,
    port: u16,
    unit_hint: Option<&str>,
) -> anyhow::Result<String> {
    let port = port.to_string();
    let mut args = vec![action.as_str(), &port];
    if let Some(unit) = unit_hint {
        args.push(unit);
    }
    let out = privilege.run_raw(conn, &command("service", &args), &[], STEP_TIMEOUT)?;
    service_output(out)
}

/// Turn a service command's raw output into its state or a typed failure carrying only its journal.
fn service_output(out: Output) -> anyhow::Result<String> {
    if !out.ok() {
        return Err(ServiceFailed {
            tail: out.stderr_text().lines().map(str::to_owned).collect(),
        }
        .into());
    }
    parse_service(&out.stdout_text())
}

/// Read at most the selected number of lines, using `dir_hint` only if location finds no core.
pub fn log_tail(
    conn: &Conn,
    privilege: &Privilege,
    port: u16,
    n: LogLines,
    dir_hint: Option<&str>,
) -> anyhow::Result<LogTail> {
    let port = port.to_string();
    let n = n.count().to_string();
    let mut args = vec![port.as_str(), n.as_str()];
    if let Some(dir) = dir_hint {
        args.push(dir);
    }
    let out = privilege.run_raw(conn, &command("log", &args), &[], STEP_TIMEOUT)?;
    anyhow::ensure!(out.ok(), "the core log could not be read");
    Ok(parse_log(&out.stdout_text()))
}

/// List the daily trading logs a core still has, newest first, using `dir_hint` only if location
/// finds no core.
pub fn log_days(
    conn: &Conn,
    privilege: &Privilege,
    port: u16,
    dir_hint: Option<&str>,
) -> anyhow::Result<Vec<LogDay>> {
    let port = port.to_string();
    let mut args = vec![port.as_str()];
    if let Some(dir) = dir_hint {
        args.push(dir);
    }
    let out = privilege.run_raw(conn, &command("logdays", &args), &[], STEP_TIMEOUT)?;
    anyhow::ensure!(out.ok(), "the core logs could not be listed");
    Ok(parse_log_days(&out.stdout_text()))
}

/// Pull one whole day of a core's trading log, or `None` when the core has no file for that day.
///
/// The service journal is never returned in its place: it is a different log, and a caller that
/// saves the result under the day's name would be saving the wrong thing.
pub fn log_day(
    conn: &Conn,
    privilege: &Privilege,
    port: u16,
    date: &str,
    dir_hint: Option<&str>,
) -> anyhow::Result<Option<Vec<u8>>> {
    anyhow::ensure!(is_log_date(date), "{date} is not a calendar day");
    let port = port.to_string();
    // The server refuses a larger file before sending it: the reply is held in memory whole.
    let limit = LOG_DAY_MAX_BYTES.to_string();
    let mut args = vec![port.as_str(), date, limit.as_str()];
    if let Some(dir) = dir_hint {
        args.push(dir);
    }
    let out = privilege.run_raw(conn, &command("logday", &args), &[], LOG_DAY_TIMEOUT)?;
    anyhow::ensure!(out.ok(), "the core log could not be read");
    match split_log_day(&out.stdout) {
        Some(LogDayReply::Absent) => Ok(None),
        Some(LogDayReply::TooBig(bytes)) => Err(LogDayUnusable(format!(
            "the log is {} MB, over the {} MB limit",
            bytes / (1024 * 1024),
            LOG_DAY_MAX_BYTES / (1024 * 1024)
        ))
        .into()),
        Some(LogDayReply::Gzip(gzip)) => Ok(Some(gunzip_log_day(gzip)?)),
        None => Err(LogDayUnusable("the server did not answer with a log".into()).into()),
    }
}

/// Move a marked instance's MoonProto port and its recorded firewall rule. An instance without the
/// marker — a core MoonBot's own installer set up — only gets the new port admitted in an active
/// ufw: no marker is written and no rule is deleted.
pub fn retarget(conn: &Conn, privilege: &Privilege, dir: &str, port: u16) -> anyhow::Result<()> {
    let port = port.to_string();
    let out = privilege.run(conn, &command("retarget", &[dir, &port]), &[], STEP_TIMEOUT)?;
    anyhow::ensure!(
        script::value(&out.stdout_text(), "RETARGET_OK") == Some(port.as_str()),
        "the server did not confirm the new MoonProto port"
    );
    Ok(())
}

/// Let UDP port `open` of the core on MoonProto port `port` through the server's firewall, the way
/// the core's own port is let through; see [`PortAdmission`] for what that can come to.
///
/// Errors:
///     [`script::StepRefused`] when the script said no; any other error is the connection's.
pub fn open_udp(
    conn: &Conn,
    privilege: &Privilege,
    port: u16,
    open: u16,
) -> anyhow::Result<PortAdmission> {
    let args = [port.to_string(), open.to_string()];
    let out = privilege.run_raw(
        conn,
        &command("open-udp", &[&args[0], &args[1]]),
        &[],
        STEP_TIMEOUT,
    )?;
    script::refused(&out, "opening the port")?;
    parse_port_admission(&out.stdout_text())
        .ok_or_else(|| anyhow::anyhow!("the server did not say what became of the port"))
}

/// A successful MoonProto setup, including a retarget failure that must not discard its key.
pub struct AddressChanged {
    /// The connection key returned by the core.
    pub key: Zeroizing<String>,
    /// Whether the installation marker and recorded firewall rule were moved.
    pub retarget: Result<(), String>,
}

/// Configure MoonProto at `host:port`, retarget its marker and firewall ([`retarget`]), and return
/// its secret key.
pub fn set_moonproto_address(
    conn: &Conn,
    privilege: &Privilege,
    dir: &str,
    host: Ipv4Addr,
    port: u16,
) -> anyhow::Result<AddressChanged> {
    let key = crate::core_new::setup_moonproto(conn, privilege, dir, host, port)?;
    Ok(address_changed(key, retarget(conn, privilege, dir, port)))
}

/// Keep a successful setup's key beside a fixed, stdout-free retarget failure description.
fn address_changed(key: Zeroizing<String>, retarget: anyhow::Result<()>) -> AddressChanged {
    AddressChanged {
        key,
        retarget: retarget.map_err(|_| {
            "MoonProto was configured, but its marker and firewall rule could not be updated"
                .to_owned()
        }),
    }
}

/// List the working directories of running MoonBot services without accessing their keys.
pub fn running_instances(conn: &Conn, privilege: &Privilege) -> anyhow::Result<Vec<String>> {
    let out = privilege.run(conn, &command("running-instances", &[]), &[], STEP_TIMEOUT)?;
    let mut dirs: Vec<_> = std::str::from_utf8(&out.stdout)?
        .split_terminator('\0')
        .map(str::to_owned)
        .collect();
    dirs.sort();
    dirs.dedup();
    Ok(dirs)
}

/// A MoonBot core whose service runs on a server, with the exchange account it is set up for.
///
/// No `Debug` on purpose: it holds the core's exchange API key, which no log may carry.
pub struct RunningCore {
    /// Its working directory.
    pub dir: String,
    /// The name of its exchange, empty when the core did not say.
    pub exchange: String,
    /// The public API key of that exchange: empty when the core has no keys, `None` when it did
    /// not answer or is a build that does not report the key.
    api_key: Option<String>,
}

impl RunningCore {
    /// Read the core in `dir` from its `--status` reply, `None` when it gave none.
    fn from_status(dir: String, status: Option<&serde_json::Value>) -> Self {
        let text = |name| Some(status?.get(name)?.as_str()?.trim().to_owned());
        let has_keys = status.and_then(|s| s.get("has_api_keys")?.as_bool());
        Self {
            dir,
            exchange: text("exchange_name").unwrap_or_default(),
            api_key: match has_keys {
                Some(false) => Some(String::new()),
                _ => text("api_key"),
            },
        }
    }

    /// Whether this core uses exchange API key `key`; `None` when that cannot be told, because
    /// the core does not report its own or `key` itself is not known.
    pub fn uses_key(&self, key: Option<&str>) -> Option<bool> {
        match (self.api_key.as_deref(), key) {
            (Some(""), _) => Some(false),
            // A wallet address, Hyperliquid's API key, is the same one in either case.
            (Some(own), Some(key)) => Some(own.eq_ignore_ascii_case(key.trim())),
            _ => None,
        }
    }
}

/// The cores [`running_instances`] finds, each asked for its `--status`. A core that does not
/// answer is listed all the same.
pub fn running_cores(conn: &Conn, privilege: &Privilege) -> anyhow::Result<Vec<RunningCore>> {
    let dirs = running_instances(conn, privilege)?;
    let ask = |dir: String| {
        // Not `CoreStatus`: that one is logged, so it leaves the API key out.
        let status = crate::core_new::mb_within(
            conn,
            privilege,
            &dir,
            &["--status"],
            &[],
            crate::core_new::STATUS_TIMEOUT,
        );
        if let Err(e) = &status {
            log::info!("the core in {dir} did not give its status: {e:#}");
        }
        RunningCore::from_status(dir, status.as_ref().ok())
    };
    Ok(dirs.into_iter().map(ask).collect())
}

/// Read the core's existing MoonProto connection key without exposing an unreadable reply in errors.
pub fn moonproto_key(
    conn: &Conn,
    privilege: &Privilege,
    dir: &str,
) -> anyhow::Result<Zeroizing<String>> {
    let out = privilege.run_raw(
        conn,
        &command("mb", &[dir, "--moonProtoKey"]),
        &[],
        STEP_TIMEOUT,
    )?;
    let stdout = Zeroizing::new(out.stdout_text());
    key_reply(out.ok(), &stdout, &out.stderr_text())
}

/// The connection key in a `--moonProtoKey` reply. MoonBot 7.73 prints the bare packet, unlike
/// the JSON its other commands answer with: a successful reply's last packet-shaped line is the
/// key, whatever else stdout carries. Anything else — a JSON reply with `key`, the core's refusal,
/// no reply at all — is read the way [`crate::core_new::mb_within`] reads a reply, which reports stderr
/// or the output's size. No error carries stdout: it is the secret.
fn key_reply(exited_ok: bool, stdout: &str, stderr: &str) -> anyhow::Result<Zeroizing<String>> {
    let base64 = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=');
    let packet = stdout
        .lines()
        .map(str::trim)
        .rfind(|line| line.len() >= 64 && line.chars().all(base64));
    match packet {
        Some(packet) if exited_ok => Ok(Zeroizing::new(packet.to_owned())),
        _ => connection_key(crate::core_new::parse_reply(exited_ok, stdout, stderr)?),
    }
}

/// Move, trim and wipe the connection key; the SSH stdout buffer remains a residual copy.
fn connection_key(mut reply: serde_json::Value) -> anyhow::Result<Zeroizing<String>> {
    let key = match reply.get_mut("key").map(serde_json::Value::take) {
        Some(serde_json::Value::String(key)) => Zeroizing::new(key),
        _ => anyhow::bail!("the core did not hand back a connection key"),
    };
    let key = Zeroizing::new(key.trim().to_owned());
    anyhow::ensure!(
        !key.is_empty(),
        "the core did not hand back a connection key"
    );
    Ok(key)
}

#[cfg(test)]
mod script_tests;
#[cfg(test)]
mod tests;
