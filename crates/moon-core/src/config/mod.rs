//! Primary server configuration split across two files below [`paths::data_dir`]:
//! - `servers.enc` in the data root (encrypted): uid/name/key as portable secrets plus the
//!   Telegram token, pairing, and preferences; host and port are encoded in the Moonbot key
//!   itself, and so is the transport mode the key seeds;
//! - `cfg/settings.toml` (plaintext): schema version, groups, and per-server metadata such as
//!   active/feed flags, group, market, and color, joined to servers by uid.
//!
//! An older `settings.toml` without newer fields remains readable through serde defaults. A
//! `version` below `SCHEMA_VERSION` triggers one write that adds defaulted fields while retaining
//! existing values.
//!
//! Module responsibilities:
//! - `schema` defines the serde file structures and schema version;
//! - `store` reads and writes files, including encryption and damaged-settings backups;
//! - `reconcile` merges file data into runtime state and assigns stable uids;
//! - `migrate` performs one-time migrations from legacy formats;
//! - `backup` creates daily snapshots in `backups/settings/` and protects schema migrations;
//! - `uid_counter` requires every counter construction path to name the optional store floor;
//! - `endpoint_override` parses the hand-typed address that overrides a core's key (#616);
//! - `key_change` makes the key that replaces a core's connection key;
//! - `key_endpoint` resolves a core's connection target for draft display and live connections.
//! - `station_cores` selects enabled credentials and names keyless omissions before installation.

pub mod ai_access;
pub mod arb_view;
pub mod auto_figures;
pub mod badges;
pub mod chart_defaults;
pub mod chart_labels;
pub mod core_groups;
pub mod core_updates;
pub mod crypto;
pub mod custom_colors;
pub mod detect_view;
pub mod eula;
pub mod groups;
pub mod hotkeys;
pub mod lang;
pub mod layout;
pub mod lite;
pub mod moonbot_import;
pub mod news_tags;
pub mod orders;
pub mod paths;
pub mod presets;
pub mod quiet;
pub mod secrets;
pub mod servers;
pub mod storage;
pub mod tab_badges;
pub mod telegram_access;
pub mod telegram_layout;
pub mod telegram_menu;
pub mod theme;
pub mod theme_legacy;
pub mod tour;
pub mod trade_sounds;

mod backup;
pub mod book_width;
pub mod endpoint_override;
mod key_change;
mod key_endpoint;
mod migrate;
mod persistence;
pub use persistence::ConfigSnapshot;
mod reconcile;
mod schema;
mod station_cores;
mod store;
mod tolerant;
pub(crate) mod toml_io;
pub use toml_io::{preserve_unreadable_config, read_config_text};
mod uid_counter;
mod wire_id;

#[cfg(test)]
mod tests;

pub use crate::util::fmt::Notation;
pub use ai_access::AiAccessConfig;
pub use arb_view::{
    ARB_MAX_ROWS, ArbRow, ArbShow, ArbVenueCfg, ArbViewCfg, LABEL_SCROLL_TAIL,
    label_scroll_first_max,
};
pub use badges::{BadgeEntry, BadgesConfig};
pub use chart_defaults::{ChartTabDefaults, ChartTabKind};
pub use chart_labels::{
    ARB_PART_BASE, CHART_LABEL_PARTS, CHART_LABEL_ROWS, ChartAction, ChartLabelField,
    ChartLabelGroup, ChartLabelPart, ChartLabelRow, ChartLabelsCfg, FILTER_HEADER_PART,
    LABEL_GAP_MAX, LABEL_SIZE_MULT_MAX, LABEL_SIZE_MULT_MIN, LABEL_SPAN_MINUTES_MAX,
    LABEL_SPAN_SECONDS_MAX, LABEL_SPAN_TRADES_MAX, LABEL_WINDOW_COUNT, LABEL_WRAP_LINES,
    LabelAlign, LabelColor, LabelFlow, LabelPreset, LabelSpan, LabelStyle, LabelTf, LabelWindow,
    LabelZone, PREFIX_PART_BASE, PnlBasis, ROW_NAME_PART, ROW_RUN_STRIDE, ResolvedLabelStyle,
    SpanAnchor, TempBanSpan, VolumeSpanKey, VolumeUnits, WRAP_PART_BASE,
};
pub use chart_labels::{action_rows_at, strategy_filters_row};
pub use core_groups::{
    CORE_GROUP_MEMBERS_MAX, CORE_GROUP_NAME_MAX, CORE_GROUPS_MAX, CoreGroup, move_group,
    sanitize_core_groups, unique_group_name,
};
pub use core_updates::CoreUpdateHistory;
pub use detect_view::{
    DETECT_RAIL_MAX, DETECT_SIZE_LARGE, DETECT_SIZE_MEDIUM, DETECT_SIZE_MINI, DetectChart,
    DetectField, DetectSizeCfg, DetectSlot, DetectViewCfg, DetectViewFile, detect_slot_count,
};
pub use endpoint_override::{
    CoreHost, EndpointOverride, InvalidEndpoint, parse_endpoint_override, station_endpoint,
};
pub use groups::{
    DEFAULT_ORDER_SIZES_USD, GroupConfig, GroupExitSettings, GroupTradeSettings, TakeProfitMode,
};
pub use hotkeys::{
    GestureSlot, HotkeysConfig, KeySlot, MANUAL_STRATEGY_KEYS, MouseGestureBinding,
    MoveGestureCommand, MoveHalf, MoveKind, MoveKindSlot, MoveSide, ORDER_SIZE_KEYS, Placement,
    RulerDrag, SELL_PRESET_KEYS, SHIFT_PERCENT, SPLIT_ORDER_PARTS, SPLIT_PARTS_MAX,
    SPLIT_PARTS_MIN, WheelModifier,
};
pub use key_change::{NoReplacement, replacement_for};
pub(crate) use key_endpoint::target_from_network;
pub use key_endpoint::{CoreTarget, ResolvedTarget, target_from_key};
pub use lang::Language;
pub use layout::{
    ALERT_DURATION_S_DEFAULT, ALERT_DURATION_S_MAX, ALERT_DURATION_S_MIN, ALERT_REPEAT_DEFAULT,
    ALERT_REPEAT_MAX, AUTO_WORKSPACE_RAIL_WIDTH_DEFAULT, AUTO_WORKSPACE_RAIL_WIDTH_MAX,
    AUTO_WORKSPACE_RAIL_WIDTH_MIN, BookKind, ChartGraphicsCfg, CoinsAxisLayout, CursorLabel,
    CursorLabelAnchor, CursorLabelSpot, CursorLabelsCfg, DetachedLayout, ExchangePick, GeomRect,
    GroupLayout, HVOL_TF_MAX_S, HvolSide, Listings, PriceLevelLabel, ReportFilterPrefs,
    ScreenerCoin, ScreenerCoins, ScreenerLevels, ScreenerSelection, TableSortPreference,
    TicksAxisLayout, TradeHistoryStyle, TradeKind, WindowLayout, WorkspaceMode,
    clamp_auto_workspace_rail_width, resolve_alert_duration_s, resolve_alert_repeat,
};
pub use lite::LiteCfg;
pub use news_tags::NewsTagSettings;
pub use orders::{LineStyle, OrdersStyle, OrdersStyleSet};
pub use quiet::{QuietCfg, QuietWarnBypass};
pub use schema::{TelegramConfig, UiThemeMode};
pub use secrets::Secret;
pub use servers::{
    ChartBucket, CoreSortMode, FeedFlags, LiveScope, MANUAL_STRAT_SLOTS, ManualStratState,
    ServerConfig, StratSlot, TotalMode, TransportVersion, WorkspaceMembership, key_is_readable,
    seeded_transport,
};
pub use station_cores::{StationCoreSelection, select_station_cores};
pub use store::{CoreKeyEntry, read_core_keys};
pub use tab_badges::TabBadgeSettings;
pub use telegram_layout::{
    CardField, CardLayout, GroupRowStyle, MessageLayout, ReportColumn, ReportLayout, TotalPlace,
    TotalSeparation,
};
pub use theme::{ChartColorSet, ChartTheme, ChartThemeSet};
// Keep the counter private to `config` so external code cannot construct or replace it.
use uid_counter::UidCounter;

