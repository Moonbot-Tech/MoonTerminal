//! Shared config I/O. Missing files accept defaults; unread originals remain protected for this
//! process, including saves through an older in-memory copy after a temporary read failure.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Why trading defaults replaced the saved settings on this launch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsReset {
    Missing,
    Unreadable,
    Quarantined,
}

/// Read failures across the pre-login and post-login stages of one launch.
#[derive(Clone, Default)]
pub struct ConfigProblems {
    pub sealed: std::collections::BTreeSet<PathBuf>,
    pub settings_reset: Option<SettingsReset>,
    pub layout_keys: Vec<String>,
}

static PROBLEMS: std::sync::LazyLock<std::sync::Mutex<ConfigProblems>> =
    std::sync::LazyLock::new(Default::default);

/// Keep pre-login read outcomes and write guards under one lock.
pub(super) fn problems() -> std::sync::MutexGuard<'static, ConfigProblems> {
    PROBLEMS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Snapshot the failures once for the first group window.
pub fn config_problems() -> ConfigProblems {
    problems().clone()
}

/// Keep an unread or unparsed config intact until restart, even if a later
/// read succeeds: an older copy may still hold defaults.
pub fn preserve_unreadable_config(path: &Path) {
    problems().sealed.insert(path.to_path_buf());
}

/// Whether this path still has an unread original.
pub fn is_sealed(path: &Path) -> bool {
    problems().sealed.contains(path)
}

/// A missing JSON file starts empty. Keep an unread original out of
/// reach of delayed autosaves, even if it becomes readable in the meantime.
pub fn load_json<T: Default + DeserializeOwned>(path: &Path, label: &str) -> T {
    match read_config_text(path, label) {
        Ok(Some(text)) => serde_json::from_str(&text).unwrap_or_else(|error| {
            preserve_unreadable_config(path);
            // The error's own text can quote a value of the file.
            log::warn!(
                "{label} parse failed ({:?} at line {}, column {}), preserving the original",
                error.classify(),
                error.line(),
                error.column()
            );
            T::default()
        }),
        Ok(None) | Err(_) => T::default(),
    }
}

/// Read a config without confusing absence with unreadability; a failed read seals write-back.
pub fn read_config_text(path: &Path, label: &str) -> std::io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => {
            preserve_unreadable_config(path);
            log::error!("{label}: read failed ({error}); preserving the original until restart");
            Err(error)
        }
    }
}

/// Config-load outcome used by the caller to decide whether writing back is safe.
///
/// The four outcomes are NOT interchangeable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigLoad {
    /// The file was read and parsed; in-memory state reflects its contents.
    Present,
    /// The file is absent on first launch; defaults can be saved safely.
    Absent,
    /// The file exists but does not parse, and `on_corrupt` moved it to `.bak` successfully.
    /// The original bytes are preserved, so defaults can fill the now-absent path.
    ///
    /// Failed quarantine yields [`ConfigLoad::Unreadable`]: the user's file remains in place and
    /// permitting a write would destroy it.
    Corrupt,
    /// The file may exist and contain valid data but be unreadable because of permissions, a
    /// sharing violation, or an unhydrated cloud placeholder.
    ///
    /// Returned defaults may be used in memory but must not be saved: a temporary read failure must
    /// not overwrite a valid config.
    Unreadable,
}

/// Replace the parser error before a caller can attach it to a printable error chain.
pub fn parse_toml<T: DeserializeOwned>(text: &str) -> anyhow::Result<T> {
    toml::from_str(text).map_err(|error| anyhow::Error::msg(parse_diagnostic(&error, text)))
}

/// Keep the failure and its location without the source line, key path or offending value.
pub fn parse_diagnostic(error: &toml::de::Error, text: &str) -> String {
    diagnostic(error.message(), error.span(), text)
}

/// The comment-preserving editor reports the same parser messages and byte offsets.
pub(crate) fn diagnostic(
    message: &str,
    span: Option<std::ops::Range<usize>>,
    text: &str,
) -> String {
    let message = parse_reason(message);
    let Some(prefix) = span.and_then(|span| text.get(..span.start)) else {
        return message;
    };
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let column = prefix
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .chars()
        .count()
        + 1;
    format!("line {line}, column {column}: {message}")
}

