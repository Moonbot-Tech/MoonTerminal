//! A static IPv4 for a new core's Vultr server: its DHCP address pinned in Netplan, so the server
//! keeps its network when Vultr's DHCP server stops answering — across a reboot as well, which the
//! install script's own keep-the-lease setting (`ensure_keep_ip`) cannot cover.
//!
//! Two steps, because a wrong network setting locks the user out: [`start`] applies the settings
//! for [`ROLLBACK`] and the server undoes them by itself unless [`confirm`] arrives over a NEW
//! login — the session that applied them may outlive a network nobody can reach any more. The
//! script declines anything but a plain single-interface Vultr DHCP setup, and a server that runs
//! a core already. The saved settings carry a cloud-init script that drops them on a server
//! deployed from a snapshot, which comes up at another address.

use std::net::Ipv4Addr;
use std::time::Duration;

use crate::script::{self, Privilege, sh_quote};
use crate::ssh::Conn;

/// The server-side script, read by `python3` from stdin.
pub const SCRIPT: &str = include_str!("../remote/vultr-ipv4.py");
/// How long a trial waits for [`confirm`] before the server undoes it.
pub const ROLLBACK: Duration = Duration::from_secs(120);

/// The script's answer to `try` when the trial is applied and waits for `confirm`.
const TRIAL: &str = "VPS_STATIC_TRIAL";
/// The script's answer to `confirm` once the settings are saved.
const SAVED: &str = "VPS_STATIC_SAVED";

/// Starts the script. A server without `python3` keeps its network as it is rather than failing
/// the install; `confirm` only ever follows a `try` that ran, so there a missing `python3` is an
/// error.
const LAUNCH: &str = "command -v python3 >/dev/null 2>&1 || { test \"$1\" = try || exit 1; \
     echo 'Static IPv4 skipped. Network unchanged. The server has no python3.'; exit 0; }; \
     exec python3 -I - \"$@\"";

/// What [`start`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Trial {
    /// The static settings are live and wait for [`confirm`] over a new login.
    Pending,
    /// The network is unchanged, for the script's reason.
    Skipped(String),
}

impl Trial {
    /// Read the script's answer: its last line, after anything `netplan apply` printed.
    fn parse(text: &str) -> Self {
        let answer = last_line(text);
        if answer == TRIAL {
            Self::Pending
        } else {
            Self::Skipped(answer.to_owned())
        }
    }
}

/// The last non-empty line of a step's output.
fn last_line(text: &str) -> &str {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
}

/// A fresh id for one trial: `confirm` saves only the trial it names, and the rollback timer
/// removes only its own.
pub fn attempt_id() -> anyhow::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).map_err(|e| anyhow::anyhow!("getrandom: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The command line running `action` of the script for `host` and `attempt`.
fn command(action: &str, host: Ipv4Addr, attempt: &str) -> String {
    format!(
        "sh -c {} vultr-ipv4 {action} {host} {}",
        sh_quote(LAUNCH),
        sh_quote(attempt)
    )
}

/// Apply the static settings for `host`, the address the user logged in at, on trial. An error
/// stops the install: if the settings went live before it, the server goes back to DHCP within
/// [`ROLLBACK`].
pub fn start(
    conn: &Conn,
    privilege: &Privilege,
    host: Ipv4Addr,
    attempt: &str,
) -> anyhow::Result<Trial> {
    let out = privilege.run(
        conn,
        &command("try", host, attempt),
        SCRIPT.as_bytes(),
        script::STEP_TIMEOUT,
    )?;
    Ok(Trial::parse(&out.stdout_text()))
}

/// Verify the trial `attempt` over `conn`, a login opened after [`start`], and save it. An answer
/// lost on the way may still have saved it: the next [`start`] then finds the settings and leaves
/// them.
pub fn confirm(
    conn: &Conn,
    privilege: &Privilege,
    host: Ipv4Addr,
    attempt: &str,
) -> anyhow::Result<()> {
    let out = privilege.run(
        conn,
        &command("confirm", host, attempt),
        SCRIPT.as_bytes(),
        script::STEP_TIMEOUT,
    )?;
    let text = out.stdout_text();
    let answer = last_line(&text);
    anyhow::ensure!(answer == SAVED, "the static IPv4 was not saved: {answer}");
    Ok(())
}

#[cfg(test)]
mod tests;
