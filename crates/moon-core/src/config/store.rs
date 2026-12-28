//! Low-level config-file I/O: encrypted servers.enc (cores and Telegram secrets) and plaintext settings.toml.
//! This module contains NO domain logic; merging and uids belong in `reconcile`.
//!
//! A corrupt settings.toml must not be lost silently: move it to `.bak` and continue with
//! defaults. Otherwise one invalid value could erase all groups and server checkboxes.

use std::path::Path;

use anyhow::Context;

use super::crypto;
use super::paths;
use super::schema::{ServersFile, SettingsFile};
use super::toml_io::ConfigLoad;

/// Both unlock and station export must discard the parser's copy of decrypted credentials.
fn parse_servers(plain: &[u8]) -> anyhow::Result<ServersFile> {
    super::parse_toml(std::str::from_utf8(plain)?)
}

/// Decrypts and parses servers.enc. Read/decryption failures are fatal because these are
/// user secrets and must not be discarded silently.
///
/// A failure to DECRYPT is reported as the typed [`crypto::AccessError`] so a caller can tell
/// "ask the user for the encryption password" apart from "there is no way into this file". It also
/// seals the vault, so no later save can overwrite a file whose key slots are still needed.
pub fn read_servers() -> anyhow::Result<ServersFile> {
    let bytes = std::fs::read(paths::servers_path()).context("чтение servers.enc")?;
    let plain = crypto::decrypt_config(&bytes)?;
    parse_servers(&plain).context("разбор servers.enc")
}

/// One core's credential and endpoint override as stored, for handing both to the station.
pub struct CoreKeyEntry {
    pub uid: u64,
    pub name: String,
    pub key: super::Secret,
    /// The hand-typed endpoint for the STATION: the core's override where the user ticked it for
    /// the station, empty otherwise (`config::station_endpoint`).
    pub endpoint_override: String,
    /// The terminal's transport override from settings.toml; `None` = the key's own mode.
    pub transport: Option<super::TransportVersion>,
    /// Switched on in the terminal (settings.toml; on when the file does not say, as there).
    pub active: bool,
}

/// Every core's key from servers.enc, READ ONLY: decrypted without adopting the file's key
/// material and parsed without [`super::AppConfig::load`], which may assign uids, upgrade the
/// schema and save — racing a running terminal's own saves. Endpoint overrides ride the keys;
/// settings.toml is read only for transport overrides and the on/off switch; unreadable,
/// it is an error and nothing is moved.
pub fn read_core_keys() -> anyhow::Result<Vec<CoreKeyEntry>> {
    let bytes = std::fs::read(paths::servers_path()).context("read servers.enc")?;
    let plain = zeroize::Zeroizing::new(crypto::decrypt_standalone(&bytes)?);
    let sf = parse_servers(&plain).context("parse servers.enc")?;
    // No file is a terminal that never saved one: every core on, as there. A file that cannot be
    // read or parsed — the terminal may be writing it this instant — is an error, not "all on":
    // guessing would ship a core the user switched off.
    let meta: std::collections::HashMap<u64, (bool, Option<super::TransportVersion>)> =
        match std::fs::read_to_string(paths::settings_path()) {
            Ok(text) => super::parse_toml::<SettingsFile>(&text)
                .context("parse settings.toml")?
                .servers
                .into_iter()
                .map(|s| (s.uid, (s.active, s.transport)))
                .collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
            Err(e) => return Err(e).context("read settings.toml"),
        };
    Ok(sf
        .servers
        .into_iter()
        .map(|entry| {
            let (active, transport) = meta.get(&entry.uid).copied().unwrap_or((true, None));
            CoreKeyEntry {
                active,
                transport,
                uid: entry.uid,
                name: entry.name,
                key: entry.key,
                endpoint_override: super::station_endpoint(
                    &entry.endpoint_override,
                    entry.endpoint_to_station,
                )
                .to_owned(),
            }
        })
        .collect())
}

/// Encrypts and writes servers.enc, including Telegram credentials when present.
///
/// Refuses to write over a file this process never opened; see [`refuse_blind_overwrite`].
pub fn write_servers(sf: &ServersFile) -> anyhow::Result<()> {
    ensure_servers_writable()?;
    let plain = zeroize::Zeroizing::new(toml::to_string(sf)?);
    let enc = crypto::encrypt_config(plain.as_bytes())?;
    // The ciphertext differs on every save, so the memo is keyed on the plaintext; slots still
    // waiting for the disk always force the write.
    super::toml_io::write_atomic_memo(
        &paths::servers_path(),
        plain.as_bytes(),
        &enc,
        may_skip_servers_write(crypto::access_state()),
        "servers.enc",
    )
    .context("запись servers.enc")?;
    // Only now are the key slots actually on disk. Marking them persisted before the write would
    // hide a failed one: the flag is the only thing that asks for the retry.
    crypto::mark_persisted();
    Ok(())
}

