//! Config and user-data paths.
//!
//! - **Windows**: files live beside the executable for a portable installation.
//! - **macOS / Linux**: files live in a user-writable directory *outside* the application
//!   bundle so an update (replacing the `.app` through a DMG/package) does not delete cores
//!   and settings:
//!     - macOS: `~/Library/Application Support/com.moonbot.moonterminal/`
//!     - Linux: `~/.config/com.moonbot.moonterminal/`
//!
//! `servers.enc` is encrypted with its own file key, wrapped by one slot per machine (each
//! machine's key lives in its OS keyring) plus an optional password slot; see `crypto/`.
//!
//! All paths are based on `data_dir()`; on Windows, `data_dir() == exe_dir()`.
//!
//! UI settings and layout (plaintext `settings.toml`/`theme.toml`/`orders.toml`/
//! `layout.toml`/`docks.json`/`auto_dock.json`/`detached.json`/`charts.json`) live in `cfg/` under
//! `data_dir`. The data root retains the `servers.enc` secret, logs in `logs/`, and config
//! snapshots in `backups/`; databases use `db_dir()` (`data/` on Windows, the data root
//! elsewhere). See `config::backup`. Flat config files are moved to `cfg/` once at startup;
//! see `migrate_flat_to_cfg`.

use std::path::{Path, PathBuf};

use moon_market_record::price::MARKET_PRICES_DB_FILE;
use sha2::{Digest, Sha256};

/// Private MCP grants and hashed tokens, separate from published knowledge.
pub fn station_mcp_auth() -> PathBuf {
    data_dir().join("mcp-auth.json")
}

/// Socket file in the Station's runtime directory for the separately scoped Unix agent.
pub const STATION_LOCAL_AGENT_SOCKET_FILE: &str = "agent.sock";

/// The Classic stdio adapter has no account key. Bind the channel to the installed copy instead.
#[cfg(windows)]
pub fn classic_ai_endpoint(user: &str) -> PathBuf {
    let folder = instance_identity_token(&exe_dir());
    PathBuf::from(format!(r"\\.\pipe\MoonBotClassic-{folder}-{user}"))
}

/// Classic keeps its private replica and receipts separate from both Terminal and the trading folder.
#[cfg(windows)]
pub fn classic_ai_root() -> Option<PathBuf> {
    Some(
        dirs::data_local_dir()?
            .join("MoonBotAI")
            .join(instance_identity_token(&exe_dir())),
    )
}

/// The local agent's private action journal, separate from existing MCP grants.
pub fn station_local_agent_audit() -> PathBuf {
    data_dir().join("local-agent").join("audit.json")
}

/// Last complete MoonDoc snapshot; replacing one file cannot mix documentation revisions.
pub fn station_mcp_knowledge() -> PathBuf {
    data_dir().join("mcp-knowledge.json")
}

/// The channel the terminal of this data folder answers `user`'s AI clients on (`moon_ai::mcp::local`).
///
/// The terminal and the clients it is started for (`moonterminal mcp-stdio`) both derive it, so
/// nothing has to be written down; a copy in another folder has another channel. On Windows it is a
/// pipe named after the folder and the user, elsewhere a socket in a directory of its own, which
/// [`local_ai_dir`] names and the host creates. Creates nothing.
///
/// Args:
///     user: The user's security identifier. Unused where the data folder is the user's own.
pub fn local_ai_endpoint(user: &str) -> PathBuf {
    if cfg!(windows) {
        let folder = instance_identity_token(&data_dir_raw());
        PathBuf::from(format!(r"\\.\pipe\MoonTerminal-ai-{folder}-{user}"))
    } else {
        local_ai_dir().join(STATION_LOCAL_AGENT_SOCKET_FILE)
    }
}

/// The directory of the local AI channel's socket where it is one: its owner's alone.
pub fn local_ai_dir() -> PathBuf {
    data_dir_raw().join("ai")
}

/// Application identifier for user directories outside the bundle. Matches
/// `CFBundleIdentifier` in `.github/scripts/make-dmg.sh`. Unused on Windows, where data
/// lives beside the executable.
#[cfg_attr(windows, allow(dead_code))]
const APP_ID: &str = "com.moonbot.moonterminal";

/// File names that form the complete SQLite reports-replica set.
const REPORTS_DB_FILE_NAMES: [&str; 3] =
    ["reports.sqlite", "reports.sqlite-wal", "reports.sqlite-shm"];

/// Name of the directory containing preserved damaged report replicas.
const DAMAGED_REPORTS_DIR_NAME: &str = "damaged-reports";

/// File names that form the complete historical-valuation SQLite set.
pub(crate) const VALUATION_DB_FILE_NAMES: [&str; 3] = [
    "valuation.sqlite",
    "valuation.sqlite-wal",
    "valuation.sqlite-shm",
];

/// Legacy directory containing quarantined derived valuation caches.
const DAMAGED_VALUATION_DIR_NAME: &str = "damaged-valuation";

/// Legacy staging directory for an interrupted valuation retirement.
const VALUATION_RECOVERY_PENDING_NAME: &str = "pending";

/// Coordination database used only for the process-lifetime reports lease.
const REPORTS_LEASE_DB_NAME: &str = "reports-recovery-lock.sqlite";

/// Metadata file inside one published damaged-replica snapshot.
const REPORT_RECOVERY_METADATA_NAME: &str = "recovery.json";

/// Subdirectory holding atomically retired source files after publication.
const REPORT_RECOVERY_ORIGINALS_NAME: &str = "originals";

/// Unpublished finalization marker used as the atomic commit source.
const REPORT_RECOVERY_FINALIZING_NAME: &str = ".finalized.incoming";

/// Marker proving that a published recovery snapshot finished source retirement.
const REPORT_RECOVERY_FINALIZED_NAME: &str = "finalized";

