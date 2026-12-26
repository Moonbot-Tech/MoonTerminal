//! Settings window, ported from egui's `src/settings/*` and `window/settings_window.rs`.
//! The separate OS window gives draft-backed tabs a live `Backend.preview`; closing the window
//! discards unsaved changes, while the Storage tab applies its separately persisted settings
//! immediately.
//! Save writes to disk through `AppConfig::save`; the shared daily scheduler independently owns
//! recovery copies in `backups/settings/`.
//!
//! The window is split into pages like the egui original. Six strip buttons reach them:
//! Connections, Telegram, Station, Hotkeys, Interface, and General. Interface and General each
//! open an inner switch over the pages that used to be their own buttons. This module owns the
//! `SettingsView` state and `open`; tab state and `impl SettingsView` blocks live in submodules.
//! [`render`] owns the tab bar, header, body, and Save footer, [`apply`] owns persistence and
//! activation, and [`common`] provides the shared UI and draft-binding helpers re-exported below.

pub(crate) mod ai_access;
mod apply;
mod badges;
mod common;
pub(crate) mod connections;
mod frame;
mod general;
mod hotkeys;
mod import_preview;
mod interface;
#[cfg(test)]
mod layout_probe;
mod lines;
mod nav;
mod render;
mod security;
mod share;
mod sound_folder;
mod station_mcp;
mod storage;
pub(crate) use storage::tape_weights;
pub(crate) use storage::trades_cleanup_startup;
/// Open for the core move window, which takes the station form's address parser and progress
/// log; the tab's own items keep their narrower visibility.
pub(crate) mod telegram;
mod trade_sounds;

use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use gpui::*;
use moon_ui::{
    IndexPath, MoonBackgroundPolicy, MoonCheckbox, MoonInputEvent, MoonInputState, MoonSelectEvent,
    MoonSelectItem, MoonSelectState, MoonSliderState, Root,
};
use rust_i18n::t;

use crate::Backend;
use crate::controls::language_picker::{LanguageState, language_state};
use crate::media::icons::IconSet;
use moon_core::config::{AppConfig, CoreSortMode, GroupConfig, LiveScope, Notation, UiThemeMode};
use moon_core::db::valuation::ValuationMode;
use moon_core::market::MarketDataMode;
use moon_core::session::CoreId;

use badges::BadgesEd;
use common::{color_row, draft_color, draft_slider, open_folder};
use connections::ConnRow;
use interface::Iface;
use lines::Lines;

const SETTINGS_HEADER_H: f32 = 30.0;

/// One Settings page, in navigation order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Tab {
    Cores,
    AiAccess,
    TgBot,
    TgNotify,
    TgMessages,
    TgCore,
    StOverview,
    StCores,
    StTape,
    StMaint,
    Appearance,
    Lines,
    Badges,
    Hotkeys,
    General,
    Security,
    Storage,
    Sounds,
}

impl Tab {
    /// Every page in navigation order.
    pub(crate) const ALL: [Tab; 18] = [
        Tab::Cores,
        Tab::AiAccess,
        Tab::TgBot,
        Tab::TgNotify,
        Tab::TgMessages,
        Tab::TgCore,
        Tab::StOverview,
        Tab::StCores,
        Tab::StTape,
        Tab::StMaint,
        Tab::Appearance,
        Tab::Lines,
        Tab::Badges,
        Tab::Hotkeys,
        Tab::General,
        Tab::Security,
        Tab::Storage,
        Tab::Sounds,
    ];

    /// Stable, untranslated page id used for element ids.
    fn id(self) -> &'static str {
        match self {
            Tab::Cores => "cores",
            Tab::AiAccess => "ai-access",
            Tab::TgBot => "tg-bot",
            Tab::TgNotify => "tg-notify",
            Tab::TgMessages => "tg-msg",
            Tab::TgCore => "tg-core",
            Tab::StOverview => "st-over",
            Tab::StCores => "st-cores",
            Tab::StTape => "st-tape",
            Tab::StMaint => "st-maint",
            Tab::Appearance => "appearance",
            Tab::Lines => "lines",
            Tab::Badges => "badges",
            Tab::Hotkeys => "hotkeys",
            Tab::General => "general",
            Tab::Security => "security",
            Tab::Storage => "storage",
            Tab::Sounds => "sounds",
        }
    }

    /// Localized page name.
    fn title(self) -> String {
        match self {
            Tab::Cores => t!("settings.page.cores.title"),
            Tab::AiAccess => t!("ai_access.title"),
            Tab::TgBot => t!("settings.page.tg_bot.title"),
            Tab::TgNotify => t!("settings.page.tg_notify.title"),
            Tab::TgMessages => t!("settings.page.tg_msg.title"),
            Tab::TgCore => t!("settings.page.tg_core.title"),
            Tab::StOverview => t!("settings.page.st_over.title"),
            Tab::StCores => t!("settings.page.st_cores.title"),
            Tab::StTape => t!("settings.page.st_tape.title"),
            Tab::StMaint => t!("settings.page.st_maint.title"),
            Tab::Appearance => t!("settings.page.appearance.title"),
            Tab::Lines => t!("settings.page.lines.title"),
            Tab::Badges => t!("settings.page.badges.title"),
            Tab::Hotkeys => t!("settings.page.hotkeys.title"),
            Tab::General => t!("settings.page.general.title"),
            Tab::Security => t!("settings.page.security.title"),
            Tab::Storage => t!("settings.page.storage.title"),
            Tab::Sounds => t!("settings.page.sounds.title"),
        }
        .to_string()
    }

    /// Localized one-line page description.
    fn desc(self) -> String {
        match self {
            Tab::Cores => t!("settings.page.cores.desc"),
            Tab::AiAccess => t!("ai_access.read_only"),
            Tab::TgBot => t!("settings.page.tg_bot.desc"),
            Tab::TgNotify => t!("settings.page.tg_notify.desc"),
            Tab::TgMessages => t!("settings.page.tg_msg.desc"),
            Tab::TgCore => t!("settings.page.tg_core.desc"),
            Tab::StOverview => t!("settings.page.st_over.desc"),
            Tab::StCores => t!("settings.page.st_cores.desc"),
            Tab::StTape => t!("settings.page.st_tape.desc"),
            Tab::StMaint => t!("settings.page.st_maint.desc"),
            Tab::Appearance => t!("settings.page.appearance.desc"),
            Tab::Lines => t!("settings.page.lines.desc"),
            Tab::Badges => t!("settings.page.badges.desc"),
            Tab::Hotkeys => t!("settings.page.hotkeys.desc"),
            Tab::General => t!("settings.page.general.desc"),
            Tab::Security => t!("settings.page.security.desc"),
            Tab::Storage => t!("settings.page.storage.desc"),
            Tab::Sounds => t!("settings.page.sounds.desc"),
        }
        .to_string()
    }

    /// Localized search keywords, lowercase and space-separated.
    fn keywords(self) -> String {
        match self {
            Tab::Cores => t!("settings.page.cores.keywords"),
            Tab::AiAccess => t!("ai_access.keywords"),
            Tab::TgBot => t!("settings.page.tg_bot.keywords"),
            Tab::TgNotify => t!("settings.page.tg_notify.keywords"),
            Tab::TgMessages => t!("settings.page.tg_msg.keywords"),
            Tab::TgCore => t!("settings.page.tg_core.keywords"),
            Tab::StOverview => t!("settings.page.st_over.keywords"),
            Tab::StCores => t!("settings.page.st_cores.keywords"),
            Tab::StTape => t!("settings.page.st_tape.keywords"),
            Tab::StMaint => t!("settings.page.st_maint.keywords"),
            Tab::Appearance => t!("settings.page.appearance.keywords"),
            Tab::Lines => t!("settings.page.lines.keywords"),
            Tab::Badges => t!("settings.page.badges.keywords"),
            Tab::Hotkeys => t!("settings.page.hotkeys.keywords"),
            Tab::General => t!("settings.page.general.keywords"),
            Tab::Security => t!("settings.page.security.keywords"),
            Tab::Storage => t!("settings.page.storage.keywords"),
            Tab::Sounds => t!("settings.page.sounds.keywords"),
        }
        .to_string()
    }

    /// Navigation group the page is listed under.
    fn group(self) -> NavGroup {
        match self {
            Tab::Cores | Tab::AiAccess => NavGroup::Connections,
            Tab::TgBot | Tab::TgNotify | Tab::TgMessages | Tab::TgCore => NavGroup::Telegram,
            Tab::StOverview | Tab::StCores | Tab::StTape | Tab::StMaint => NavGroup::Station,
            Tab::Appearance | Tab::Lines | Tab::Badges => NavGroup::Appearance,
            Tab::Hotkeys => NavGroup::Control,
            Tab::General | Tab::Security | Tab::Storage | Tab::Sounds => NavGroup::Common,
        }
    }

    /// How an edit on this page takes effect.
    ///
    /// Args:
    ///     station: Whether the Telegram bot runs on a known station.
    pub(crate) fn save_mode(self, station: bool) -> SaveMode {
        match self {
            // TgCore's settings live in the core itself, not in the terminal's config.
            Tab::StOverview | Tab::StCores | Tab::StTape | Tab::StMaint | Tab::TgCore => {
                SaveMode::Remote
            }
            Tab::TgBot | Tab::TgMessages | Tab::TgNotify if station => SaveMode::Remote,
            // While the station is the chosen way, the page itself says Remote.
            Tab::AiAccess | Tab::Storage | Tab::Sounds | Tab::TgNotify => SaveMode::Live,
            Tab::Cores
            | Tab::Appearance
            | Tab::Lines
            | Tab::Badges
            | Tab::Hotkeys
            | Tab::General
            | Tab::Security
            | Tab::TgBot
            | Tab::TgMessages => SaveMode::Draft,
        }
    }
}