use std::collections::HashSet;
use std::path::Path;

use crate::db::valuation::ValuationMode;
use crate::market::MarketDataMode;

/// Interface preferences readable WITHOUT any key, for a window shown before the config is open.
///
/// The login window has to be painted before `servers.enc` can be decrypted, and everything it
/// needs is in plaintext `settings.toml` anyway. Exposing these three values keeps that window from
/// either flashing default colours or reaching into the config internals.
#[derive(Clone, Copy, Debug)]
pub struct PresentationPrefs {
    pub ui_theme_mode: UiThemeMode,
    pub ui_scale: f32,
    pub language: Language,
}

/// Whether this profile has ever been configured, decided from the FILES on disk.
///
/// The ONE provenance fact behind every first-run default. It exists because the alternatives all
/// disagree with each other: an absent `ui_theme_mode` field, an empty `WindowLayout::groups` map
/// and an unconfigured core each look like a first run from where they sit, while describing an
/// established profile that merely never touched that particular setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileAge {
    /// No file of a configured profile exists: nothing has ever been saved here.
    FirstRun,
    /// At least one file of a configured profile exists, however incomplete the set.
    Established,
}

/// Decided ONCE per process and cached, because startup itself creates files.
///
/// `ChartThemeSet::load` writes `theme.toml` the moment it finds none, and later steps save
/// settings and layout, so a profile that was demonstrably fresh at launch stops looking fresh
/// part-way through startup. Re-deriving this at each default's own call site would therefore give
/// different answers depending on call order — which is exactly the class of bug this fact removes.
static PROFILE_AGE: std::sync::OnceLock<ProfileAge> = std::sync::OnceLock::new();

/// Report whether this profile is brand new, from the state of the disk at the FIRST call.
///
/// Deliberately checks a file SET rather than any single file, and BOTH sides of the installation.
/// The `cfg/` side alone is not enough: `settings.toml` can be absent beside a live `servers.enc`
/// after a partial restore, `layout.toml` can be absent for a user who never moved a window, and a
/// profile can lose its whole configuration while its REPORTS, STRATEGY HISTORY, chart specs and
/// figures survive. None of those is a first run, and treating one as such would re-theme,
/// re-lay-out or re-place the window of somebody who has been here for months. The durable stores
/// are the same authorities `observed_uid_floor` already trusts to recover the uid high-water mark,
/// so this asks exactly the question the brief asks: is there NEITHER `cfg/` NOR `data/` state here.
///
/// Runs both path migrations first. They only MOVE existing files and are documented idempotent, so
/// this costs a handful of `exists` checks, but without them a profile whose files still sit at the
/// pre-`cfg/` flat paths would read as brand new.
///
/// Deliberately NOT checked: `theme.toml`, which `ChartThemeSet::load` CREATES on a first run before
/// anything else could observe it, and the kline cache, which is market data rather than evidence of
/// a user.
///
/// # Call order
///
/// The answer is memoized, so the FIRST call decides it for the process, and that call must happen
/// before anything can write one of the files above. Production has exactly one call site that can
/// be first — `WindowLayout::load(profile_age())` in `startup.rs`, which runs strictly before
/// `unlock::start` reaches `AppConfig::load`. Nothing enforces that at runtime, so the invariant is
/// kept structurally instead: every consumer of this fact takes `ProfileAge` as a PARAMETER
/// (`resolve_ui_theme_mode`, `first_run_workspace_mode`, `WindowLayout::load`), which is what lets
/// a test exercise any of them without touching this function and without one test's timing
/// deciding the answer for its siblings in the same process.
///
/// Returns:
///     [`ProfileAge::FirstRun`] only when every one of those files is absent.
pub fn profile_age() -> ProfileAge {
    *PROFILE_AGE.get_or_init(|| {
        paths::migrate_bundle_data();
        paths::migrate_flat_to_cfg();
        let established = paths::settings_path().exists()
            || paths::servers_path().exists()
            || paths::layout_path().exists()
            || paths::legacy_enc_path().exists()
            || paths::legacy_toml_path().exists()
            // Durable state that OUTLIVES the configuration: a profile carrying any of it has been
            // used before, whatever happened to its `cfg/` files.
            || paths::docks_path().exists()
            || paths::charts_path().exists()
            || paths::figures_path().exists()
            || paths::reports_db_path().exists()
            || paths::strategies_db_path().exists();
        if established {
            ProfileAge::Established
        } else {
            ProfileAge::FirstRun
        }
    })
}

/// Read interface preferences from `settings.toml`, falling back to defaults.
///
/// Uses the same repair helpers as a full load, so a hand-edited `nan` cannot reach layout through
/// this shorter path.
pub fn presentation_prefs() -> PresentationPrefs {
    let (settings, load) = store::read_settings();
    PresentationPrefs {
        ui_theme_mode: schema::resolve_ui_theme_mode(settings.ui_theme_mode, load, profile_age()),
        ui_scale: schema::repair_ui_scale(settings.ui_scale),
        language: settings.language,
    }
}

/// Atomically writes a user config/layout file through a temporary sibling plus rename.
/// Used for both TOML and persisted UI JSON.
pub fn write_file_atomic(path: &Path, bytes: &[u8], label: &str) -> anyhow::Result<()> {
    toml_io::write_atomic(path, bytes, label)
}

/// Bring the latest due settings slot current for the unified backup scheduler.
pub(crate) fn backup_due_at(now_ms: i64) -> anyhow::Result<crate::backups::DueOutcome> {
    backup::backup_due_at(now_ms)
}

/// Add a default [`GroupConfig`] for every server group that has no persisted row yet.
///
/// Existing rows are never replaced or removed, so callers can use this while editing an
/// incomplete group name without losing its local manual-trading state. Returns whether at least
/// one row was inserted.
pub fn ensure_server_group_configs(
    servers: &[ServerConfig],
    groups: &mut Vec<GroupConfig>,
) -> bool {
    let mut names: Vec<String> = servers.iter().map(|server| server.group.clone()).collect();
    names.sort();
    names.dedup();

    let mut changed = false;
    for name in names {
        if groups.iter().all(|group| group.name != name) {
            groups.push(GroupConfig::new(name));
            changed = true;
        }
    }
    changed
}