/// Directory beside the executable. This is the data directory on Windows; on macOS/Linux,
/// it is only the source of a one-time migration from inside the bundle.
fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Absolute path of the executable that owns the portable installation.
///
/// Returns:
///     The absolute current process executable.
///
/// Errors:
///     Returns the operating-system lookup failure or rejects a non-absolute result.
pub fn executable_path() -> std::io::Result<PathBuf> {
    let executable = std::env::current_exe()?;
    if !executable.is_absolute() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "current executable path is not absolute",
        ));
    }
    Ok(executable)
}

/// Directory reserved for self-update transaction artifacts beside the executable.
///
/// Returns:
///     A path that does not create the directory and never enters a portable data subtree.
pub fn update_root() -> std::io::Result<PathBuf> {
    Ok(update_root_for_executable(&executable_path()?))
}

/// Directory for one nonce-bound update transaction.
///
/// Args:
///     nonce: Lowercase hexadecimal transaction identifier generated by the application.
///
/// Returns:
///     The transaction directory under [`update_root`] after validating the nonce.
pub fn update_transaction_dir(nonce: &str) -> std::io::Result<PathBuf> {
    validate_update_nonce(nonce)?;
    Ok(update_root()?.join(nonce))
}

/// Path in the user's Downloads folder for one downloaded installer file.
///
/// Args:
///     file_name: Installer file name, such as `MoonTerminal-0.24.1.dmg`.
///
/// Returns:
///     The platform Downloads folder (falling back to `$HOME/Downloads`) joined with
///     `file_name`, or `None` when neither folder can be resolved.
pub fn user_download_path(file_name: &str) -> Option<PathBuf> {
    let folder =
        dirs::download_dir().or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))?;
    Some(folder.join(file_name))
}

/// Staged executable path for one update transaction.
///
/// The file names inside a transaction directory keep their `.exe` spelling on every platform.
/// They are part of the manifest an OLD application writes and a NEW helper validates, so they
/// may never change between versions, and one spelling for all platforms is one contract.
///
/// Args:
///     nonce: Lowercase hexadecimal transaction identifier generated by the application.
///
/// Returns:
///     The exact staged executable path under the transaction directory.
pub fn update_staged_executable_path(nonce: &str) -> std::io::Result<PathBuf> {
    Ok(update_transaction_dir(nonce)?.join("MoonTerminal.exe"))
}

/// Canonical paths for one same-directory update transaction.
pub struct UpdateTransactionPaths {
    /// Installed executable that will be replaced.
    ///
    /// Authoritative only when built via [`update_transaction_paths`] (the real installed exe
    /// path). When built via [`update_helper_paths`] this is a lexical placeholder used only so
    /// `.parent()` yields the install root, and must never be trusted by a future reader as the
    /// accepted install name.
    pub target: PathBuf,
    /// Versioned transaction manifest.
    pub manifest: PathBuf,
    /// Downloaded helper executable inside the transaction directory.
    pub staged: PathBuf,
    /// Incoming replacement copy.
    pub incoming: PathBuf,
    /// Previous executable backup.
    pub backup: PathBuf,
    /// Helper-ready acknowledgement.
    pub ready: PathBuf,
    /// Old-application commit acknowledgement after helper readiness.
    pub commit: PathBuf,
    /// New-process started acknowledgement.
    pub started: PathBuf,
    /// New-process healthy acknowledgement.
    pub healthy: PathBuf,
    /// Best-effort helper-failure diagnostic file, living alongside the existing markers in
    /// the same nonce-bound transaction directory.
    pub reason: PathBuf,
}

/// Derive every canonical update path from one executable lookup and validated nonce.
pub fn update_transaction_paths(nonce: &str) -> std::io::Result<UpdateTransactionPaths> {
    validate_update_nonce(nonce)?;
    let target = executable_path()?;
    let transaction = update_root_for_executable(&target).join(nonce);
    Ok(transaction_paths(target, transaction))
}

/// Reconstruct canonical paths from an untrusted helper manifest location.
///
/// The downloaded helper runs inside `.moonterminal-update/<nonce>/`, so its own
/// `current_exe()` cannot identify the installation root. This parser instead requires that exact
/// lexical layout and derives the installed executable from it.
pub fn update_helper_paths(
    manifest: &Path,
    nonce: &str,
) -> std::io::Result<UpdateTransactionPaths> {
    validate_update_nonce(nonce)?;
    let transaction = manifest.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "manifest has no transaction",
        )
    })?;
    let root = transaction.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "manifest has no update root",
        )
    })?;
    let install = root.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "manifest has no install root",
        )
    })?;
    if !manifest.is_absolute()
        || manifest.file_name().and_then(|name| name.to_str()) != Some("transaction.json")
        || transaction.file_name().and_then(|name| name.to_str()) != Some(nonce)
        || root.file_name().and_then(|name| name.to_str()) != Some(".moonterminal-update")
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "manifest is outside the canonical update layout",
        ));
    }
    Ok(transaction_paths(
        install.join("MoonTerminal.exe"),
        transaction.to_path_buf(),
    ))
}

/// Populate one transaction bundle from its validated target and directory.
///
/// Args:
///     target: Exact installed executable path.
///     transaction: Validated nonce-bound transaction directory.
///
/// Returns:
///     Every manifest, executable, and acknowledgement path owned by the transaction.
fn transaction_paths(target: PathBuf, transaction: PathBuf) -> UpdateTransactionPaths {
    UpdateTransactionPaths {
        target,
        manifest: transaction.join("transaction.json"),
        staged: transaction.join("MoonTerminal.exe"),
        incoming: transaction.join("MoonTerminal.incoming.exe"),
        backup: transaction.join("MoonTerminal.backup.exe"),
        ready: transaction.join("helper-ready"),
        commit: transaction.join("install-committed"),
        started: transaction.join("app-started"),
        healthy: transaction.join("app-healthy"),
        reason: transaction.join("helper-error"),
    }
}

/// Return whether metadata identifies a directory without a link or Windows reparse point.
pub fn is_plain_directory(metadata: &std::fs::Metadata) -> bool {
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// Derive the update root from an explicit executable path for production and path tests.
fn update_root_for_executable(executable: &Path) -> PathBuf {
    executable
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(".moonterminal-update")
}

/// Require a fixed-length lowercase hexadecimal transaction identifier.
fn validate_update_nonce(nonce: &str) -> std::io::Result<()> {
    if nonce.len() == 32
        && nonce
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Ok(());
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "update nonce must be 32 lowercase hexadecimal characters",
    ))
}

