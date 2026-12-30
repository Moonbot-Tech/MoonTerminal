//! Report panel ported from egui's `src/dock/report_view.rs`.
//!
//! It displays trades from the local SQLite database — closed ones within the selected period,
//! plus still-running positions only when the host does not force closed rows, that period reaches
//! the present, AND the scope field's open-positions switch admits them ([`RowScope`], whose money
//! the footer states apart from the realized total) — with core, coin, exact-strategy,
//! Auto strategy-name, and date filters, one merged scope field (side, order kind, deleted trades,
//! open positions, comment pane) plus column selection above the table, the current row's comment
//! and exact period
//! totals below it. The
//! generic table supports every displayable database column and header-click sorting. A writer
//! generation counter in `Backend.reports` triggers throttled automatic refreshes.
//!
//! Responsibilities are split across this module for state, queries, and lifecycle; [`controls`]
//! for selectors and the column menu; [`columns`] for column, cell, and header formatting; and
//! [`export`] for file export; and [`totals`] for footer fact priority and recovery text.

mod actions;
pub(crate) mod columns;
mod comment;
mod controls;
mod double_click;
mod export;
mod keys;
mod overview_narrow;
mod query;
mod render;
mod selection;
mod state;
mod strategy_filter;
mod totals;
mod trade_detail;
mod trade_log;
mod widths;
mod window;

mod block;

pub(super) use query::GENERATION_QUERY_INTERVAL;
pub(super) use state::row_rejection_counts;

use crate::panels::instance::BlockCx;
use columns::{as_i64, value_to_string};
use controls::ReportScopeControl;
use moon_core::config::presets::ids::BlockKind;
use query::ReportData;
use selection::ReportSelection;
use strategy_filter::{
    ReportStrategyCatalog, ReportStrategyChoice, ReportStrategyDelegate, ReportStrategySearch,
    exact_strategy_selection, merge_strategy_metadata, normalized_strategy_filter_keys,
    ordered_strategy_cores, strategy_choice_indices, strategy_groups, strategy_selection_summary,
};
use widths::{NaturalWidthsCache, complete_widths};

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::prelude::FluentBuilder;
use gpui::*;
use jiff::tz::TimeZone;
use moon_ui::MoonWindowExt as _;
use moon_ui::{
    DockArea, MoonButton, MoonButtonIconSlot, MoonButtonSize, MoonButtonVariant, MoonCheckbox,
    MoonCombobox, MoonComboboxEvent, MoonComboboxMenuChrome, MoonComboboxState, MoonDataCell,
    MoonDataRow, MoonDataTable, MoonDataTableColumn, MoonDataTableState, MoonDataTableWidthPolicy,
    MoonDateTimePicker, MoonDateTimePickerEvent, MoonDateTimePickerState, MoonDropdown, MoonInput,
    MoonInputEvent, MoonInputState, MoonMenuItem, MoonNotification, MoonPalette,
    MoonScrollbarVisibility, MoonTone, MoonWindowFrame, Panel, PanelEvent, PanelState, Root,
    StyledExt, h_flex, rgba_from, v_flex,
};
use rusqlite::types::Value;
use rust_i18n::t;

use crate::controls::date_range::{self, Bound};
use crate::load_state::{LoadState, Note, note_el};
use crate::workspace::scope_marker::ScopeMarker;
use crate::workspace::{
    EffectiveCoreScope, EffectiveScopeLabel, RetainedCoreScope, query_core_ids,
};
use crate::{Backend, design};
use moon_core::db::valuation::ValuationStatus;
use moon_core::db::{
    self, ReadResult, ReportAxis, ReportFilter, ReportStrategy, ReportStrategyKey, SideFilter,
};
use moon_core::session::CoreId;
use moon_core::session::core_order::CoreOrder;

pub use window::open_scoped;

/// Moonbot-style report period presets with selected-zone civil-day boundaries.
///
/// Two families, deliberately named apart because a preset that only says "week" or "year" cannot
/// be read: a CALENDAR preset starts at the period's own boundary (Monday, the 1st, January 1st),
/// while a ROLLING one counts a fixed number of days back from today inclusive. The menu keeps the
/// families in separate groups for the same reason.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Period {
    All,
    Today,
    Yesterday,
    /// The calendar week from Monday to today.
    CurWeek,
    /// The calendar month from the 1st to today.
    CurMonth,
    /// The previous calendar month, ending at the inclusive second before the current month starts.
    LastMonth,
    /// The calendar year from January 1st to today.
    CurYear,
    /// The rolling seven days ending today.
    Days7,
    /// The rolling thirty days ending today.
    Days30,
    /// The rolling three hundred and sixty-five days ending today.
    Days365,
}

impl Period {
    /// The menu's four groups in display order, rendered with a separator between them.
    ///
    /// This is the single declaration of menu membership and grouping, so a variant added without
    /// a home here remains unreachable from the menu rather than being silently appended.
    pub(super) const GROUPS: [&'static [Self]; 4] = [
        &[Self::Today, Self::Yesterday],
        &[
            Self::CurWeek,
            Self::CurMonth,
            Self::LastMonth,
            Self::CurYear,
        ],
        &[Self::Days7, Self::Days30, Self::Days365],
        &[Self::All],
    ];