/// Runtime configuration merged from the persisted config files.
///
/// This type is deliberately not `Default`; config-internal construction goes through
/// [`AppConfig::blank`] so every path names an optional durable-store uid floor. See
/// [`UidCounter`] for the invariant.
#[derive(Clone, Debug)]
pub struct AppConfig {
    pub servers: Vec<ServerConfig>,
    pub groups: Vec<GroupConfig>,
    /// The newcomer exit is still to be written into the first core's group row
    /// (`schema::SettingsFile::newcomer_exit_pending`). While set, a group row this config makes
    /// up carries `GroupExitSettings::newcomer`; [`Self::prepare_save`] writes it and clears the
    /// flag on the first save that has a core.
    pub newcomer_exit_pending: bool,
    /// User-saved named sets of cores (settings.toml), applied from the shared core picker.
    ///
    /// Unrelated to [`Self::groups`], which is per-server-group trading state. These are a
    /// selection bookmark and nothing else, so they are deliberately absent from
    /// [`Self::structural_sig`]: renaming one must never reconnect a core.
    pub core_groups: Vec<CoreGroup>,
    /// Interface language (settings.toml). Defaults to the system locale.
    pub language: Language,
    /// Market-data source (settings.toml). Defaults to Dedup, one provider per exchange and account
    /// currency; a pair quoted in another group's currency reads that group's provider.
    pub market_mode: MarketDataMode,
    /// Separate AddToChart tab per core (settings.toml).
    pub charts_split_by_core: bool,
    /// AddToChart stack: vertical scrolling (true) or divided window height (false, as before).
    pub charts_stack_scroll: bool,
    /// Compress the scroll stack as it fills so no scrollbar appears. Defaults to false.
    pub charts_stack_compress: bool,
    /// Height of one chart in the scroll stack, in logical pixels. Defaults to 360.
    pub chart_stack_height: u16,
    /// When true, a left drag that misses every order line pans the chart from inside the
    /// order-book zone (settings.toml). Order gestures always stay in that zone. Defaults to true.
    pub separate_control_zones: bool,
    /// Main-chart auto-close delay for window inactivity, in seconds (settings.toml). 0 disables it.
    /// Inactive means either unfocused or focused with no mouse movement. Each chart closes after
    /// N seconds of its own inactivity, newest last; fullscreen charts are included.
    pub main_idle_close_secs: u32,
    /// Whether to write application/core logs to files under logs/ (settings.toml). Defaults to on.
    pub log_to_file: bool,
    /// Log-file retention in days; 0 keeps everything (settings.toml). Defaults to 14.
    pub log_retention_days: u32,
    /// Interface theme mode (plaintext settings.toml); Graphite shares the dark colour set.
    pub ui_theme_mode: UiThemeMode,
    /// Window content zoom applied to every window. Defaults to 1.0.
    pub ui_scale: f32,
    /// Startup retained-history depth percentage passed to MoonProto.
    ///
    /// Dense market/category histories allocate lazily. The legacy field name remains for config
    /// compatibility; the value is applied when a feed client is created or explicitly respawned.
    pub chart_memory_percent: u16,
    /// Order of every core list in the application (`settings.toml`). Defaults to `Name`.
    pub core_sort: CoreSortMode,
    /// Which conversion every quote-money surface applies (`settings.toml`). Defaults to
    /// `Historical`, the at-trade-time rate; the current-rate mode is deliberately opt-in.
    pub report_valuation_mode: ValuationMode,
    /// Whether a pan reaches every chart or only its own (`settings.toml`). Defaults to
    /// `AllCharts`, the original application-wide Live flag (#688).
    pub live_scope: LiveScope,
    /// How a shortened figure spells its unit (`settings.toml`). Defaults to MoonBot's `12.3 k`.
    ///
    /// Stored here; PRINTED through the process-wide copy `util::fmt::set_notation` holds, which
    /// the application writes at startup and after a saved change.
    pub number_notation: Notation,
    /// Whether closing the last main window asks before the whole terminal quits
    /// (`settings.toml`, #1170). Defaults to `false`: the close quits at once, as it always did.
    ///
    /// Read from the SAVED config at the moment of the close, never from the Settings draft, so an
    /// unsaved tick does not change what the cross does.
    pub confirm_quit: bool,
    /// Whether AI clients on this computer reach the cores, and what they may do on each
    /// (`settings.toml`). Off by default. The running service follows it through
    /// `Backend::reconcile_ai_access`.
    pub ai_access: AiAccessConfig,
    /// Next uid candidate after config entries and the supplied durable-store floor are reconciled.
    ///
    /// Private to `config`: a `pub` field could be overwritten with a stale counter from
    /// outside, undoing the floor without ever calling a constructor.
    pub(in crate::config) next_uid: UidCounter,
    /// Terminal hotkeys (plaintext hotkeys.toml).
    pub hotkeys: HotkeysConfig,
    /// Chart theme per colour set (dark/light) in separate portable theme.toml.
    pub theme: ChartThemeSet,
    /// Order-line styles per colour set (dark/light) in separate portable orders.toml.
    pub orders: OrdersStyleSet,
    /// Detect-type badges (code plus per-type colours for each colour set) in badges.json.
    pub badges: BadgesConfig,
    /// Runtime flag (NOT serialized): `settings.toml` EXISTS but could not be read because of
    /// permissions, a share, or an unhydrated cloud placeholder, so memory holds DEFAULTS rather
    /// than the user's settings.
    ///
    /// While set, EVERY config write is forbidden; see `save_impl`. Suppressing only the automatic
    /// startup save is insufficient: the routine `config_dirty` drain from the 100-ms loop, the
    /// application-exit write, and the Save button in Settings are three independent paths, each of
    /// which could turn a temporary read failure into irreversible replacement of the live config
    /// with defaults.
    pub settings_unreadable: bool,
    /// Runtime flag (NOT serialized): the config came from before `COREID_UID_VERSION`, when
    /// `charts.json` stored positional CoreIds. At startup, the UI rebinds them once to stable
    /// uids (see `chart_persist::remap_core_ids`). Defaults to false.
    pub chart_core_remap_needed: bool,
    /// Telegram credentials, pairing, and preferences from `servers.enc`.
    ///
    /// An empty token is the hard off switch. This field is absent from plaintext
    /// `settings.toml`; [`Secret`]'s `Debug` already redacts the token.
    pub telegram: TelegramConfig,
}

impl AppConfig {
    /// Build a default-valued config whose uid counter incorporates `uid_floor`.
    ///
    /// Confined to `config` so code elsewhere cannot create and persist a config without naming
    /// the optional floor. See [`UidCounter`] for the guarantee and its best-effort boundary.
    ///
    /// Every other field uses its `Default` implementation, and spelling out every field makes a
    /// newly added field a compile error until its initialization is considered here.
    pub(in crate::config) fn blank(uid_floor: Option<u64>) -> Self {
        Self {
            next_uid: UidCounter::new(0, uid_floor),
            servers: Default::default(),
            groups: Default::default(),
            newcomer_exit_pending: Default::default(),
            core_groups: Default::default(),
            language: Default::default(),
            market_mode: Default::default(),
            charts_split_by_core: Default::default(),
            charts_stack_scroll: Default::default(),
            charts_stack_compress: Default::default(),
            chart_stack_height: Default::default(),
            separate_control_zones: Default::default(),
            main_idle_close_secs: Default::default(),
            log_to_file: Default::default(),
            log_retention_days: Default::default(),
            ui_theme_mode: Default::default(),
            ui_scale: Default::default(),
            chart_memory_percent: Default::default(),
            core_sort: Default::default(),
            report_valuation_mode: Default::default(),
            live_scope: Default::default(),
            number_notation: Default::default(),
            confirm_quit: Default::default(),
            ai_access: Default::default(),
            hotkeys: Default::default(),
            theme: Default::default(),
            orders: Default::default(),
            badges: Default::default(),
            settings_unreadable: Default::default(),
            chart_core_remap_needed: Default::default(),
            telegram: Default::default(),
        }
    }

    /// A config holding `servers` and defaults for everything else, for a headless host that
    /// takes its cores from its own configuration rather than from `servers.enc` — the station.
    /// Nothing reads or writes the terminal's files through it. Server ids follow their uids and
    /// every server's group exists, as in every loaded config.
    pub fn headless(servers: Vec<ServerConfig>) -> Self {
        let floor = servers.iter().map(|s| s.uid).max();
        let mut cfg = Self::blank(floor);
        cfg.chart_memory_percent = schema::default_chart_memory_percent();
        cfg.servers = servers
            .into_iter()
            .map(|mut s| {
                s.id = s.uid;
                s
            })
            .collect();
        ensure_server_group_configs(&cfg.servers, &mut cfg.groups);
        cfg
    }