/// Keys may themselves contain delimiters, so discard the entire detail of data-bearing errors.
fn parse_reason(message: &str) -> String {
    // Serde calls an unrecognized TOML key a field and includes its spelling.
    if message.starts_with("unknown field") {
        return "unknown key".to_owned();
    }
    if let Some(field) = message
        .strip_prefix("missing field `")
        .and_then(|s| s.split_once('`'))
        .map(|(field, _)| field)
        .filter(|field| {
            !field.is_empty()
                && field
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
    {
        return format!("missing field `{field}`");
    }
    for category in [
        // The comment marker is grammar, so the complete recovery hint is safe.
        "expected newline, `#`",
        "duplicate key",
        "dotted key",
        "invalid type",
        "invalid value",
        "invalid length",
        "unknown variant",
        "missing field",
        "duplicate field",
    ] {
        if message.lines().any(|line| line.starts_with(category)) {
            return category.to_owned();
        }
    }
    let mut reason = String::new();
    let mut chars = message.chars();
    while let Some(c) = chars.next() {
        if matches!(c, '"' | '\'' | '`') {
            while let Some(inner) = chars.next() {
                if inner == c {
                    break;
                }
                if inner == '\\' {
                    chars.next();
                }
            }
        } else {
            reason.push(c);
        }
    }
    if reason.trim().is_empty() {
        return "invalid TOML".to_owned();
    }
    reason
}

/// Read TOML into `T` and report HOW it was read.
///
/// A missing file yields defaults for first launch. A corrupt file is logged, passed to
/// `on_corrupt(path)` for quarantine such as a move to `.bak`, and replaced with defaults. An
/// unreadable file yields defaults plus [`ConfigLoad::Unreadable`] so the caller cannot overwrite
/// the live config; see [`ConfigLoad`].
pub fn load_or_default_status<T: Default + DeserializeOwned>(
    path: &Path,
    label: &str,
    on_corrupt: impl FnOnce(&Path) -> bool,
) -> (T, ConfigLoad) {
    load_checked(path, label, |_| true, on_corrupt)
}

/// An empty file can be invalid even when empty TOML provides valid defaults.
pub(super) fn load_checked<T: Default + DeserializeOwned>(
    path: &Path,
    label: &str,
    valid: impl FnOnce(&str) -> bool,
    on_corrupt: impl FnOnce(&Path) -> bool,
) -> (T, ConfigLoad) {
    let text = match read_config_text(path, label) {
        Ok(Some(text)) => text,
        Ok(None) => {
            return (defaults_for_absent_file(label), ConfigLoad::Absent);
        }
        // This is NOT file absence: the distinction prevents the caller from turning a temporary
        // read failure into a permanent overwrite during write-back.
        Err(_) => {
            return (defaults_for_absent_file(label), ConfigLoad::Unreadable);
        }
    };
    match toml::from_str(&text) {
        Ok(value) if valid(&text) => return (value, ConfigLoad::Present),
        Ok(_) => log::warn!("{label} is empty"),
        Err(error) => log::warn!("{label}: {}", parse_diagnostic(&error, &text)),
    }
    // Failed quarantine leaves the user's file in place.
    let status = if on_corrupt(path) {
        ConfigLoad::Corrupt
    } else {
        preserve_unreadable_config(path);
        log::error!("{label}: could not quarantine, preserving the original");
        ConfigLoad::Unreadable
    };
    (defaults_for_absent_file(label), status)
}

/// Load a config whose callers need fallback values but cannot carry a load status in the model.
/// Write-back remains protected unless the corruption handler actually removes the original.
pub fn load_or_default<T: Default + DeserializeOwned>(
    path: &Path,
    label: &str,
    on_corrupt: impl FnOnce(&Path),
) -> T {
    load_or_default_status(path, label, |p| {
        on_corrupt(p);
        p.try_exists().is_ok_and(|exists| !exists)
    })
    .0
}

/// Build defaults for an absent or unreadable file by deserializing EMPTY TOML rather than calling
/// `T::default()`.
///
/// These paths are not interchangeable. A field with `#[serde(default = "...")]` receives that
/// value only during DESERIALIZATION, while derived `Default` returns `0`, `false`, or `""`.
/// Calling `T::default()` for an absent file would, for example, produce `ui_scale = 0.0` instead
/// of `1.0` and collapse every UI hit target to zero size.
///
/// Parsing an empty document follows the same defaulting path as an incomplete existing file.
/// `T::default()` remains a fallback for a type that cannot be built from empty TOML.
fn defaults_for_absent_file<T: Default + DeserializeOwned>(label: &str) -> T {
    parse_toml("").unwrap_or_else(|e| {
        log::warn!("{label}: пустой документ не разбирается ({e}); беру Default");
        T::default()
    })
}

/// Writes a value as human-readable TOML.
pub fn save<T: Serialize>(path: &Path, value: &T, label: &str) -> anyhow::Result<()> {
    write_atomic(path, toml::to_string_pretty(value)?.as_bytes(), label)?;
    Ok(())
}

/// Writes a file through a temporary sibling plus rename. A direct `fs::write` can leave a
/// truncated config if the process or power fails during the write. Compare actual bytes before
/// skipping: length and mtime cannot detect foreign rewrites on coarse-timestamp filesystems.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8], label: &str) -> anyhow::Result<()> {
    if std::fs::read(path).is_ok_and(|on_disk| on_disk == bytes) {
        return Ok(());
    }
    write_atomic_raw(path, bytes, label)
}

/// What this process last wrote to a path: content hash and length of the memo key, plus the
/// file's length and mtime right after the write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Memo {
    pub(crate) hash: u64,
    pub(crate) key_len: usize,
    pub(crate) file_len: u64,
    pub(crate) mtime: Option<std::time::SystemTime>,
}