    /// Return the stable menu-item element id for this preset.
    ///
    /// Named rather than positional so reordering [`Self::GROUPS`] cannot silently re-point a menu
    /// item at a different preset. Returned whole and `'static` because the menu is rebuilt on the
    /// panel's render path, where formatting nine ids per frame would allocate for nothing.
    ///
    /// Returns:
    ///     The element id, unique across the menu.
    pub(super) fn menu_key(self) -> &'static str {
        match self {
            Self::All => "rp-all",
            Self::Today => "rp-today",
            Self::Yesterday => "rp-yesterday",
            Self::CurWeek => "rp-cur-week",
            Self::CurMonth => "rp-cur-month",
            Self::LastMonth => "rp-last-month",
            Self::CurYear => "rp-cur-year",
            Self::Days7 => "rp-days-7",
            Self::Days30 => "rp-days-30",
            Self::Days365 => "rp-days-365",
        }
    }

    /// Restore a preset from a persisted [`Self::menu_key`].
    ///
    /// Deliberately its OWN exhaustive match rather than a lookup over [`Self::GROUPS`]. Deriving
    /// it from the menu would make writing and reading share one authority: dropping a variant
    /// from `GROUPS`, or renaming every key coherently, would keep a round-trip green while every
    /// value already on disk silently stopped restoring.
    ///
    /// Args:
    ///     key: Stored menu key.
    ///
    /// Returns:
    ///     The preset, or `None` for a key this build does not know — which leaves the panel's own
    ///     default standing.
    pub(super) fn from_menu_key(key: &str) -> Option<Self> {
        Some(match key {
            "rp-all" => Self::All,
            "rp-today" => Self::Today,
            "rp-yesterday" => Self::Yesterday,
            "rp-cur-week" => Self::CurWeek,
            "rp-cur-month" => Self::CurMonth,
            "rp-last-month" => Self::LastMonth,
            "rp-cur-year" => Self::CurYear,
            "rp-days-7" => Self::Days7,
            "rp-days-30" => Self::Days30,
            "rp-days-365" => Self::Days365,
            _ => return None,
        })
    }

    /// Return this preset's localized menu label.
    ///
    /// The rolling presets deliberately keep the older `report.period.week`/`.month`/`.year` keys,
    /// whose values now name a day count in all three languages: a bare "week" beside a calendar
    /// "this week" is exactly the ambiguity the grouping exists to remove.
    ///
    /// Returns:
    ///     The label in the active locale.
    pub(super) fn label(self) -> String {
        match self {
            Self::All => t!("report.filter.all"),
            Self::Today => t!("report.period.today"),
            Self::Yesterday => t!("report.period.yesterday"),
            Self::CurWeek => t!("report.period.cur_week"),
            Self::CurMonth => t!("report.period.cur_month"),
            Self::LastMonth => t!("report.period.last_month"),
            Self::CurYear => t!("report.period.cur_year"),
            Self::Days7 => t!("report.period.week"),
            Self::Days30 => t!("report.period.month"),
            Self::Days365 => t!("report.period.year"),
        }
        .to_string()
    }

    /// Return inclusive preset bounds at one pinned UTC instant.
    ///
    /// Args:
    ///     now: Current UTC Unix timestamp in seconds.
    ///     zone: User-selected display time zone.
    ///
    /// Returns:
    ///     Inclusive absolute bounds; `None` leaves that edge unbounded.
    pub(super) fn range_at(self, now: i64, zone: &TimeZone) -> (Option<i64>, Option<i64>) {
        let Some(today) = moon_core::util::display_time::date(now, zone) else {
            return (None, None);
        };
        let day_start = |date| moon_core::util::display_time::day_start(date, zone);
        let day = day_start(today);
        let shifted_start = |days| {
            day.and_then(|start| moon_core::util::display_time::shift_day_start(start, days, zone))
        };
        let calendar = |first: Option<jiff::civil::Date>| (first.and_then(day_start).or(day), None);
        match self {
            Self::All => (None, None),
            Self::Today => (day, None),
            Self::Yesterday => (shifted_start(-1), day.map(|value| value - 1)),
            // Calendar presets differ ONLY in which first date they step back to; the rest of the
            // rule is shared. `day_start` survives a zone whose midnight does not exist that day,
            // and `.or(day)` keeps a preset that cannot resolve its boundary bounded at today
            // rather than silently unbounded.
            Self::CurWeek => calendar(Some(moon_core::util::display_time::shift_date(
                today,
                -i64::from(today.weekday().to_monday_zero_offset()),
            ))),
            Self::CurMonth => calendar(Some(today.first_of_month())),
            Self::LastMonth => {
                let (prev_month_start_date, cur_month_start_date) =
                    moon_core::util::display_time::prev_and_cur_month_start(today);
                // The lower bound is the previous month's own first day; the upper bound is one
                // second before the CURRENT month starts, so a shorter or longer previous month
                // (28/29/30/31 days) needs no explicit length check.
                (
                    day_start(prev_month_start_date),
                    day_start(cur_month_start_date).map(|value| value - 1),
                )
            }
            Self::CurYear => calendar(Some(today.first_of_year())),
            // Rolling windows count back from today INCLUSIVE, so the shift is one day short of the
            // window: seven days is today plus the six before it.
            Self::Days7 => (shifted_start(-6), None),
            Self::Days30 => (shifted_start(-29), None),
            Self::Days365 => (shifted_start(-364), None),
        }
    }
}

/// Durable period slot selected by the live Report workspace scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReportPeriodBucket {
    /// Auto Overview, which owns its dedicated stored period.
    Overview,
    /// Classic and every Auto single-server scope, which share the legacy stored period.
    Single,
}

/// Resolve which trades the panel's current controls ask the database for.
///
/// THREE authorities meet here and their precedence is fixed rather than incidental.
///
/// `closed_only` is a QUERY predicate the HOST set — today only the strategy- or coin-scoped standalone window
/// — so it wins outright: someone who asked for closed trades gets closed trades whatever else is
/// showing. `show_open` is the USER's own toolbar switch and comes next: with it off, the panel
/// excludes still-running positions however far into the present the period reaches. Only when
/// neither has excluded them does the PERIOD decide — and the period's verdict is no longer this
/// layer's to give. `date_to` is compared against a CORE-LOCAL column, so one window can have
/// ended for a core running behind UTC and still be current for one running ahead; the panel sees
/// one period and cannot resolve that for a fleet. It therefore records the INTENT
/// ([`db::RowScope::ClosedAndOpenIfCurrent`]) and `db::report_read` decides per offset group,
/// where both the axis and the cores in play are known.
///
/// The first two are written as ONE disjunction rather than a nesting because both roads lead to
/// the same answer, and spelling it that way keeps "the period only decides when nobody asked"
/// visible at a glance.
///
/// Written as one named function rather than a field threaded through, so the three facts compose
/// in exactly one place instead of at every construction site. That single place is what makes the
/// rows, the totals and the export agree by construction: they share ONE [`db::ReportFilter`], so
/// there is no second path on which a footer could total trades the table is not showing.
///
/// Args:
///     closed_only: Whether the HOST deliberately excludes still-running positions.
///     show_open: Whether the USER's toolbar switch admits still-running positions.
///
/// Returns:
///     The row scope the database filter carries.
pub(super) fn row_scope_for(closed_only: bool, show_open: bool) -> db::RowScope {
    if closed_only || !show_open {
        db::RowScope::Closed
    } else {
        db::RowScope::ClosedAndOpenIfCurrent
    }
}

/// Resolve which timestamp the period bounds apply to.
///
/// `closed_only` is the HOST's word, as in [`row_scope_for`]: the strategy- or coin-scoped window hands
/// over close-date bounds, so it stays on the close date whatever the user's dormant scope-menu
/// value says — enforced here, at the one composition point, rather than by overwriting that value.
///
/// Args:
///     closed_only: Whether the HOST forces closed trades.
///     basis: The USER's scope-menu choice.
///
/// Returns:
///     The basis the database filter carries.
pub(super) fn period_basis_for(closed_only: bool, basis: db::PeriodBasis) -> db::PeriodBasis {
    if closed_only {
        db::PeriodBasis::CloseDate
    } else {
        basis
    }
}

/// Resolve the durable period slot for one effective workspace scope.
///
/// Args:
///     scope: Current group scope, or `None` for a standalone Report.
///
/// Returns:
///     Overview only for workspace-owned non-core scope; every other scope is Single.
pub(super) fn period_bucket_for_scope(scope: Option<&EffectiveCoreScope>) -> ReportPeriodBucket {
    if scope.is_some_and(|scope| scope.is_workspace_owned() && !scope.is_auto_core()) {
        ReportPeriodBucket::Overview
    } else {
        ReportPeriodBucket::Single
    }
}

/// Decode the period stored for one live bucket over the panel's current value.
///
/// Args:
///     prefs: Persisted toolbar filters for the current host context.
///     bucket: Live period bucket.
///     current: Period currently displayed by the panel.
///
/// Returns:
///     The valid bucket value, the legacy Single value for an absent or unknown Overview value,
///     or `current` when neither applicable stored id is known.
pub(super) fn apply_period_from_prefs(
    prefs: &moon_core::config::ReportFilterPrefs,
    bucket: ReportPeriodBucket,
    current: Period,
) -> Period {
    let decode = |value: Option<&String>| value.map(String::as_str).and_then(Period::from_menu_key);
    match bucket {
        ReportPeriodBucket::Overview => decode(prefs.period_overview.as_ref())
            .or_else(|| decode(prefs.period.as_ref()))
            .unwrap_or(current),
        ReportPeriodBucket::Single => decode(prefs.period.as_ref()).unwrap_or(current),
    }
}

