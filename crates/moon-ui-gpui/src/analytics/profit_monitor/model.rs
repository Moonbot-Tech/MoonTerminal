//! Render-free Profit Monitor model and refresh policy.

use std::cmp::Ordering as SortOrdering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use moon_core::session::CoreId;
use rust_i18n::t;

use super::rows::{LiveContext, MonitorRow};
use super::settings::MonitorPrefs;

const TRADES_WIDTH: f32 = 390.0;
const STACKED_CONTROLS_WIDTH: f32 = 460.0;
const RATIO_COLUMNS_WIDTH: f32 = 620.0;
const STATUS_LABEL_WIDTH: f32 = 700.0;
const AVERAGE_ORDER_WIDTH: f32 = 760.0;

/// Compact monitor-specific period choices.
///
/// Two families, deliberately named apart because a preset that only says "week" or "year"
/// cannot be read: a CALENDAR preset starts at the period's own boundary (Monday, the 1st,
/// January 1st), while a ROLLING one counts a fixed number of days back from today inclusive.
/// The day-only pair and the unbounded `All` round out the set. The menu keeps the families in
/// separate groups for the same reason (see [`Self::GROUPS`]).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum MonitorPeriod {
    /// Current calendar day in the application-wide selected zone.
    #[default]
    Today,
    /// Previous calendar day in the application-wide selected zone.
    Yesterday,
    /// The calendar week from Monday to today.
    CurWeek,
    /// Current calendar month in the application-wide selected zone.
    CurMonth,
    /// The previous selected-zone calendar month as `[previous-month start, current-month start)`.
    LastMonth,
    /// The calendar year from January 1st to today.
    CurYear,
    /// Rolling seven days ending today.
    Days7,
    /// Rolling thirty days ending today.
    Days30,
    /// Rolling three hundred and sixty-five days ending today.
    Days365,
    /// Complete retained report history.
    All,
}

impl MonitorPeriod {
    /// Presets in their stable restore and completeness order.
    pub(super) const ALL: [Self; 10] = [
        Self::Today,
        Self::Yesterday,
        Self::CurWeek,
        Self::CurMonth,
        Self::LastMonth,
        Self::CurYear,
        Self::Days7,
        Self::Days30,
        Self::Days365,
        Self::All,
    ];

    /// The menu's four groups in display order, rendered with a separator between them.
    ///
    /// This is the single declaration of menu membership and grouping, so a variant added without
    /// a home here remains unreachable from the menu rather than being silently appended. [`Self::ALL`]
    /// above stays the restore/completeness authority [`Self::from_id`] iterates; this const
    /// governs menu layout only.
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

