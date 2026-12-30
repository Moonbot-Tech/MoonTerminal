//! Coins table preferences, scan generations and chart identity for the current core.

use std::collections::HashSet;

use moon_core::config::TableSortPreference;
use moon_core::market::SharedScreenerRow;
use moon_core::session::CoreId;

use crate::screener::ColumnChoice;
use crate::screener::table::{self, ColDef, Entry};

/// Keep the chart symbol beside the two requested ranges and the day's quote volume.
const DEFAULT_COLUMNS: [&str; 4] = ["coin", "d3h", "d24h", "vol24"];

/// Put the dock's short default set first, then follow the Screener's catalogue order.
pub(super) fn columns() -> impl Iterator<Item = &'static ColDef> + Clone {
    DEFAULT_COLUMNS
        .into_iter()
        .filter_map(|key| table::COLS.iter().find(|c| c.0 == key))
        .chain(
            table::COLS
                .iter()
                .filter(|c| !DEFAULT_COLUMNS.contains(&c.0)),
        )
}

impl super::CoinsPanel {
    /// Keep the compact captions and the complete Screener tail in the preset inspector.
    pub(crate) fn editor_columns() -> Vec<(&'static str, String, bool)> {
        columns()
            .map(|col| {
                (
                    col.0,
                    super::column_def(col).title.to_string(),
                    DEFAULT_COLUMNS.contains(&col.0),
                )
            })
            .collect()
    }
}

/// Ignore removed keys without letting an old layout produce a table with no headers.
pub(super) fn visible_columns(saved: Option<Vec<String>>) -> HashSet<String> {
    let visible: HashSet<_> = saved
        .into_iter()
        .flatten()
        .filter(|key| columns().any(|c| c.0 == key))
        .collect();
    if visible.is_empty() {
        DEFAULT_COLUMNS.map(String::from).into_iter().collect()
    } else {
        visible
    }
}

/// Apply a menu choice to the latest set, retaining one column even on repeated clicks.
pub(super) fn choose_columns(visible: &mut HashSet<String>, choice: ColumnChoice) {
    match choice {
        ColumnChoice::Default => *visible = visible_columns(None),
        ColumnChoice::All if columns().all(|c| visible.contains(c.0)) => {
            *visible = HashSet::from(["coin".to_string()]);
        }
        ColumnChoice::All => *visible = columns().map(|c| c.0.to_string()).collect(),
        ColumnChoice::Toggle(key) if visible.contains(key) => {
            if visible.len() > 1 {
                visible.remove(key);
            }
        }
        ColumnChoice::Toggle(key) => {
            visible.insert(key.to_string());
        }
    }
}

/// Only these columns require the account overlay or the Screener's cross-listing book.
pub(super) fn needs_member_rows(visible: &HashSet<String>) -> bool {
    ["listed", "lev", "pos", "pnl", "session_profit"]
        .iter()
        .any(|key| visible.contains(*key))
}

/// The column is always a known, visible Screener key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Sort {
    pub key: &'static str,
    pub desc: bool,
}

impl Default for Sort {
    /// Rank the widest three-hour ranges first on a fresh panel.
    fn default() -> Self {
        Self {
            key: "d3h",
            desc: true,
        }
    }
}

impl Sort {
    /// Prefer the last visible choice, then the default, then the first remaining header.
    pub(super) fn restore(saved: Option<TableSortPreference>, visible: &HashSet<String>) -> Self {
        if let Some(pref) = saved
            && visible.contains(&pref.column)
            && let Some(col) = columns().find(|c| c.0 == pref.column)
        {
            return Self {
                key: col.0,
                desc: !pref.ascending,
            };
        }
        if visible.contains(Self::default().key) {
            return Self::default();
        }
        columns()
            .find(|c| visible.contains(c.0))
            .map_or_else(Self::default, |c| Self {
                key: c.0,
                desc: c.3,
            })
    }

    /// The shared layout and the table arrow use ascending, opposite to the scan comparator.
    pub(super) fn preference(self) -> TableSortPreference {
        TableSortPreference {
            column: self.key.to_string(),
            ascending: !self.desc,
        }
    }
}