/// User-data directory without creating it as a side effect, used for migration path comparison.
/// Location logic is centralized here.
/// Process-wide replacement for the data root, installed before any path is resolved.
///
/// Set by [`set_data_dir_override`] and never cleared: every path in this module funnels through
/// `data_dir_raw`, so a value that could change mid-run would let two callers disagree about where
/// the databases live.
static DATA_DIR_OVERRIDE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Point every data path at `dir` instead of the platform default.
///
/// For the fixture bench (`--fixture`), which runs the real application against a throwaway copy
/// of a committed database set. Environment variables are deliberately NOT read
/// here: the caller decides, and a stray variable must not be able to move a user's live databases.
///
/// Args:
///     dir: Existing directory that becomes the data root for this process.
///
/// Returns:
///     Whether this call installed the override. `false` means one was already installed, and the
///     caller is too late — some path has probably been resolved already.
pub fn set_data_dir_override(dir: PathBuf) -> bool {
    DATA_DIR_OVERRIDE.set(dir).is_ok()
}

/// Whether this process runs against a replaced data root.
pub fn has_data_dir_override() -> bool {
    DATA_DIR_OVERRIDE.get().is_some()
}

/// Data root before any directory is created: the override when one is installed, otherwise the
/// platform location.
pub(crate) fn data_dir_raw() -> PathBuf {
    if let Some(dir) = DATA_DIR_OVERRIDE.get() {
        return dir.clone();
    }
    #[cfg(windows)]
    {
        exe_dir()
    }
    #[cfg(target_os = "macos")]
    {
        // ~/Library/Application Support
        dirs::data_dir()
            .map(|d| d.join(APP_ID))
            .unwrap_or_else(exe_dir)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        // Linux and other Unix systems: ~/.config
        dirs::config_dir()
            .map(|d| d.join(APP_ID))
            .unwrap_or_else(exe_dir)
    }
}

/// Diagnostics switches (`cfg/diagnostics.toml`), resolved WITHOUT creating the directory and,
/// crucially, without logging.
///
/// For the read that happens BEFORE the logger is installed — the file decides the logger's own
/// filter, so it cannot wait for it. [`cfg_dir`] both creates the directory and warns when it
/// cannot, and that warning would be handed to a logger that does not exist yet and vanish.
/// Resolves to the same path as [`diagnostics_path`]; a test in `diagnostics` pins them together.
pub fn diagnostics_path_no_create() -> PathBuf {
    data_dir_raw().join("cfg").join("diagnostics.toml")
}

/// Diagnostics switches, creating `cfg/` like every other configuration path.
pub fn diagnostics_path() -> PathBuf {
    cfg_dir().join("diagnostics.toml")
}

/// User data/config directory. Created on first access; on Windows this is exe_dir and already
/// exists, so `create_dir_all` is a no-op.
pub fn data_dir() -> PathBuf {
    let dir = data_dir_raw();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log::warn!(
            "не удалось создать директорию данных {}: {e}",
            dir.display()
        );
    }
    dir
}

/// Canonical install/data directory that identifies one running instance.
///
/// Follows [`data_dir`], including a fixture override, so two copies in two folders can both run
/// and a shortcut's working directory cannot steal the identity. Callers that need a comparable
/// string should use [`instance_identity_key`].
pub fn instance_identity_dir() -> PathBuf {
    let dir = data_dir();
    std::fs::canonicalize(&dir).unwrap_or(dir)
}

/// Stable identity string for an install/data directory.
///
/// Canonicalizes when the path exists, then applies platform path equivalence: Windows case-fold,
/// `\\?\` prefix strip, slash unification, trailing-separator trim. Independent of process cwd
/// when `dir` is already absolute, which [`data_dir`] always is after the first lookup.
///
/// Args:
///     dir: Install or data directory to identify.
///
/// Returns:
///     A comparable UTF-8 key. Two paths that name the same folder on this platform produce the
///     same key; two distinct folders do not.
pub fn instance_identity_key(dir: &Path) -> String {
    let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| {
        if dir.is_absolute() {
            dir.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(dir))
                .unwrap_or_else(|_| dir.to_path_buf())
        }
    });
    #[cfg(windows)]
    {
        windows_instance_identity_key(&canonical)
    }
    #[cfg(not(windows))]
    {
        let mut text = canonical.to_string_lossy().into_owned();
        if text.len() > 1 {
            text = text.trim_end_matches('/').to_string();
        }
        text
    }
}

/// SHA-256 token of [`instance_identity_key`], truncated to 32 hex characters.
///
/// Short enough for a Windows named-object suffix, stable across Rust releases (unlike
/// `DefaultHasher`), and not a full digest of a user path sitting in a kernel object name.
///
/// Args:
///     dir: Install or data directory to identify.
///
/// Returns:
///     Lowercase hex of the first 16 digest bytes.
pub fn instance_identity_token(dir: &Path) -> String {
    let digest = Sha256::digest(instance_identity_key(dir).as_bytes());
    let mut out = String::with_capacity(32);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for &byte in &digest[..16] {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0xf) as usize] as char);
    }
    out
}

/// Cross-process lock file under [`data_dir`]. Held with flock on non-Windows; unused on Windows
/// where a named mutex is the lock.
pub fn instance_lock_path() -> PathBuf {
    data_dir().join(INSTANCE_LOCK_FILE_NAME)
}

/// Wake flag the already-running instance peeks from its coordination loop.
///
/// Second launch creates or truncates this file; the owner deletes it when activating. A leftover
/// after a crash activates once and then disappears — it is not a lock.
pub fn instance_wake_path() -> PathBuf {
    data_dir().join(INSTANCE_WAKE_FILE_NAME)
}

/// Lock-file name kept as a constant so migration lists can be proven not to carry it.
const INSTANCE_LOCK_FILE_NAME: &str = "instance.lock";