    /// Load and merge server secrets, settings, and separate UI config files.
    ///
    /// The `settings.toml` read status is computed before choosing a load branch so every
    /// construction path sets `settings_unreadable` and blocks an unsafe write-back.
    ///
    /// Runs the two storage migrations itself so it stays self-contained, even though the caller
    /// must already have run them to resolve `uid_floor` against the post-move paths. Both are
    /// idempotent, so the second pass costs a handful of `exists` checks.
    ///
    /// `uid_floor` is the highest core uid observed in the durable stores that outlive this
    /// config — reports, strategy history, and the persisted UI state keyed by core. The caller
    /// reads them, so config keeps no dependency on the database. It must be supplied HERE
    /// rather than raised afterwards: this function already assigns uids to entries that carry
    /// none and persists them, so a floor applied later would arrive after the collision it
    /// exists to prevent. `None` means no durable store contributed a uid, whether because the
    /// stores were absent, empty, or unreadable.
    /// `backups_allowed` is false for FireTest, whose run must not create durable backups.
    pub fn load(uid_floor: Option<u64>, backups_allowed: bool) -> anyhow::Result<Self> {
        // On macOS/Linux, the first launch after the storage move migrates configs from the
        // bundle beside the executable to the user-data directory. On Windows this is a no-op
        // because data_dir == exe_dir.
        paths::migrate_bundle_data();
        // Settings/layout moved from the data root to `cfg/`; move legacy flat files once on
        // every platform after bundle migration.
        paths::migrate_flat_to_cfg();
        // Theme and order-line style are separate portable files loaded independently of
        // servers/groups.
        let theme = ChartThemeSet::load();
        let orders = OrdersStyleSet::load();
        let badges = BadgesConfig::load();
        // Hotkeys use a separate portable file since v13; None means not yet migrated.
        let hotkeys_file = HotkeysConfig::load();
        if let Some(cfg) =
            Self::load_plaintext_env(uid_floor, theme.clone(), orders.clone(), badges.clone())?
        {
            return Ok(cfg);
        }
        // Read ONCE and BEFORE branch selection: the settings.toml status decides whether ANY
        // branch below may write to disk, not only the primary branch. Reading it only inside the
        // `servers.enc` branch misses an absent servers.enc paired with an unreadable settings.toml
        // after partial sync, manual deletion, or restoration. Migration and fresh-config branches
        // would then leave the flag clear, allowing the next Settings save to replace unread
        // settings with defaults.
        let (meta, meta_load) = store::read_settings();
        let settings_unreadable = !meta_load.permits_overwrite();

        if paths::servers_path().exists() {
            let sf = store::read_servers()?;
            // Capture this BEFORE `merge` consumes `meta`, avoiding an extra `Merged` field for a
            // value already known here.
            let schema_upgrade = meta.version < schema::SCHEMA_VERSION;
            // Snapshot BEFORE any write on this path: the save below replaces both files by atomic
            // rename, after which the pre-migration bytes cannot be recovered.
            if schema_upgrade && backups_allowed {
                backup::backup_before_schema_migration();
            }
            let merged = reconcile::merge(sf, meta, uid_floor);
            // hotkeys.toml takes precedence. If absent, migrate the legacy settings.toml
            // section (or its default) once into the new file.
            let hotkeys = hotkeys_file.unwrap_or_else(|| {
                let mut h = merged.hotkeys.clone();
                // The legacy section predates the shipped keys, so it goes through the same
                // one-time fill the new file gets on load — otherwise an upgrader would see the
                // unbound slots on this launch and the keys only on the next one.
                h.fill_unbound_slots();
                if let Err(e) = h.save() {
                    log::warn!("не записал hotkeys.toml при миграции: {e:#}");
                }
                h
            });
            let mut cfg = Self {
                servers: merged.servers,
                groups: merged.groups,
                newcomer_exit_pending: merged.newcomer_exit_pending,
                core_groups: merged.core_groups,
                language: merged.language,
                market_mode: merged.market_mode,
                charts_split_by_core: merged.charts_split_by_core,
                charts_stack_scroll: merged.charts_stack_scroll,
                charts_stack_compress: merged.charts_stack_compress,
                chart_stack_height: merged.chart_stack_height,
                separate_control_zones: merged.separate_control_zones,
                main_idle_close_secs: merged.main_idle_close_secs,
                log_to_file: merged.log_to_file,
                log_retention_days: merged.log_retention_days,
                ui_theme_mode: merged.ui_theme_mode,
                ui_scale: merged.ui_scale,
                chart_memory_percent: merged.chart_memory_percent,
                core_sort: merged.core_sort,
                report_valuation_mode: merged.report_valuation_mode,
                live_scope: merged.live_scope,
                number_notation: merged.number_notation,
                confirm_quit: merged.confirm_quit,
                ai_access: merged.ai_access,
                next_uid: merged.next_uid,
                hotkeys,
                theme,
                orders,
                badges,
                settings_unreadable,
                chart_core_remap_needed: merged.chart_core_remap_needed,
                telegram: merged.telegram,
            };
            log::info!(
                "конфиг: {} серверов, {} групп",
                cfg.servers.len(),
                cfg.groups.len()
            );
            // Write new defaults and freshly assigned uids back to disk. Failure is non-fatal;
            // continue with the state already in memory.
            //
            // FAIL CLOSED: `save` itself rejects `settings_unreadable` (see `save_impl`). This
            // explicit log makes the reason visible instead of presenting a mysterious write
            // failure.
            // `needs_rewrite` is the third reason to save: reading the file changed its key
            // slots without changing any setting — an upgrade from the pre-slot format, or this
            // machine recording its own slot. Nothing else would ask for that write, and until it
            // happens the work is repeated on every launch.
            if merged.dirty || backup::pair_write_pending() || crypto::access_state().needs_rewrite
            {
                if cfg.settings_unreadable {
                    log::error!(
                        "settings.toml не прочитался — запись конфига отключена на весь сеанс, \
                         чтобы не затереть настройки дефолтами"
                    );
                } else if let Err(e) = cfg.save() {
                    log::warn!("не удалось дослоить конфиг на диск: {e}");
                }
            }
            return Ok(cfg);
        }

        // One-time migration from legacy formats; save() writes the new files.
        if paths::legacy_enc_path().exists() {
            let mut cfg = migrate::from_legacy_enc(uid_floor)?;
            cfg.theme = theme;
            cfg.orders = orders;
            cfg.badges = badges.clone();
            cfg.charts_split_by_core = true;
            cfg.chart_stack_height = schema::default_chart_stack_height();
            cfg.log_to_file = true;
            cfg.log_retention_days = 14;
            cfg.ui_theme_mode = UiThemeMode::default();
            cfg.ui_scale = schema::default_ui_scale();
            // The serde default is `true` while the field's `Default` is `false`; `save()` below
            // persists the selected value.
            cfg.separate_control_zones = servers::default_true();
            cfg.chart_memory_percent = schema::default_chart_memory_percent();
            cfg.hotkeys = hotkeys_file.unwrap_or_default();
            cfg.settings_unreadable = settings_unreadable;
            if settings_unreadable {
                log::error!(
                    "settings.toml есть, но не прочитался — миграция из config.enc НЕ записана"
                );
            } else {
                cfg.save()?;
                log::info!("мигрировано из config.enc → servers.enc + settings.toml");
            }
            return Ok(cfg);
        }
        if paths::legacy_toml_path().exists() {
            let mut cfg = migrate::from_legacy_toml(uid_floor)?;
            cfg.theme = theme;
            cfg.orders = orders;
            cfg.badges = badges.clone();
            cfg.charts_split_by_core = true;
            cfg.chart_stack_height = schema::default_chart_stack_height();
            cfg.log_to_file = true;
            cfg.log_retention_days = 14;
            cfg.ui_theme_mode = UiThemeMode::default();
            cfg.ui_scale = schema::default_ui_scale();
            // The serde default is `true` while the field's `Default` is `false`; `save()` below
            // persists the selected value.
            cfg.separate_control_zones = servers::default_true();
            cfg.chart_memory_percent = schema::default_chart_memory_percent();
            cfg.hotkeys = hotkeys_file.unwrap_or_default();
            cfg.settings_unreadable = settings_unreadable;
            if settings_unreadable {
                log::error!(
                    "settings.toml есть, но не прочитался — миграция из config.toml НЕ записана"
                );
            } else {
                cfg.save()?;
                log::info!("мигрировано из config.toml → servers.enc + settings.toml");
            }
            return Ok(cfg);
        }

        log::warn!("конфиг не найден — добавь сервера в Настройках");
        // Asked BEFORE anything below can write: `profile_age` answers from the disk as it was at
        // launch, and `meta_load` from this process's own read.
        let first_run =
            profile_age() == ProfileAge::FirstRun && meta_load == toml_io::ConfigLoad::Absent;
        // Even an empty config must name the optional store floor; see `UidCounter` for why.
        let fresh = Self {
            theme,
            orders,
            badges,
            charts_split_by_core: true, // Default to a separate tab per core.
            chart_stack_height: schema::default_chart_stack_height(),
            log_to_file: true,
            log_retention_days: 14,
            // A brand-new profile opens LIGHT; anyone else keeps exactly what they had. Reaching
            // this branch already proves `servers.enc` and both legacy configs are absent, but NOT
            // that `settings.toml` and `layout.toml` are — so the shared fact is asked rather than
            // assumed, and it answers from the disk as it was at launch rather than as startup has
            // since left it. The chart palette needs nothing here: `ChartThemeSet::default()`
            // already carries a complete `default_light()`, and `chart_theme()` selects it from
            // this value alone.
            ui_theme_mode: schema::resolve_ui_theme_mode(
                meta.ui_theme_mode,
                meta_load,
                profile_age(),
            ),
            ui_scale: schema::repair_ui_scale(meta.ui_scale),
            chart_memory_percent: schema::default_chart_memory_percent(),
            hotkeys: hotkeys_file.unwrap_or_default(),
            // Set explicitly instead of inheriting it from `blank` because the serde default is
            // `true` while the field's own `Default` is `false`, which would make the first
            // Settings save invert the control zones silently. The other fields introduced with
            // this struct update all have zero defaults.
            separate_control_zones: servers::default_true(),
            // Core files are absent, but settings.toml may still exist and be unreadable; this
            // branch must not overwrite it either.
            settings_unreadable,
            // A brand-new profile starts with the newcomer exit still to be written, and a profile
            // that has not reached its first core since keeps it pending: this branch is also the
            // second launch of a newcomer who closed the terminal before adding a core, and
            // `settings.toml` (written at first run or by a wizard look change) is what remembers.
            newcomer_exit_pending: first_run || meta.newcomer_exit_pending,
            ..Self::blank(uid_floor)
        };
        if first_run {
            fresh.persist_first_run_settings();
        }
        Ok(fresh)
    }

