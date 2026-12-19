//! On-disk config formats (serde). This module contains ONLY data structures, with no
//! reading/writing (see `store`) or runtime merging (see `reconcile`).
//!
//! Forward compatibility: mark every new field with `#[serde(default = …)]` so an older
//! file without it remains readable and receives the default. The `version` below allows
//! these defaults to be written back once (see `AppConfig::load`).

use serde::{Deserialize, Serialize};

use super::ProfileAge;
use super::ai_access::AiAccessConfig;
use super::core_groups::CoreGroup;
use super::groups::{self, GroupConfig};
use super::hotkeys::HotkeysConfig;
use super::lang::Language;
use super::secrets::Secret;
use super::servers::{
    self, CoreSortMode, FeedFlags, LiveScope, TotalMode, TransportVersion, WorkspaceMembership,
};
use super::toml_io::ConfigLoad;
use crate::db::valuation::ValuationMode;
use crate::market::MarketDataMode;
use crate::util::fmt::Notation;

/// Current `settings.toml` schema version.
///
/// Incremented when persisted fields need serde defaults written back.
///
/// Version 16 moves manual size/exit controls from per-core base-coin settings to group-local
/// USD-equivalent settings and deliberately discards old sizes whose units are ambiguous.
/// Version 17 makes every group exit generation complete and neutral from first load, removing
/// the startup dependency on whichever core settings snapshot happens to arrive first.
/// Version 18 drops the per-slot button caption (`StratSlot::label`) — a button is named by the
/// strategy it fires — and adds the pinned strategy id to a core's manual-strategy selection. The
/// bump exists for the REMOVAL: the first save after an upgrade rewrites the file without those
/// captions, and the version gate is what puts a pre-change snapshot beside it first.
pub const SCHEMA_VERSION: u32 = 18;

/// Schema version from which runtime `CoreId == uid` and is stable. Older configs stored
/// POSITIONAL CoreIds in `charts.json`, which must be rebound to uids once. This is fixed,
/// NOT `SCHEMA_VERSION`, so future schema bumps do not repeat the remap. See
/// `reconcile::merge` and `chart_persist::remap_core_ids`.
pub const COREID_UID_VERSION: u32 = 11;

/// Older files without `version` load as 0, below SCHEMA_VERSION, triggering a save
/// that writes newly defaulted fields.
pub fn default_version() -> u32 {
    0
}

/// Return the default UI scale: the window content zoom every window opens at.
pub fn default_ui_scale() -> f32 {
    1.0
}

/// Repair a stored UI scale on the way in, touching ONLY values that cannot mean anything.
///
/// The scale is the window content zoom (`MoonScale::zoom`). MoonUI's `set_zoom` replaces an
/// impossible value with `1.0` on install, so a stored `0.0` would not blank the interface — but
/// the slider and the saved file would keep showing a number the windows do not honour, and the
/// next save would write it back. A `settings.toml` written before the loader applied schema
/// defaults holds exactly that, so it is repaired where it is read.
///
/// Only non-finite and non-positive values are repaired. There is deliberately NO upper or lower
/// bound beyond that: hand-edited scales outside the Settings slider range remain valid.
/// The repaired value is persisted by the next save; clamping a merely unusual number
/// would silently destroy a deliberate choice.
pub fn repair_ui_scale(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        default_ui_scale()
    }
}

/// Return MoonProto's production-baseline retained-history depth percentage.
pub fn default_chart_memory_percent() -> u16 {
    moonproto::state::MarketHistorySizing::DEFAULT_BUDGET_PERCENT
}

/// Clamp a persisted retained-history depth to MoonProto's supported startup range.
pub fn clamp_chart_memory_percent(value: u16) -> u16 {
    moonproto::state::MarketHistorySizing::clamp_budget_percent(value)
}

pub fn default_chart_stack_height() -> u16 {
    360
}

pub fn clamp_chart_stack_height(value: u16) -> u16 {
    value.clamp(120, 2000)
}

