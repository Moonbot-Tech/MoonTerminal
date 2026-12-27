//! The station server's own Linux packages, from the terminal: "Update Linux" and the night
//! switch. The helper's `linux-*` commands do the work as root (`remote/moon-station-admin.sh`);
//! the state they keep reaches the terminal in the helper's `status`
//! ([`moon_core::station_api::linux::LinuxUpdate`], read by [`super::bot::bot_state`]).

use std::time::{Duration, Instant};

use moon_core::station_api::linux::{LinuxPhase, LinuxUpdate};

use super::{AdminConn, admin_conn, current_helper_status};
use crate::error::StationError;
use crate::progress::{Progress, Step};
use crate::script::{self, STEP_TIMEOUT};
use crate::ssh::Target;

/// How long "Update Linux" follows an installation before leaving it to run on: an upgrade of a
/// long-neglected server on one slow vCPU takes minutes, rarely more than a quarter of an hour.
const FOLLOW: Duration = Duration::from_secs(30 * 60);

/// How often the following reads the helper's state.
const LOOK_EVERY: Duration = Duration::from_secs(3);

/// Install the server's Linux updates, against `revision` — the state the user was shown: the
/// helper refuses it once that state moved on. Follows the installation until it ends, the
/// server reboots for it, or [`FOLLOW`] runs out; the station keeps running while packages are
/// installed and is away only during a reboot.
///
/// Args:
///     target: The station's server.
///     revision: The revision of the Linux state the user pressed the button on.
///     say: Progress lines.
pub fn update(target: &Target, revision: u64, say: &mut dyn FnMut(Progress)) -> anyhow::Result<()> {
    let conn = admin_conn(target)?;
    super::require_capability(&current_helper_status(&conn)?, "linux_update")?;
    let out = conn.run(
        &script::helper("linux-update", &[&revision.to_string()]),
        &[],
        STEP_TIMEOUT,
    )?;
    let answer = out.stdout_text();
    match script::value(&answer, "linux") {
        Some("started") => {}
        Some("stale") => return Err(StationError::LinuxStale.into()),
        Some("busy") => return Err(StationError::LinuxBusy.into()),
        Some("nothing") => return Err(StationError::LinuxNothing.into()),
        Some("not-owner") => return Err(StationError::LinuxNotOwner.into()),
        _ => {
            script::checked(out)?;
            anyhow::bail!(
                "the helper did not start the Linux update: {}",
                answer.trim()
            );
        }
    }
    say(Progress::step(Step::LinuxStarted, "Linux update started"));
    follow(&conn, say)
}

/// Read the helper's state until the installation is no longer under way.
fn follow(conn: &AdminConn, say: &mut dyn FnMut(Progress)) -> anyhow::Result<()> {
    let deadline = Instant::now() + FOLLOW;
    loop {
        std::thread::sleep(LOOK_EVERY);
        let read = conn
            .run(&script::helper("status", &[]), &[], STEP_TIMEOUT)
            .and_then(script::checked)
            .map(|out| LinuxUpdate::parse(&out.stdout_text()));
        let state = match read {
            Ok(Some(state)) => state,
            Ok(None) => anyhow::bail!("the helper stopped reporting the server's Linux updates"),
            // The server stopped answering mid-installation: the reboot that ends one, almost
            // always. The next read of the page tells for sure.
            Err(e) => {
                say(Progress::step(
                    Step::LinuxLost,
                    format!("the server stopped answering: {e:#}"),
                ));
                return Ok(());
            }
        };
        match state.phase {
            LinuxPhase::Installing => {}
            LinuxPhase::Rebooting => {
                say(Progress::step(Step::LinuxRebooting, "the server reboots"));
                return Ok(());
            }
            LinuxPhase::Failed => {
                return Err(anyhow::anyhow!("{}", state.detail).context(StationError::LinuxFailed));
            }
            _ => {
                say(Progress::step(Step::LinuxDone, "Linux updates installed"));
                return Ok(());
            }
        }
        if Instant::now() >= deadline {
            say(Progress::step(
                Step::LinuxStillRunning,
                "the Linux update runs on; read the station again later",
            ));
            return Ok(());
        }
    }
}

/// Set the night switch: whether critical updates are installed (and the server rebooted when
/// they need it) at `hour`, in the server's own time.
///
/// Args:
///     target: The station's server.
///     on: The switch.
///     hour: 0..=23, server time.
///     say: Progress lines.
pub fn set_auto(
    target: &Target,
    on: bool,
    hour: u8,
    say: &mut dyn FnMut(Progress),
) -> anyhow::Result<()> {
    anyhow::ensure!(hour < 24, "not an hour: {hour}");
    let conn = admin_conn(target)?;
    super::require_capability(&current_helper_status(&conn)?, "linux_update")?;
    let switch = if on { "yes" } else { "no" };
    let out = conn.run(
        &script::helper("linux-auto", &[switch, &hour.to_string()]),
        &[],
        STEP_TIMEOUT,
    )?;
    script::checked(out)?;
    say(Progress::step(
        Step::LinuxAutoSet,
        format!("Linux night switch: {switch} at {hour:02}:00"),
    ));
    Ok(())
}

#[cfg(test)]
mod tests;