    /// Restore a persisted monitor period.
    ///
    /// A saved `"m-hour"` (the retired rolling-hour preset) matches nothing in [`Self::ALL`] and
    /// returns `None` here; callers fall back to the default `Today`, the same documented
    /// contract as `analytics/period.rs`'s own unknown-id fallback.
    ///
    /// Args:
    ///     id: Stable layout id.
    ///
    /// Returns:
    ///     Matching period, or `None` for an unknown future value.
    pub(super) fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|period| period.id() == id)
    }

    /// Return the stable layout id.
    ///
    /// The three renamed rolling variants (`Days7`/`Days30`/`Days365`, formerly `Week`/`Month`/
    /// `Year`) keep their old ids: the range semantics are unchanged, so resetting a user's saved
    /// choice over a label rename alone would be pure churn. `CurWeek` and `CurYear` are new
    /// variants and get new ids; `m-hour` is retired with no successor.
    ///
    /// Returns:
    ///     A short period key.
    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Today => "m-today",
            Self::Yesterday => "m-yesterday",
            Self::CurWeek => "m-cur-week",
            Self::CurMonth => "m-current-month",
            Self::LastMonth => "m-last-month",
            Self::CurYear => "m-cur-year",
            Self::Days7 => "m-week",
            Self::Days30 => "m-month",
            Self::Days365 => "m-year",
            Self::All => "m-all",
        }
    }

    /// Return the localized button title.
    ///
    /// `CurWeek` borrows `report.period.cur_week` rather than a `profit_monitor`-local key: the
    /// Report panel's calendar-week preset already carries the exact label this needs, and
    /// cross-namespace `t!("report.*")` borrowing from `analytics/*` is already precedented
    /// elsewhere (`analytics/toolbar.rs`, `analytics/tuner/list/mod.rs`).
    ///
    /// Returns:
    ///     User-facing period label.
    pub(super) fn title(self) -> String {
        match self {
            Self::Today => t!("analytics.period.today"),
            Self::Yesterday => t!("analytics.period.yesterday"),
            Self::CurWeek => t!("report.period.cur_week"),
            Self::CurMonth => t!("analytics.period.cur_month"),
            Self::LastMonth => t!("analytics.period.last_month"),
            Self::CurYear => t!("analytics.period.cur_year"),
            Self::Days7 => t!("analytics.period.week"),
            Self::Days30 => t!("analytics.period.month"),
            Self::Days365 => t!("analytics.period.year"),
            Self::All => t!("analytics.period.all"),
        }
        .to_string()
    }

    /// Resolve the query's UTC Unix-second bounds in the selected header-clock zone.
    ///
    /// Args:
    ///     now: Current UTC instant pinned for this calculation.
    ///     zone: IANA zone selected by the window's header clock.
    ///
    /// Returns:
    ///     Inclusive lower and exclusive upper bound.
    pub(super) fn range_at(self, now: Timestamp, zone: &TimeZone) -> (i64, i64) {
        let today = zone.to_datetime(now).date();
        let shift = |days| moon_core::util::display_time::shift_date(today, days);
        let start = |date| {
            moon_core::util::display_time::day_start(date, zone)
                .expect("current display-zone date has a valid nearby instant")
        };
        let today_start = start(today);
        let tomorrow = start(shift(1));
        let shifted = |days| {
            moon_core::util::display_time::shift_day_start(today_start, days, zone)
                .unwrap_or(today_start)
        };
        match self {
            Self::Today => (today_start, tomorrow),
            Self::Yesterday => (shifted(-1), today_start),
            Self::CurWeek => {
                let week_start = shift(-i64::from(today.weekday().to_monday_zero_offset()));
                (start(week_start), tomorrow)
            }
            Self::CurMonth => (start(today.first_of_month()), tomorrow),
            Self::LastMonth => {
                let (prev_month_start_date, cur_month_start_date) =
                    moon_core::util::display_time::prev_and_cur_month_start(today);
                // The upper bound is the current month's own start (exclusive), so a shorter or
                // longer previous month (28/29/30/31 days) needs no explicit length check.
                (start(prev_month_start_date), start(cur_month_start_date))
            }
            Self::CurYear => (start(today.first_of_year()), tomorrow),
            Self::Days7 => (shifted(-6), tomorrow),
            Self::Days30 => (shifted(-29), tomorrow),
            Self::Days365 => (shifted(-364), tomorrow),
            Self::All => (-1, tomorrow),
        }
    }
}

/// Effect of a non-report Backend update on the open monitor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ContextChange {
    /// No visible or query input changed.
    None,
    /// Cached database rows need only a new display grouping pass.
    Regroup,
    /// Query inputs changed, so database values must be re-read and the clock may need re-arming.
    Reload {
        /// Whether a selected-zone change invalidated the current midnight timer.
        restart_clock: bool,
    },
}

/// Complete responsive presentation selected from one monitor width.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct MonitorLayout {
    /// Whether controls remain on one horizontal line.
    pub(super) inline_controls: bool,
    /// Whether the clock includes seconds.
    pub(super) clock_seconds: bool,
    /// Whether automatic-refresh status includes its text label.
    pub(super) status_label: bool,
    /// Whether trade counts remain visible.
    pub(super) trades: bool,
    /// Whether the table has room for win rate and the user allows it.
    pub(super) win_rate: bool,
    /// Whether the table has room for profit factor and the user allows it.
    pub(super) profit_factor: bool,
    /// Whether average order remains visible.
    pub(super) average_order: bool,
}

impl MonitorLayout {
    /// Apply both independent opt-ins before measuring or drawing any part of the table.
    pub(super) fn with_preferences(mut self, prefs: MonitorPrefs) -> Self {
        self.win_rate &= prefs.win_rate;
        self.profit_factor &= prefs.profit_factor;
        self
    }