/// Interface theme the user picked on the General tab.
///
/// SIX modes, but only TWO colour sets for badges, order styles and lines. `Graphite` is a middle
/// theme — mid-tone neutral surfaces between `Dark`'s near-black and `Light` — and `Obsidian` is
/// a second dark theme with an interface palette of its own. Both share the DARK set there. The
/// two experimental modes are MoonUI's colour-role modes and draw the set of the side they are
/// on.
///
/// The CHART theme is the one exception: it has a third table for `Obsidian`, whose near-black
/// panels the dark set's grey chart ground does not sit in. That choice is not made here — see
/// [`super::theme::ChartColorSet::for_mode`], the only place a mode maps onto a chart table.
///
/// [`Self::is_light`] is the only sanctioned way to ask which of the TWO sets a mode draws. A
/// bare equality test against the `Light` variant reads correctly today and then silently answers
/// "not light, therefore dark" for a variant added later — which is exactly how Graphite would
/// have been handed the light set at half of its call sites.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UiThemeMode {
    Light,
    /// Mid-tone neutral surfaces with light text; draws the DARK colour set.
    Graphite,
    /// MoonUI's Obsidian interface palette, a dark theme beside `Dark`; draws the DARK colour set
    /// for badges, orders and lines, and its OWN chart table.
    Obsidian,
    /// MoonUI's light colour mode, built from its colour roles; draws the LIGHT colour set.
    ///
    /// Experimental: the roles are still being adopted, so components not yet migrated take the
    /// palette MoonUI derives from the roles rather than a reviewed design.
    #[serde(rename = "light-experimental")]
    LightExperimental,
    /// MoonUI's dark colour mode, built from its colour roles; draws the DARK colour set.
    ///
    /// Experimental for the same reason as [`Self::LightExperimental`].
    #[serde(rename = "dark-experimental")]
    DarkExperimental,
    /// Also where a mode this build does not know lands: `SettingsFile::ui_theme_mode` reads
    /// through `config::tolerant`, which falls back to this default with a warning.
    #[default]
    Dark,
}

impl UiThemeMode {
    /// Whether this mode draws the LIGHT colour set.
    ///
    /// `Graphite`, `Obsidian` and `DarkExperimental` are dark and answer `false`, so the two-entry
    /// colour tables (`badges`, `orders`, `lines`) keep their two entries. The chart theme has
    /// three and is NOT chosen by this answer; see [`super::theme::ChartColorSet::for_mode`].
    ///
    /// Returns:
    ///     `true` for [`UiThemeMode::Light`] and [`UiThemeMode::LightExperimental`].
    pub const fn is_light(self) -> bool {
        matches!(self, UiThemeMode::Light | UiThemeMode::LightExperimental)
    }
}

/// Interface theme a profile receives when `settings.toml` has never been written.
///
/// Deliberately NOT the `Default` of [`UiThemeMode`]. `Default` is what serde substitutes for an
/// absent FIELD in a settings file that DOES exist, so moving it would re-theme every long-time
/// user whose file predates `ui_theme_mode`. First run is a property of the FILE, not the field,
/// and [`resolve_ui_theme_mode`] is the only place the two are told apart.
///
/// Returns:
///     The theme a brand-new profile opens in.
pub const fn first_run_ui_theme_mode() -> UiThemeMode {
    UiThemeMode::Light
}