/// Wake-file name beside the lock file.
const INSTANCE_WAKE_FILE_NAME: &str = "instance.wake";

/// Windows path equivalence for [`instance_identity_key`].
#[cfg(windows)]
fn windows_instance_identity_key(canonical: &Path) -> String {
    let mut text = canonical.to_string_lossy().into_owned();
    if let Some(rest) = text.strip_prefix("\\\\?\\UNC\\") {
        text = format!("\\\\{rest}");
    } else if let Some(rest) = text.strip_prefix("\\\\?\\") {
        text = rest.to_string();
    }
    text = text.replace('/', "\\");
    text.make_ascii_lowercase();
    while text.ends_with('\\') {
        let without = &text[..text.len() - 1];
        if without.ends_with(':') || without == "\\" || without.is_empty() {
            break;
        }
        text.pop();
    }
    text
}

/// The `cfg/` data subdirectory contains UI settings and layout as plaintext TOML/JSON.
/// Flat configuration files move here; `servers.enc`, databases under `db_dir()`, `logs/`, and
/// `backups/` remain outside. `db_dir()` is `data/` on Windows and the `data_dir` root elsewhere.
/// Created on first access.
pub fn cfg_dir() -> PathBuf {
    let dir = data_dir().join("cfg");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log::warn!("не удалось создать директорию cfg {}: {e}", dir.display());
    }
    dir
}

/// Encrypted server file containing only uid/name/key as portable secrets.
/// Remains in the `data_dir` root (beside the exe on Windows), separate from settings.
pub fn servers_path() -> PathBuf {
    data_dir().join("servers.enc")
}

/// Marker proving a two-file config replacement did not finish cleanly.
pub(crate) fn config_pair_pending_path() -> PathBuf {
    cfg_dir().join(".config-pair-pending")
}

/// A secret-free journal preventing two pollers after an interrupted station hand-over.
pub fn station_handover_path() -> PathBuf {
    cfg_dir().join("station-handover.json")
}

/// Resolve the write guard on the UI thread without creating directories.
pub fn settings_path_no_create() -> PathBuf {
    data_dir_raw().join("cfg").join("settings.toml")
}

/// Remaining config (groups, etc.) as plaintext TOML without secrets.
pub fn settings_path() -> PathBuf {
    cfg_dir().join("settings.toml")
}

/// Chart theme in a separate portable file that can be shared.
pub fn theme_path() -> PathBuf {
    cfg_dir().join("theme.toml")
}

/// Order-line style in a separate portable file.
pub fn orders_path() -> PathBuf {
    cfg_dir().join("orders.toml")
}

/// Window layout (positions/sizes/minimized state/active tab + detached windows) in a
/// separate portable file.
pub fn layout_path() -> PathBuf {
    cfg_dir().join("layout.toml")
}

/// GPUI shell dock layout (DockAreaState per group) as separate JSON. gpui-component defines
/// the structure, so it is not TOML; see moon-ui-gpui.
pub fn docks_path() -> PathBuf {
    cfg_dir().join("docks.json")
}

/// Shared topology-only Auto workspace layout as separate JSON.
///
/// This file never contains Classic dock panel state or detached-window records.
pub fn auto_dock_path() -> PathBuf {
    cfg_dir().join("auto_dock.json")
}

/// Detached GPUI shell dock panels (panel, source group, and window geometry) as separate JSON.
/// Detached windows are restored at startup.
pub fn detached_path() -> PathBuf {
    cfg_dir().join("detached.json")
}

/// Pending joint Classic dock/detached snapshot used to recover an interrupted two-file commit.
pub fn window_state_pending_path() -> PathBuf {
    cfg_dir().join("window-state.pending.json")
}

/// Chart-tab state (per-tab scale + detached-tab window geometry) as JSON. Detached tabs are
/// restored empty at startup, showing only the logo until a detect arrives.
pub fn charts_path() -> PathBuf {
    cfg_dir().join("charts.json")
}

/// Per-tab state of additional chart blocks, independent of the legacy chart file.
pub fn chart_hosts_path() -> PathBuf {
    cfg_dir().join("chart_hosts.json")
}

/// User-defined chart figures (drawing layer; key = core+coin) as JSON.
pub fn figures_path() -> PathBuf {
    cfg_dir().join("figures.json")
}

/// Detect-type badges (code + per-strategy-type colors, per theme) as portable JSON.
pub fn badges_path() -> PathBuf {
    cfg_dir().join("badges.json")
}

/// App-local custom HEX history shared by all terminal color pickers.
pub fn custom_colors_path() -> PathBuf {
    cfg_dir().join("custom_colors.json")
}

/// Local per-tag colours for the News panel, in a small portable JSON file.
pub fn news_tags_path() -> PathBuf {
    cfg_dir().join("news_tags.json")
}

/// Dock-tab unread counters: per-panel display switches and read watermarks, in a small portable
/// JSON file.
pub fn tab_badges_path() -> PathBuf {
    cfg_dir().join("tab_badges.json")
}

/// The user's own notification sounds, as loose `.wav` files. Not created here — an absent folder
/// is the common case and means "the embedded sounds only"; the player's scan treats it exactly
/// like an empty one.
pub fn sounds_dir() -> PathBuf {
    data_dir().join("sounds")
}

/// The user's acceptance of MoonBot's user agreement (`config::eula`).
pub fn eula_path() -> PathBuf {
    cfg_dir().join("eula.json")
}

/// Retained per-core update-queue history, in a small portable JSON file.
pub fn core_updates_path() -> PathBuf {
    cfg_dir().join("core_updates.json")
}

/// Arbitrage column presentation (which venues, in what order, name and colour) in a separate
/// portable file: it is a roster a trader sets once and carries between machines, not a per-chart
/// setting like the caption modules that print it.
pub fn arb_view_path() -> PathBuf {
    cfg_dir().join("arb_view.toml")
}

