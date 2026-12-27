//! Bidirectional mapping between file formats (`schema`) and runtime `AppConfig`.
//!
//! Metadata binds to a server through a stable `uid`. Older files without uids bind once by
//! `name` and immediately receive a fresh uid; subsequent renames no longer lose their settings.

use super::ServerConfig;
use super::ai_access::AiAccessConfig;
use super::core_groups::{CoreGroup, sanitize_core_groups};
use super::groups::GroupConfig;
use super::hotkeys::HotkeysConfig;
use super::lang::Language;
use super::schema::{
    COREID_UID_VERSION, SCHEMA_VERSION, ServerEntry, ServerMeta, ServersFile, SettingsFile,
    TelegramConfig, UiThemeMode, clamp_chart_memory_percent, clamp_chart_stack_height,
    repair_ui_scale,
};
use super::servers::{self, CoreSortMode, LiveScope};
use super::uid_counter::UidCounter;
use crate::db::valuation::ValuationMode;
use crate::market::MarketDataMode;
use crate::util::fmt::Notation;

/// Result of merging the two files into runtime state.
pub struct Merged {
    pub servers: Vec<ServerConfig>,
    pub groups: Vec<GroupConfig>,
    /// User-saved named sets of cores, already sanitized.
    pub core_groups: Vec<CoreGroup>,
    /// Interface language from settings.toml, or the system default.
    pub language: Language,
    /// Market-data source from settings.toml, or the Dedup default.
    pub market_mode: MarketDataMode,
    /// Separate chart tab per core (AddToChart).
    pub charts_split_by_core: bool,
    /// AddToChart stack: vertical scrolling (true) or divided window height (false).
    pub charts_stack_scroll: bool,
    /// Compress the scroll stack as it fills, without a scrollbar.
    pub charts_stack_compress: bool,
    /// Height of one chart in the scroll stack, in logical pixels.
    pub chart_stack_height: u16,
    /// When true, a left drag that misses every order line pans the chart from inside the
    /// order-book zone. Order gestures always stay in that zone.
    pub separate_control_zones: bool,
    /// Main-chart auto-close delay for window inactivity, in seconds (0 = disabled).
    pub main_idle_close_secs: u32,
    /// Whether to write logs to files under logs/.
    pub log_to_file: bool,
    /// Log-file retention period in days (0 = keep everything).
    pub log_retention_days: u32,
    /// Dark/light MoonUI theme.
    pub ui_theme_mode: UiThemeMode,
    /// Overall UI geometry scale.
    pub ui_scale: f32,
    /// Startup retained-history depth percentage applied when MoonProto feed clients are created.
    ///
    /// The legacy field name is retained for persisted-config compatibility; it no longer denotes
    /// a process-wide RAM budget, and an existing client is not resized in place.
    pub chart_memory_percent: u16,
    /// How core lists are ordered app-wide.
    pub core_sort: CoreSortMode,
    /// Which conversion every quote-money surface applies.
    pub report_valuation_mode: ValuationMode,
    /// Whether a pan reaches every chart or only its own.
    pub live_scope: LiveScope,
    /// How a shortened figure spells its unit.
    pub number_notation: Notation,
    /// Whether closing the last main window asks before the terminal quits.
    pub confirm_quit: bool,
    /// AI clients' access to the cores.
    pub ai_access: AiAccessConfig,
    /// Durable uid counter, already advanced past any uid handed out during this merge.
    pub next_uid: UidCounter,
    /// Legacy hotkeys from settings.toml (schema < v13), used only for one-time migration
    /// to `hotkeys.toml`; ignored when hotkeys.toml already exists.
    pub hotkeys: HotkeysConfig,
    /// Whether schema, density migration, assigned uids or the durable uid counter require a save.
    pub dirty: bool,
    /// The explicit config version was below `COREID_UID_VERSION`, so `charts.json` contains POSITIONAL
    /// CoreIds that must be rebound once to stable uids. The UI does this at startup because the
    /// `charts.json` format lives in the UI crate. After write-back raises the version, this flag
    /// no longer activates.
    pub chart_core_remap_needed: bool,
    /// Telegram credentials and preferences from the encrypted aggregate.
    /// The token is not compared or copied here.
    pub telegram: TelegramConfig,
    /// Whether the newcomer exit is still to be written (`SettingsFile::newcomer_exit_pending`).
    pub newcomer_exit_pending: bool,
}