/// Check whether `servers.enc` may be written at all, before any file is touched.
///
/// Called by `AppConfig::save` BEFORE the config-pair write begins. The guard must not fire from
/// inside that sequence: by then the pending marker exists and `settings.toml` has not been
/// written, so refusing there would leave the pair permanently marked as half-replaced.
pub(super) fn ensure_servers_writable() -> anyhow::Result<()> {
    refuse_blind_overwrite(
        paths::servers_path().exists(),
        crypto::access_state().opened,
    )
}

/// An unchanged servers.enc may be skipped only when no key slot is still waiting to reach disk.
fn may_skip_servers_write(access: crypto::AccessState) -> bool {
    !access.needs_rewrite
}

/// Refuse to replace an existing `servers.enc` that this process never opened.
///
/// `crypto` seals itself after a FAILED decryption, but it cannot see the case where decryption
/// was never attempted at all: `MOON_CONFIG_PLAINTEXT` returns from `AppConfig::load` before the
/// file is read, and a Settings save in that mode would then encrypt the synthetic config under
/// brand-new key material straight over the user's real cores — and over the password slot that
/// was the way back into them.
///
/// The check lives here rather than in `crypto` because the path is what makes it decidable, and
/// `crypto` deliberately knows nothing about paths.
fn refuse_blind_overwrite(file_exists: bool, opened: bool) -> anyhow::Result<()> {
    anyhow::ensure!(
        !file_exists || opened,
        "запись servers.enc запрещена: файл существует, но не был прочитан в этом запуске — \
         перезапись уничтожила бы ключи ядер"
    );
    Ok(())
}

#[cfg(test)]
mod tests;

/// Read settings.toml together with its read STATUS.
///
/// A missing file returns defaults for first launch. A corrupt file is moved to `.bak`, logged,
/// and replaced with defaults so data is not lost silently. An unreadable file returns defaults
/// plus [`ConfigLoad::Unreadable`].
///
/// Status is required here because `AppConfig::load` automatically saves an outdated schema.
/// Without this distinction, one temporary read failure could overwrite the live config with
/// defaults.
pub fn read_settings() -> (SettingsFile, ConfigLoad) {
    use super::{SettingsReset, toml_io};
    let path = paths::settings_path();
    let has_servers = paths::servers_path().exists();
    let (settings, mut status) = toml_io::load_checked(
        &path,
        "settings.toml",
        |text| !has_servers || !text.trim().is_empty(),
        |file| !toml_io::is_sealed(file) && backup_corrupt(file),
    );
    let mut issues = toml_io::problems();
    // The login screen can already have moved the original aside. The
    // second read must still report corruption, not a first run.
    if status == ConfigLoad::Absent && issues.settings_reset == Some(SettingsReset::Quarantined) {
        status = ConfigLoad::Corrupt;
    }
    issues.settings_reset = match status {
        ConfigLoad::Present => None,
        ConfigLoad::Absent => has_servers.then_some(SettingsReset::Missing),
        ConfigLoad::Corrupt => Some(SettingsReset::Quarantined),
        ConfigLoad::Unreadable => Some(SettingsReset::Unreadable),
    };
    (settings, status)
}

/// Check the same guard for UI, background and Telegram writes before the pair changes.
pub(super) fn ensure_settings_writable() -> anyhow::Result<()> {
    anyhow::ensure!(
        !super::toml_io::is_sealed(&paths::settings_path_no_create()),
        "settings.toml could not be read at startup. Repair the file and restart before saving."
    );
    Ok(())
}

/// Writes settings.toml as plaintext, human-readable TOML without secrets.
pub fn write_settings(sf: &SettingsFile) -> anyhow::Result<()> {
    super::toml_io::save(&paths::settings_path(), sf, "settings.toml")
}

/// Rename corrupt settings.toml to settings.toml.bak instead of discarding it silently.
///
/// Returns `false` when quarantine FAILED. The distinction is critical: successful quarantine
/// means the original bytes survive in `.bak`, so defaults can safely be written to the now-absent
/// path. Failure means the user's file remains in place and must not be overwritten.
fn backup_corrupt(path: &Path) -> bool {
    let bak = path.with_extension("toml.bak");
    match std::fs::rename(path, &bak) {
        Ok(()) => true,
        Err(e) => {
            log::warn!("не удалось увести битый settings.toml в .bak: {e}");
            false
        }
    }
}

/// A failure after the encrypted replacement. Accepted access changes
/// already reached disk and must not be rolled back in the live vault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartialSave {
    ServersOnly,
    MarkerPending,
}

impl std::fmt::Display for PartialSave {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::ServersOnly => "servers.enc saved, settings.toml not saved",
            Self::MarkerPending => {
                "servers.enc and settings.toml saved, completion marker still present"
            }
        })
    }
}

/// Keep the pair ordered and identify the commit point even on error.
pub(super) fn write_pair(
    replace_servers: impl FnOnce() -> anyhow::Result<()>,
    settings: &SettingsFile,
) -> anyhow::Result<()> {
    super::backup::with_config_pair(|| {
        super::backup::begin_pair_write()?;
        replace_servers()?;
        write_settings(settings).context(PartialSave::ServersOnly)?;
        super::backup::finish_pair_write().context(PartialSave::MarkerPending)
    })
}