/// Detect-tape presentation (dimensions/chart/rail/size slots, per group) in a separate
/// portable file that can be shared through Copy/Paste in the ⚙ popup.
pub fn detects_view_path() -> PathBuf {
    cfg_dir().join("detects_view.toml")
}

/// Workspace preset selections and remembered edits for this profile.
pub fn presets_state_path() -> PathBuf {
    cfg_dir().join("presets.json")
}

/// Shared definitions have their own version, independent of the workspace journal.
pub fn blocks_path() -> PathBuf {
    cfg_dir().join("blocks.json")
}

/// Recover a definition and its journal together before opening the catalogue.
pub fn preset_commit_path() -> PathBuf {
    cfg_dir().join("preset-commit.pending.json")
}

/// Default directory for native preset export prompts, if the OS has a user home.
pub fn preset_export_home() -> Option<PathBuf> {
    dirs::home_dir()
}

/// Independent user definitions live next to the selection and edit journal.
pub fn user_presets_dir() -> PathBuf {
    cfg_dir().join("presets")
}

/// Only a validated UUID is allowed to supply a local filename.
pub fn user_preset_file(root: &Path, id: uuid::Uuid) -> PathBuf {
    root.join(format!("{id}.json"))
}

/// Hotkeys and mouse gestures in a separate portable file that can be shared. Before schema v13,
/// they lived in a settings.toml section and are migrated once during load.
pub fn hotkeys_path() -> PathBuf {
    cfg_dir().join("hotkeys.toml")
}

/// Database directory path with no create or migrate side effects.
///
/// [`db_dir`] also creates the folder and runs the one-time layout migration. A
/// UI string that only needs to NAME the folder must not do that: the migration
/// `OnceLock` latches the first `data_dir()` it sees, so a later
/// [`set_data_dir_override`] in the same process would open a folder that was
/// never created.
///
/// Returns:
///     The same path [`db_dir`] would return, without touching the filesystem.
pub fn db_dir_path() -> PathBuf {
    let root = data_dir_raw();
    #[cfg(windows)]
    {
        root.join("data")
    }
    #[cfg(not(windows))]
    {
        root
    }
}

/// Per-launch diagnostics, without creating directories or triggering a migration.
pub fn runs_dir() -> PathBuf {
    db_dir_path().join("runs")
}

/// Numbered problem reports, resolved without creating the directory.
pub fn reports_dir() -> PathBuf {
    db_dir_path().join("reports")
}

/// Database directory (reports/klines). On Windows, use `data/` beside the exe to avoid
/// cluttering the portable root with large files. On macOS/Linux, `data_dir` is already a
/// dedicated application directory (Application Support/.config), so databases live there.
/// One-time migration renames the old root `reports.sqlite` plus -wal/-shm; rename is instant
/// on one volume and moving wal/shm together preserves database consistency.
///
/// Returns:
///     Canonical database directory after the one-time layout migration attempt.
pub fn db_dir() -> PathBuf {
    let dir = db_dir_path();
    static MIGRATED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    MIGRATED.get_or_init(|| {
        if let Err(e) = std::fs::create_dir_all(&dir) {
            log::warn!("не удалось создать директорию БД {}: {e}", dir.display());
            return;
        }
        for name in REPORTS_DB_FILE_NAMES {
            let old = data_dir().join(name);
            let new = dir.join(name);
            if old != new && old.exists() && !new.exists() {
                if let Err(e) = std::fs::rename(&old, &new) {
                    log::warn!(
                        "миграция {} → {} не удалась: {e}",
                        old.display(),
                        new.display()
                    );
                }
            }
        }
    });
    dir
}

/// SQLite report DB (typed `orders_rep` replica; legacy `closed_sell_reports` read-only).
///
/// Returns:
///     Canonical main report-replica path.
pub fn reports_db_path() -> PathBuf {
    db_dir().join(REPORTS_DB_FILE_NAMES[0])
}

/// Last completed UTC-noon database compaction slot, beside the SQLite files.
pub fn compaction_marker_path() -> PathBuf {
    db_dir().join(".compacted")
}

/// Report-replica path for a diagnostic that only names the file.
///
/// [`reports_db_path`] creates the database directory and latches [`db_dir`]'s
/// one-time layout migration on the first data root it sees. Classifying a
/// failure against an in-memory connection must not do that: a later
/// [`set_data_dir_override`] would open a folder this process never created.
///
/// Returns:
///     The same path [`reports_db_path`] would return, without touching the filesystem.
pub fn reports_db_path_no_create() -> PathBuf {
    db_dir_path().join(REPORTS_DB_FILE_NAMES[0])
}

/// Station-owned allocation watermark, independent of terminal-pushed configuration and reports.
pub fn station_core_uid_path() -> PathBuf {
    data_dir().join("station-core-uid.txt")
}

/// Main, WAL, and SHM paths that together form the reports-replica file set.
///
/// Returns:
///     Canonical report paths in main, WAL, and SHM order.
pub fn reports_db_files() -> [PathBuf; 3] {
    let dir = db_dir();
    REPORTS_DB_FILE_NAMES.map(|name| dir.join(name))
}

/// Directory containing immutable snapshots of confirmed-damaged report replicas.
///
/// Returns:
///     Canonical damaged-reports directory.
pub fn damaged_reports_dir() -> PathBuf {
    db_dir().join(DAMAGED_REPORTS_DIR_NAME)
}

/// SQLite file used to hold the reports-replica interprocess lease.
///
/// Returns:
///     Canonical coordination database path.
pub fn reports_recovery_lease_path() -> PathBuf {
    db_dir().join(REPORTS_LEASE_DB_NAME)
}

/// Versioned recovery metadata inside one damaged-replica snapshot.
///
/// Args:
///     snapshot: Published or staging snapshot directory.
///
/// Returns:
///     Metadata path within that snapshot.
pub fn report_recovery_metadata_path(snapshot: &Path) -> PathBuf {
    snapshot.join(REPORT_RECOVERY_METADATA_NAME)
}