/// Heading a run of pages in the navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NavGroup {
    Connections,
    Telegram,
    Station,
    Appearance,
    Control,
    Common,
}

impl NavGroup {
    /// Every group in navigation order.
    pub(crate) const ALL: [NavGroup; 6] = [
        NavGroup::Connections,
        NavGroup::Telegram,
        NavGroup::Station,
        NavGroup::Appearance,
        NavGroup::Control,
        NavGroup::Common,
    ];

    /// Localized group heading.
    fn title(self) -> String {
        match self {
            NavGroup::Connections => t!("settings.nav.group.connections"),
            NavGroup::Telegram => t!("settings.nav.group.telegram"),
            NavGroup::Station => t!("settings.nav.group.station"),
            NavGroup::Appearance => t!("settings.nav.group.appearance"),
            NavGroup::Control => t!("settings.nav.group.control"),
            NavGroup::Common => t!("settings.nav.group.common"),
        }
        .to_string()
    }
}

/// How an edit on a page takes effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SaveMode {
    /// Kept in the draft until Save.
    Draft,
    /// Written as soon as it is made.
    Live,
    /// Sent to the station by the page's own action.
    Remote,
}

/// A set of pages, one bit per [`Tab`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TabSet(u32);

impl TabSet {
    fn bit(tab: Tab) -> u32 {
        1 << Tab::ALL.iter().position(|t| *t == tab).unwrap_or(0)
    }

    pub(crate) fn insert(&mut self, tab: Tab) {
        self.0 |= Self::bit(tab);
    }

    pub(crate) fn contains(self, tab: Tab) -> bool {
        self.0 & Self::bit(tab) != 0
    }

    pub(crate) fn iter(self) -> impl Iterator<Item = Tab> {
        Tab::ALL.into_iter().filter(move |t| self.contains(*t))
    }

    pub(crate) fn len(self) -> usize {
        self.0.count_ones() as usize
    }
}

/// Data-source modes for the Connections tab, paired with stable i18n keys.
/// Labels are localized at the call site through `conn.market_dedup` and `conn.market_percore`.
const MODE_LABELS: [(&str, MarketDataMode); 2] = [
    ("conn.market_dedup", MarketDataMode::Dedup),
    ("conn.market_percore", MarketDataMode::PerCore),
];

/// Labels and values for the quote-money conversion selector, historical first: it is the default
/// and the one almost every user should keep.
const VALUATION_LABELS: [(&str, ValuationMode); 2] = [
    (
        "general.valuation_mode.historical",
        ValuationMode::Historical,
    ),
    ("general.valuation_mode.current", ValuationMode::Current),
];

/// Labels and values for the Live-scope selector (#688), the application-wide default first.
const LIVE_SCOPE_LABELS: [(&str, LiveScope); 2] = [
    ("general.live_scope.all", LiveScope::AllCharts),
    ("general.live_scope.each", LiveScope::EachChart),
];

/// Labels and values for the number-notation selector, MoonBot's spelling first: it is the
/// default (#1390).
const NOTATION_LABELS: [(&str, Notation); 2] = [
    ("general.notation.moonbot", Notation::MoonBot),
    ("general.notation.compact", Notation::Compact),
];

/// Dropdown items for the number-notation selector, each captioned with what it prints.
///
/// The example is FORMATTED, not written into the dictionary: printed through the same function
/// every surface uses, it cannot show a spelling the terminal does not produce, and the locale
/// files stay free of glyphs (`locales/README.md`).
fn notation_items() -> Vec<MoonSelectItem<Notation>> {
    use moon_core::util::fmt::{Form, short_in};
    NOTATION_LABELS
        .iter()
        .map(|(key, notation)| {
            let example = [12_345.0, 1_234_567.0]
                .map(|v| short_in(v, Form::Label, *notation))
                .join(" · ");
            MoonSelectItem::new(*notation, format!("{} — {example}", t!(*key)))
        })
        .collect()
}

/// Labels and values for the interface-theme selector, ordered light to dark so the list reads
/// as a brightness ramp rather than as the order the themes happened to be written in, with
/// Obsidian, the second dark theme, after Dark. The experimental colour-role modes follow the
/// reviewed four, as the same light-to-dark pair.
pub(crate) const THEME_MODE_LABELS: [(&str, UiThemeMode); 6] = [
    ("iface.light_theme", UiThemeMode::Light),
    ("iface.graphite_theme", UiThemeMode::Graphite),
    ("iface.dark_theme", UiThemeMode::Dark),
    ("iface.obsidian_theme", UiThemeMode::Obsidian),
    (
        "iface.light_experimental_theme",
        UiThemeMode::LightExperimental,
    ),
    (
        "iface.dark_experimental_theme",
        UiThemeMode::DarkExperimental,
    ),
];

/// Labels and values for the global core-order selector.
const CORE_SORT_LABELS: [(&str, CoreSortMode); 3] = [
    ("conn.core_sort.name", CoreSortMode::Name),
    ("conn.core_sort.added", CoreSortMode::AddedOldest),
    ("conn.core_sort.added_newest", CoreSortMode::AddedNewest),
];

/// Dropdown items for one label table, captioned in the CURRENT locale.
///
/// A select copies its captions into its own state, so they do not follow a later locale switch
/// the way a `t!` call in `render` does: [`SettingsView::captions_sync`] builds them again when
/// the language changes.
fn localized_items<T: Copy>(labels: &[(&str, T)]) -> Vec<MoonSelectItem<T>> {
    labels
        .iter()
        .map(|(key, value)| MoonSelectItem::new(*value, t!(*key).to_string()))
        .collect()
}