/// Process-wide record for encrypted files whose fresh nonces prevent direct byte comparison.
static WRITE_MEMO: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<PathBuf, Memo>>> =
    std::sync::LazyLock::new(Default::default);

/// Hash an encrypted file's plaintext memo key without retaining its secrets.
fn content_hash(bytes: &[u8]) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

/// Read an encrypted file's stamp outside the process memo lock.
fn file_stamp(path: &Path) -> Option<(u64, Option<std::time::SystemTime>)> {
    std::fs::metadata(path)
        .ok()
        .map(|m| (m.len(), m.modified().ok()))
}

/// An encrypted write may be skipped when its plaintext key and the stored file stamp match.
/// Plain files instead compare their bytes, since a matching stamp cannot prove equal contents.
pub(crate) fn memo_hit(
    memo: Option<&Memo>,
    hash: u64,
    key_len: usize,
    on_disk: Option<(u64, Option<std::time::SystemTime>)>,
) -> bool {
    let (Some(memo), Some((len, mtime))) = (memo, on_disk) else {
        return false;
    };
    memo.hash == hash
        && memo.key_len == key_len
        && memo.file_len == len
        && memo.mtime.is_some()
        && memo.mtime == mtime
}

/// [`write_atomic`] with the memo keyed on `memo_key` rather than the written bytes — for a file
/// whose bytes differ on every save (servers.enc is re-encrypted with a fresh nonce). `may_skip`
/// false forces the write while still refreshing the memo.
pub(crate) fn write_atomic_memo(
    path: &Path,
    memo_key: &[u8],
    bytes: &[u8],
    may_skip: bool,
    label: &str,
) -> anyhow::Result<()> {
    write_atomic_memo_with(path, memo_key, bytes, may_skip, label, write_atomic_raw)
}

/// Check and update the memo around a writer without holding its global lock during disk I/O.
fn write_atomic_memo_with(
    path: &Path,
    memo_key: &[u8],
    bytes: &[u8],
    may_skip: bool,
    label: &str,
    write: impl FnOnce(&Path, &[u8], &str) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let hash = content_hash(memo_key);
    let stamp = file_stamp(path);
    let mut memo = WRITE_MEMO
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if may_skip && memo_hit(memo.get(path), hash, memo_key.len(), stamp) {
        return Ok(());
    }
    memo.remove(path);
    drop(memo);
    write(path, bytes, label)?;
    if let Some((file_len, mtime)) = file_stamp(path) {
        WRITE_MEMO
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                path.to_path_buf(),
                Memo {
                    hash,
                    key_len: memo_key.len(),
                    file_len,
                    mtime,
                },
            );
    }
    Ok(())
}

/// Atomically replace a file, propagating errors so the caller retries a failed save.
fn write_atomic_raw(path: &Path, bytes: &[u8], label: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !is_sealed(path),
        "{label}: preserving a config that could not be loaded; repair it and restart before saving"
    );
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).with_context(|| format!("создание папки для {label}"))?;
    }
    let tmp = atomic_tmp_path(path);
    let write_result = (|| -> anyhow::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&tmp)
            .with_context(|| format!("создание временного {label}"))?;
        file.write_all(bytes)
            .with_context(|| format!("запись временного {label}"))?;
        file.sync_all()
            .with_context(|| format!("flush временного {label}"))?;
        drop(file);
        std::fs::rename(&tmp, path).with_context(|| format!("замена {label}"))?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    write_result
}

fn atomic_tmp_path(path: &Path) -> PathBuf {
    let pid = std::process::id();
    let mut ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map_or_else(|| "tmp".to_string(), |e| format!("{e}.tmp"));
    ext.push('.');
    ext.push_str(&pid.to_string());
    path.with_extension(ext)
}

#[cfg(test)]
/// Defaulting contract for config files absent from disk.
mod tests;