/// Compose the next persisted toolbar entry while changing only the live period bucket.
///
/// Args:
///     existing: Current host entry, retained so the inactive period bucket survives.
///     bucket: Live period bucket receiving an explicit pick.
///     picked_period: Explicit menu pick, or `None` to preserve both stored period values.
///     live: The panel's live toolbar filters. Its `period` member is deliberately NOT read —
///         the period slot is chosen by `bucket` and written only from `picked_period`, because
///         a displayed period is not always an explicit menu pick.
///
/// Returns:
///     A complete host entry with shared filters refreshed and only the selected period slot
///     changed.
pub(super) fn next_prefs_for_period_pick(
    existing: Option<&moon_core::config::ReportFilterPrefs>,
    bucket: ReportPeriodBucket,
    picked_period: Option<Period>,
    live: &state::ReportFilterSet,
) -> moon_core::config::ReportFilterPrefs {
    let mut prefs = existing.cloned().unwrap_or_default();
    prefs.side = Some(side_id(live.side).to_string());
    prefs.kind = Some(live.kind.id().to_string());
    prefs.deleted_only = Some(live.deleted_only);
    prefs.show_open = Some(live.show_open);
    prefs.period_basis = Some(period_basis_id(live.period_basis).to_string());
    prefs.strategy_name_mask = Some(live.strategy_name_mask.clone());
    prefs.enabled_strategies_only = Some(live.enabled_strategies_only);
    if let Some(period) = picked_period {
        let key = Some(period.menu_key().to_string());
        match bucket {
            ReportPeriodBucket::Overview => prefs.period_overview = key,
            ReportPeriodBucket::Single => prefs.period = key,
        }
    }
    prefs
}

/// Return whether the effective workspace owns the strategy-name mask.
///
/// Both Auto Overview and a selected Auto core are workspace-owned Report scopes. Classic and
/// standalone Reports retain the stored value but must neither render nor apply it.
fn strategy_name_mask_enabled(scope: Option<&crate::workspace::EffectiveCoreScope>) -> bool {
    scope.is_some_and(crate::workspace::EffectiveCoreScope::is_workspace_owned)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod leak_fixture;

/// Report order-type filter: all, real, or emulator orders.
///
/// Real orders are selected by default.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReportKind {
    All,
    Real,
    Emu,
}

impl ReportKind {
    /// Convert to the database filter: `None` selects all, `Some(false)` real, and `Some(true)` emulated.
    fn to_filter(self) -> Option<bool> {
        match self {
            ReportKind::All => None,
            ReportKind::Real => Some(false),
            ReportKind::Emu => Some(true),
        }
    }

    /// Return the stable id this kind persists as.
    ///
    /// Named rather than positional, and matched exhaustively so a new variant fails the build
    /// until it has an id of its own. `id`/`from_id` is the repo's settled spelling for a
    /// persisted-enum pair.
    fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Real => "real",
            Self::Emu => "emu",
        }
    }

    /// Restore a kind from a persisted [`Self::id`].
    ///
    /// Args:
    ///     id: Stored id.
    ///
    /// Returns:
    ///     The kind, or `None` for an id this build does not know.
    fn from_id(id: &str) -> Option<Self> {
        Some(match id {
            "all" => Self::All,
            "real" => Self::Real,
            "emu" => Self::Emu,
            _ => return None,
        })
    }

    /// Restore the UI kind selector from the database emulator filter.
    ///
    /// Args:
    ///     emulator: Database emulator constraint.
    ///
    /// Returns:
    ///     The equivalent Report kind option.
    fn from_filter(emulator: Option<bool>) -> Self {
        match emulator {
            None => Self::All,
            Some(false) => Self::Real,
            Some(true) => Self::Emu,
        }
    }
}

/// Return the stable id a direction filter persists as.
///
/// A free function because [`SideFilter`] belongs to `moon-core`, where nothing else needs a UI
/// persistence id. The match is exhaustive, so a new direction there fails this build until it has
/// an id.
///
/// Args:
///     side: Direction filter to encode.
///
/// Returns:
///     The stored id.
fn side_id(side: SideFilter) -> &'static str {
    match side {
        SideFilter::All => "all",
        SideFilter::Long => "long",
        SideFilter::Short => "short",
    }
}

/// Stable persisted id of a period basis — the vocabulary [`ReportFilterPrefs::period_basis`]
/// deliberately does not hold.
///
/// [`ReportFilterPrefs::period_basis`]: moon_core::config::ReportFilterPrefs::period_basis
///
/// Args:
///     basis: Timestamp the period bounds apply to.
///
/// Returns:
///     `"close"` or `"open"`.
fn period_basis_id(basis: db::PeriodBasis) -> &'static str {
    match basis {
        db::PeriodBasis::CloseDate => "close",
        db::PeriodBasis::OpenDate => "open",
    }
}

/// Return the locale key of the tooltip naming the timestamp a period basis filters on.
///
/// Args:
///     basis: Effective period basis.
///
/// Returns:
///     The `report.period_basis.tooltip_*` key.
fn period_basis_tooltip_key(basis: db::PeriodBasis) -> &'static str {
    match basis {
        db::PeriodBasis::CloseDate => "report.period_basis.tooltip_close",
        db::PeriodBasis::OpenDate => "report.period_basis.tooltip_open",
    }
}

/// Return the locale key of the scope-caption marker for a period basis, if it shows one.
///
/// The basis choice lives inside the closed scope menu, so a non-default one must surface on the
/// trigger caption; the default close date adds nothing. `closed_only` pins the close date exactly
/// as [`period_basis_for`] does, so a host-scoped panel never advertises a basis its query ignores.
///
/// Args:
///     closed_only: Whether the HOST forces closed trades.
///     basis: The USER's menu choice.
///
/// Returns:
///     `Some("report.period_basis.open_short")` under the effective open date, else `None`.
pub(super) fn period_basis_caption_key(
    closed_only: bool,
    basis: db::PeriodBasis,
) -> Option<&'static str> {
    match period_basis_for(closed_only, basis) {
        db::PeriodBasis::CloseDate => None,
        db::PeriodBasis::OpenDate => Some("report.period_basis.open_short"),
    }
}

/// Restore a period basis from a persisted [`period_basis_id`].
///
/// Args:
///     id: Stored id.
///
/// Returns:
///     The basis, or `None` for an id this build does not know.
fn period_basis_from_id(id: &str) -> Option<db::PeriodBasis> {
    Some(match id {
        "close" => db::PeriodBasis::CloseDate,
        "open" => db::PeriodBasis::OpenDate,
        _ => return None,
    })
}

/// Restore a direction filter from a persisted [`side_id`].
///
/// Args:
///     id: Stored id.
///
/// Returns:
///     The direction, or `None` for an id this build does not know.
fn side_from_id(id: &str) -> Option<SideFilter> {
    Some(match id {
        "all" => SideFilter::All,
        "long" => SideFilter::Long,
        "short" => SideFilter::Short,
        _ => return None,
    })
}

/// Return the storage key this host context's toolbar filters persist under.
///
/// Spelled once so the reader and the writer cannot drift onto different contexts. Keyed exactly
/// like the panel's column layout, through the shared context-id helper.
///
/// Args:
///     detached: Whether the host is a window rather than a docked tab.
///
/// Returns:
///     `report-filters:win` or `report-filters:dock`.
fn filters_ctx_id(detached: bool) -> String {
    crate::persistence::table_persist::ctx_id("report-filters", detached)
}