/// Toggle a repeated click. Start numeric columns largest first and text columns A to Z.
pub(super) fn next_sort(current: Sort, clicked: &ColDef) -> Sort {
    Sort {
        key: clicked.0,
        desc: if current.key == clicked.0 {
            !current.desc
        } else {
            clicked.3
        },
    }
}

/// Sort indices rather than copying all market rows on every header click.
pub(super) fn sorted_indices(rows: &[Entry], sort: Sort) -> Vec<usize> {
    let mut order: Vec<_> = (0..rows.len()).collect();
    table::sort_indices(rows, &mut order, sort.key, sort.desc);
    // The Screener orders raw numbers. Coins also keeps its missing-history dashes last.
    if rows.iter().any(|entry| entry.missing_number(sort.key)) {
        order.sort_by_key(|&ix| rows[ix].missing_number(sort.key));
    }
    order
}

/// What the panel shows.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum CoinsState {
    /// There is no visible core, so no scan can start.
    NoCore,
    /// The first scan for the current core and generation has not returned.
    Loading,
    /// The chart core is known but not connected; carries its display name.
    Offline(String),
    /// The coin rows are on screen.
    Rows,
}

/// The core the panel follows.
///
/// Args:
///     main: The window's Main chart core, when it has one.
///     main_in_workspace: Whether that core belongs to the window's workspace.
///     active: The window's active trade core, the stand-in for an empty or foreign Main.
pub(super) fn chart_core(
    main: Option<CoreId>,
    main_in_workspace: bool,
    active: Option<CoreId>,
) -> Option<CoreId> {
    main.filter(|_| main_in_workspace).or(active)
}

/// The panel's state from what the UI thread knows.
///
/// Args:
///     core_name: The followed core's name, `None` when there is no core to follow.
///     connected: Whether that core's own feed is ready (a shared provider's rows do not count).
///     loaded: Whether a scan for that core and required column set has returned.
pub(super) fn state(core_name: Option<&str>, connected: bool, loaded: bool) -> CoinsState {
    match core_name {
        None => CoinsState::NoCore,
        Some(name) if !connected => CoinsState::Offline(name.to_string()),
        Some(_) if !loaded => CoinsState::Loading,
        Some(_) => CoinsState::Rows,
    }
}

/// Split the recovery path at the Cores page so the disclosure stays beside its setting.
pub(super) fn no_core_text(hidden: bool) -> (String, String, String) {
    use rust_i18n::t;

    let page = format!(
        "{} → {} → {} →",
        t!("settings.title"),
        t!("settings.nav.group.connections"),
        t!("settings.page.cores.title")
    );
    if hidden {
        (
            t!("dock.coins.hidden").to_string(),
            page,
            format!("{} → {}", t!("conn.card.advanced"), t!("conn.card.preset")),
        )
    } else {
        (
            t!("core_status.empty.no_cores_title").to_string(),
            page,
            t!("conn.add_core_btn").to_string(),
        )
    }
}

/// What one scan was started for. A finished scan whose generation is no longer current is
/// dropped: the core changed, or its catalog or the workspace moved while it ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Generation {
    pub core: CoreId,
    pub revision: u64,
}

/// Whether a finished scan may be shown.
pub(super) fn accept_scan(current: Option<Generation>, scan: Generation) -> bool {
    current == Some(scan)
}

/// Whether a row is the coin on the window's chart: the same core AND the same market.
pub(super) fn is_chart_row(row: &SharedScreenerRow, chart: Option<(CoreId, &str)>) -> bool {
    chart.is_some_and(|(core, market)| row.core == core && row.market == market)
}

/// What a click on a row opens: the row's own core and canonical market.
pub(super) fn click_target(row: &SharedScreenerRow) -> (CoreId, String) {
    (row.core, row.market.clone())
}

/// The footer's two parts: the coin count (its noun agreeing with the number) and the exchange
/// caption («—» when the exchange is unknown), which the footer may ellipsize.
pub(super) fn footer(count: usize, exchange: &str) -> (String, String) {
    let exchange = if exchange.trim().is_empty() {
        "—"
    } else {
        exchange
    };
    let count_key = crate::display_text::plural_key("dock.coins.count", count as u64);
    (
        rust_i18n::t!(count_key.as_str(), count = count.to_string()).to_string(),
        rust_i18n::t!("dock.coins.exchange", exchange = exchange).to_string(),
    )
}
