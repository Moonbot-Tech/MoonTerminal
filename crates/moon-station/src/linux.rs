//! The server's own Linux packages, for the station's bot and status. The station runs
//! unprivileged and installs nothing: its root helper checks and installs them (the helper's
//! `linux-*` commands, run by systemd units the terminal's setup installs) and publishes their
//! state into the data root, which this reads ([`moon_core::station_api::linux`]). The bot's
//! "Update Linux" files a request there naming the revision its chat was shown; a path unit hands
//! it to the helper, which refuses it once the state moved on.

use std::path::Path;
use std::time::{Duration, SystemTime};

use moon_core::station_api::linux::LinuxUpdate;
use moon_tg::UpdateRefusal;

/// The helper's published state, in the data root.
const STATE: &str = "linux-update.state";
/// The bot's request, in the data root; the path unit watches for it.
const REQUEST: &str = "linux-update.request";
/// The path unit that hands the request to the helper, as enabled. A helper from a terminal that
/// installs it puts it there.
const REQUEST_PATH_ENABLED: &str =
    "/etc/systemd/system/paths.target.wants/moon-station-linux-request.path";
/// A request older than this was never taken: the path unit that takes it at once has stopped.
const STALE_REQUEST: Duration = Duration::from_secs(15 * 60);

/// The packages' state as the helper last published it; `None` before it published anything
/// (a helper older than it), or where it cannot be read.
pub fn state(data_root: &Path) -> Option<LinuxUpdate> {
    let text = std::fs::read_to_string(data_root.join(STATE)).ok()?;
    LinuxUpdate::parse(&text)
}

/// File the bot's "Update Linux" for the helper, against `revision`.
///
/// Returns:
///     Why the request was not filed: the server has no Linux updater (set up by an older
///     terminal), one is already filed, or the file could not be written.
pub fn request(data_root: &Path, revision: u64) -> Result<(), UpdateRefusal> {
    if !Path::new(REQUEST_PATH_ENABLED).exists() {
        return Err(UpdateRefusal::UpdaterMissing);
    }
    request_file(data_root, revision)
}

/// Write the request without replacing one still waiting for the helper. The revision is written
/// to a file of its own first and then linked under the watched name: the path unit fires as
/// that name appears, and must never find it empty.
fn request_file(data_root: &Path, revision: u64) -> Result<(), UpdateRefusal> {
    let path = data_root.join(REQUEST);
    let staged = data_root.join(format!("{REQUEST}.{}", std::process::id()));
    let failed = |e: std::io::Error| UpdateRefusal::WriteFailed(format!("{}: {e}", path.display()));
    std::fs::write(&staged, revision.to_string()).map_err(failed)?;
    // A link fails where the name exists, so a waiting request is never replaced.
    let linked = std::fs::hard_link(&staged, &path);
    let _ = std::fs::remove_file(&staged);
    match linked {
        Ok(()) => {
            log::info!("linux update: requested at revision {revision}");
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let age = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|at| SystemTime::now().duration_since(at).ok());
            // The path unit takes the file at once: one this old was never taken.
            match age.is_some_and(|age| age >= STALE_REQUEST) {
                true => Err(UpdateRefusal::RequestStale),
                false => Err(UpdateRefusal::AlreadyRunning),
            }
        }
        Err(e) => Err(UpdateRefusal::WriteFailed(format!(
            "{}: {e}",
            path.display()
        ))),
    }
}

#[cfg(test)]
mod tests;