/// Choose the interface theme from a settings read, keeping first run distinct from an old file.
///
/// Only [`ConfigLoad::Absent`] paired with an otherwise empty profile is a first run. The other
/// three outcomes all mean the file EXISTED, and existence is proof of a profile someone already
/// configured:
///
/// * `Present` — the user's own value, whether they chose it or inherited it from the field's
///   `Default` because their file predates it.
/// * `Unreadable` — a permissions error, a sharing violation or an unhydrated cloud placeholder.
///   This repeats per launch, so treating it as first run would re-theme the user on every failed
///   read and un-theme them on the next success — a flicker with no user act behind it.
/// * `Corrupt` — the file was just quarantined to `.bak`. Re-theming on top of that reads as data
///   loss rather than a fresh start.
///
/// The match is EXHAUSTIVE for the same reason [`ConfigLoad::permits_overwrite`] is: a fifth
/// variant added later for some other partial read must not compile here until its author decides
/// which side it belongs on.
///
/// Args:
///     stored: Value the settings read produced, already defaulted by serde where the field was
///         absent.
///     load: How that read went. Kept SEPARATE from `age` because it is the only thing that can
///         tell `Corrupt` and `Unreadable` apart from `Absent`, a distinction the age of the
///         profile cannot express.
///     age: The one shared provenance fact, taken from the disk as it was at launch. Required
///         because `settings.toml` can be missing beside a live `servers.enc` after a partial
///         restore, and the pre-login window resolves its theme from `settings.toml` ALONE while
///         the shell resolves it from the merged config; without a shared fact the two disagree
///         and an existing user gets a light login screen that flashes to dark.
///
/// Returns:
///     The theme to install.
pub(crate) fn resolve_ui_theme_mode(
    stored: UiThemeMode,
    load: ConfigLoad,
    age: ProfileAge,
) -> UiThemeMode {
    match (age, load) {
        (ProfileAge::FirstRun, ConfigLoad::Absent) => first_run_ui_theme_mode(),
        (
            _,
            ConfigLoad::Absent | ConfigLoad::Present | ConfigLoad::Corrupt | ConfigLoad::Unreadable,
        ) => stored,
    }
}

/// Server entry in servers.enc (secret + stable uid).
///
/// host/port are NOT stored because they are encoded in the Moonbot key itself (see
/// `parse_key_info` in feed/live/mod.rs). Older servers.enc files with host/port fields still
/// load: serde ignores unknown fields and connection details come from the key. Those two names
/// stay retired for that reason: the hand-typed override below is `endpoint_override`, because a
/// field called `host` would bring a long-stale address back to life from an old file. The
/// transport mode is the other connection detail the key only SEEDS -- it is kept in
/// `ServerMeta::transport`, because MoonBot lets a core's own V0/V1/V2 switch move without issuing
/// a new key.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServerEntry {
    /// Stable core identifier (see `ServerConfig::uid`). A 0 in older files is assigned
    /// on first load (see `reconcile::merge`).
    // wire-id-exempt: terminal-issued, never a core id — see `config::wire_id`.
    #[serde(default)]
    pub uid: u64,
    pub name: String,
    #[serde(default)]
    pub key: Secret,
    /// Hand-typed endpoint override; see `ServerConfig::endpoint_override`. Absent in older files
    /// and whenever the row follows its key.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub endpoint_override: String,
    /// Whether the station gets `endpoint_override` too; see `ServerConfig::endpoint_to_station`.
    /// Beside the override it qualifies, so the station push reads both from one file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub endpoint_to_station: bool,
    /// The replacement key of an undecided key change; see `ServerConfig::replacement_key`. A field
    /// of its own rather than a new meaning for `key`: a build that does not know it skips it and
    /// keeps dialing the last key that worked. Not written at rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement_key: Option<Secret>,
}

impl ServerEntry {
    /// The entry that stores `server`. The one constructor behind every write of `servers.enc`:
    /// a writer that left a field out would drop a key from the only file that holds it.
    pub fn of(server: &servers::ServerConfig) -> Self {
        Self {
            uid: server.uid,
            name: server.name.clone(),
            key: server.key.clone(),
            endpoint_override: server.endpoint_override.clone(),
            endpoint_to_station: server.endpoint_to_station,
            replacement_key: server.replacement_key.clone(),
        }
    }
}