/// Merge server secrets and settings into runtime server records.
///
/// Metadata binds by uid, with a one-time name fallback for files that carry no uid. The initial
/// counter is raised above `uid_floor` before any missing uids are assigned, and a raised counter
/// marks the result dirty so the high-water mark is persisted. Saved core groups are sanitized
/// without consulting the current server list, preserving temporarily absent members.
/// Missing density resolves to Standard and is marked dirty for one write-back.
pub fn merge(sf: ServersFile, meta: SettingsFile, uid_floor: Option<u64>) -> Merged {
    let mut next_uid = next_free_uid(&sf, &meta, uid_floor);
    // A counter that had to be raised is written back, so the repair survives a later boot on
    // which the stores cannot be read.
    let mut dirty = meta.version < SCHEMA_VERSION || next_uid.get() > meta.next_uid;
    // Before v11, runtime CoreId was positional, so charts.json contains positional ids.
    // A missing or unreadable settings file also has version zero. It says
    // nothing about chart ownership, so leave the stored UIDs alone.
    let chart_core_remap_needed = (1..COREID_UID_VERSION).contains(&meta.version);
    let language = meta.language;
    let market_mode = meta.market_mode;
    let charts_split_by_core = meta.charts_split_by_core;
    let charts_stack_scroll = meta.charts_stack_scroll;
    let charts_stack_compress = meta.charts_stack_compress;
    let chart_stack_height = clamp_chart_stack_height(meta.chart_stack_height);
    let separate_control_zones = meta.separate_control_zones;
    let main_idle_close_secs = meta.main_idle_close_secs;
    let log_to_file = meta.log_to_file;
    let log_retention_days = meta.log_retention_days;
    let ui_theme_mode = meta.ui_theme_mode;
    let ui_scale = repair_ui_scale(meta.ui_scale);
    let chart_memory_percent = clamp_chart_memory_percent(meta.chart_memory_percent);
    let core_sort = meta.core_sort;
    let report_valuation_mode = meta.report_valuation_mode;
    let live_scope = meta.live_scope;
    let number_notation = meta.number_notation;
    let confirm_quit = meta.confirm_quit;
    let ai_access = meta.ai_access;
    let hotkeys = meta.hotkeys;
    // Pending only while no core exists: the in-app flow clears the flag on the first save that
    // has a core, in the same pair write that stores the core. A settings.toml that says pending
    // next to a servers.enc WITH cores is a mismatched pair (a copied or partly restored file) on a
    // profile that is not new, and must never switch a stop on for it.
    let newcomer_exit_pending = meta.newcomer_exit_pending && sf.servers.is_empty();
    let mut telegram = sf.telegram;
    dirty |= telegram.adopt_legacy_owner();
    let mut groups = meta.groups.clone();
    dirty |= repair_group_trades(&mut groups);
    let mut meta_servers = meta.servers.clone();
    dirty |= repair_core_trades(&mut meta_servers, &groups);
    // A repaired list is written back so a hand-edited file converges once instead of being
    // re-repaired on every launch. Absent members are NOT a repair — see `core_groups`.
    let mut core_groups = meta.core_groups.clone();
    dirty |= sanitize_core_groups(&mut core_groups);

    let servers: Vec<ServerConfig> = sf
        .servers
        .into_iter()
        .map(|e| runtime_server(e, &meta_servers, &mut next_uid, &mut dirty))
        .collect();

    // Older settings files can name a server group without carrying a matching `[[groups]]` row.
    // Materialize those rows now so every server immediately has durable local manual controls.
    dirty |= super::ensure_server_group_configs(&servers, &mut groups);

    Merged {
        servers,
        groups,
        core_groups,
        language,
        market_mode,
        charts_split_by_core,
        charts_stack_scroll,
        charts_stack_compress,
        chart_stack_height,
        separate_control_zones,
        main_idle_close_secs,
        log_to_file,
        log_retention_days,
        ui_theme_mode,
        ui_scale,
        chart_memory_percent,
        core_sort,
        report_valuation_mode,
        live_scope,
        number_notation,
        confirm_quit,
        ai_access,
        next_uid,
        hotkeys,
        dirty,
        chart_core_remap_needed,
        telegram,
        newcomer_exit_pending,
    }
}