    /// Write `settings.toml` for a brand-new profile, so the next launch sees what this one showed.
    ///
    /// Without it the first-run look lives in memory only. The first session still writes
    /// `layout.toml`, `docks.json` and the chart files, so the next launch is
    /// [`ProfileAge::Established`]; there an absent `settings.toml` resolves to the field's serde
    /// default, and a user who never touched the theme opens Light once and Dark ever after.
    ///
    /// Only the plaintext half is written. A full [`Self::save`] would also create `servers.enc`
    /// with fresh key material before the user has added a core or chosen a password, which is the
    /// connect wizard's decision to make, not startup's. A failure is logged and left at that: the
    /// session runs on the in-memory config as it did before this write existed.
    fn persist_first_run_settings(&self) {
        let (_, settings) = self.split_files();
        match store::write_settings(&settings) {
            Ok(()) => log::info!(
                "first run: settings.toml written (theme {:?})",
                self.ui_theme_mode
            ),
            Err(e) => log::warn!("first run: could not write settings.toml: {e:#}"),
        }
    }

    /// Build the environment-backed plaintext config when that mode is enabled.
    ///
    /// The fixed core uses uid 1, while `uid_floor` supplies the optional lower bound for its next
    /// uid. Returns `Ok(None)` when plaintext mode is disabled.
    fn load_plaintext_env(
        uid_floor: Option<u64>,
        theme: ChartThemeSet,
        orders: OrdersStyleSet,
        badges: BadgesConfig,
    ) -> anyhow::Result<Option<Self>> {
        if std::env::var_os("MOON_CONFIG_PLAINTEXT").is_none() {
            return Ok(None);
        }

        // `MOON_CONFIG_PLAINTEXT_SYNTHETIC=1` makes that core the SYNTHETIC feed (`feed::synth`):
        // no network, no API key, a deterministic tick/book/news stream. It is how chart behaviour
        // that needs specific market or news data is driven locally without touching a real config.
        let synthetic = std::env::var_os("MOON_CONFIG_PLAINTEXT_SYNTHETIC").is_some();
        let key = match std::env::var("MOON_CONFIG_PLAINTEXT_KEY") {
            Ok(key) if !key.trim().is_empty() => key,
            // A synthetic core never authenticates, so it needs no key.
            _ if synthetic => "synthetic".to_string(),
            _ => {
                let path = std::env::var("MOON_CONFIG_PLAINTEXT_KEY_FILE").map_err(|_| {
                    anyhow::anyhow!(
                        "MOON_CONFIG_PLAINTEXT=1 задан, но нет MOON_CONFIG_PLAINTEXT_KEY \
                         или MOON_CONFIG_PLAINTEXT_KEY_FILE"
                    )
                })?;
                std::fs::read_to_string(&path).map_err(|e| {
                    anyhow::anyhow!("не прочитал MOON_CONFIG_PLAINTEXT_KEY_FILE {path}: {e}")
                })?
            }
        };
        let key = key.trim().to_string();
        if key.is_empty() {
            anyhow::bail!("MOON_CONFIG_PLAINTEXT key пустой");
        }

        // One core, or a list of them. The list exists because a bench's cores have to BE the
        // cores its data belongs to: `orders_rep` carries `core_uid` and `core_name`, and a core
        // list invented beside the data can only drift from it. The caller reads the pairs out of
        // the database and passes them here.
        let cores = std::env::var("MOON_CONFIG_PLAINTEXT_CORES")
            .ok()
            .map(|list| Self::parse_plaintext_cores(&list))
            .transpose()?;
        let name = std::env::var("MOON_CONFIG_PLAINTEXT_NAME").unwrap_or_else(|_| "default".into());
        let group = std::env::var("MOON_CONFIG_PLAINTEXT_GROUP")
            .unwrap_or_else(|_| servers::default_group());
        let market = std::env::var("MOON_CONFIG_PLAINTEXT_MARKET")
            .unwrap_or_else(|_| servers::default_market());

        log::warn!(
            "MOON_CONFIG_PLAINTEXT=1: тестовый plaintext-конфиг, servers.enc/keyring пропущены"
        );
        let cores = cores.unwrap_or_else(|| vec![(1, name)]);
        // The developer's own settings, read the same way a normal run reads them. This mode
        // replaces the CORES and nothing else: everything arranged by hand — how charts split, the
        // stack height, the font scale — has to survive to the next launch, or a bench layout
        // cannot be pinned at all.
        let (settings, load) = store::read_settings();
        Ok(Some(Self::build_plaintext_config(
            uid_floor,
            theme,
            orders,
            badges,
            cores,
            group,
            market,
            key,
            synthetic,
            settings,
            !load.permits_overwrite(),
        )))
    }