/// Directory containing the atomically retired original main/WAL/SHM files.
///
/// Args:
///     snapshot: Published or staging snapshot directory.
///
/// Returns:
///     Retired-originals directory within that snapshot.
pub fn report_recovery_originals_dir(snapshot: &Path) -> PathBuf {
    snapshot.join(REPORT_RECOVERY_ORIGINALS_NAME)
}

/// Unpublished finalization-marker path inside one damaged-replica snapshot.
///
/// Args:
///     snapshot: Published snapshot directory.
///
/// Returns:
///     Temporary marker path used before the atomic commit rename.
pub fn report_recovery_finalizing_path(snapshot: &Path) -> PathBuf {
    snapshot.join(REPORT_RECOVERY_FINALIZING_NAME)
}

/// Completion marker inside one fully finalized damaged-replica snapshot.
///
/// Args:
///     snapshot: Published snapshot directory.
///
/// Returns:
///     Finalization-marker path within that snapshot.
pub fn report_recovery_finalized_path(snapshot: &Path) -> PathBuf {
    snapshot.join(REPORT_RECOVERY_FINALIZED_NAME)
}

/// SQLite database for the local kline cache (see `market::kline_cache`), separate from reports.
pub fn klines_db_path() -> PathBuf {
    db_dir().join(moon_market_record::kline::cache::FILE_NAME)
}

/// SQLite database of persisted trade prints for replays (see `market::trade_replay::trade_cache`).
///
/// Its own file rather than a table beside the bars: prints are a different volume, keep their
/// own retention, and are the one cache the reader may switch off or delete on their own.
pub fn trades_db_path() -> PathBuf {
    db_dir().join(moon_market_record::store::trade::TRADES_DB_FILE)
}

/// The same trade cache address without initializing the DB directory or running migrations.
pub fn trades_db_path_no_create() -> PathBuf {
    db_dir_path().join(moon_market_record::store::trade::TRADES_DB_FILE)
}

/// SQLite database the tape recorder files into (see `market::tape_recorder`): the layout of
/// [`trades_db_path`], kept apart so the station's tape can be compared with the ring captures
/// the terminal files there, and deleted after a run without touching them.
pub fn tape_recorder_db_path() -> PathBuf {
    db_dir().join(TAPE_RECORDER_DB_FILE)
}

/// The station tape recorder's store, under the data root.
const TAPE_RECORDER_DB_FILE: &str = "tape_recorder.sqlite";

/// The same recorder address without initializing the DB directory or running migrations.
pub fn tape_recorder_db_path_no_create() -> PathBuf {
    db_dir_path().join(TAPE_RECORDER_DB_FILE)
}

/// SQLite database the price recorder files into (see `market::price_recorder`): bid, ask, mark
/// and funding from the core's market list around every trade. One file on a terminal and on a
/// station alike, apart from either tape file, because the module that writes it is one.
pub fn market_prices_db_path() -> PathBuf {
    db_dir().join(MARKET_PRICES_DB_FILE)
}

/// The same recorder address without initializing the DB directory or running migrations.
pub fn market_prices_db_path_no_create() -> PathBuf {
    db_dir_path().join(MARKET_PRICES_DB_FILE)
}

/// SQLite database for historical quote-to-USDT rates and prepared report valuations.
///
/// The file is deliberately separate from `reports.sqlite`: reports are a recoverable replica,
/// while historical rates are expensive immutable public data that should survive a replica reset.
///
/// Returns:
///     Canonical historical-valuation database path.
pub fn valuation_db_path() -> PathBuf {
    db_dir().join(VALUATION_DB_FILE_NAMES[0])
}

/// Main, WAL, and SHM paths that together form the historical-valuation cache.
///
/// Returns:
///     Canonical valuation paths in main, WAL, and SHM order.
pub fn valuation_db_files() -> [PathBuf; 3] {
    let dir = db_dir();
    VALUATION_DB_FILE_NAMES.map(|name| dir.join(name))
}

/// Root directory containing quarantined historical-valuation cache families.
///
/// Returns:
///     Canonical damaged-valuation directory.
pub fn damaged_valuation_dir() -> PathBuf {
    db_dir().join(DAMAGED_VALUATION_DIR_NAME)
}

/// Stable staging directory for crash-consistent valuation-cache retirement.
///
/// Returns:
///     Pending directory resumed before a replacement cache may be created.
pub fn valuation_recovery_pending_dir() -> PathBuf {
    damaged_valuation_dir().join(VALUATION_RECOVERY_PENDING_NAME)
}

/// SQLite database for strategies and their versions (`strat_db`). DELIBERATELY separate from
/// `reports.sqlite`: the report replica is a recoverable cache resynchronized from the core,
/// while strategy version history is the only copy and must survive replica resets/resyncs.
pub(crate) const STRATEGIES_DB_FILE: &str = "strategies.sqlite";

/// Return the canonical strategy-history database path.
pub fn strategies_db_path() -> PathBuf {
    db_dir().join(STRATEGIES_DB_FILE)
}

/// SQLite database for the archived order traces of closed trades (`db::order_traces`).
/// DELIBERATELY separate from `reports.sqlite`, for the reason the strategy database is: the
/// replica is rebuilt from the core, while the core's own trace archive is bounded in time, so once
/// it has aged out this file is the only copy left.
pub fn order_traces_db_path() -> PathBuf {
    db_dir().join(ORDER_TRACES_DB_FILE)
}

/// Observed exit executions survive report replica rebuilds and trace schema changes.
pub fn exit_fills_db_path() -> PathBuf {
    db_dir().join(EXIT_FILLS_DB_FILE)
}

/// The saved sets of the tuner's Backtest page (`db::backtest_sets`).
pub fn backtest_sets_db_path() -> PathBuf {
    db_dir().join(BACKTEST_SETS_DB_FILE)
}

/// The same address for a reader: looking for the sets makes no directory and migrates nothing.
pub(crate) fn backtest_sets_db_path_no_create() -> PathBuf {
    db_dir_path().join(BACKTEST_SETS_DB_FILE)
}

/// Same name in the live directory and in each completed daily snapshot.
pub(crate) const BACKTEST_SETS_DB_FILE: &str = "backtest_sets.sqlite";