/// Repair every group's trade generation; true when any group changed.
///
/// Every group is repaired, also after an earlier one already changed.
fn repair_group_trades(groups: &mut [GroupConfig]) -> bool {
    let mut changed = false;
    for group in groups {
        if group.trade.repair() {
            changed = true;
        }
    }
    changed
}

/// Seed and repair each core's OWN trade generation; true when any core changed.
///
/// A core's OWN generation is repaired on exactly the same terms as a group's: it feeds the same
/// order path, so a hand-edited or truncated file must not be able to size an order from a
/// non-finite preset just because the values live under a server row instead of a group row.
fn repair_core_trades(meta_servers: &mut [ServerMeta], groups: &[GroupConfig]) -> bool {
    let mut changed = false;
    for server in meta_servers {
        // A core whose switch is on but which carries no generation predates the seeding rule in
        // `set_core_own_trade` — every file written while the flag meant "read the values back out
        // of the core" is in that state. Seed it from its group HERE, once, so no later reader has
        // to decide what an enabled-but-empty core shows: the display and write routes would
        // otherwise disagree about it, and the sync loop would push a generation the toolbar never
        // displayed.
        if server.own_trade_config && server.trade.is_none() {
            server.trade = Some(
                groups
                    .iter()
                    .find(|g| g.name == server.group)
                    .map(|g| g.trade.clone())
                    .unwrap_or_default(),
            );
            changed = true;
        }
        if let Some(trade) = server.trade.as_mut() {
            if trade.repair() {
                changed = true;
            }
        }
    }
    changed
}

/// Build one runtime server from its `servers.enc` entry and its bound metadata.
///
/// A missing uid is issued from `next_uid` and sets `dirty`.
fn runtime_server(
    e: ServerEntry,
    meta_servers: &[ServerMeta],
    next_uid: &mut UidCounter,
    dirty: &mut bool,
) -> ServerConfig {
    // Bind metadata by uid, or by name for an older file.
    let m = if e.uid != 0 {
        meta_servers.iter().find(|m| m.uid == e.uid)
    } else {
        meta_servers.iter().find(|m| m.name == e.name)
    };
    // Use the stable uid from the file or issue a fresh one and mark the config dirty.
    let uid = if e.uid != 0 {
        e.uid
    } else {
        *dirty = true;
        next_uid.issue()
    };
    // Same once-only rule the Settings key field applies, through the same function: an
    // older config that predates the field gets its mode from the key it already has,
    // while a stored choice outranks the key it was seeded from.
    let transport = servers::seeded_transport(m.and_then(|m| m.transport), e.key.expose());
    ServerConfig {
        // Runtime CoreId equals the stable uid, NOT a position, so it survives server
        // additions/removals/reordering without recreating windows, subscriptions, or layout.
        id: uid,
        uid,
        name: e.name,
        active: m.map(|m| m.active).unwrap_or(true),
        feed: m.map(|m| m.feed).unwrap_or_default(),
        key: e.key,
        replacement_key: e.replacement_key,
        endpoint_override: e.endpoint_override,
        endpoint_to_station: e.endpoint_to_station,
        group: m
            .map(|m| m.group.clone())
            .unwrap_or_else(servers::default_group),
        market: m
            .map(|m| m.market.clone())
            .unwrap_or_else(servers::default_market),
        color: m.map(|m| m.color).unwrap_or_else(servers::default_color),
        synthetic: false,
        chart_bundle: m.map(|m| m.chart_bundle.clone()).unwrap_or_default(),
        default_alert_strategy: m.map(|m| m.default_alert_strategy).unwrap_or(0),
        own_trade_config: m.is_some_and(|m| m.own_trade_config),
        strat_slots: m.and_then(|m| m.strat_slots.clone()),
        manual_strategy: m.and_then(|m| m.manual_strategy.clone()),
        trade: m.and_then(|m| m.trade.clone()),
        transport,
        workspace_membership: m.map(|m| m.workspace_membership).unwrap_or_default(),
        total_mode: m.map(|m| m.total_mode).unwrap_or_default(),
    }
}