    /// Read `uid:name` pairs out of `MOON_CONFIG_PLAINTEXT_CORES`.
    ///
    /// Args:
    ///     list: Comma-separated pairs, e.g. `1:BB1,3:BinF1`.
    ///
    /// Returns:
    ///     The cores in the order given.
    ///
    /// Errors:
    ///     Refuses an empty list, a malformed pair or a repeated uid rather than silently
    ///     configuring fewer cores than asked for: a bench missing a core shows empty panels and
    ///     looks like a data problem.
    fn parse_plaintext_cores(list: &str) -> anyhow::Result<Vec<(u64, String)>> {
        let mut cores: Vec<(u64, String)> = Vec::new();
        for entry in list.split(',').map(str::trim).filter(|e| !e.is_empty()) {
            let (uid, name) = entry.split_once(':').ok_or_else(|| {
                anyhow::anyhow!("MOON_CONFIG_PLAINTEXT_CORES: {entry:?} не вида uid:имя")
            })?;
            let uid: u64 = uid
                .trim()
                .parse()
                .map_err(|_| anyhow::anyhow!("MOON_CONFIG_PLAINTEXT_CORES: {uid:?} не число"))?;
            let name = name.trim();
            if uid == 0 || name.is_empty() {
                anyhow::bail!(
                    "MOON_CONFIG_PLAINTEXT_CORES: пустое имя или нулевой uid в {entry:?}"
                );
            }
            if cores.iter().any(|(known, _)| *known == uid) {
                anyhow::bail!("MOON_CONFIG_PLAINTEXT_CORES: uid {uid} повторяется");
            }
            cores.push((uid, name.to_string()));
        }
        if cores.is_empty() {
            anyhow::bail!("MOON_CONFIG_PLAINTEXT_CORES задан, но пуст");
        }
        Ok(cores)
    }

    /// Build the runtime config after environment parsing has supplied one plaintext server.
    ///
    /// The constructor is separate from environment access so its complete runtime invariants can
    /// be tested without reading or mutating process credentials.
    #[allow(clippy::too_many_arguments)]
    fn build_plaintext_config(
        uid_floor: Option<u64>,
        theme: ChartThemeSet,
        orders: OrdersStyleSet,
        badges: BadgesConfig,
        cores: Vec<(u64, String)>,
        group: String,
        market: String,
        key: String,
        synthetic: bool,
        settings: schema::SettingsFile,
        settings_unreadable: bool,
    ) -> Self {
        // The uid the counter must start above. Taken from the cores actually configured rather
        // than fixed at 2: a bench whose data uses uid 3 would otherwise have the next core issued
        // a uid that is already in use.
        let next = cores.iter().map(|(uid, _)| *uid).max().unwrap_or(1) + 1;
        let servers = cores
            .into_iter()
            .map(|(uid, name)| ServerConfig {
                // Since schema v11 the runtime CoreId EQUALS the uid, and panels, databases,
                // subscriptions and layout all bind to it. A positional id here made the second
                // core come up as core 2 while its trades were recorded under core 3.
                id: uid,
                uid,
                name,
                active: true,
                feed: FeedFlags::default(),
                key: Secret::new(key.clone()),
                replacement_key: None,
                endpoint_override: String::new(),
                endpoint_to_station: false,
                group: group.clone(),
                market: market.clone(),
                color: servers::default_color(),
                synthetic,
                chart_bundle: String::new(),
                default_alert_strategy: 0,
                own_trade_config: false,
                strat_slots: None,
                manual_strategy: None,
                trade: None,
                transport: servers::transport_from_key(&key),
                workspace_membership: WorkspaceMembership::default(),
                total_mode: TotalMode::default(),
            })
            .collect();
        let mut config = Self {
            servers,
            groups: Vec::new(),
            // The plaintext environment (fixture, bench, FireTest) is not a newcomer's profile.
            newcomer_exit_pending: false,
            core_groups: Vec::new(),
            language: settings.language,
            market_mode: settings.market_mode,
            charts_split_by_core: settings.charts_split_by_core,
            charts_stack_scroll: settings.charts_stack_scroll,
            charts_stack_compress: settings.charts_stack_compress,
            chart_stack_height: settings.chart_stack_height,
            separate_control_zones: settings.separate_control_zones,
            // Idle close stays OFF whatever the file says: a bench is looked at rather than used,
            // and a Main chart that closes itself after a quiet minute takes the screenshot with it.
            main_idle_close_secs: 0,
            log_to_file: settings.log_to_file,
            log_retention_days: settings.log_retention_days,
            ui_theme_mode: settings.ui_theme_mode,
            ui_scale: settings.ui_scale,
            chart_memory_percent: settings.chart_memory_percent,
            core_sort: settings.core_sort,
            report_valuation_mode: settings.report_valuation_mode,
            live_scope: settings.live_scope,
            number_notation: settings.number_notation,
            confirm_quit: settings.confirm_quit,
            ai_access: settings.ai_access,
            // The counter starts above the highest uid issued above, before applying the optional
            // store floor. This mode can share `data/` with encrypted-config runs.
            next_uid: UidCounter::new(next, uid_floor),
            hotkeys: HotkeysConfig::default(),
            theme,
            orders,
            badges,
            // Carried from the read above: an unreadable settings.toml must block a write-back
            // here for the same reason it does on every other path — a save would replace settings
            // that were never read with defaults.
            settings_unreadable,
            chart_core_remap_needed: false,
            telegram: TelegramConfig::default(),
        };
        ensure_server_group_configs(&config.servers, &mut config.groups);
        config
    }

    /// Saves split server/settings configuration plus portable theme, orders, badges, and hotkeys
    /// files. Assigns stable uids and validates unique names and API keys.
    /// Takes `&mut self` because it may assign uids to new cores.
    ///
    /// Daily recovery snapshots are owned by the unified scheduler, not by individual saves.
    pub fn save(&mut self) -> anyhow::Result<()> {
        self.save_impl()
    }

    /// Normalize the live authority before capturing it for the serial background writer.
    /// Callers must order deliberate writes after any earlier snapshot still in flight.
    pub fn persistence_snapshot(&mut self) -> anyhow::Result<ConfigSnapshot> {
        self.prepare_save()?;
        Ok(ConfigSnapshot(Box::new(self.clone())))
    }

    /// Replace only the encrypted aggregate, preserving the validated saved server secrets.
    ///
    /// Pairing must not report failure after its authorization has already reached disk in a
    /// multi-file save. Refuse unreadable, interrupted, or unassigned config; the sole commit
    /// point here is the atomic encrypted replacement, with no fallible operation after it.
    pub fn save_telegram(&self) -> anyhow::Result<()> {
        anyhow::ensure!(!self.settings_unreadable, "configuration is unreadable");
        self.validate()?;
        backup::with_config_pair(|| {
            anyhow::ensure!(
                !backup::pair_write_pending(),
                "configuration repair is pending"
            );
            store::ensure_servers_writable()?;
            let mut uids = HashSet::new();
            anyhow::ensure!(
                self.servers
                    .iter()
                    .all(|server| server.uid != 0 && uids.insert(server.uid)),
                "server identities require a full settings save"
            );
            // Use the already opened config, retaining pending encryption key-slot changes.
            // Reopening servers.enc here would replace the live vault with its older slots.
            let encrypted = schema::ServersFile {
                servers: self.servers.iter().map(schema::ServerEntry::of).collect(),
                telegram: self.telegram.clone(),
            };
            store::write_servers(&encrypted)
        })
    }