/// Footer status represented by an i18n key or a ready-to-display message.
///
/// Keys are resolved during rendering so changing languages cannot leave a cached status in the
/// previous locale. Ready-to-display messages are used for non-localized I/O errors.
pub(crate) enum StatusMsg {
    Key(&'static str),
    Text(String),
}

/// Settings editor whose draft is previewed in the backend and committed only on save.
pub struct SettingsView {
    backend: Entity<Backend>,
    /// Native owner at creation, resolved against live windows for group-local actions.
    owner_id: Option<WindowId>,
    active: Tab,
    /// Navigation search box; its text filters the page list.
    nav_query: Entity<MoonInputState>,
    /// Narrow-window page picker; its items follow [`Self::nav_pick_labels`].
    nav_pick: Entity<MoonSelectState<Tab>>,
    /// Captions the picker was last filled with, so it is refilled only when one changes.
    nav_pick_labels: Vec<String>,
    /// Numbers beside page names, recomputed only when [`Self::last_sig`] moves.
    nav_counts: nav::NavCounts,
    /// Pages whose config fields differ from the saved config; empty while the draft is clean.
    dirty_pages: TabSet,
    /// Per-page signatures of the SAVED config, refreshed only when a Save moves it.
    saved_page_sigs: SavedPageSigs,
    /// Keys of the `hint_row`s whose long help is unfolded. Not persisted.
    more_open: HashSet<&'static str>,
    /// The user chose to close without saving; the next close request goes through.
    close_confirmed: bool,
    // Per-page UI state for the pages rebuilt in phases 3-5. Each page's branch adds fields
    // inside its own struct; these lines stay as they are.
    appearance_ui: interface::AppearanceUi,
    lines_ui: lines::LinesUi,
    badges_ui: badges::BadgesUi,
    general_ui: general::GeneralUi,
    telegram_ui: telegram::TelegramUi,
    storage_ui: storage::StorageUi,
    sounds_ui: trade_sounds::SoundsUi,
    /// "Save and close" sent the station draft and waits for the station's answer to close.
    close_after_station: Option<common::Action>,
    /// Save status as `(message, is_error)`.
    status: Option<(StatusMsg, bool)>,
    iface: Iface,
    lines: Lines,
    /// Detect-type badge editor for the Badges tab; rebuilt after additions and removals.
    badges: BadgesEd,
    /// Per-server editor states for the Connections tab; rebuilt after additions and removals.
    conn: Vec<ConnRow>,
    /// UI-zoom slider for the personal geometry scale in settings.toml.
    ui_zoom: Entity<MoonSliderState>,
    /// Immediate, automatically persisted trade-only loudness slider.
    trade_volume: Entity<MoonSliderState>,
    /// Interface-theme selector for the General tab.
    theme_mode: Entity<MoonSelectState<UiThemeMode>>,
    /// Language selector for the General tab.
    lang: Entity<LanguageState>,
    /// Quote-money conversion selector for the General tab.
    valuation: Entity<MoonSelectState<ValuationMode>>,
    /// Live-scope selector for the General tab's charts section (#688).
    live_scope: Entity<MoonSelectState<LiveScope>>,
    /// Number-notation selector for the General tab's language section (#1390).
    notation: Entity<MoonSelectState<Notation>>,
    /// Data-source selector for the Connections tab.
    mode: Entity<MoonSelectState<MarketDataMode>>,
    /// Order selector shared by every core list on the Connections tab.
    core_sort: Entity<MoonSelectState<CoreSortMode>>,
    /// The language the dropdowns above were last captioned in: [`Self::captions_sync`].
    captions_locale: String,
    /// Active Hotkeys category, matching Moonbot's hotkey pages.
    hotkeys_group: hotkeys::HotkeyGroup,
    /// Hotkeys search box: a command name, a MoonBot name or a key; searches every category.
    hotkeys_query: Entity<MoonInputState>,
    /// The Hotkeys table shows only the rows with a conflict or a bare-key warning.
    hotkeys_conflicts_only: bool,
    /// Hotkeys rows (by row id) whose gesture editor "+ жест" revealed while still unset.
    hotkeys_gesture_open: HashSet<String>,
    /// The built-in combos block on the Hotkeys page is unfolded.
    hotkeys_builtin_open: bool,
    /// Core and `core_config_recv_rev` baseline of an in-flight "pull hotkey layout from core"
    /// request, or `None` when none is pending. The baseline is the revision seen when the pull
    /// was requested; the request is settled once the store's revision has moved past it.
    core_pull: Option<(CoreId, u64)>,
    /// Storage-tab state: `storage.toml` configuration plus a background size/count snapshot.
    storage: storage::StorageEd,
    /// Group-icon cache for the Connections tab.
    icons: IconSet,
    /// Group whose icon picker is open, or `None` when closed; ported from egui's `picking`.
    picking: Option<String>,
    /// Row key of the core whose card the Cores page shows. Re-validated by every rebuild of the
    /// core rows (`rebuild_conn`) and on every frame (`valid_selection`).
    conn_selected: Option<u64>,
    /// The next row key `connections::build_conn` issues in this window: starts at 1 and only goes
    /// up, so a rebuilt row never reuses a deleted row's key (see `build_conn`).
    next_row_key: u64,
    /// Core and captured ownership form of the open server-command context menu.
    core_menu_open: Option<(u64, crate::backend::core_cmds::MenuForm)>,
    /// The watch over the core on this computer whose card is shown.
    local_watch: Option<connections::LocalWatch>,
    /// The backend's count of rows changed outside this window, as the Connections fields last
    /// showed it (`Backend::servers_changed_outside`).
    servers_changed_seen: u64,
    /// Signature of data consumed by Settings: draft/configuration fields plus session statuses.
    last_sig: u64,
    /// Whether the CONFIG draft differed from the saved config as of the last backend
    /// notification.
    ///
    /// Kept beside [`Self::last_sig`] because it is the SECOND repaint trigger: `settings_sig`
    /// deliberately ignores `transport` and `chart_bundle`, so a keystroke in the Charts field or
    /// a pick in the Proto dropdown moves this flag while leaving that signature untouched, and
    /// the footer would never learn about it.
    ///
    /// It carries the CONFIG term ONLY, and the observer below is its ONLY writer. The footer
    /// combines it with the pending-password term locally and writes nothing back: a field
    /// written under one definition and compared under another masks exactly the transitions it
    /// exists to catch. Reading it in `render` rather than recomputing also keeps `draft_sig`
    /// off the render path, where 56 servers would be serialized twice per frame.
    draft_dirty: bool,
    /// Last valid Main auto-close timeout retained for this Settings session.
    ///
    /// Disabling the checkbox writes zero to the draft; re-enabling restores this value instead
    /// of the 120-second default. Zero means no value has been retained, so `IDLE_DEFAULT_SECS` is
    /// used. `Cell` lets `general_tab(&self)` update it while rendering.
    idle_last_secs: std::cell::Cell<u32>,
    /// Open MoonBot settings import preview, or `None` when closed; see [`import_preview`].
    import: Option<import_preview::ImportState>,
    /// Launch and `servers.enc` password editors on the General tab; see [`security`].
    security: security::SecurityEd,
    /// Telegram tab editor; see [`telegram`].
    telegram: telegram::TelegramEd,
    mcp: station_mcp::McpEd,
    /// AI access through this computer; see [`ai_access`].
    ai: ai_access::AiPage,
}

impl SettingsView {
    /// Builds the shared draft-backed checkbox used by the Lines, Connections, and General tabs.
    ///
    /// The supplied value initializes the control. On change, `apply` updates `Backend.preview`;
    /// the backend and view are notified only when the setter reports a change. The caller adds
    /// the label and size to the returned base `MoonCheckbox`.
    pub(super) fn draft_checkbox(
        &self,
        cx: &Context<Self>,
        id: impl Into<SharedString>,
        init: bool,
        apply: impl Fn(&mut AppConfig, bool) -> bool + 'static,
    ) -> MoonCheckbox {
        MoonCheckbox::new(id.into())
            .checked(init)
            .on_change(cx.listener(move |this, ch: &bool, _w, cx| {
                let v = *ch;
                let changed = this.backend.update(cx, |b, bcx| {
                    let mut changed = false;
                    if let Some(p) = b.preview.as_mut()
                        && apply(p, v)
                    {
                        bcx.notify();
                        changed = true;
                    }
                    changed
                });
                if changed {
                    cx.notify();
                }
            }))
    }