/// Only this switch belongs to Autopilot. All other filters retain their host context.
const AUTOPILOT_FILTERS: &str = "report-filters:autopilot";

/// An independent Report's opening filter, over either a strategy or one or more exact coins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReportScopeSubject {
    /// Every trade of one exact strategy.
    Strategy {
        /// Exact strategy identity, including the core on which the id is meaningful.
        key: ReportStrategyKey,
        /// Human-readable name retained even when report metadata has not loaded yet.
        name: String,
    },
    /// Every trade of one exact coin on one core, across all strategies.
    Coin {
        /// Core whose report rows are read.
        core_uid: u64,
        /// The coin as the Report column prints it (`PAID`, sometimes `VINEUSDT`), trimmed.
        coin: String,
    },
    /// Every trade of the selected tickers across the cores that supplied the selected rows.
    Coins {
        /// Distinct source cores in visible row order.
        cores: Vec<CoreId>,
        /// Exact stored tickers, in visible row order.
        coins: Vec<String>,
    },
}

/// Initial or replacement filter applied to a standalone Report window.
#[derive(Clone, Debug)]
pub struct ReportScope {
    /// The strategy or coin the window is opened on.
    pub subject: ReportScopeSubject,
    /// Inclusive UTC lower close-date bound.
    pub date_from: Option<i64>,
    /// Inclusive UTC upper close-date bound.
    pub date_to: Option<i64>,
    /// Direction of the scoped query.
    pub side: SideFilter,
    /// Emulator filter of the scoped query.
    pub emulator: Option<bool>,
}

impl ReportScope {
    /// Build the independent all-time scope opened from a strategy's context menu.
    pub fn for_strategy(strategy: ReportStrategyKey, strategy_name: String) -> Self {
        Self::all_time(ReportScopeSubject::Strategy {
            key: strategy,
            name: strategy_name,
        })
    }

    /// Build the independent all-time scope opened from a coin's context menu.
    ///
    /// The same width the strategy item starts from — all time, both sides, the default kind —
    /// so the two items differ only in their subject.
    ///
    /// Args:
    ///     core_uid: Core of the clicked row; the same ticker on another core is another market.
    ///     coin: The coin as the clicked surface prints it.
    ///
    /// Returns:
    ///     A coin scope over every strategy of that core.
    pub fn for_coin(core_uid: u64, coin: &str) -> Self {
        Self::all_time(ReportScopeSubject::Coin {
            core_uid,
            coin: coin.trim().to_string(),
        })
    }

    /// Build an all-time Report over a nonempty set of exact tickers and source cores.
    pub(crate) fn for_coins(cores: Vec<CoreId>, coins: Vec<String>) -> Option<Self> {
        if cores.is_empty() || coins.is_empty() {
            return None;
        }
        let mut seen = HashSet::new();
        let cores = cores
            .into_iter()
            .filter(|&core| seen.insert(core))
            .collect();
        Some(Self::all_time(ReportScopeSubject::Coins { cores, coins }))
    }

    fn all_time(subject: ReportScopeSubject) -> Self {
        Self {
            subject,
            date_from: None,
            date_to: None,
            side: SideFilter::All,
            emulator: ReportFilter::default().emulator,
        }
    }

    /// Return the first source core for placing and grouping this Report window.
    pub fn core_uid(&self) -> u64 {
        match &self.subject {
            ReportScopeSubject::Strategy { key, .. } => key.core_uid,
            ReportScopeSubject::Coin { core_uid, .. } => *core_uid,
            ReportScopeSubject::Coins { cores, .. } => cores.first().copied().unwrap_or_default(),
        }
    }

    /// Return the initial core selection, including offline historical identities.
    fn selected_cores(&self) -> HashSet<CoreId> {
        match &self.subject {
            ReportScopeSubject::Coins { cores, .. } => cores.iter().copied().collect(),
            _ => HashSet::from([self.core_uid()]),
        }
    }

    /// Return the exact database coin set for the plural scope.
    fn exact_coins(&self) -> Option<Vec<String>> {
        match &self.subject {
            ReportScopeSubject::Coins { coins, .. } => Some(coins.clone()),
            _ => None,
        }
    }

    /// Return the subject text used in the window title.
    pub fn title_subject(&self) -> String {
        match &self.subject {
            ReportScopeSubject::Strategy { name, .. } => name.clone(),
            ReportScopeSubject::Coin { coin, .. } => coin.clone(),
            ReportScopeSubject::Coins { coins, .. } => plural_scope_title(coins),
        }
    }

    /// Return the exact strategy this scope selects, or `None` for a coin scope (every strategy).
    pub fn strategy(&self) -> Option<ReportStrategyKey> {
        match &self.subject {
            ReportScopeSubject::Strategy { key, .. } => Some(*key),
            ReportScopeSubject::Coin { .. } | ReportScopeSubject::Coins { .. } => None,
        }
    }

    /// Seed the field with the scope's ticker, ticker list, or empty text for a strategy.
    pub fn coin_field_text(&self) -> String {
        match &self.subject {
            ReportScopeSubject::Strategy { .. } => String::new(),
            ReportScopeSubject::Coin { coin, .. } => exact_coin_field_text(coin),
            ReportScopeSubject::Coins { coins, .. } => coins.join(", "),
        }
    }
}

/// Limit the title to three tickers while the coin field and exact query keep the full set.
fn plural_scope_title(coins: &[String]) -> String {
    let mut title = coins[..coins.len().min(3)].join(", ");
    if coins.len() > 3 {
        let more = t!("report.scope_more_coins", n = coins.len() - 3);
        title.push(' ');
        title.push_str(&more);
    }
    title
}

/// Spell one ticker as the Report coin field's exact-match text.
///
/// The trailing space is the field's own exact-ticker switch (`report_coin_is_exact`): `SOL `
/// keeps `SOL` and its contract tails (`SOL_RP`, `SOL_0925`) and drops `SOLV`, the same text a
/// pick from the field's match list writes.
///
/// Args:
///     coin: The ticker as printed; surrounding whitespace is dropped.
///
/// Returns:
///     `"<ticker> "`, or an empty string for a blank ticker.
pub(super) fn exact_coin_field_text(coin: &str) -> String {
    let coin = coin.trim();
    if coin.is_empty() {
        String::new()
    } else {
        format!("{coin} ")
    }
}

/// Resolve the coin-search group for one Report core.
///
/// Args:
///     backend: Shared application backend.
///     core_uid: Exact Report core identity.
///     cx: Application context used to inspect live sessions.
///
/// Returns:
///     The live core group, or the same deterministic fallback used for offline cores.
fn report_group_for_core(backend: &Entity<Backend>, core_uid: u64, cx: &App) -> String {
    backend
        .read(cx)
        .session
        .sessions()
        .iter()
        .find(|session| session.id == core_uid)
        .map(|session| session.group.clone())
        .unwrap_or_else(|| "default".to_string())
}

/// Database column names visible by default.
///
/// Listed in `db::DISPLAY_COLUMNS` order for readability only: the set is collapsed into a
/// name-keyed `HashSet`, and render order comes from that constant, never from here.
const DEFAULT_VISIBLE: &[&str] = &[
    "buydate",
    "closedate",
    "core_name",
    "coin",
    "isshort",
    "quantity",
    "buyprice",
    "sellprice",
    "profitbtc",
    "valuation_profit_usdt",
    "profitpct",
    "lev",
    "sellreason",
    "comment",
];