    /// Shared save implementation for every config persistence path.
    ///
    /// This is the general config write point; the Telegram-only path enforces the same read
    /// guard. It covers Settings, the timer drain, the exit write, and migration.
    fn save_impl(&mut self) -> anyhow::Result<()> {
        self.prepare_save()?;
        self.write_prepared()
    }

    /// Apply all in-memory save normalization before a snapshot leaves its owner; performs no I/O.
    fn prepare_save(&mut self) -> anyhow::Result<()> {
        if self.settings_unreadable {
            anyhow::bail!(
                "settings.toml не был прочитан при старте — запись запрещена, чтобы не \
                 заменить настройки дефолтами; перезапустите приложение"
            );
        }
        reconcile::ensure_uids(&mut self.servers, &mut self.next_uid);
        ensure_server_group_configs(&self.servers, &mut self.groups);
        self.write_newcomer_exit();
        self.prune_orphan_groups();
        // Sanitize on the way OUT as well as on the way in: every settings persistence path
        // funnels through this write, so the file cannot retain a shape the loader would repair.
        // Deliberately NOT pruned like `prune_orphan_groups` above — a saved core group keeps a
        // member whose core is currently gone.
        core_groups::sanitize_core_groups(&mut self.core_groups);
        self.ai_access.forget_rights_of_gone(&self.servers);
        self.validate()
    }

    /// Write a validated immutable authority without assigning identities on a discarded copy.
    fn write_prepared(&self) -> anyhow::Result<()> {
        let (sf, meta) = self.split_files();
        // Refuse an unwritable servers.enc BEFORE the pair write starts. Failing inside the block
        // below would leave the "replacement in progress" marker behind with settings.toml never
        // written, turning a refusal into a permanently half-replaced pair.
        store::ensure_servers_writable()?;
        // Theme, line styles, and hotkeys each use their own portable file, independently of
        // settings.toml. Persist them BEFORE the encrypted pair write so an auxiliary failure
        // cannot follow a newly written Telegram credential in servers.enc. This ordering is
        // the credential truthfulness boundary, not a multi-file transaction.
        self.theme.save()?;
        self.orders.save()?;
        self.hotkeys.save()?;
        // Hold one pair lock across both atomic replacements so a background snapshot cannot mix
        // servers from one config generation with settings metadata from another.
        backup::with_config_pair(|| -> anyhow::Result<()> {
            backup::begin_pair_write()?;
            store::write_servers(&sf)?;
            store::write_settings(&meta)?;
            backup::finish_pair_write()?;
            Ok(())
        })?;
        // Detect badges stay best-effort after the pair write; they do not fail Save.
        self.badges.save();
        Ok(())
    }

    /// Lay this config out as the two files it is stored in: `servers.enc` and `settings.toml`.
    ///
    /// The one place the field list is spelled, shared by the full save and the first-run
    /// settings write, so the settings a first run leaves behind cannot drift from what a full
    /// save would have written for the same config.
    fn split_files(&self) -> (schema::ServersFile, schema::SettingsFile) {
        let (servers, mut settings) = reconcile::split(
            &self.servers,
            &self.groups,
            &self.core_groups,
            self.language,
            self.market_mode,
            self.charts_split_by_core,
            self.charts_stack_scroll,
            self.charts_stack_compress,
            self.chart_stack_height,
            self.separate_control_zones,
            self.main_idle_close_secs,
            self.log_to_file,
            self.log_retention_days,
            self.ui_theme_mode,
            self.ui_scale,
            self.chart_memory_percent,
            self.core_sort,
            self.report_valuation_mode,
            self.live_scope,
            self.number_notation,
            self.confirm_quit,
            &self.ai_access,
            self.next_uid.get(),
            self.telegram.clone(),
        );
        settings.newcomer_exit_pending = self.newcomer_exit_pending;
        (servers, settings)
    }

    /// The uid a first core is issued on a freshly loaded, never-used installation.
    ///
    /// `AppConfig::blank` seeds the counter at 0 and a load over an empty pair raises it to
    /// `max(0, 0 + 1) == 1` (`reconcile::next_free_uid`), so 1 is "nothing has ever been issued".
    const FIRST_ISSUED_UID: u64 = 1;

    /// Chart theme for the active UI mode's colour set; Graphite uses the dark entry and Obsidian
    /// its own.
    ///
    /// Chosen by the MODE through [`ChartColorSet::for_mode`], never by `is_light()`: a bool
    /// cannot name the `[obsidian]` table and would hand the Obsidian theme the dark one.
    pub fn chart_theme(&self) -> &ChartTheme {
        self.theme.for_mode(self.ui_theme_mode)
    }

    /// Mutable counterpart of [`Self::chart_theme`]: the table the Appearance editors write.
    ///
    /// The editors and the chart must resolve the SAME table, or a picker would show one set's
    /// colour and write it into another; going through this pair is what keeps them together.
    pub fn chart_theme_mut(&mut self) -> &mut ChartTheme {
        self.theme.for_mode_mut(self.ui_theme_mode)
    }

    /// A group is meaningful only while at least one core references it. Do not save orphans,
    /// such as intermediate values created while typing a name.
    fn prune_orphan_groups(&mut self) {
        let used: HashSet<&str> = self.servers.iter().map(|s| s.group.as_str()).collect();
        self.groups.retain(|g| used.contains(g.name.as_str()));
    }

    /// Validates unique server names and keys. The endpoint is encoded in the key, so an
    /// identical key means the same core was added twice. Empty keys are ignored because they
    /// represent incomplete rows during editing.
    fn validate(&self) -> anyhow::Result<()> {
        let mut names = HashSet::new();
        let mut keys = HashSet::new();
        for s in &self.servers {
            // The core is i18n-agnostic, so validation uses plain text.
            if !names.insert(s.name.to_lowercase()) {
                anyhow::bail!("duplicate server name: {}", s.name);
            }
            if !s.key.is_empty() && !keys.insert(s.key.expose().to_owned()) {
                anyhow::bail!("duplicate API key (server: {})", s.name);
            }
        }
        Ok(())
    }