/// Telegram bot credentials, pairing, and preferences stored only in `servers.enc`.
///
/// The token is a [`Secret`] and must never be copied into plaintext `settings.toml`, a
/// `Debug` string, or an allocated signature buffer. Pairing identities are chat ids, not
/// tokens; they still travel with the encrypted aggregate so one generation stays atomic.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TelegramConfig {
    /// Bot API token. Empty is the hard off switch.
    #[serde(default)]
    pub token: Secret,
    /// Chat ids allowed to issue commands after a successful `/pair`.
    #[serde(default)]
    pub authorized_chat_ids: Vec<i64>,
    /// Sole owner. Legacy configurations get their first paired chat written here once on load.
    #[serde(default)]
    pub owner_chat_id: Option<i64>,
    /// Named chat profiles; viewers receive only explicitly assigned stable core uids.
    #[serde(default)]
    pub chat_access: Vec<super::telegram_access::TelegramChatAccess>,
    /// Whether the Mini App / tunnel path is requested. The process itself starts in a later phase.
    #[serde(default)]
    pub mini_app_enabled: bool,
    /// The bot's menu and report preferences. Kept last: TOML writes a table after the plain
    /// values.
    #[serde(default)]
    pub bot: super::telegram_menu::BotSettings,
}

#[derive(Default, Serialize, Deserialize)]
pub struct ServersFile {
    #[serde(default)]
    pub servers: Vec<ServerEntry>,
    /// Telegram credentials and preferences. Absent in older files; serde supplies defaults.
    #[serde(default)]
    pub telegram: TelegramConfig,
}

/// Per-server metadata in plaintext settings.toml, without secrets.
/// Binds to a server by stable `uid`; older files without a uid bind once by `name`
/// (see `reconcile::merge`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServerMeta {
    // wire-id-exempt: terminal-issued, never a core id — see `config::wire_id`.
    #[serde(default)]
    pub uid: u64,
    /// Duplicated from servers.enc for plaintext-file readability and legacy binding.
    pub name: String,
    #[serde(default = "servers::default_true")]
    pub active: bool,
    #[serde(default)]
    pub feed: FeedFlags,
    #[serde(default = "servers::default_group")]
    pub group: String,
    #[serde(default = "servers::default_market")]
    pub market: String,
    #[serde(default = "servers::default_color")]
    pub color: [u8; 3],
    /// AddToChart chart-bundle name (see `ServerConfig::chart_bundle`). Empty uses the
    /// global setting. Older files default to an empty string.
    #[serde(default)]
    pub chart_bundle: String,
    /// Default alert strategy (id of type "Alerts"); see `ServerConfig::default_alert_strategy`.
    ///
    /// A core-issued id, so it uses the whole `u64` range and goes through `config::wire_id`:
    /// TOML integers are `i64`, and one id above that ceiling used to abort the entire
    /// `settings.toml` write rather than just this field.
    #[serde(default, with = "crate::config::wire_id")]
    pub default_alert_strategy: u64,
    /// Per-core manual-trading opt-in; see `ServerConfig::own_trade_config`. The alias reads files
    /// written under the flag's previous name.
    #[serde(default, alias = "use_core_manual_config")]
    pub own_trade_config: bool,
    /// This core's manual-strategy quick-select slots; see `ServerConfig::strat_slots`. Absent
    /// while the core still follows its own `manual_strats_names`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strat_slots: Option<[servers::StratSlot; servers::MANUAL_STRAT_SLOTS]>,
    /// This core's manual-strategy mode; see `ServerConfig::manual_strategy`. Absent in files
    /// written before the terminal owned this mode, which is what makes the one-time seed from the
    /// core's own snapshot distinguishable from a trader who deliberately turned it off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_strategy: Option<servers::ManualStratState>,
    /// This core's own manual-trading generation; see `ServerConfig::trade`. Absent in older files
    /// and whenever the core shares its group's generation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trade: Option<groups::GroupTradeSettings>,
    /// MoonProto transport mode (`V0`/`V1`/`V2`); see `ServerConfig::transport`. Absent in older
    /// files and while no key has been read, in which case the key decides.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::config::tolerant::or_default"
    )]
    pub transport: Option<TransportVersion>,
    /// This core's workspace-preset display membership; see `ServerConfig::workspace_membership`.
    #[serde(default, deserialize_with = "crate::config::tolerant::or_default")]
    pub workspace_membership: WorkspaceMembership,
    /// How this core counts toward the Assets footer and Telegram Mini App totals; see `ServerConfig::total_mode`.
    #[serde(default, deserialize_with = "crate::config::tolerant::or_default")]
    pub total_mode: TotalMode,
}