/// File name of the order-trace archive, shared with its snapshot directories.
pub(crate) const ORDER_TRACES_DB_FILE: &str = "order_traces.sqlite";

/// Same name in the live directory and in each completed daily snapshot.
pub(crate) const EXIT_FILLS_DB_FILE: &str = "exit_fills.sqlite";

/// SQLite database for core warning episodes (sustained CPU / memory growth / connectivity), kept
/// forever. DELIBERATELY separate from `reports.sqlite`: warning history is the only copy and must
/// survive a report-replica reset, like the strategy database.
pub fn core_warnings_db_path() -> PathBuf {
    db_dir().join("core_warnings.sqlite")
}

/// Local storage settings for report/strategy databases. The Settings tab writes UI-managed
/// values, while system values such as the version ignore list are edited manually.
pub fn storage_path() -> PathBuf {
    cfg_dir().join("storage.toml")
}

/// The servers the terminal prepared for its station (`moon-remote`): each host's pinned key and
/// administrator in `hosts.toml`, the app's own SSH key sealed in `app_key.enc`. Created on first
/// access.
pub fn remote_dir() -> PathBuf {
    let dir = data_dir().join("remote");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log::warn!(
            "could not create the remote directory {}: {e}",
            dir.display()
        );
    }
    dir
}

/// The extension bundle generated for Claude Desktop (`ai_clients`), in a folder of its own that the
/// user can be shown when installing it by hand. Holds the terminal's path and no secrets.
pub fn claude_desktop_bundle() -> PathBuf {
    data_dir().join("ai-clients").join("MoonTerminal.mcpb")
}

/// Where the terminal keeps its record of each core of this computer (`local_core`) on Linux, where
/// a core's own folder is root's, as on a server. A Windows core is found by its service and needs
/// no record. Not created here.
pub fn local_cores_dir() -> PathBuf {
    if has_data_dir_override() {
        return data_dir().join("cores");
    }
    match dirs::data_local_dir() {
        Some(base) => base.join("MoonTerminal").join("cores"),
        None => data_dir().join("cores"),
    }
}

/// Where Moonbot's backtest library is installed, one directory per build. The installer creates it
/// when it downloads the library: naming the path leaves nothing on disk.
pub fn backtest_library_dir() -> PathBuf {
    data_dir().join("backtest")
}

/// Log directory for diagnostic core commands/reports.
pub fn logs_dir() -> PathBuf {
    data_dir().join("logs")
}

/// [`logs_dir`] resolved without creating the data directory and, crucially, without logging.
///
/// For callers reached FROM inside a log record — `applog::DatedWriter::open` is one — where a
/// warning would re-enter the logger on the same thread and deadlock on its own mutex. Callers
/// create the directory themselves.
pub fn logs_dir_no_create() -> PathBuf {
    data_dir_raw().join("logs")
}

/// Crash report file, written by the panic hook and the native crash handler.
///
/// Deliberately relative to the working directory rather than [`data_dir`]: a crash can happen
/// before — or because of — storage setup, and this file must not depend on it.
pub fn panic_log() -> PathBuf {
    PathBuf::from("panic.log")
}

/// Parent directory for application-managed backups.
///
/// Lives in the `data_dir` root beside `logs/` and `servers.enc`, NOT inside `cfg/`: a snapshot
/// contains files from `cfg/` and `data/`, so nesting it in either source directory would make a
/// later snapshot copy its predecessor.
///
/// Unlike [`cfg_dir`], deliberately does NOT create the directory. On Windows, `data_dir` is beside
/// the executable and is often cloud-synchronized, so an empty `backups/` is unnecessary before
/// the first snapshot. Each backup domain creates its own child lazily when it has data to write.
pub fn backups_dir() -> PathBuf {
    data_dir().join(BACKUPS_DIR_NAME)
}

/// Directory containing timestamped snapshots of the encrypted servers and settings metadata.
///
/// The directory is created lazily by `config::backup` only when a source file exists.
pub fn settings_backups_dir() -> PathBuf {
    backups_dir().join("settings")
}

/// Directory containing manual and scheduled snapshots of the strategy database.
///
/// The directory is created lazily by `strat_db::backup` only when the database exists.
pub fn strategies_backups_dir() -> PathBuf {
    backups_dir().join("strategies")
}

/// Directory containing manual and scheduled snapshots of the order-trace archive.
///
/// The directory is created lazily by `db::order_traces::backup` only when the archive exists.
pub fn order_traces_backups_dir() -> PathBuf {
    backups_dir().join("order_traces")
}

/// Independent noon slots let a fills-only installation back up without a trace file.
pub fn exit_fills_backups_dir() -> PathBuf {
    backups_dir().join("exit_fills")
}

/// Daily snapshots of the Backtest page's saved sets, which can be read off nothing else.
pub fn backtest_sets_backups_dir() -> PathBuf {
    backups_dir().join("backtest_sets")
}

/// Snapshot directory name, kept as a constant so a test can prove that migration lists exclude it.
/// See `the_migration_lists_never_carry_the_backup_directory`.
const BACKUPS_DIR_NAME: &str = "backups";

/// Directory name for Telegram-owned helper binaries, staging, and web-asset cache.
///
/// Kept as a constant so migration lists can be proven not to carry it. Path functions below
/// do not create this directory: an empty token must not create a Telegram-specific file.
const TELEGRAM_DIR_NAME: &str = "telegram";

/// Verified `cloudflared` executable file name for the current target.
#[cfg(windows)]
const CLOUDFLARED_EXECUTABLE_NAME: &str = "cloudflared.exe";
/// Verified `cloudflared` executable file name for the current target.
#[cfg(not(windows))]
const CLOUDFLARED_EXECUTABLE_NAME: &str = "cloudflared";

/// Parent directory for Telegram helper binaries and caches.
///
/// Lives in the `data_dir` root beside `logs/` and `servers.enc`. Deliberately does not create
/// the directory: constructing a path must not be enough to leave a Telegram-specific file on
/// disk when the token is empty.
///
/// Returns:
///     Canonical Telegram data directory, which may not yet exist.
pub fn telegram_dir() -> PathBuf {
    data_dir().join(TELEGRAM_DIR_NAME)
}