/// Closed-trade report surface shared by docked, detached, and scoped standalone hosts.
pub struct ReportPanel {
    block: crate::persistence::table_persist::TableBinding,
    pub(super) backend: Entity<Backend>,
    /// User-selected zone applied to every visible date and civil period boundary.
    pub(super) display_zone: TimeZone,
    /// The measured time axis this panel reads replicated timestamps on, cached.
    ///
    /// Rebuilt from the retained core snapshots whenever the backend changes or the zone moves,
    /// never inside `render`: it is read once per cell and once per filter, and rebuilding it
    /// there would walk the whole core list on every paint. Starts as the identity, which is the
    /// correct answer until something has actually been measured.
    pub(super) axis: Arc<ReportAxis>,
    /// Revision last compared with the backend's measured axis.
    pub(super) last_axis_rev: u64,
    /// Whether picker civil values must be rewritten from their preserved absolute bounds.
    display_zone_fields_dirty: bool,
    pub(super) group: String,
    generation: Option<Arc<AtomicU64>>,
    /// Historical-cache and current-rate data generation combined with report commits for refresh
    /// detection.
    valuation_generation: Option<Arc<AtomicU64>>,
    /// Latest published worker health, refreshed only when its revision moves. Polled separately
    /// from the data generation because a stalled worker commits no rows at all.
    valuation_status: ValuationStatus,
    /// Startup notice already reflected in this panel; it can arrive without a report commit.
    recovery_notice: Option<&'static db::report_recovery::RecoveryNotice>,
    last_gen: u64,
    /// Health revision already folded into `valuation_status`.
    last_status_rev: u64,
    /// Valuation mode this panel's current rows were queried under.
    ///
    /// Settings may change the application-wide mode while this panel is open, and the change
    /// moves no data generation, so the queried mode is tracked separately.
    last_valuation_mode: moon_core::db::valuation::ValuationMode,
    /// Configured core names this panel's rows and strategy list were built with: a rename moves
    /// no data generation either.
    last_core_names: db::CoreNames,

    pub(super) cores: Vec<(u64, String)>,
    /// Strategy identities currently available to the exact strategy selector.
    pub(super) strategies: Vec<ReportStrategy>,
    /// Exact keys confirmed by the latest metadata refresh, excluding retained stale choices.
    pub(super) available_strategy_keys: HashSet<ReportStrategyKey>,
    /// Cached schema, kept outside `data` so failures cannot collapse controls or widths.
    pub(super) cols: Rc<Vec<String>>,
    /// Report rows and totals; in-flight refreshes may retain stale data, but
    /// `NotReady` and `Failed` retain none.
    data: LoadState<ReportData>,

    sort_key: String,
    sort_desc: bool,

    /// Retained core filter for Classic group views and standalone Reports; empty means all cores.
    /// Group Auto mode pins its effective workspace scope without using or mutating this set.
    pub(super) sel_cores: HashSet<u64>,
    /// Report-only narrowing of the Auto Overview scope; empty means the whole Overview. Kept
    /// apart from [`Self::sel_cores`] so switching Auto and Classic never leaks one into the other.
    pub(super) overview_cores: HashSet<u64>,
    /// Exact selected strategies, or `None` for implicit All as in the shared core selector.
    pub(super) selected_strategies: Option<HashSet<ReportStrategyKey>>,
    /// Searchable, grouped, virtualized MoonUI selector synchronized with Report filters.
    strategy_select: Entity<MoonComboboxState<ReportStrategyDelegate>>,
    /// Immutable grouped rows and availability indices retained until metadata changes.
    strategy_catalog: Rc<ReportStrategyCatalog>,
    /// Search text shared across metadata delegate replacements.
    strategy_search: ReportStrategySearch,
    /// Whether metadata changes require replacing the grouped combobox delegate on next render.
    strategy_select_items_dirty: bool,
    /// Interface language the strategy selector's fixed rows were written in.
    strategy_select_locale: String,
    /// Whether filter changes require replacing the retained combobox selection on next render.
    strategy_select_selection_dirty: bool,
    /// Literal strategy-name substring retained across Classic and Auto workspace switches.
    strategy_name_mask: String,
    /// Auto-workspace input whose value is mirrored in [`Self::strategy_name_mask`].
    strategy_name_mask_input: Entity<MoonInputState>,
    coin: Entity<MoonInputState>,
    /// Mirror of the coin input, updated on `Change`.
    ///
    /// This distinguishes manual edits, which open the match popup, from `on_pick` substitutions,
    /// which update the mirror first so their change event does not reopen the popup.
    coin_query: String,
    /// Exact stored tickers from a bulk action, cleared by the first subsequent field edit.
    exact_coins: Option<Vec<String>>,
    /// Whether the shared `controls::coin_search` match popup is open.
    coin_popup_open: bool,
    /// Coin-field text a coin scope seeded (`"PAID "`), or `None` for any other panel.
    ///
    /// The standalone title names the coin only while the field still holds exactly this text;
    /// an edit or a cleared field returns the window to its strategy or core title.
    scoped_coin: Option<String>,
    /// Coin rows of that popup whose core list the user has flipped open or shut.
    ///
    /// Holds what was TOGGLED away from the default, not what is open; see
    /// `controls::coin_search::group_is_open`.
    coin_expanded: HashSet<crate::controls::coin_search::CoinGroupKey>,
    from: Entity<MoonDateTimePickerState>,
    /// Mirror of the From field in UTC unix seconds, used to suppress duplicate scoped-update
    /// queries. The field picks whole minutes, so this is the first second of the picked minute.
    from_query: Option<i64>,
    to: Entity<MoonDateTimePickerState>,
    /// Mirror of the To field in UTC unix seconds, on the same whole-minute grid as `from_query`.
    /// The inclusive filter bound is derived from it in `filter()`, not stored here.
    to_query: Option<i64>,
    /// Whether a bound changed while its popup was open and still owes a query.
    ///
    /// Every clock-drum step emits `Change`; the mirrors follow it immediately, but the read is
    /// issued once, when the popup closes.
    bounds_pending: bool,
    /// Direction filter, persisted per host in `layout.report_filters`.
    ///
    /// This and the three fields below are the scope control's FILTER members: they decide which
    /// trades the panel reads, so they are stored where a quit cannot lose them and a report-replica
    /// recovery cannot take them with it. A preset-owned Report stores its own display choices.
    pub(super) side: SideFilter,
    /// Period preset, defaulting to Today as in Moonbot. Persisted beside [`Self::side`].
    ///
    /// Editing a non-empty manual date switches to All. Under other presets, the preset lower bound
    /// overrides From, while only Yesterday supplies an upper bound that overrides To.
    pub(super) period: Period,
    /// Last resolved workspace period bucket, used to distinguish cross-bucket rail switches.
    last_period_bucket: ReportPeriodBucket,
    /// Scope consumed by the last query request; unrelated workspace events leave rows intact.
    last_workspace_scope: Option<EffectiveCoreScope>,
    /// All, real, or emulated order kind, defaulting to real as in Orders. Persisted beside
    /// [`Self::side`].
    pub(super) kind: ReportKind,
    /// Show ONLY soft-deleted trades when set; hide them when clear (the default). Persisted beside
    /// [`Self::side`].
    pub(super) deleted_only: bool,
    /// Keep only trades of strategies whose checkbox is on on the core today
    /// ([`ReportFilter::enabled_strategies_only`]). OFF by default, so neither an upgrade nor a
    /// restart hides a trade nobody asked to hide. Persisted beside [`Self::side`].
    pub(super) enabled_strategies_only: bool,
    /// Show still-running positions alongside closed trades. ON by default, which is what the
    /// panel has always done. Persisted beside [`Self::side`].
    ///
    /// A DIFFERENT axis from [`Self::kind`] — that one is a trade's ORIGIN (real or emulated),
    /// this one is its LIFECYCLE — which is why the two are independently selectable rather than
    /// rows of one list. [`Self::scoped`] still wins outright over it; the precedence is
    /// spelled once, in [`row_scope_for`].
    pub(super) show_open: bool,
    /// Remember the last host so leaving Autopilot restores the dock's own switch.
    autopilot: bool,
    /// Which timestamp the period bounds apply to: close date by default, open date on the user's
    /// pick. Persisted beside [`Self::side`]; [`Self::scoped`] forces the close date, spelled
    /// once in [`period_basis_for`].
    pub(super) period_basis: db::PeriodBasis,
    /// Whether a caller owns this panel's strategy- or coin-scoped filters.
    ///
    /// A scoped standalone window is handed its side, kind and dates by its caller and forces
    /// closed trades under `Period::All`; persisted values neither apply to it nor are written from it, or reopening a
    /// strategy would show something other than that strategy. Set from the constructor's scope
    /// argument and by `apply_scope`, never from `detached` or `standalone` — the first is a host
    /// class, and the second is assigned after the host change has already read the store.
    pub(super) scoped: bool,
    /// Whether the full-width comment pane is shown between the table and the totals. On by
    /// default and persisted in `app_meta` per host: a docked tab and a detached window keep
    /// separate answers, exactly as their column sets and widths do. A display choice, not a filter.
    pub(super) show_comment: bool,
    /// Last host preference, restored when leaving a preset with its own comment pane.
    legacy_comment: bool,
    /// Whether the background metadata read has supplied the current host preference.
    comment_metadata_loaded: bool,
    /// User-edit generations that reject stale initial or host-specific metadata.
    preference_revisions: state::ReportPreferenceRevisions,
    /// Retained owner-scoped dropdown whose popup invalidations never rebuild the Report body.
    scope_control: Entity<ReportScopeControl>,
    /// Controlled multi-selection keyed by stable report row identity.
    selection: ReportSelection,
    /// Per-core hide/restore refusal count (`CoreData::report_rows_rejected`) this panel last
    /// acted on. Seeded at construction, so refusals that predate the panel deselect nothing.
    seen_row_rejections: HashMap<u64, u64>,
    /// Pairs a row double-click with the row its FIRST press clicked, which the comment pane
    /// appearing or resizing between the presses can move away from the pointer (#1598).
    double_click: double_click::RowDoubleClick,
    needs_query: bool,
    query_inflight: bool,
    query_seq: u64,
    /// Start time of the last query, used to throttle writer-generation refreshes.
    ///
    /// The writer advances its generation after writes; without coalescing, a large database could
    /// be rescanned at the same high event frequency.
    last_query_start: Option<std::time::Instant>,
    /// Durable state for writer-generation refreshes and restore catch-up.
    generation_refresh: query::GenerationRefreshGate,
    /// Dropping or covering a draft cancels its deferred database wake.
    preview_timer: Option<gpui::Task<()>>,
    /// Time when periodic selector metadata was last published.
    last_metadata_at: Option<std::time::Instant>,
    /// Canonical non-strategy filter scope of the last successfully published strategy catalog.
    last_strategy_scope: Option<ReportFilter>,