/// Plaintext preferences; absent density is distinguished from an explicit Standard choice.
#[derive(Default, Serialize, Deserialize)]
pub struct SettingsFile {
    #[serde(default = "default_version")]
    pub version: u32,
    /// Interface language. Missing in older files means the serde default, the system locale.
    #[serde(default, deserialize_with = "crate::config::tolerant::or_default")]
    pub language: Language,
    /// Market-data source (deduplicated by provider or per core). Older files use the default.
    #[serde(default, deserialize_with = "crate::config::tolerant::or_default")]
    pub market_mode: MarketDataMode,
    /// Separate chart tab per core (AddToChart): true = 1-HL-core, false = all cores in
    /// one 1-HL tab. Older files default to true.
    #[serde(default = "servers::default_true")]
    pub charts_split_by_core: bool,
    /// An AddToChart tab with multiple charts: true enables vertical scrolling with fixed chart
    /// heights; false divides the window height as before. Older files default to false.
    #[serde(default)]
    pub charts_stack_scroll: bool,
    /// Scroll mode compression: charts retain their configured height until they fill the window,
    /// then shrink as in non-scroll mode instead of showing a scrollbar. Defaults to false.
    #[serde(default)]
    pub charts_stack_compress: bool,
    /// Height of one chart in logical pixels in scroll mode. Defaults to 360.
    #[serde(default = "default_chart_stack_height")]
    pub chart_stack_height: u16,
    /// When true, a left drag that misses every order line pans the chart from inside the
    /// order-book zone. When false, that zone is orders only (no pan, no zoom). Order gestures
    /// are always confined to the book zone regardless. Defaults to true.
    #[serde(default = "servers::default_true")]
    pub separate_control_zones: bool,
    /// Auto-close delay for Main charts when the window is inactive, in seconds. 0 disables it.
    #[serde(default)]
    pub main_idle_close_secs: u32,
    /// Whether to write application and core logs to `logs/<date>_<source>.log`. Defaults to on.
    #[serde(default = "servers::default_true")]
    pub log_to_file: bool,
    /// Number of days to retain log files; older files are deleted. 0 keeps all. Defaults to 14.
    #[serde(default = "servers::default_log_retention_days")]
    pub log_retention_days: u32,
    /// Interface theme mode. Graphite and Obsidian share dark colour data, except that Obsidian
    /// has a chart table of its own; this plaintext setting is not secret.
    #[serde(default, deserialize_with = "crate::config::tolerant::or_default")]
    pub ui_theme_mode: UiThemeMode,
    /// Window content zoom, the one UI scale control in Settings. A retired `ui_density` key in
    /// an older file is ignored on load and not written back.
    #[serde(default = "default_ui_scale")]
    pub ui_scale: f32,
    /// Startup retained-history depth percentage passed to MoonProto.
    ///
    /// The legacy field name is retained for on-disk compatibility. Dense market/category
    /// histories allocate lazily; 75 shortens heavy histories, 100 is the production baseline,
    /// and 800 is the maximum. A saved value applies when a feed client is created or respawned,
    /// not by resizing an existing client in place.
    #[serde(default = "default_chart_memory_percent")]
    pub chart_memory_percent: u16,
    /// Legacy (schema < v13): hotkeys lived in this section and now use a separate portable
    /// `hotkeys.toml`. Read for one-time migration but never written.
    #[serde(default, skip_serializing)]
    pub hotkeys: HotkeysConfig,
    #[serde(default)]
    pub groups: Vec<GroupConfig>,
    /// User-saved named sets of cores, applied from the shared core picker.
    ///
    /// Named `core_groups` rather than `groups`, which is already taken by the unrelated
    /// server-group settings above; the two are different concepts and must not be conflated.
    ///
    /// No schema bump accompanies this field. The empty list is both the serde default and the
    /// intended default, so an older file that omits it already reads correctly, and a bump would
    /// force a `backups/` snapshot on every user's next launch for nothing.
    #[serde(default)]
    pub core_groups: Vec<CoreGroup>,
    /// How core lists are ordered app-wide; missing values default to `Name`.
    #[serde(default, deserialize_with = "crate::config::tolerant::or_default")]
    pub core_sort: CoreSortMode,
    /// Which conversion every quote-money surface applies; missing values default to `Historical`.
    ///
    /// No schema bump accompanies this field: `Historical` is both the serde default and the
    /// intended default, so an older file that omits it already reads correctly, and the next save
    /// materializes the key.
    #[serde(default, deserialize_with = "crate::config::tolerant::or_default")]
    pub report_valuation_mode: ValuationMode,
    /// Whether a pan on one chart pauses every chart (`all`) or only itself (`each`), #688.
    ///
    /// No schema bump: `AllCharts` is both the serde default and the intended default, so an
    /// older file that omits it keeps today's behaviour, and a newer code degrades to it.
    #[serde(default, deserialize_with = "crate::config::tolerant::or_default")]
    pub live_scope: LiveScope,
    /// How a shortened figure spells its unit: `moonbot` (`12.3 k`) or `compact` (`12.3K`).
    ///
    /// No schema bump: an older file that omits it reads as `MoonBot`, which is the intended
    /// default — the user chose MoonBot's spelling for everyone who never touched the setting —
    /// and an unknown code degrades to it.
    #[serde(default, deserialize_with = "crate::config::tolerant::or_default")]
    pub number_notation: Notation,
    /// Whether closing the last main window asks before the whole terminal quits (#1170).
    ///
    /// Off by default, by the developer's call: an older file that omits it, or carries a value
    /// that is not a bool, reads as `false` and the close quits at once exactly as before. No
    /// schema bump: the absent key already reads correctly and the next save materializes it.
    #[serde(default, deserialize_with = "crate::config::tolerant::or_default")]
    pub confirm_quit: bool,
    /// AI clients' access to the cores; see [`AiAccessConfig`].
    ///
    /// No schema bump: an absent section is "off", and an older build ignores the key. A section
    /// this build cannot read is "off" too, never a guess at what it meant to grant.
    #[serde(default, deserialize_with = "crate::config::tolerant::or_default")]
    pub ai_access: AiAccessConfig,
    /// A brand-new profile whose first window group has not been written with the newcomer exit
    /// yet (`GroupExitSettings::newcomer`: the stop loss on at −2 %, S1-S6 at 1/3/5/10/20/30 %).
    ///
    /// Set only by the first-run load and cleared by the first save that has a core, after that
    /// save gave the core's group row the newcomer exit (`AppConfig::prepare_save`). Persisted
    /// because a group row cannot carry the seed by itself: a save with no core prunes every group
    /// row, and a profile closed before its first core must still get it on the next launch.
    ///
    /// No schema bump: an older file omits it and reads `false` — an established profile never
    /// receives the newcomer exit — and a value that is not a bool reads `false` too.
    #[serde(default, deserialize_with = "crate::config::tolerant::or_default")]
    pub newcomer_exit_pending: bool,
    /// Next uid to issue, persisted so deleted identities are not reused.
    ///
    /// Zero falls back to one past the highest surviving uid. This field is the only durable
    /// record of deleted high-water marks, so losing it also loses that history.
    // wire-id-exempt: terminal-issued, never a core id — see `config::wire_id`.
    #[serde(default)]
    pub next_uid: u64,
    #[serde(default)]
    pub servers: Vec<ServerMeta>,
}

#[cfg(test)]
mod tests;