    /// Select every responsive decision in deterministic priority order.
    ///
    /// Args:
    ///     width: Current logical window width.
    ///     ui_scale: Active MoonUI geometry scale applied to rendered controls and table cells.
    ///
    /// Returns:
    ///     Name and Profit are always present; Trades appears at the scaled 390-design-pixel
    ///     boundary. Controls stack and the clock drops seconds below scaled 460. Win rate and
    ///     profit factor have room at scaled 620, the status label at scaled 700, and Average order at
    ///     scaled 760. The `total(last)` suffix has no tier of its own: `table::profit_column`
    ///     measures whether it fits the room this selection leaves, which is the only question a
    ///     tier approximated.
    pub(super) fn for_width(width: f32, ui_scale: f32) -> Self {
        Self {
            inline_controls: width >= STACKED_CONTROLS_WIDTH * ui_scale,
            clock_seconds: width >= STACKED_CONTROLS_WIDTH * ui_scale,
            status_label: width >= STATUS_LABEL_WIDTH * ui_scale,
            trades: width >= TRADES_WIDTH * ui_scale,
            win_rate: width >= RATIO_COLUMNS_WIDTH * ui_scale,
            profit_factor: width >= RATIO_COLUMNS_WIDTH * ui_scale,
            average_order: width >= AVERAGE_ORDER_WIDTH * ui_scale,
        }
    }
}

/// Sortable columns exposed by the Profit Monitor header.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum MonitorSortColumn {
    /// Visible group label.
    Name,
    /// Projected profit.
    Profit,
    /// Closed-trade count.
    Trades,
    /// Profitable-trade percentage.
    WinRate,
    /// Winning money over losing money.
    ProfitFactor,
    /// Average positive order spend.
    AverageOrder,
}

impl MonitorSortColumn {
    /// Restore one stable persisted column id.
    ///
    /// Args:
    ///     id: Stable layout value.
    ///
    /// Returns:
    ///     Matching column, or `None` for an unknown future value.
    fn from_id(id: &str) -> Option<Self> {
        match id {
            "name" => Some(Self::Name),
            "profit" => Some(Self::Profit),
            "trades" => Some(Self::Trades),
            "win-rate" => Some(Self::WinRate),
            "profit-factor" => Some(Self::ProfitFactor),
            "average-order" => Some(Self::AverageOrder),
            _ => None,
        }
    }

    /// Return the stable layout id.
    ///
    /// Returns:
    ///     Column key suitable for `layout.toml`.
    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Profit => "profit",
            Self::Trades => "trades",
            Self::WinRate => "win-rate",
            Self::ProfitFactor => "profit-factor",
            Self::AverageOrder => "average-order",
        }
    }

    /// Return the useful direction for a first click on this column.
    ///
    /// Returns:
    ///     Name sorts ascending; numeric columns sort descending.
    fn first_click_descending(self) -> bool {
        self != Self::Name
    }

    /// Compare two rows in this column's ascending order.
    ///
    /// Args:
    ///     left: First row.
    ///     right: Second row.
    ///
    /// Returns:
    ///     Ascending column ordering.
    fn compare(self, left: &MonitorRow, right: &MonitorRow) -> SortOrdering {
        match self {
            Self::Name => left.name.to_lowercase().cmp(&right.name.to_lowercase()),
            Self::Profit => left.profit.total_cmp(&right.profit),
            Self::Trades => left.trades.cmp(&right.trades),
            // A row with no denominator sorts as zero rather than dropping out of the ordering:
            // the column has to place every visible row somewhere, and the cell it draws is empty.
            Self::WinRate => left
                .win_rate()
                .unwrap_or(0.0)
                .total_cmp(&right.win_rate().unwrap_or(0.0)),
            Self::ProfitFactor => left
                .profit_factor()
                .unwrap_or(0.0)
                .total_cmp(&right.profit_factor().unwrap_or(0.0)),
            Self::AverageOrder => left
                .average_order()
                .unwrap_or(0.0)
                .total_cmp(&right.average_order().unwrap_or(0.0)),
        }
    }
}

/// One explicit user-selected table ordering.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct MonitorSort {
    /// Primary column.
    pub(super) column: MonitorSortColumn,
    /// Whether the primary comparison is reversed.
    pub(super) descending: bool,
}