    /// Visible columns by name rather than index, so runtime schema additions do not shift choices.
    /// A newly discovered column is visible only if its name is already present in the resolved
    /// default, `app_meta`, or per-context set.
    pub(super) visible: HashSet<String>,
    /// Retain the database fallback while a block supplies a different set of columns.
    legacy_visible: HashSet<String>,
    table_state: Entity<MoonDataTableState>,
    /// Order this table last observed. Group reports share `report-table-v2:dock`, so a resize
    /// or a click on one must not replace a drag another open report just saved.
    col_order_cache: Vec<SharedString>,
    /// Versioned context-qualified width-storage ID for docked or detached Report layouts.
    widths_id: String,
    /// Content-derived base widths cached until report data, locale, or resolved typography changes.
    natural_widths: NaturalWidthsCache,
    /// Whether the panel is detached; a Classic docked tab omits the manual date fields for a
    /// compact filter row (see [`Self::date_bounds_visible`] for the Auto tab).
    detached: bool,
    /// Whether the filter row's two selectors currently render compact, and what undoes that.
    ///
    /// Resolved from the row's own measured size rather than from the window's width: this panel
    /// lives in a dock, where a narrow tab in a wide window is exactly the case a window-width
    /// ladder gets wrong. Written only by the row probe in `render`.
    wrap_fit: crate::controls::wrap_fit::WrapFit,
    /// Whether the last render drew the From/To fields. A workspace-mode switch compares it with
    /// [`Self::date_bounds_visible`] to repaint exactly when the row gains or loses them, rather
    /// than on every workspace revision.
    dates_rendered: bool,
    /// Whether this panel owns the dedicated standalone Report tool window and its title bar.
    standalone: bool,
    /// The actual standalone window, including independent multi-coin reports.
    standalone_window: Option<AnyWindowHandle>,
    // `table_state()` exposes the retained state to the detached window's automatic-width button.
    dock: Option<WeakEntity<DockArea>>,
    /// Focus ancestor for the filter controls and their focused popovers.
    filter_focus: FocusHandle,
    focus: FocusHandle,
}

impl crate::controls::CoreComboHost for ReportPanel {
    /// A selected Auto core pins the picker; Auto Overview edits its Report-only narrowing.
    fn core_selection_pinned(&self, cx: &App) -> bool {
        let backend = self.backend.read(cx);
        self.workspace_scope(backend)
            .is_some_and(|scope| scope.is_workspace_owned())
            && self.overview_universe(backend).is_none()
    }

    /// Route saved-group edits to the Overview narrowing while Auto Overview is active.
    fn core_selection_target(&mut self, cx: &App) -> &mut HashSet<u64> {
        if self.overview_universe(self.backend.read(cx)).is_some() {
            &mut self.overview_cores
        } else {
            &mut self.sel_cores
        }
    }

    /// Return the retained Classic or standalone core filter for shared picker edits.
    fn core_selection_mut(&mut self) -> &mut HashSet<u64> {
        &mut self.sel_cores
    }

    /// Re-scope the strategy filter to the new core set, then requery.
    fn after_core_selection_change(&mut self, cx: &mut Context<Self>) {
        if self.overview_universe(self.backend.read(cx)).is_some() {
            self.persist_filters(None, cx);
        } else {
            self.block
                .save_selection(&self.backend, &mut self.sel_cores, cx);
            self.reconcile_strategy_core(cx);
        }
        self.request_requery(cx);
    }
}

/// Read the same universe for every group Report and tile before applying its own selection.
/// A session universe hidden by membership must never fall back to configured cores.
pub(super) fn report_scope(
    b: &Backend,
    group: &str,
    retained: RetainedCoreScope<'_>,
) -> EffectiveCoreScope {
    b.effective_workspace_scope(group, retained)
        .or_configured(|| b.configured_workspace_scope(group, retained))
}

