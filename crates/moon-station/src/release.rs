//! The station's version and its updates from the terminal's GitHub releases (STATION.md §1 п. 20,
//! §4.6).
//!
//! The version is the terminal's release tag the station was built from (`build.rs`, the
//! terminal's own rules). A release that carries `moon-station-<arch>` newer than it is an update:
//! the bot's "Status" offers it, and "Update" files a request — a file without parameters in the
//! data root. The install itself also takes the release of the build's own version when the build
//! is not that release's binary ([`discovery_for`]): how the terminal's "Update the service"
//! returns a development build to the release. The station runs unprivileged and does not install
//! anything itself: a systemd path unit (`moon-station-update.path`) sees the file and starts the
//! helper as root, and the helper runs THIS binary as `release-fetch` to find the release and
//! download it, checked against the immutable release's SHA-256 digest by the terminal's own
//! updater code (`moon_core::update`).
//! The request names no version, so a station taken over cannot pick what root installs.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::Context;
use moon_core::update::{
    BuildIdentity, GitHubReleaseClient, ReleaseDiscovery, ReleaseVersion, UpdateEligibility,
    station_asset_name,
};
use moon_tg::UpdateRefusal;

mod watch;
pub use watch::ReleaseWatch;

/// The update request's name in the data root; the path unit watches for it.
pub const UPDATE_REQUEST: &str = "update.request";
/// The last update's verdict with its time, written by the helper into the data root.
const UPDATE_RESULT: &str = "update.result";
/// The path unit that turns the request into an update, as enabled: the link `systemctl enable`
/// makes. A helper from a terminal that installs it puts it there.
const UPDATE_PATH_ENABLED: &str = "/etc/systemd/system/paths.target.wants/moon-station-update.path";
/// A request older than this was never taken: the path unit that takes it at once has stopped or
/// failed — the helper's `update-from-release`, run from the terminal, brings it back.
const STALE_REQUEST: Duration = Duration::from_secs(15 * 60);

/// The release tag the station was built from, `unknown` for a build outside a tagged history.
pub(crate) fn release_base() -> &'static str {
    option_env!("MOONTERMINAL_RELEASE_BASE").unwrap_or("unknown")
}

/// The release this binary was built from exactly: the release base, when the build's commit
/// carries that tag itself (`build.rs`). `None` for a build of any other commit, whose base is
/// only the latest tag behind it, and for a build outside a tagged history.
pub(crate) fn exact_release() -> Option<ReleaseVersion> {
    let base = BuildIdentity::from_release_base(release_base()).baseline()?;
    option_env!("MOONSTATION_EXACT_TAGS")
        .unwrap_or("")
        .split_whitespace()
        .any(|tag| ReleaseVersion::parse(tag) == Some(base))
        .then_some(base)
}

/// The station's version as it reports it: the release tag and the exact revision.
pub fn version() -> String {
    let revision = option_env!("MOONTERMINAL_GIT_REV").unwrap_or("unknown");
    match BuildIdentity::from_release_base(release_base()).baseline() {
        Some(version) => format!("{version} ({revision})"),
        None => format!("dev ({revision})"),
    }
}

/// File the request for the root updater: the latest release, found and checked by it.
///
/// Args:
///     data_root: The station's data root, where the path unit watches.
///
/// Returns:
///     Why the request was not filed: the server has no updater enabled (set up by an older
///     terminal), one is already filed, or the file could not be written.
pub fn request_update(data_root: &Path) -> Result<(), UpdateRefusal> {
    if !Path::new(UPDATE_PATH_ENABLED).exists() {
        return Err(UpdateRefusal::UpdaterMissing);
    }
    request_update_file(data_root)
}

/// File a request without replacing one already waiting for the updater.
/// Returns a typed refusal; the file operations and stale deadline are unchanged.
fn request_update_file(data_root: &Path) -> Result<(), UpdateRefusal> {
    let request = data_root.join(UPDATE_REQUEST);
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&request)
    {
        Ok(_) => {
            log::info!("update: requested");
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(waiting_request_refusal(&request))
        }
        Err(e) => Err(UpdateRefusal::WriteFailed(format!(
            "{}: {e}",
            request.display()
        ))),
    }
}

/// Why a new request is refused while the one at `request` still waits, for this updater's file and
/// the Linux packages' ([`crate::linux`]).
///
/// Returns:
///     `RequestStale` once the file is [`STALE_REQUEST`] old; `AlreadyRunning` for a younger one,
///     and for one whose age cannot be told (it was taken meanwhile, or its time is ahead).
pub(crate) fn waiting_request_refusal(request: &Path) -> UpdateRefusal {
    let age = std::fs::metadata(request)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| SystemTime::now().duration_since(at).ok());
    // A watcher that runs takes the file at once: one this old was never taken.
    match age.is_some_and(|age| age >= STALE_REQUEST) {
        true => UpdateRefusal::RequestStale,
        false => UpdateRefusal::AlreadyRunning,
    }
}

/// The last update's verdict as the helper left it: `<UTC time> <its last line>`; `None` before
/// the first one, or where it cannot be read.
pub fn last_update(data_root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(data_root.join(UPDATE_RESULT)).ok()?;
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| line.chars().take(300).collect())
}

/// The release discovery [`fetch`] installs from: a release's own binary takes only a newer
/// release; any other build also takes the release of its own version (see [`fetch`]). The
/// chat's status ([`ReleaseWatch`]) stays strictly newer on purpose: it announces a new version.
fn discovery_for(identity: BuildIdentity, asset: &'static str) -> ReleaseDiscovery {
    let discovery = ReleaseDiscovery::for_asset(identity, asset);
    match exact_release() {
        Some(_) => discovery,
        None => discovery.including_baseline(),
    }
}

/// `moon-station release-fetch --out <path>`: what the root updater runs. Prints one line —
/// `release=<tag> sha256=<hex>` with the binary verified at `<path>`, or `release=current` /
/// `release=unversioned` with nothing downloaded; fails with why otherwise.
///
/// A release's own binary takes only a newer release. Any other build — a development build of a
/// later commit, which names the latest tag behind it as its version — takes the release of that
/// version too: it is a different binary, and installing it is how a server returns to the
/// release (2026-11-24: a development build answered `current` and stayed).
pub fn fetch(mut args: impl Iterator<Item = String>) -> anyhow::Result<()> {
    const USAGE: &str = "usage: moon-station release-fetch --out <path>";
    let out = match (args.next().as_deref(), args.next(), args.next()) {
        (Some("--out"), Some(path), None) => PathBuf::from(path),
        _ => anyhow::bail!(USAGE),
    };
    let asset = station_asset_name().with_context(|| {
        format!(
            "no station binary is released for {}",
            std::env::consts::ARCH
        )
    })?;
    let identity = BuildIdentity::from_release_base(release_base());
    if identity.baseline().is_none() {
        println!("release=unversioned");
        return Ok(());
    }
    let scan = discovery_for(identity, asset)
        .scan()
        .map_err(|e| anyhow::anyhow!("GitHub releases: {e}"))?;
    match scan.eligibility {
        UpdateEligibility::Available(release) => {
            GitHubReleaseClient::new()
                .download_verified_to(&release, &out)
                .with_context(|| format!("download {} {}", release.release_tag(), asset))?;
            let sha256: String = release
                .asset_sha256()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            println!("release={} sha256={sha256}", release.release_tag());
        }
        UpdateEligibility::Current => println!("release=current"),
        UpdateEligibility::Unsupported => println!("release=unversioned"),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