/// Convert runtime configuration to the two file formats for writing.
///
/// Server connection keys go to `ServersFile`; server metadata, server-group settings, saved core
/// groups, and presentation preferences go to `SettingsFile`. Saved core groups are copied as
/// supplied because the caller owns sanitizing the runtime list before persistence.
/// The retired `ui_density` and `ui_font_delta` keys, and the retired per-core window checkbox,
/// are never written: a file that still carries them loses them on its next save.
#[allow(clippy::too_many_arguments)]
pub fn split(
    servers: &[ServerConfig],
    groups: &[GroupConfig],
    core_groups: &[CoreGroup],
    language: Language,
    market_mode: MarketDataMode,
    charts_split_by_core: bool,
    charts_stack_scroll: bool,
    charts_stack_compress: bool,
    chart_stack_height: u16,
    separate_control_zones: bool,
    main_idle_close_secs: u32,
    log_to_file: bool,
    log_retention_days: u32,
    ui_theme_mode: UiThemeMode,
    ui_scale: f32,
    chart_memory_percent: u16,
    core_sort: CoreSortMode,
    report_valuation_mode: ValuationMode,
    live_scope: LiveScope,
    number_notation: Notation,
    confirm_quit: bool,
    ai_access: &AiAccessConfig,
    next_uid: u64,
    telegram: TelegramConfig,
) -> (ServersFile, SettingsFile) {
    let sf = ServersFile {
        servers: servers.iter().map(ServerEntry::of).collect(),
        telegram,
    };
    let meta = SettingsFile {
        version: SCHEMA_VERSION,
        language,
        market_mode,
        charts_split_by_core,
        charts_stack_scroll,
        charts_stack_compress,
        chart_stack_height: clamp_chart_stack_height(chart_stack_height),
        separate_control_zones,
        main_idle_close_secs,
        log_to_file,
        log_retention_days,
        ui_theme_mode,
        ui_scale,
        chart_memory_percent: clamp_chart_memory_percent(chart_memory_percent),
        // Legacy field: since v13 it lives in hotkeys.toml and is not serialized in settings.toml.
        hotkeys: HotkeysConfig::default(),
        groups: groups.to_vec(),
        core_groups: core_groups.to_vec(),
        core_sort,
        report_valuation_mode,
        live_scope,
        number_notation,
        confirm_quit,
        ai_access: ai_access.clone(),
        // Not a split argument: only `AppConfig::split_files` knows it, and sets it there; the
        // structural signature compares settings without it, as it should.
        newcomer_exit_pending: false,
        next_uid,
        servers: servers
            .iter()
            .map(|s| ServerMeta {
                uid: s.uid,
                name: s.name.clone(),
                active: s.active,
                feed: s.feed,
                group: s.group.clone(),
                market: s.market.clone(),
                color: s.color,
                chart_bundle: s.chart_bundle.clone(),
                default_alert_strategy: s.default_alert_strategy,
                own_trade_config: s.own_trade_config,
                strat_slots: s.strat_slots.clone(),
                manual_strategy: s.manual_strategy.clone(),
                trade: s.trade.clone(),
                transport: s.transport,
                workspace_membership: s.workspace_membership,
                total_mode: s.total_mode,
            })
            .collect(),
    };
    (sf, meta)
}

/// Assign stable ids to servers with `uid == 0` and advance the durable counter.
///
/// The existing maximum supports a zero persisted counter. The raise happens even when no server
/// needs a uid so the counter catches up with configured identities before it is persisted.
pub fn ensure_uids(servers: &mut [ServerConfig], counter: &mut UidCounter) {
    let highest = servers.iter().map(|s| s.uid).max().unwrap_or(0);
    counter.raise_to(highest + 1);
    for s in servers.iter_mut() {
        if s.uid == 0 {
            let uid = counter.issue();
            s.uid = uid;
            // Keep runtime CoreId equal to uid before reconcile; otherwise layout/session
            // state and reports.sqlite would refer to different identities until restart.
            s.id = uid;
        }
    }
}

/// Seed a counter from the persisted value, both config-file maxima, and `uid_floor`.
///
/// `None` leaves the config-derived seed unchanged. See `SettingsFile::next_uid` for the
/// persistence boundary and [`UidCounter`] for the floor's guarantee.
fn next_free_uid(sf: &ServersFile, meta: &SettingsFile, uid_floor: Option<u64>) -> UidCounter {
    let from_entries = sf.servers.iter().map(|e| e.uid).max().unwrap_or(0);
    let from_meta = meta.servers.iter().map(|m| m.uid).max().unwrap_or(0);
    UidCounter::new(
        meta.next_uid.max(from_entries.max(from_meta) + 1),
        uid_floor,
    )
}

#[cfg(test)]
mod uid_tests;

#[cfg(test)]
/// Repairs `merge` must apply to values coming off disk.
mod tests;