/// A single quote keeps its own currency. A mixed scope needs complete conversion.
pub(super) fn footer_valuation(totals: &db::QuoteBreakdown) -> (bool, Option<db::UsdtTotal>) {
    let mixed = matches!(
        totals.scope(),
        db::QuoteScope::Mixed | db::QuoteScope::Unknown
    );
    (mixed, mixed.then(|| totals.unified_usdt()).flatten())
}

impl ReportPanel {
    /// Expose the report's stored period keys in exactly the live menu order.
    pub(crate) fn editor_periods() -> Vec<(&'static str, String)> {
        Period::GROUPS
            .into_iter()
            .flatten()
            .map(|period| (period.menu_key(), period.label()))
            .collect()
    }

    /// Resolve a partial preset exactly like the live toolbar, without reading any table stores.
    pub(crate) fn editor_filters(
        prefs: &moon_core::config::ReportFilterPrefs,
        overview: bool,
    ) -> (
        &'static str,
        moon_core::config::presets::sections::blocks::TableKind,
    ) {
        let bucket = if overview {
            ReportPeriodBucket::Overview
        } else {
            ReportPeriodBucket::Single
        };
        let period = apply_period_from_prefs(prefs, bucket, Period::Today);
        let kind = prefs
            .kind
            .as_deref()
            .and_then(ReportKind::from_id)
            .unwrap_or(ReportKind::Real);
        (period.menu_key(), kind.into())
    }

    /// The inspector includes every report field even before the local database has rows.
    pub(crate) fn editor_columns() -> Vec<(&'static str, String, bool)> {
        db::DISPLAY_COLUMNS
            .iter()
            .map(|&key| {
                (
                    key,
                    columns::header_label(key),
                    DEFAULT_VISIBLE.contains(&key),
                )
            })
            .collect()
    }

    /// The time axis every replicated report timestamp in this window is read through.
    ///
    /// Answers from the CACHED axis rather than rebuilding one: this is called from the render
    /// path and from every filter construction, and the value only moves when a core adopts a new
    /// offset or the user picks a different zone — both of which refresh the field directly. A
    /// core with no measurement contributes nothing, so it still reads exactly as stored, which is
    /// what reproduces MoonBot's own report for an unmeasured fleet.
    ///
    /// Returns:
    ///     The cached time axis for replicated report timestamps.
    pub(super) fn report_axis(&self) -> Arc<ReportAxis> {
        self.axis.clone()
    }

    /// The zone a period BOUND and a calendar window resolve in.
    ///
    /// A bound is compared against the raw replicated column, so it must land on the SAME axis as
    /// that column — never on the user's display zone independently, which is what made a picked
    /// day select a different day's rows. Day labels follow it for the same reason: a caption that
    /// disagreed with the window it selects is worse than either answer alone.
    ///
    /// Returns:
    ///     The display zone carried by the cached report axis.
    pub(super) fn bound_zone(&self) -> TimeZone {
        self.report_axis().zone().clone()
    }

    /// Return whether this host draws the manual From/To date fields.
    ///
    /// A window always draws them. An Auto group dock tab draws them too, because Auto refuses
    /// detached windows and the tab is the only place those fields could appear — the same split
    /// the Assets panel uses for its wallets. The tab keeps its own `:dock` storage: only the two
    /// fields are added, never the window's widths or saved filters, so `detached` stays false.
    /// The strategy-scoped standalone window is detached, so it needs no clause of its own.
    ///
    /// Args:
    ///     b: Backend snapshot holding the group's workspace mode.
    ///
    /// Returns:
    ///     `true` when the From/To fields belong on this host's filter row.
    pub(super) fn date_bounds_visible(&self, b: &Backend) -> bool {
        self.detached
            || b.workspace_mode(&self.group) == moon_core::config::WorkspaceMode::AutoTrading
    }

    /// Resolve workspace scope for group-owned Report instances.
    ///
    /// The strategy- or coin-scoped standalone window deliberately returns `None` and keeps its exact
    /// `ReportScope`, including offline historical core identities.
    ///
    /// Args:
    ///     b: Backend snapshot containing workspace authority and live group membership.
    ///
    /// Returns:
    ///     Effective group scope, or `None` for an explicit standalone report.
    pub(super) fn workspace_scope(&self, b: &Backend) -> Option<EffectiveCoreScope> {
        if self.standalone {
            return None;
        }
        let retained = self.retained_core_ids();
        let retained = Self::retained_core_scope(&retained);
        Some(self.block.scope(b, retained))
    }

    /// Resolve the group's Report scope, widened when its session-derived universe is empty.
    ///
    /// Like [`Self::workspace_scope`], the strategy- or coin-scoped standalone window returns `None` and
    /// keeps its exact `ReportScope`. Where it differs: an empty session-derived universe falls
    /// back to that group's configured, non-hidden active cores instead of resolving to the whole,
    /// unfiltered report database.
    ///
    /// Args:
    ///     b: Backend snapshot containing workspace authority and live group membership.
    ///
    /// Returns:
    ///     Effective group scope, widened to configured active cores when its session universe is
    ///     empty, or `None` for an explicit standalone report.
    fn report_scope(&self, b: &Backend) -> Option<EffectiveCoreScope> {
        if self.standalone {
            return None;
        }
        let retained = self.retained_core_ids();
        let retained_scope = if self.block.entry(b).is_some() {
            RetainedCoreScope::All
        } else {
            Self::retained_core_scope(&retained)
        };
        let scope = report_scope(b, &self.group, retained_scope);
        Some(self.block.narrow(b, scope))
    }

    /// Collect the panel's retained Classic filter as owned IDs.
    ///
    /// Returns:
    ///     The panel's explicitly retained core selection, possibly empty.
    fn retained_core_ids(&self) -> Vec<CoreId> {
        self.sel_cores.iter().copied().collect()
    }