/// Directory that holds the verified `cloudflared` executable and its staging area.
///
/// Returns:
///     Canonical cloudflared cache directory, which may not yet exist.
pub fn cloudflared_cache_dir() -> PathBuf {
    telegram_dir().join("cloudflared")
}

/// Path of the promoted, verified `cloudflared` executable.
///
/// Returns:
///     Exact executable path under [`cloudflared_cache_dir`].
pub fn cloudflared_executable_path() -> PathBuf {
    cloudflared_cache_dir().join(CLOUDFLARED_EXECUTABLE_NAME)
}

/// Staging directory for a `cloudflared` download before digest verification and promotion.
///
/// Returns:
///     Canonical staging directory, which may not yet exist.
pub fn cloudflared_staging_dir() -> PathBuf {
    cloudflared_cache_dir().join("staging")
}

/// Per-chat Telegram notification settings, announce ledger, and outbox.
///
/// Returns:
///     `notifications.json` under [`telegram_dir`]. Constructing the path does not create it.
pub fn telegram_notifications() -> PathBuf {
    telegram_dir().join("notifications.json")
}

/// Delivery receipts beside a host's notification snapshot, including isolated station roots.
pub fn telegram_notify_receipts(notifications: &Path) -> PathBuf {
    notifications.with_extension("receipts")
}

/// Legacy combined encrypted config for one-time migration. Read from beside the executable,
/// where older builds left it.
pub fn legacy_enc_path() -> PathBuf {
    exe_dir().join("config.enc")
}

/// One-time migration of user files from the bundle (beside the executable) to the user-data
/// directory. On Windows, `data_dir() == exe_dir()`, so this is a no-op. A file is copied only
/// when it exists beside the executable and is absent from its destination.
///
/// This machine's wrapping key lives in its OS keyring and does not move with the file, so the
/// copy stays readable here — the migration is between directories on ONE machine. Carrying the
/// file to a different machine is the case the password slot exists for; see `config::crypto`.
pub fn migrate_bundle_data() {
    // A replaced data root is a throwaway copy, never an installation that needs repairing. On
    // Windows the early return below normally covers everything, because `data_dir == exe_dir`;
    // under an override the two differ, and this migration would then copy the REAL `servers.enc`,
    // report replica and whole `cfg/` from beside the executable into the copy — the exact
    // isolation the override exists to provide.
    if has_data_dir_override() {
        return;
    }
    let src_dir = exe_dir();
    let dst_dir = data_dir();
    if src_dir == dst_dir {
        return; // Windows or launch from the same directory: nothing to migrate.
    }
    // Older builds wrote all files flat beside the executable inside the bundle. Put each file
    // directly in its current location: secrets/databases in the data_dir root, settings/layout
    // in `cfg/`. This avoids orphaned root duplicates; otherwise a root `dst.exists()` would not
    // see a file already moved to `cfg/` and would copy it again on every launch.
    // AppConfig::load migrates config.enc from beside the executable.
    let cfg_root = cfg_dir();
    let targets = ROOT_FILES
        .iter()
        .map(|n| (*n, dst_dir.clone()))
        .chain(CFG_FILES.iter().map(|n| (*n, cfg_root.clone())));

    let mut migrated = false;
    for (name, dst_dir) in targets {
        let src = src_dir.join(name);
        let dst = dst_dir.join(name);
        if src.exists() && !dst.exists() {
            match std::fs::copy(&src, &dst) {
                Ok(_) => migrated = true,
                Err(e) => log::warn!("миграция {name} из бандла не удалась: {e}"),
            }
        }
    }
    if migrated {
        log::info!(
            "Migrated MoonTerminal config from app bundle to {}",
            dst_dir.display()
        );
    }
}

/// Files that remain in the `data_dir` root during migration from the application bundle.
///
/// Both lists (this one and [`CFG_FILES`]) contain ONLY file names. `migrate_bundle_data` and
/// `migrate_flat_to_cfg` use `fs::copy`/`fs::rename` and do not recurse into directories, but a
/// directory name here would not be a no-op: the directory and all its contents would move silently.
const ROOT_FILES: &[&str] = &["servers.enc", "reports.sqlite"];

/// Settings/layout files moved from the `data_dir` root to the `cfg/` subdirectory.
/// Move `.bak` too so the recovery copy of a corrupt settings.toml is not orphaned in the root.
const CFG_FILES: &[&str] = &[
    "settings.toml",
    "settings.toml.bak",
    "theme.toml",
    "orders.toml",
    "layout.toml",
    "docks.json",
    "auto_dock.json",
    "detached.json",
    "charts.json",
    "badges.json",
    "hotkeys.toml",
];

/// One-time move of flat settings/layout files from the `data_dir` root to their new `cfg/`
/// location. Idempotent: move a file only when it exists in the root and is NOT already in
/// `cfg/`. Failures are non-fatal; the file remains in place, the error is logged, and the next
/// launch retries.
///
/// Call AFTER `migrate_bundle_data`, which places bundle files directly in their current
/// destinations, and BEFORE the first settings read.
pub fn migrate_flat_to_cfg() {
    let root = data_dir();
    let cfg = cfg_dir();
    let mut moved = 0u32;
    for name in CFG_FILES {
        let src = root.join(name);
        let dst = cfg.join(name);
        if src.exists() && !dst.exists() {
            match std::fs::rename(&src, &dst) {
                Ok(_) => moved += 1,
                Err(e) => log::warn!("перенос {name} в cfg/ не удался: {e}"),
            }
        }
    }
    if moved > 0 {
        log::info!("настройки перенесены в {}", cfg.display());
    }
}

#[cfg(test)]
mod tests;

/// Bot identity scopes persisted outgoing message IDs without storing credentials.
pub fn telegram_chat_history(bot_id: i64) -> PathBuf {
    telegram_dir().join(format!("chat-history-{bot_id}.json"))
}