    /// Build Settings window state and synchronized selectors from the current draft.
    ///
    /// Args:
    ///     backend: Application backend that owns the settings draft and live session state.
    ///     owner_id: Group or detached window that owns this Settings session.
    ///     tab: Initial page.
    ///     window: Newly opened Settings window.
    ///     cx: Application context used to create controls and subscriptions.
    ///
    /// Returns:
    ///     Fully initialized Settings state with a retained Connections virtual-list scroll handle.
    fn new(
        backend: Entity<Backend>,
        owner_id: Option<WindowId>,
        tab: Tab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let iface = interface::build(&backend, window, cx);
        let lines = lines::build(&backend, window, cx);
        let badges = badges::build(&backend, window, cx);
        let mut next_row_key = 1;
        let conn = connections::build_conn(&backend, &mut next_row_key, window, cx);
        let security_ed = security::build(&backend, window, cx);
        let telegram_ed = telegram::build(&backend, window, cx);
        let mcp = station_mcp::McpEd::new(window, cx);
        let ai = ai_access::AiPage::new(window, cx);

        // The zoom slider reinstalls the draft theme only on release; dragging keeps its percentage caption live.
        let ui_zoom = general::build_zoom(&backend, cx);
        let draft = {
            let b = backend.read(cx);
            b.preview.as_ref().unwrap_or(&b.config).clone()
        };
        let appearance_ui = interface::AppearanceUi::init(&backend, cx);
        let lines_ui = lines::LinesUi::init(&draft, window, cx);
        let general_ui = general::GeneralUi::init(&draft, window, cx);
        let storage_ed = storage::build();
        let storage_ui = storage::StorageUi::init(&storage_ed.cfg, window, cx);
        let trade_volume = trade_sounds::build_volume(&backend, cx);

        // Persist the Settings window position and size in layout so it reopens in the same place.
        // The debounced persistence loop drains `layout_dirty`, as it does for Strategies/Assets.
        cx.observe_window_bounds(window, |this, window, cx| {
            let geom = crate::window::windowing::window_geom_rect(window, cx);
            this.backend.update(cx, |b, _| {
                let geom = geom.keeping_display_of(b.layout.settings_window);
                if b.layout.settings_window != Some(geom) {
                    b.layout.settings_window = Some(geom);
                    b.layout_dirty = true;
                }
            });
        })
        .detach();

        // Initialize the language dropdown, ported from egui's ComboBox, from the current draft.
        let (cur_lang, cur_mode, cur_core_sort, cur_valuation, cur_theme_mode, cur_live_scope) = {
            let b = backend.read(cx);
            let d = b.preview.as_ref().unwrap_or(&b.config);
            (
                d.language,
                d.market_mode,
                d.core_sort,
                d.report_valuation_mode,
                d.ui_theme_mode,
                d.live_scope,
            )
        };

        // Interface theme. Unlike every other selector here it is consumed LIVE from the draft:
        // the palette is installed on change and rolls back with the draft if Settings closes
        // unsaved, which is what makes picking a theme feel like previewing one.
        let theme_mode_items = localized_items(&THEME_MODE_LABELS);
        let theme_mode_idx = THEME_MODE_LABELS
            .iter()
            .position(|(_, m)| *m == cur_theme_mode)
            .unwrap_or(0);
        let theme_mode = cx.new(|cx| {
            MoonSelectState::new(
                theme_mode_items,
                Some(IndexPath::new(theme_mode_idx)),
                window,
                cx,
            )
        });
        // `subscribe_in` rather than `subscribe`: the per-mode colour editors below need a
        // `&mut Window` to be rebuilt, and a plain subscription does not carry one.
        cx.subscribe_in(
            &theme_mode,
            window,
            |this, _e, ev: &MoonSelectEvent<UiThemeMode>, window, cx| {
                let MoonSelectEvent::Confirm(Some(mode)) = ev else {
                    return;
                };
                let mode = *mode;
                let changed = this.backend.update(cx, |b, bcx| {
                    let Some(p) = b.preview.as_mut() else {
                        return false;
                    };
                    if p.ui_theme_mode == mode {
                        return false;
                    }
                    p.ui_theme_mode = mode;
                    crate::install_moon_theme_for_config(p, bcx);
                    bcx.notify();
                    true
                });
                if changed {
                    // The per-mode editors hold a SNAPSHOT of the variant that was live when
                    // their widgets were built: a slider or colour picker keeps its own state
                    // entity and does not re-read the draft on render. The write side resolves
                    // the mode live, so leaving those snapshots in place would show one
                    // variant's numbers while the next edit wrote them into the other. Rebuild
                    // them here, exactly as paste and import already do.
                    this.iface = interface::build(&this.backend, window, cx);
                    this.lines = lines::build(&this.backend, window, cx);
                    this.badges = badges::build(&this.backend, window, cx);
                    cx.notify();
                }
            },
        )
        .detach();
        let picked = |this: &mut Self, language, cx: &mut Context<Self>| {
            this.backend.update(cx, |b, bcx| {
                if let Some(p) = b.preview.as_mut() {
                    p.language = language;
                    bcx.notify();
                }
            });
        };
        let lang = language_state(cur_lang, picked, window, cx);

        // Quote-money conversion. It lives here rather than on the Report or Analytics toolbars
        // because it is an expert setting almost nobody should touch: the default answers "what was
        // this trade worth when it closed", which is the right question for nearly every user.
        let valuation_items = localized_items(&VALUATION_LABELS);
        let valuation_idx = VALUATION_LABELS
            .iter()
            .position(|(_, m)| *m == cur_valuation)
            .unwrap_or(0);
        let valuation = cx.new(|cx| {
            MoonSelectState::new(
                valuation_items,
                Some(IndexPath::new(valuation_idx)),
                window,
                cx,
            )
        });
        cx.subscribe(
            &valuation,
            |this, _e, ev: &MoonSelectEvent<ValuationMode>, cx| {
                if let MoonSelectEvent::Confirm(Some(mode)) = ev {
                    let mode = *mode;
                    this.backend.update(cx, |b, bcx| {
                        if let Some(p) = b.preview.as_mut() {
                            p.report_valuation_mode = mode;
                            bcx.notify();
                        }
                    });
                }
            },
        )
        .detach();

        // Live scope (#688). Consumed live from the draft by every chart, like the book-zone pan,
        // and rolled back with the draft if Settings closes unsaved.
        let live_scope_items = localized_items(&LIVE_SCOPE_LABELS);
        let live_scope_idx = LIVE_SCOPE_LABELS
            .iter()
            .position(|(_, s)| *s == cur_live_scope)
            .unwrap_or(0);
        let live_scope = cx.new(|cx| {
            MoonSelectState::new(
                live_scope_items,
                Some(IndexPath::new(live_scope_idx)),
                window,
                cx,
            )
        });
        cx.subscribe(
            &live_scope,
            |this, _e, ev: &MoonSelectEvent<LiveScope>, cx| {
                if let MoonSelectEvent::Confirm(Some(scope)) = ev {
                    let scope = *scope;
                    this.backend.update(cx, |b, bcx| {
                        if let Some(p) = b.preview.as_mut() {
                            p.live_scope = scope;
                            bcx.notify();
                        }
                    });
                }
            },
        )
        .detach();

        // Number notation (#1390). Written to the draft only: the process-wide copy every surface
        // prints with moves on Save (`apply_settings`), so an unsaved pick previews nothing outside
        // the dropdown's own captions, which show each spelling already.
        let cur_notation = {
            let b = backend.read(cx);
            b.preview.as_ref().unwrap_or(&b.config).number_notation
        };
        let notation_idx = NOTATION_LABELS
            .iter()
            .position(|(_, n)| *n == cur_notation)
            .unwrap_or(0);
        let notation = cx.new(|cx| {
            MoonSelectState::new(
                notation_items(),
                Some(IndexPath::new(notation_idx)),
                window,
                cx,
            )
        });
        cx.subscribe(&notation, |this, _e, ev: &MoonSelectEvent<Notation>, cx| {
            if let MoonSelectEvent::Confirm(Some(picked)) = ev {
                let picked = *picked;
                this.backend.update(cx, |b, bcx| {
                    if let Some(p) = b.preview.as_mut() {
                        p.number_notation = picked;
                        bcx.notify();
                    }
                });
            }
        })
        .detach();

        // Build the data-source dropdown, ported from egui's ComboBox.
        let mode_items = localized_items(&MODE_LABELS);
        let mode_idx = MODE_LABELS
            .iter()
            .position(|(_, m)| *m == cur_mode)
            .unwrap_or(0);
        let mode = cx
            .new(|cx| MoonSelectState::new(mode_items, Some(IndexPath::new(mode_idx)), window, cx));
        cx.subscribe(
            &mode,
            |this, _e, ev: &MoonSelectEvent<MarketDataMode>, cx| {
                if let MoonSelectEvent::Confirm(Some(mode)) = ev {
                    let mode = *mode;
                    this.backend.update(cx, |b, bcx| {
                        if let Some(p) = b.preview.as_mut() {
                            p.market_mode = mode;
                            bcx.notify();
                        }
                    });
                }
            },
        )
        .detach();

        // One order mode controls every core list.
        let core_sort_items = localized_items(&CORE_SORT_LABELS);
        let core_sort_idx = CORE_SORT_LABELS
            .iter()
            .position(|(_, m)| *m == cur_core_sort)
            .unwrap_or(0);
        let core_sort = cx.new(|cx| {
            MoonSelectState::new(
                core_sort_items,
                Some(IndexPath::new(core_sort_idx)),
                window,
                cx,
            )
        });
        cx.subscribe(
            &core_sort,
            |this, _e, ev: &MoonSelectEvent<CoreSortMode>, cx| {
                if let MoonSelectEvent::Confirm(Some(mode)) = ev {
                    let mode = *mode;
                    this.backend.update(cx, |b, bcx| {
                        if let Some(p) = b.preview.as_mut() {
                            p.core_sort = mode;
                            bcx.notify();
                        }
                    });
                }
            },
        )
        .detach();

        let nav_query = cx.new(|cx| MoonInputState::new(window, cx));
        cx.subscribe(&nav_query, |_, _, ev: &MoonInputEvent, cx| {
            if matches!(ev, MoonInputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        let hotkeys_query = cx.new(|cx| MoonInputState::new(window, cx));
        cx.subscribe(&hotkeys_query, |_, _, ev: &MoonInputEvent, cx| {
            if matches!(ev, MoonInputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        let nav_pick = cx.new(|cx| {
            let mut state = MoonSelectState::new(Vec::new(), None, window, cx);
            state.set_selected_value(&tab);
            state
        });
        cx.subscribe(&nav_pick, |this, _, ev: &MoonSelectEvent<Tab>, cx| {
            if let MoonSelectEvent::Confirm(Some(tab)) = ev {
                this.show_page(*tab, cx);
            }
        })
        .detach();

        let initial_sig = settings_sig(backend.read(cx));
        let servers_changed_seen = backend.read(cx).servers_changed_outside;
        let initial_counts = nav_counts(backend.read(cx));
        let initial_dirty = backend_dirty(backend.read(cx));
        let initial_saved = SavedPageSigs::of(&backend.read(cx).config);
        let initial_pages = backend_dirty_pages(backend.read(cx), initial_dirty, &initial_saved);
        cx.observe(&backend, |this, backend, cx| {
            if this.mcp.settle(backend.read(cx).station.mcp.as_ref()) {
                cx.notify();
            }
            // The way AI clients go, or the station itself, may have changed.
            this.ai_page_sync(cx);
            let b = backend.read(cx);
            let sig = settings_sig(b);
            // The dirty flag is a SECOND repaint trigger, not a consequence of the first:
            // `settings_sig` skips `transport` and `chart_bundle`, so an edit to either moves
            // only this one and the footer would otherwise keep painting the stale caption.
            // It flips at most once per clean-to-dirty transition, so this costs one repaint,
            // not one per keystroke.
            let dirty = backend_dirty(b);
            let mut changed = false;
            if sig != this.last_sig || dirty != this.draft_dirty {
                if sig != this.last_sig {
                    let diverging = this.nav_counts.station_diverging;
                    this.nav_counts = nav_counts(b);
                    this.nav_counts.station_diverging = diverging;
                }
                this.last_sig = sig;
                this.draft_dirty = dirty;
                changed = true;
            }
            // The station's count moves with the station's answers, not with the draft.
            let diverging = this.station_diverging_count(cx);
            if diverging != this.nav_counts.station_diverging {
                this.nav_counts.station_diverging = diverging;
                changed = true;
            }
            // Per-page dirt is hashed only while the draft is dirty at all, and then on every
            // notify: an edit to a field `settings_sig` skips moves no other trigger.
            // The saved side moves only on Save, so its page signatures are cached and every
            // notify hashes the draft alone.
            this.saved_page_sigs.refresh(&b.config);
            let pages = backend_dirty_pages(b, dirty, &this.saved_page_sigs);
            if pages != this.dirty_pages {
                this.dirty_pages = pages;
                changed = true;
            }
            // A moved core's address or a wizard's new row reaches the draft from outside; the render that sees
            // the count move rebuilds the Connections fields (it has the window they need).
            changed |= b.servers_changed_outside != this.servers_changed_seen;
            if changed {
                cx.notify();
            }
        })
        .detach();

        // Closing with unsaved work asks first; see `SettingsView::should_close`.
        let view = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, app| {
            let _stall = crate::diag::stall::span(crate::diag::stall::StallKind::Close, "settings")
                .with_window(|| window.window_handle().window_id().as_u64());
            view.update(app, |this, cx| {
                this.should_close(window, cx, std::rc::Rc::new(|w, _| w.remove_window()))
            })
            .unwrap_or(true)
        });

        // Dropping the window view discards the draft and restores the saved theme, cancelling
        // unsaved live-preview changes as in the egui implementation.
        cx.on_release(|this, app| {
            let _stall =
                crate::diag::stall::span(crate::diag::stall::StallKind::Close, "settings:release");
            this.backend.update(app, |b, cx| {
                crate::install_moon_theme_for_config(&b.config, cx);
                b.preview = None;
                b.settings_window = None;
                cx.notify();
            });
        })
        .detach();
        Self {
            backend,
            owner_id,
            active: tab,
            nav_query,
            nav_pick,
            nav_pick_labels: Vec::new(),
            nav_counts: initial_counts,
            status: None,
            iface,
            lines,
            badges,
            conn,
            next_row_key,
            ui_zoom,
            trade_volume,
            theme_mode,
            lang,
            valuation,
            live_scope,
            notation,
            mode,
            core_sort,
            captions_locale: rust_i18n::locale().to_string(),
            hotkeys_group: hotkeys::HotkeyGroup::Presets,
            hotkeys_query,
            hotkeys_conflicts_only: false,
            hotkeys_gesture_open: HashSet::new(),
            hotkeys_builtin_open: false,
            core_pull: None,
            storage: storage_ed,
            icons: IconSet::discover(),
            picking: None,
            conn_selected: None,
            core_menu_open: None,
            local_watch: None,
            servers_changed_seen,
            last_sig: initial_sig,
            draft_dirty: initial_dirty,
            dirty_pages: initial_pages,
            saved_page_sigs: initial_saved,
            more_open: HashSet::new(),
            close_confirmed: false,
            appearance_ui,
            lines_ui,
            badges_ui: Default::default(),
            general_ui,
            telegram_ui: Default::default(),
            storage_ui,
            sounds_ui: Default::default(),
            close_after_station: None,
            idle_last_secs: std::cell::Cell::new(0),
            import: None,
            security: security_ed,
            telegram: telegram_ed,
            mcp,
            ai,
        }
    }
}

/// Hash settings whose changes require refreshing the open window's editor state.
///
/// Args:
///     b: Backend containing the active draft or saved configuration and live session state.
///
/// Returns:
///     A signature for configuration and status inputs that affect Settings rendering.
fn settings_sig(b: &Backend) -> u64 {
    let cfg = b.preview.as_ref().unwrap_or(&b.config);
    let mut h = DefaultHasher::new();

    b.quiet_sleeping.hash(&mut h);
    cfg.language.code().hash(&mut h);
    cfg.market_mode.code().hash(&mut h);
    cfg.core_sort.hash(&mut h);
    cfg.report_valuation_mode.hash(&mut h);
    cfg.live_scope.hash(&mut h);
    cfg.number_notation.hash(&mut h);
    cfg.confirm_quit.hash(&mut h);
    cfg.charts_split_by_core.hash(&mut h);
    cfg.charts_stack_scroll.hash(&mut h);
    cfg.charts_stack_compress.hash(&mut h);
    cfg.chart_stack_height.hash(&mut h);
    cfg.log_to_file.hash(&mut h);
    cfg.log_retention_days.hash(&mut h);
    cfg.ui_theme_mode.hash(&mut h);
    cfg.ui_scale.to_bits().hash(&mut h);
    cfg.hotkeys.hash(&mut h);
    format!("{:?}", cfg.theme).hash(&mut h);
    format!("{:?}", cfg.orders).hash(&mut h);
    format!("{:?}", cfg.badges).hash(&mut h);

    cfg.servers.len().hash(&mut h);
    for s in &cfg.servers {
        s.id.hash(&mut h);
        s.uid.hash(&mut h);
        s.name.hash(&mut h);
        s.active.hash(&mut h);
        s.feed.orders.hash(&mut h);
        s.feed.detects.hash(&mut h);
        s.feed.reports.hash(&mut h);
        s.feed.balance.hash(&mut h);
        s.feed.strategies.hash(&mut h);
        s.feed.log.hash(&mut h);
        s.feed.alerts.hash(&mut h);
        s.feed.arb.hash(&mut h);
        s.feed.log_delivery.hash(&mut h);
        // Key input and Paste callbacks explicitly refresh draft endpoint cells.
        // Keep secret contents out of this broader settings signature.
        s.key.is_empty().hash(&mut h);
        // A move or an update turns the card's key button off.
        b.key_change_engaged(s)
            .map(|held| std::mem::discriminant(&held))
            .hash(&mut h);
        s.group.hash(&mut h);
        s.market.hash(&mut h);
        s.color.hash(&mut h);
        s.synthetic.hash(&mut h);
    }

    // Token plaintext is never hashed; emptiness plus the non-secret preference fields
    // are enough to repaint the Telegram tab.
    b.telegram.revision.hash(&mut h);
    // The station job's progress lives in the backend (the Station tab).
    b.station.revision.hash(&mut h);
    // AI access and its switch between the station and this terminal, which end on their own.
    b.config.ai_access.enabled.hash(&mut h);
    b.ai_switching().hash(&mut h);
    b.ai_switch_problem().hash(&mut h);
    // So does a key change, and the core card shows how it stands.
    b.key_changes.revision.hash(&mut h);
    // And what is being done with a core on this computer.
    b.local_cores.revision.hash(&mut h);
    cfg.telegram.token.is_empty().hash(&mut h);
    cfg.telegram.authorized_chat_ids.hash(&mut h);
    cfg.telegram.owner_chat_id.hash(&mut h);
    cfg.telegram.chat_access.hash(&mut h);
    cfg.telegram.mini_app_enabled.hash(&mut h);
    cfg.telegram.bot.hash(&mut h);

    cfg.groups.len().hash(&mut h);
    for g in &cfg.groups {
        g.name.hash(&mut h);
        g.active.hash(&mut h);
        g.icon.hash(&mut h);
    }

    // The Connections tab renders a connection VERDICT, not just a status dot, so its repaint
    // signature has to cover every input that verdict reads. Hashing the coarse status alone left
    // the tooltip frozen at an earlier init step for as long as `Stage(..)` held the same value —
    // which is most of a slow startup, exactly when someone is watching it.
    let faults = b.session.fault_map();
    let startups = b.session.startup_map();
    let mut statuses = b.session.status_map().into_iter().collect::<Vec<_>>();
    statuses.sort_by_key(|(id, _)| *id);
    for (id, status) in statuses {
        id.hash(&mut h);
        format!("{status:?}").hash(&mut h);
        // The fault is hashed by the few fields the tooltip turns into words, not by Debug-
        // serialising the whole record: a `ConnFault` carries an entire frozen startup snapshot,
        // and formatting that per core per notify is a string built only to be thrown away.
        if let Some(f) = faults.get(&id) {
            std::mem::discriminant(&f.kind).hash(&mut h);
            f.identity.hash_into(&mut h);
        }
        // Only the fields the tooltip actually shows: hashing the whole snapshot would churn the
        // signature on byte counters that move every poll and change nothing a reader can see.
        if let Some(s) = startups.get(&id) {
            format!("{:?}", s.state).hash(&mut h);
            format!("{:?}", s.current_step).hash(&mut h);
            s.completed_mask.hash(&mut h);
            (s.elapsed_ms / 1000).hash(&mut h);
        }
        if let Some(data) = b.session.store().core(id) {
            data.telegram_rev.hash(&mut h);
            data.telegram_fresh.hash(&mut h);
            // The Cores list's Compact badge: the value, not `sys_rev`, which moves every Ping.
            data.is_compact().hash(&mut h);
        }
    }

    h.finish()
}

/// Feed a serde stream straight into a hasher, so no serialized copy is ever allocated.
///
/// `ServerConfig::key` is a `Secret`, which is `#[serde(transparent)]` over the PLAINTEXT core
/// key (`moon_core::config::secrets`). `serde_json::to_string`/`to_vec` would therefore build a
/// `String` holding every one of the user's Moonbot keys -- unzeroized, once per check. Streaming
/// into the hasher allocates nothing and leaves no plaintext copy behind.
struct HashSink<'a>(&'a mut DefaultHasher);

impl std::io::Write for HashSink<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Hasher::write(self.0, buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Fold one serializable config aggregate into the running signature.
///
/// Serde is what makes this EXHAUSTIVE per struct: a field added to `ServerConfig` or
/// `GroupConfig` joins the signature without anyone remembering to list it here.
///
/// INVARIANT for whoever adds the next field: every type hashed here must have an INFALLIBLE
/// `Serialize`. Today all of them do, so the error branch below is unreachable. It is not
/// merely a fallback if that ever changes: `HashSink` forwards each buffer to the hasher before
/// any error is known, so a mid-stream failure leaves the bytes written so far mixed in, and two
/// configs differing only AFTER the common failure point would hash equal. A fallible field
/// needs a fixed sentinel or a buffered path, not this branch. The one shape that introduces
/// one is a map with non-string or non-finite-float keys.
///
/// KNOWN LIMIT, deliberately not chased: `serde_json` writes a non-finite `f32`/`f64` as `null`
/// rather than failing, so `NaN` and `+Infinity` in the same nested float hash equal. Only a
/// hand-edited TOML can produce one, the effect is confined to this caption, and Save is never
/// gated on the flag -- the scalar floats this function hashes directly go through `to_bits()`
/// and are unaffected.
///
/// Args:
///     h: Running signature sink that receives the serialized bytes.
///     value: Config aggregate to serialize into the signature.
///
/// Returns:
///     Nothing; appends the aggregate's JSON representation to `h`.
fn hash_json<T: serde::Serialize>(h: &mut DefaultHasher, value: &T) {
    if let Err(err) = serde_json::to_writer(HashSink(h), value) {
        err.to_string().hash(h);
    }
}

/// Reduce a config's group list to exactly what a Save would persist.
///
/// `AppConfig::save_impl` runs `ensure_server_group_configs` (add a row for every server group
/// that lacks one) and then `prune_orphan_groups` (drop every row no server references). The net
/// persisted set is therefore one row per DISTINCT server group name, and this restates that in
/// one rule -- restated rather than called because `prune_orphan_groups` is private to
/// `moon_core::config`.
///
/// Doing it on BOTH sides of the comparison is what makes the dirty check answer "would saving
/// change anything?" instead of "do these two structs differ?". Two live failures depend on it:
/// the window seeds its draft through `sync_groups_from_servers`, so an un-normalized compare
/// reads dirty the moment Settings opens; and a group rename typed and then typed back leaves the
/// intermediate row behind in the draft (`connections/tests.rs` proves it survives until save),
/// so a reverted edit would report unsaved changes forever.
///
/// Args:
///     cfg: Saved configuration or live draft to normalize.
///
/// Returns:
///     The group rows a Save would persist for the configuration's current server groups.
fn canonical_groups(cfg: &AppConfig) -> Vec<GroupConfig> {
    let mut names: Vec<&str> = cfg.servers.iter().map(|s| s.group.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    names
        .into_iter()
        .map(|name| {
            cfg.groups
                .iter()
                .find(|g| g.name == name)
                .cloned()
                .unwrap_or_else(|| GroupConfig::new(name))
        })
        .collect()
}

/// Signature of everything a Settings Save would write, for the draft-vs-saved comparison.
///
/// Distinct from [`settings_sig`] beside it, which is a REPAINT gate and is deliberately lossy --
/// it hashes only `key.is_empty()` and skips `transport`, `chart_bundle` and
/// `workspace_membership` entirely, so reusing it here would call a changed core key or a changed
/// transport mode "no changes". Distinct from `AppConfig::structural_sig`, which neutralizes
/// exactly the presentation fields the Connections tab edits.
///
/// Four `AppConfig` fields are deliberately EXCLUDED, named here so the `theme_contract`
/// exhaustiveness test can see them and so a reader knows the omission was a decision:
/// `next_uid` moves only inside `save`, which then writes the same candidate into both the draft
/// and the saved config; `chart_core_remap_needed` is a runtime flag no
/// tab edits; `newcomer_exit_pending` is a first-run seed no tab edits, cleared by the first save
/// that has a core; `ai_access` is never a draft, because its setter (`Backend::change_ai_access`) writes
/// the saved config and the open draft together. Every other field is covered.
///
/// Args:
///     cfg: Saved config or live draft; both sides go through this identically.
///
/// Returns:
///     A signature equal for two configs that would persist the same bytes.
fn draft_sig(cfg: &AppConfig) -> u64 {
    let mut h = DefaultHasher::new();

    hash_json(&mut h, &cfg.servers);
    hash_json(&mut h, &canonical_groups(cfg));
    hash_json(&mut h, &cfg.core_groups);
    hash_json(&mut h, &cfg.hotkeys);
    hash_json(&mut h, &cfg.theme);
    hash_json(&mut h, &cfg.orders);
    hash_json(&mut h, &cfg.badges);
    // Streams the Telegram aggregate, including the token, into the hasher without allocating
    // a plaintext buffer. See [`hash_json`].
    hash_json(&mut h, &cfg.telegram);

    // `MarketDataMode` and `ValuationMode` are not `Serialize`, so they take the same
    // stable-code path `settings_sig` uses; the rest are plain scalars.
    cfg.language.code().hash(&mut h);
    cfg.market_mode.code().hash(&mut h);
    cfg.core_sort.hash(&mut h);
    cfg.report_valuation_mode.hash(&mut h);
    cfg.live_scope.hash(&mut h);
    cfg.number_notation.hash(&mut h);
    cfg.confirm_quit.hash(&mut h);
    cfg.ui_theme_mode.hash(&mut h);
    cfg.charts_split_by_core.hash(&mut h);
    cfg.charts_stack_scroll.hash(&mut h);
    cfg.charts_stack_compress.hash(&mut h);
    cfg.chart_stack_height.hash(&mut h);
    cfg.separate_control_zones.hash(&mut h);
    cfg.main_idle_close_secs.hash(&mut h);
    cfg.log_to_file.hash(&mut h);
    cfg.log_retention_days.hash(&mut h);
    cfg.chart_memory_percent.hash(&mut h);
    cfg.ui_scale.to_bits().hash(&mut h);

    h.finish()
}

/// Whether saving the draft would change anything on disk.
///
/// Args:
///     saved: The config as it currently sits on disk.
///     draft: The Settings window's live draft.
///
/// Returns:
///     `true` when a Save would persist something different.
pub(super) fn draft_dirty(saved: &AppConfig, draft: &AppConfig) -> bool {
    draft_sig(saved) != draft_sig(draft)
}

/// Whether the backend currently holds a draft that differs from the saved config.
///
/// Args:
///     b: Settings backend whose saved configuration and optional draft are compared.
///
/// Returns:
///     `true` when an open draft would change the saved configuration; `false` without a draft.
fn backend_dirty(b: &Backend) -> bool {
    b.preview
        .as_ref()
        .is_some_and(|draft| draft_dirty(&b.config, draft))
}

/// `draft_sig` fields no page owns: they have no control in the window, so a change to one
/// dirties the draft without putting a dot on any page. Read as source by `theme_contract`.
#[allow(dead_code)]
const NO_PAGE_FIELDS: [&str; 4] = [
    "charts_stack_scroll",
    "charts_stack_compress",
    "chart_stack_height",
    "chart_memory_percent",
];

/// Signature of the config fields one page edits, or `None` for a page that edits none.
///
/// Every field `draft_sig` hashes belongs to exactly one page here or to [`NO_PAGE_FIELDS`];
/// `theme_contract` holds the two lists together. Secrets stream through [`hash_json`] like in
/// `draft_sig`, so no plaintext copy is built.
///
/// Args:
///     cfg: Saved config or live draft; both sides go through this identically.
///     tab: Page whose fields are hashed.
///
/// Returns:
///     A signature equal for two configs that agree on the page's fields.
fn page_sig(cfg: &AppConfig, tab: Tab) -> Option<u64> {
    let mut h = DefaultHasher::new();
    match tab {
        Tab::Cores => {
            hash_json(&mut h, &cfg.servers);
            hash_json(&mut h, &canonical_groups(cfg));
            hash_json(&mut h, &cfg.core_groups);
            cfg.market_mode.code().hash(&mut h);
            cfg.core_sort.hash(&mut h);
        }
        Tab::Hotkeys => hash_json(&mut h, &cfg.hotkeys),
        Tab::Appearance => {
            hash_json(&mut h, &cfg.theme);
            cfg.ui_theme_mode.hash(&mut h);
            cfg.ui_scale.to_bits().hash(&mut h);
        }
        Tab::Lines => hash_json(&mut h, &cfg.orders),
        Tab::Badges => hash_json(&mut h, &cfg.badges),
        Tab::General => {
            cfg.language.code().hash(&mut h);
            cfg.number_notation.hash(&mut h);
            cfg.report_valuation_mode.hash(&mut h);
            cfg.live_scope.hash(&mut h);
            cfg.charts_split_by_core.hash(&mut h);
            cfg.separate_control_zones.hash(&mut h);
            cfg.main_idle_close_secs.hash(&mut h);
            cfg.log_to_file.hash(&mut h);
            cfg.log_retention_days.hash(&mut h);
            cfg.confirm_quit.hash(&mut h);
        }
        Tab::TgBot => {
            hash_json(&mut h, &cfg.telegram.token);
            hash_json(&mut h, &cfg.telegram.authorized_chat_ids);
            hash_json(&mut h, &cfg.telegram.owner_chat_id);
            hash_json(&mut h, &cfg.telegram.chat_access);
            hash_json(&mut h, &cfg.telegram.mini_app_enabled);
            hash_json(&mut h, &cfg.telegram.bot.report_view);
            hash_json(&mut h, &cfg.telegram.bot.period_basis);
            hash_json(&mut h, &cfg.telegram.bot.extensions);
        }
        Tab::TgMessages => {
            hash_json(&mut h, &cfg.telegram.bot.menu);
            hash_json(&mut h, &cfg.telegram.bot.message_layout);
        }
        Tab::TgNotify
        | Tab::TgCore
        | Tab::StOverview
        | Tab::StCores
        | Tab::StTape
        | Tab::StMaint
        | Tab::AiAccess
        | Tab::Security
        | Tab::Storage
        | Tab::Sounds => return None,
    }
    Some(h.finish())
}

/// Pages whose config fields differ between `saved` and `draft`.
///
/// Args:
///     saved: The config as it sits on disk.
///     draft: The Settings window's live draft.
///
/// Returns:
///     Every page whose [`page_sig`] differs.
#[cfg(test)]
fn dirty_pages(saved: &AppConfig, draft: &AppConfig) -> TabSet {
    SavedPageSigs::of(saved).dirty(draft)
}

/// [`page_sig`] of every page of the saved config, keyed by the saved config's [`draft_sig`].
#[derive(Clone, Debug)]
struct SavedPageSigs {
    sig: u64,
    pages: [Option<u64>; Tab::ALL.len()],
}

impl SavedPageSigs {
    /// Signatures of `saved`.
    fn of(saved: &AppConfig) -> Self {
        Self {
            sig: draft_sig(saved),
            pages: Tab::ALL.map(|tab| page_sig(saved, tab)),
        }
    }

    /// Re-hash when `saved` is no longer the config these signatures were taken from.
    fn refresh(&mut self, saved: &AppConfig) {
        if draft_sig(saved) != self.sig {
            *self = Self::of(saved);
        }
    }

    /// Pages whose fields differ in `draft`.
    fn dirty(&self, draft: &AppConfig) -> TabSet {
        let mut set = TabSet::default();
        for (tab, saved) in Tab::ALL.into_iter().zip(self.pages) {
            if let Some(sig) = page_sig(draft, tab)
                && saved != Some(sig)
            {
                set.insert(tab);
            }
        }
        set
    }
}

/// [`dirty_pages`] of the backend's draft, skipped while the draft is clean.
///
/// Args:
///     b: Backend holding the draft.
///     dirty: Whether the draft differs from the saved config at all.
///     saved: Cached page signatures of the saved config.
///
/// Returns:
///     The dirty pages, empty when `dirty` is false or no draft exists.
fn backend_dirty_pages(b: &Backend, dirty: bool, saved: &SavedPageSigs) -> TabSet {
    match b.preview.as_ref() {
        Some(draft) if dirty => saved.dirty(draft),
        _ => TabSet::default(),
    }
}

/// Numbers drawn beside page names, read from the draft.
///
/// Args:
///     b: Backend holding the draft or the saved config.
///
/// Returns:
///     Core count and hotkey conflicts; the station count stays unknown for now.
fn nav_counts(b: &Backend) -> nav::NavCounts {
    let cfg = b.preview.as_ref().unwrap_or(&b.config);
    nav::NavCounts {
        cores: u32::try_from(cfg.servers.len()).unwrap_or(u32::MAX),
        hotkey_conflicts: hotkeys::conflict_count(&cfg.hotkeys),
        station_diverging: None,
    }
}

#[cfg(test)]
mod tests;

/// Main-window and tray teardown bypass the child window's native close hook.
/// Resume the requested action only after Settings has accepted its own close.
pub(crate) fn defer_exit(
    backend: &Entity<Backend>,
    app: &mut App,
    owner: Option<WindowId>,
    resume: impl Fn(&mut App) + Clone + 'static,
) -> bool {
    let Some(handle) = backend.read(app).settings_window else {
        return false;
    };
    AnyWindowHandle::from(handle)
        .update(app, |_, window, app| {
            let Ok(view) = Root::read(window, app)
                .view()
                .clone()
                .downcast::<SettingsView>()
            else {
                return false;
            };
            // A non-final group closes only its own tool windows.
            if owner.is_some() && view.read(app).owner_id != owner {
                return false;
            }
            let finish: common::Action = std::rc::Rc::new(move |window, app| {
                window.remove_window();
                app.defer(resume.clone());
            });
            !view.update(app, |view, cx| view.should_close(window, cx, finish))
        })
        .unwrap_or(false)
}

/// Open Settings in a separate OS window backed by a live-preview draft, for a control that names no
/// page: a new window starts on the Cores page, an open one is only brought forward.
///
/// Args:
///     backend: Application state the window edits through its preview.
///     owner: Window this one belongs to, for placement.
///     owner_display: Display the owner sits on.
///     cx: Application context.
pub fn open(
    backend: Entity<Backend>,
    owner: Option<AnyWindowHandle>,
    owner_display: Option<DisplayId>,
    cx: &mut App,
) {
    show(backend, owner, owner_display, None, cx);
}

/// Open the settings window on a named tab, for a control that sends the trader somewhere precise.
///
/// An open window goes to that page as a click in its sidebar would: the draft is one for all pages,
/// so nothing unsaved is lost.
///
/// Args:
///     backend: Application state the window edits through its preview.
///     owner: Window this one belongs to: it closes with it.
///     owner_display: Display the owner sits on.
///     tab: Tab to show.
///     cx: Application context.
pub fn open_on_tab(
    backend: Entity<Backend>,
    owner: Option<AnyWindowHandle>,
    owner_display: Option<DisplayId>,
    tab: Tab,
    cx: &mut App,
) {
    show(backend, owner, owner_display, Some(tab), cx);
}

/// [`open`], or [`open_on_tab`] with a `tab`. If a draft exists without a usable window, opening is
/// ignored so two windows cannot share one draft.
fn show(
    backend: Entity<Backend>,
    owner: Option<AnyWindowHandle>,
    owner_display: Option<DisplayId>,
    tab: Option<Tab>,
    cx: &mut App,
) {
    if let Some(handle) = backend.read(cx).settings_window {
        let shown = handle.update(cx, |root, window, cx| {
            window.activate_window();
            if let (Some(tab), Ok(view)) = (tab, root.view().clone().downcast::<SettingsView>()) {
                view.update(cx, |view, cx| view.show_page(tab, cx));
            }
        });
        if shown.is_ok() {
            return;
        }
    }
    let tab = tab.unwrap_or(Tab::Cores);
    if backend.read(cx).preview.is_some() {
        return;
    }
    backend.update(cx, |b, _| {
        b.preview = Some(apply::reverted(&b.config));
    });
    // Restore geometry saved by `SettingsView`, as the Strategies and Assets windows do.
    let title = |_: &App| t!("settings.window_title").to_string();
    let opts = crate::window::windowing::ToolWindow::Settings.tool_window_options(
        title(cx),
        backend.read(cx).layout.settings_window,
        size(px(620.0), px(420.0)),
        owner,
        owner_display,
        cx,
    );
    let b = backend.clone();
    let open_span = crate::diag::stall::span(crate::diag::stall::StallKind::Open, "settings");
    let opened = cx.open_window(opts, move |window, cx| {
        crate::window::windowing::configure_shell_clear_color(window, cx);
        let owner_id = owner.map(|handle| handle.window_id());
        let view = cx.new(|cx| SettingsView::new(b, owner_id, tab, window, cx));
        cx.new(|cx| {
            crate::window::windowing::frame(
                Root::new(view, window, cx).background_policy(MoonBackgroundPolicy::Opaque),
            )
        })
    });
    drop(open_span);
    match opened {
        Ok(handle) => {
            backend.update(cx, |b, _| b.settings_window = Some(handle));
            crate::window::titles::track(handle.into(), owner.is_some(), title, cx);
            crate::window::windowing::activate_new_window(handle.into(), cx);
        }
        Err(_) => {
            backend.update(cx, |b, cx| {
                b.preview = None;
                b.settings_window = None;
                cx.notify();
            });
        }
    }
}