    /// Turn retained IDs into the borrowed filter `resolve_group_scope` expects.
    ///
    /// Args:
    ///     retained: Owned retained IDs from [`Self::retained_core_ids`].
    ///
    /// Returns:
    ///     `RetainedCoreScope::All` for an empty selection, else the explicit borrowed subset.
    fn retained_core_scope(retained: &[CoreId]) -> RetainedCoreScope<'_> {
        if retained.is_empty() {
            RetainedCoreScope::All
        } else {
            RetainedCoreScope::Explicit(retained)
        }
    }

    /// Build the totals row's scope marker.
    ///
    /// Args:
    ///     b: Backend snapshot containing workspace authority and live group membership.
    ///
    /// Returns:
    ///     A marker derived from the same Report scope that [`Self::query_core_uids`] resolves, or
    ///     `None` for the strategy- or coin-scoped standalone report, which keeps its exact retained scope
    ///     untouched.
    pub(super) fn scope_marker(&self, b: &Backend) -> Option<ScopeMarker> {
        let scope = self.report_scope(b)?;
        let preset = b.display_preset(crate::workspace::DisplayOwner::Group(&self.group));
        Some(ScopeMarker::new(
            preset,
            scope.membership_shown(),
            scope.membership_total(),
        ))
    }

    /// Return whether this host's display lens suppresses the redundant core-name column.
    ///
    /// Args:
    ///     b: Backend snapshot containing the current group workspace scope.
    ///
    /// Returns:
    ///     `true` only for a group-owned `AutoCore` Report. Standalone, Classic, and Auto Overview
    ///     keep the raw saved `core_name` preference available.
    pub(super) fn hide_core_name_column(&self, b: &Backend) -> bool {
        self.workspace_scope(b)
            .is_some_and(|scope| scope.is_auto_core())
    }

    /// Return deterministic core IDs used by the coin menu's bulk scope and the export identity
    /// token; the QUERY goes through [`Self::query_core_uids`] instead.
    ///
    /// Args:
    ///     b: Backend snapshot containing workspace authority.
    ///
    /// Returns:
    ///     Effective group IDs or the standalone report's sorted retained IDs. Never carries the
    ///     no-match sentinel — an action path must never see a scope narrower than what is really
    ///     selected.
    pub(super) fn effective_core_ids(&self, b: &Backend) -> Vec<CoreId> {
        if let Some(scope) = self.workspace_scope(b) {
            return scope.ids().to_vec();
        }
        let mut retained: Vec<CoreId> = self.sel_cores.iter().copied().collect();
        retained.sort_unstable();
        retained
    }

    /// Return the core IDs the Report's DB read must send, distinguishing a scope that hides
    /// every core from a Report with no scope at all.
    ///
    /// Args:
    ///     b: Backend snapshot containing workspace authority.
    ///
    /// Returns:
    ///     The scope's own IDs, or `vec![NO_MATCH_CORE_UID]` when this group HAS a universe
    ///     ([`EffectiveCoreScope::membership_total`] above zero) and yet resolved to no IDs at
    ///     all. [`Self::report_scope`] widens an empty session universe to the group's configured
    ///     cores before this test runs, so `membership_total` here is never a starting-window or
    ///     all-offline artifact. Three cases follow:
    ///     - No configured active core in this group -> `membership_total == 0` -> unfiltered.
    ///     - An empty session universe whose fallback retains a core ->
    ///       `report_scope` makes `ids` non-empty -> scoped to that group's cores.
    ///     - A preset hides every configured active core, or a retained selection matches none ->
    ///       `membership_total > 0` with empty `ids` -> the no-match sentinel.
    ///     A standalone Report has no scope ([`Self::report_scope`] returns `None`) and falls
    ///     through to [`Self::effective_core_ids`] unchanged.
    pub(super) fn query_core_uids(&self, b: &Backend) -> Vec<CoreId> {
        // Resolve once here: `report_scope` walks the session universe and, when it is empty, its
        // configured fallback before membership. One scope supplies both query IDs and the
        // membership boundary for the sentinel decision.
        let Some(scope) = self.report_scope(b) else {
            // ABSENT scope. A standalone Report keeps its retained filter verbatim, where an empty
            // selection still means "every core".
            return self.effective_core_ids(b);
        };
        // PRESENT scope. `membership_total` counts the cores that survived AVAILABILITY, before
        // membership ran, so it answers "does this group have a universe to scope against at all"
        // — on whichever universe `or_configured` picked, session or configured. That is the
        // honest test, and it is not `hides_anything()`: an explicit selection whose every core is
        // offline resolves to no ids while membership hid nothing, and reading that as unfiltered
        // would broaden a narrow selection to the whole fleet.
        // Auto Overview's Report-only narrowing never empties the list (a stale one falls back to
        // the whole scope), so the sentinel decision below stays the scope's own.
        let scoped = scope.membership_total() > 0 || self.block.table(b).is_some();
        match self.overview_narrowed_ids(&scope) {
            Some(ids) => query_core_ids(ids, scoped),
            None => query_core_ids(scope.ids().to_vec(), scoped),
        }
    }

    /// Return the Auto Overview scope's ids when this group Report shows the Overview.
    ///
    /// Args:
    ///     b: Backend snapshot containing workspace authority.
    ///
    /// Returns:
    ///     The Report scope's ids under Auto Overview, the universe its core combo offers, or
    ///     `None` for Classic, a selected Auto core and the standalone window.
    pub(super) fn overview_universe(&self, b: &Backend) -> Option<Vec<CoreId>> {
        let scope = self.report_scope(b)?;
        if self.block.entry(b).is_some()
            && (b.valid_auto_workspace_core(&self.group).is_some()
                || self.block.header_scope(b, scope.clone()).is_auto_core())
        {
            return None;
        }
        (scope.label() == crate::workspace::EffectiveScopeLabel::Overview)
            .then(|| scope.ids().to_vec())
    }

    /// Apply the Report-only Overview narrowing to a resolved Report scope.
    ///
    /// Args:
    ///     scope: The scope [`Self::report_scope`] resolved.
    ///
    /// Returns:
    ///     The narrowed ids under Auto Overview, or `None` when the whole scope applies.
    fn overview_narrowed_ids(&self, scope: &EffectiveCoreScope) -> Option<Vec<CoreId>> {
        if scope.label() != crate::workspace::EffectiveScopeLabel::Overview {
            return None;
        }
        overview_narrow::narrowed_ids(scope.ids(), &self.overview_cores)
    }

    /// Whether this Report is the full summary, so the totals row omits the average-order percent.
    ///
    /// Resolved once here and handed to the footer as a flag. The footer does not re-derive it
    /// from the query's ids: Auto Overview's full summary sends those ids.
    ///
    /// Args:
    ///     b: Backend snapshot containing workspace authority.
    ///
    /// Returns:
    ///     `true` when [`omits_average_order_fact`] says this scope is the full summary.
    pub(super) fn omits_average_order(&self, b: &Backend) -> bool {
        let scope = self.report_scope(b);
        if scope.as_ref().is_some_and(|s| {
            s.is_workspace_owned() && self.block.overview_count(b, s.ids()).is_some()
        }) {
            return false;
        }
        omits_average_order_fact(
            scope.as_ref(),
            &self.overview_cores,
            self.sel_cores.is_empty(),
        )
    }
}

/// Whether the totals row must omit the average-order percent.
///
/// Decided by the scope, never by comparing how many ids the query lists. Auto Overview whose
/// Report-only narrowing leaves the whole universe ([`overview_narrow::shown_selection`] empty —
/// the same predicate that makes the core combo trigger read `workspace.overview`) omits it, and
/// so does Classic all-cores ([`EffectiveScopeLabel::All`]) and a standalone Report with no
/// retained selection. An Overview narrowed to some cores, a selected single core, and an
/// explicit Classic or standalone selection — including one that names every core — keep the fact.
///
/// Args:
///     scope: The Report scope, or `None` for the standalone window.
///     overview_cores: The Report-only Overview narrowing. Ignored unless `scope` is Overview.
///     retained_selection_empty: Whether the standalone window's retained core set is empty.
///         Ignored when `scope` is present, so an empty Classic retention cannot hide a selected
///         Auto core or a narrowed Overview.
///
/// Returns:
///     `true` when the totals row must omit the average-order fact.
pub(super) fn omits_average_order_fact(
    scope: Option<&EffectiveCoreScope>,
    overview_cores: &HashSet<CoreId>,
    retained_selection_empty: bool,
) -> bool {
    let Some(scope) = scope else {
        return retained_selection_empty;
    };
    match scope.label() {
        EffectiveScopeLabel::Overview => {
            overview_narrow::shown_selection(scope.ids(), overview_cores).is_empty()
        }
        EffectiveScopeLabel::All => true,
        EffectiveScopeLabel::Selection(_) | EffectiveScopeLabel::Core(_) => false,
    }
}