    /// Signature of the structural config: servers + server-group settings, WITHOUT saved core
    /// groups, theme, language, market mode, or hotkeys. The application uses it to decide whether
    /// saving settings requires reconnecting cores and recreating windows. Saved core groups and
    /// the other presentation or interaction settings are neutralized because they need no
    /// reconnect.
    pub fn structural_sig(&self) -> String {
        // Chart bundles and manual-trading values are local presentation/behavior settings.
        // Changing them does not reconnect cores or rebuild sessions. `own_trade_config` and the
        // per-core generation it selects join this neutralization for the same reason: they are
        // terminal-local choices about which numbers this terminal sends with an order, not facts
        // about the connection itself, so toggling either must never reconnect the core.
        // `workspace_membership` joins them for the same reason and at higher stakes: it is a
        // purely cosmetic display filter by definition (an excluded core still connects), so
        // toggling it must never reconnect the entire fleet.
        // `total_mode` only decides how the Assets footer sums balances, so it is neutralized too:
        // changing it must never reconnect a core.
        let servers: Vec<ServerConfig> = self
            .servers
            .iter()
            .map(|s| ServerConfig {
                chart_bundle: String::new(),
                default_alert_strategy: 0,
                own_trade_config: false,
                strat_slots: None,
                manual_strategy: None,
                trade: None,
                workspace_membership: WorkspaceMembership::default(),
                total_mode: TotalMode::default(),
                // Whether the STATION follows the override: it changes nothing this terminal
                // connects to or shows, so it must not reconnect or rebuild anything here.
                endpoint_to_station: false,
                // A key being replaced is decided by its own connections, never by a Save.
                replacement_key: None,
                ..s.clone()
            })
            .collect();
        let groups: Vec<GroupConfig> = self
            .groups
            .iter()
            .map(|g| GroupConfig {
                trade: GroupTradeSettings::default(),
                ..g.clone()
            })
            .collect();
        let (sf, meta) = reconcile::split(
            &servers,
            &groups,
            // Saved core groups are a selection bookmark: renaming, adding or deleting one must
            // never reconnect a core or rebuild a window, so they are neutralized to empty.
            &[],
            Language::default(),
            MarketDataMode::default(),
            true,  // The chart toggle is non-structural; no rebuild.
            false, // charts_stack_scroll is purely visual, not structural.
            false, // charts_stack_compress is purely visual.
            schema::default_chart_stack_height(), // Stack height is not structural.
            false, // separate_control_zones is behavioral, not structural.
            0,     // main_idle_close_secs is behavioral.
            true,  // Log settings are non-structural.
            14,
            UiThemeMode::default(),
            schema::default_ui_scale(),
            schema::default_chart_memory_percent(),
            // Sort mode affects presentation only. The server Vec order remains in the signature:
            // it builds `SessionManager::config_order`, which determines a reactivated session's
            // position and therefore affects the session layer.
            CoreSortMode::default(),
            // The conversion applied to quote money is a read-side presentation choice: it changes
            // no session, window, or connection.
            ValuationMode::default(),
            // Live scope is input behaviour on charts already open: no session or window.
            LiveScope::default(),
            // The notation only respells figures already on screen: no session or window.
            Notation::default(),
            // The quit question is read when a window closes: no session or window.
            false,
            // AI access opens a channel beside the sessions and reconnects none of them.
            &AiAccessConfig::default(),
            // The uid counter advances on save and does not describe structure by itself.
            0,
            // Telegram credentials are not a session/window reconnect trigger, and the token
            // must not enter this plaintext signature.
            TelegramConfig::default(),
        );
        let a = toml::to_string(&sf).unwrap_or_default();
        let b = toml::to_string(&meta).unwrap_or_default();
        format!("{a}\n{b}")
    }

    /// Wallet quote when the core supplies no base currency. An unknown market on a
    /// configured core leaves the quote empty. Only a missing core falls back to USDT.
    pub fn account_quote(&self, id: u64) -> String {
        self.servers
            .iter()
            .find(|server| server.id == id)
            .map(|server| crate::symbol::resolve_quote(&server.market))
            .unwrap_or_else(|| "USDT".to_string())
    }

    /// Return persisted group properties by name without allocating a default copy.
    pub fn group_ref(&self, name: &str) -> Option<&GroupConfig> {
        self.groups.iter().find(|g| g.name == name)
    }

    /// Unstored groups start active, just like a newly created group row.
    pub fn group_active(&self, name: &str) -> bool {
        self.group_ref(name).is_none_or(|g| g.active)
    }

    /// Group properties by name, returning existing values or defaults.
    pub fn group(&self, name: &str) -> GroupConfig {
        self.group_ref(name)
            .cloned()
            .unwrap_or_else(|| self.new_group_row(name))
    }

    /// The exit of a group this config does not store yet: the newcomer exit while
    /// [`Self::newcomer_exit_pending`] is set, the neutral [`GroupExitSettings::default`] otherwise.
    ///
    /// The same rule [`Self::group`] applies to the whole row, for a reader that wants only the
    /// exit without building a row — the toolbar of a fresh profile before its first core, which
    /// then shows the exit that first core's group will be written with.
    pub fn unstored_group_exit(&self) -> GroupExitSettings {
        if self.newcomer_exit_pending {
            GroupExitSettings::newcomer()
        } else {
            GroupExitSettings::default()
        }
    }

    /// The whole manual-trading generation of a group this config does not store yet: the
    /// standard sizes with [`Self::unstored_group_exit`]. For a reader that seeds from the group —
    /// a core switching on its own sizes copies it — so the seed and the toolbar agree.
    pub fn unstored_group_trade(&self) -> GroupTradeSettings {
        GroupTradeSettings {
            exit: self.unstored_group_exit(),
            ..GroupTradeSettings::default()
        }
    }

    /// A group row this config makes up for a group it does not store: the newcomer exit while
    /// [`Self::newcomer_exit_pending`] is set, the neutral [`GroupConfig::new`] otherwise.
    fn new_group_row(&self, name: &str) -> GroupConfig {
        GroupConfig {
            trade: self.unstored_group_trade(),
            ..GroupConfig::new(name)
        }
    }

    /// Give the first core's group the newcomer exit, then stop: the step of [`Self::prepare_save`]
    /// that consumes [`Self::newcomer_exit_pending`].
    ///
    /// Runs on the first save that has a core, after `ensure_server_group_configs` made a row for
    /// every core's group and before the flag clears, so the row that survives the save is the
    /// one with the newcomer exit. Only the group of the first core in the list gets it — one
    /// group, whatever else the same save brings in (several cores of an import in other groups
    /// stay neutral). The row is given it only while its exit is still untouched (equal to
    /// [`GroupExitSettings::default`]): the Settings draft and the loader make rows with the
    /// neutral exit, and anything else is a choice the trader already made.
    ///
    /// A Settings Save saves a clone of the open preview, whose flag was copied when Settings
    /// opened. If the wizard stored the first core meanwhile (clearing the live flag), the preview
    /// still carries the flag and a neutral row for that core's group — and this step, run on the
    /// preview's own save, gives that untouched row the newcomer exit all the same.
    fn write_newcomer_exit(&mut self) {
        if !self.newcomer_exit_pending {
            return;
        }
        let Some(first_group) = self.servers.first().map(|s| s.group.clone()) else {
            return;
        };
        if let Some(group) = self
            .groups
            .iter_mut()
            .find(|g| g.name == first_group && g.trade.exit == GroupExitSettings::default())
        {
            group.trade.exit = GroupExitSettings::newcomer();
        }
        self.newcomer_exit_pending = false;
    }

    /// Return mutable group properties, inserting safe defaults when the group is not persisted yet.
    pub fn group_mut(&mut self, name: &str) -> &mut GroupConfig {
        if let Some(index) = self.groups.iter().position(|group| group.name == name) {
            return &mut self.groups[index];
        }
        let row = self.new_group_row(name);
        self.groups.push(row);
        self.groups
            .last_mut()
            .expect("a group was inserted immediately before lookup")
    }
}

/// Sentinel uid used to represent a present-but-empty core scope.
///
/// A caller that holds a scope which is PRESENT but EMPTY (every core it names has been filtered
/// out) must query for something that matches nothing, rather than an empty uid list — an empty
/// list means UNFILTERED everywhere it is read (see [`crate::db::ReportFilter`] and
/// `crate::db::analytics::Query::cores`). On a normally reconciled configuration, uid 0 is
/// outside the issued range: [`AppConfig::FIRST_ISSUED_UID`] is 1 and [`UidCounter`] advances from
/// that floor. The counter's documented `u64::MAX` wrap remains an exceptional corrupt-state
/// limitation, so this sentinel relies on the normal non-wrapping UID range rather than proving an
/// absolute no-match invariant.
///
/// The `const _` assertion below ties this sentinel to the allocator floor at COMPILE TIME: any
/// future change that lets `FIRST_ISSUED_UID` reach 0 fails the build here instead of silently
/// invalidating the normal-range assumption this sentinel relies on.
pub const NO_MATCH_CORE_UID: u64 = 0;
const _: () = assert!(NO_MATCH_CORE_UID < AppConfig::FIRST_ISSUED_UID);

#[cfg(test)]
mod structural_sig_tests;