impl MonitorSort {
    /// Suspend a saved sort only while its column is switched off. Resizing keeps the order.
    pub(super) fn enabled(self, prefs: MonitorPrefs) -> bool {
        match self.column {
            MonitorSortColumn::WinRate => prefs.win_rate,
            MonitorSortColumn::ProfitFactor => prefs.profit_factor,
            _ => true,
        }
    }

    /// Restore one leniently parsed layout tuple.
    ///
    /// Args:
    ///     id: Persisted stable column key.
    ///     descending: Persisted direction.
    ///
    /// Returns:
    ///     Valid sort, or `None` when a future column is unknown.
    pub(super) fn from_layout(id: &str, descending: bool) -> Option<Self> {
        Some(Self {
            column: MonitorSortColumn::from_id(id)?,
            descending,
        })
    }
}

/// Derive the explicit ordering produced by one header click.
///
/// Args:
///     current: Current explicit ordering, if the user has selected one.
///     column: Clicked header column.
///
/// Returns:
///     Same-column direction toggle or the column's useful first-click direction.
pub(super) fn next_sort(current: Option<MonitorSort>, column: MonitorSortColumn) -> MonitorSort {
    MonitorSort {
        column,
        descending: match current {
            Some(sort) if sort.column == column => !sort.descending,
            _ => column.first_click_descending(),
        },
    }
}

/// Apply an explicit ordering while preserving deterministic ascending name ties.
///
/// Args:
///     rows: Grouped rows to reorder in place.
///     sort: User-selected ordering, or `None` for the grouping's natural order.
pub(super) fn sort_rows(rows: &mut [MonitorRow], sort: Option<MonitorSort>) {
    let Some(sort) = sort else {
        return;
    };
    rows.sort_by(|left, right| {
        let primary = sort.column.compare(left, right);
        let primary = if sort.descending {
            primary.reverse()
        } else {
            primary
        };
        primary
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            .then_with(|| left.primary_core.cmp(&right.primary_core))
    });
}

/// Classify a live-context update without coupling identity changes to SQLite work.
///
/// Args:
///     before: Context represented by the current table.
///     after: Newly sampled context.
///     valuation_changed: Whether the application-wide projection mode changed.
///     zone_changed: Whether the header clock selected a different IANA zone.
///
/// Returns:
///     Nothing, a cheap regroup, or a database reload plan with its timer effect.
pub(super) fn context_change(
    before: &LiveContext,
    after: &LiveContext,
    valuation_changed: bool,
    zone_changed: bool,
) -> ContextChange {
    if valuation_changed || zone_changed {
        ContextChange::Reload {
            restart_clock: zone_changed,
        }
    } else if query_scope_changed(before, after) {
        // A preset flip (or a membership save landing) changes the SQL the scoped query sends —
        // see `scoped_query_core_ids`. A plain `Regroup` over rows read under the OLD filter would
        // keep showing money for cores the new filter no longer includes, so this outranks the
        // generic equality check below and forces a real re-read instead.
        ContextChange::Reload {
            restart_clock: false,
        }
    } else if before != after {
        ContextChange::Regroup
    } else {
        ContextChange::None
    }
}

/// Resolve the configured-only fallback filter for a scoped Profit Monitor read.
///
/// The compound snapshot read expands this filter from the replica before aggregation. Keeping the
/// fallback configured-only preserves the old failure behavior when that discovery cannot run,
/// while avoiding any dependency on a previous successful result.
///
/// Args:
///     live: Current live context whose `core_order` is already narrowed by the display preset.
///
/// Returns:
///     `Vec::new()` when nothing is hidden, meaning unfiltered; otherwise visible configured ids
///     through [`crate::workspace::query_core_ids`], including the no-match sentinel for an empty
///     present scope.
pub(super) fn scoped_query_core_ids(live: &LiveContext) -> Vec<CoreId> {
    if !live.scope_marker().hides_anything() {
        return Vec::new();
    }
    crate::workspace::query_core_ids(live.core_order.clone(), true)
}

/// Own the configured ids the active preset hides so replica discovery cannot read them back in.
///
/// Args:
///     live: Current configured and display-filtered core sets.
///
/// Returns:
///     `None` for an unfiltered read; otherwise the sorted difference between every configured id
///     and the visible configured ids. The owned vector can cross the background-task boundary.
pub(super) fn replica_hidden_core_ids(live: &LiveContext) -> Option<Vec<CoreId>> {
    if !live.scope_marker().hides_anything() {
        return None;
    }
    let mut hidden: Vec<CoreId> = live
        .configured_core_ids
        .iter()
        .copied()
        .filter(|core| !live.core_order.contains(core))
        .collect();
    hidden.sort_unstable();
    Some(hidden)
}

/// Whether two live contexts would resolve [`scoped_query_core_ids`] to a different core set.
///
/// Args:
///     before: Context represented by the currently visible table.
///     after: Newly sampled context.
///
/// Returns:
///     `true` when the scoped query's inclusion list would differ: hiding started or stopped, or
///     the set of cores hidden changed while hiding stayed in effect.
fn query_scope_changed(before: &LiveContext, after: &LiveContext) -> bool {
    let before_hides = before.scope_marker().hides_anything();
    let after_hides = after.scope_marker().hides_anything();
    if before_hides != after_hides {
        return true;
    }
    // `configured_core_ids` belongs here beside `core_order` because their difference is the hidden
    // list that replica discovery subtracts. A data-only core that becomes configured-but-hidden
    // changes no visible `core_order` entry, but it must leave the read scope; comparing only the
    // visible list would retain its money until some unrelated reload.
    before_hides
        && (before.core_order != after.core_order
            || before.configured_core_ids != after.configured_core_ids)
}

/// Preserve the last known venue while a core is temporarily disconnected.
///
/// A core drops out of the session's venue map the moment its feed goes down, and without this
/// carry-forward a reconnecting core would leave its exchange row for the unidentified one and come
/// back a few seconds later — a visible flicker on a row the user is reading.
///
/// Args:
///     previous: Venue context already represented by the open monitor.
///     sampled: Newly sampled live and configured context.
///
/// Returns:
///     New context with missing venues filled from their last observed values.
pub(super) fn retain_last_known_venues(
    previous: &LiveContext,
    mut sampled: LiveContext,
) -> LiveContext {
    for (core, venue) in &previous.venues {
        sampled.venues.entry(*core).or_insert_with(|| venue.clone());
    }
    sampled
}

/// Return the delay to the next wall-clock boundary of one interval.
///
/// Recomputing from Unix time after every tick prevents refreshes from drifting with process start
/// time or executor delays.
///
/// Args:
///     now: Current system wall clock.
///     interval_ms: UTC-aligned boundary interval in milliseconds.
///
/// Returns:
///     Positive delay to the next interval boundary.
pub(super) fn duration_until_wall_clock_boundary(now: SystemTime, interval_ms: u128) -> Duration {
    let Ok(since_epoch) = now.duration_since(UNIX_EPOCH) else {
        return Duration::from_millis(interval_ms as u64);
    };
    let elapsed_ms = since_epoch.as_millis();
    let remaining_ms = interval_ms - elapsed_ms % interval_ms;
    Duration::from_millis(remaining_ms as u64)
}

/// Return the next wall-clock refresh for one period.
///
/// Args:
///     period: Active monitor preset.
///     zone: IANA zone selected by the window's header clock.
///     now: Current system wall clock.
///
/// Returns:
///     Next local midnight for every bounded preset, or `None` for `All`.
pub(super) fn duration_until_period_refresh(
    period: MonitorPeriod,
    zone: &TimeZone,
    now: SystemTime,
) -> Option<Duration> {
    match period {
        MonitorPeriod::All => None,
        MonitorPeriod::Today
        | MonitorPeriod::Yesterday
        | MonitorPeriod::CurWeek
        | MonitorPeriod::CurMonth
        | MonitorPeriod::LastMonth
        | MonitorPeriod::CurYear
        | MonitorPeriod::Days7
        | MonitorPeriod::Days30
        | MonitorPeriod::Days365 => {
            let since_epoch = now.duration_since(UNIX_EPOCH).ok()?;
            let now_utc =
                Timestamp::from_millisecond(i64::try_from(since_epoch.as_millis()).ok()?).ok()?;
            let (_, next_midnight) = MonitorPeriod::Today.range_at(now_utc, zone);
            let target_ms = u128::try_from(next_midnight).ok()?.saturating_mul(1_000);
            let remaining_ms = target_ms.saturating_sub(since_epoch.as_millis()).max(1);
            Some(Duration::from_millis(
                u64::try_from(remaining_ms).unwrap_or(u64::MAX),
            ))
        }
    }
}
