//! GPUI-free facts of the Coins panel: which core it follows, its state, sort, cells and footer.

use moon_core::config::TableSortPreference;
use moon_core::market::ScreenerRow;
use moon_core::session::CoreId;
use moon_core::util::fmt::{self, DeltaSign};

/// A sortable Coins column. The column keys double as the table's column keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SortKey {
    Coin,
    D5m,
    D15m,
    D1h,
    D24h,
}

impl SortKey {
    /// Every column in display order.
    pub(super) const ALL: [SortKey; 5] = [
        SortKey::Coin,
        SortKey::D5m,
        SortKey::D15m,
        SortKey::D1h,
        SortKey::D24h,
    ];

    /// The stable column key the table reports on a header click.
    pub(super) fn key(self) -> &'static str {
        match self {
            SortKey::Coin => "coin",
            SortKey::D5m => "d5m",
            SortKey::D15m => "d15m",
            SortKey::D1h => "d1h",
            SortKey::D24h => "d24h",
        }
    }

    /// The column for a table key, `None` for an unknown one.
    pub(super) fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }

    /// The locale key of the column's header.
    pub(super) fn title_key(self) -> &'static str {
        match self {
            SortKey::Coin => "dock.coins.coin",
            SortKey::D5m => "dock.coins.d5m",
            SortKey::D15m => "dock.coins.d15m",
            SortKey::D1h => "dock.coins.d1h",
            SortKey::D24h => "dock.coins.d24h",
        }
    }
}

/// The panel's sort: one column, one direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Sort {
    pub key: SortKey,
    pub desc: bool,
}

impl Default for Sort {
    /// The widest 15-minute range first: what moves now is what a trader opens.
    fn default() -> Self {
        Self {
            key: SortKey::D15m,
            desc: true,
        }
    }
}

impl Sort {
    /// Old layouts and columns that no longer exist keep the historical 15-minute ranking.
    pub(super) fn restore(saved: Option<TableSortPreference>) -> Self {
        saved
            .and_then(|pref| {
                SortKey::from_key(&pref.column).map(|key| Self {
                    key,
                    desc: !pref.ascending,
                })
            })
            .unwrap_or_default()
    }

    /// The shared layout and the table arrow use ascending, opposite to the scan comparator.
    pub(super) fn preference(self) -> TableSortPreference {
        TableSortPreference {
            column: self.key.key().to_string(),
            ascending: !self.desc,
        }
    }
}

/// The sort after a header click.
///
/// A click on a new numeric column sorts it largest-first (a coin column A to Z); a click on the
/// sorted column flips it. The table's own first-click "ascending" is overridden on purpose.
pub(super) fn next_sort(current: Sort, clicked: SortKey) -> Sort {
    if clicked == current.key {
        Sort {
            key: clicked,
            desc: !current.desc,
        }
    } else {
        Sort {
            key: clicked,
            desc: clicked != SortKey::Coin,
        }
    }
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
///     loaded: Whether a scan for that core and generation has returned.
pub(super) fn state(core_name: Option<&str>, connected: bool, loaded: bool) -> CoinsState {
    match core_name {
        None => CoinsState::NoCore,
        Some(name) if !connected => CoinsState::Offline(name.to_string()),
        Some(_) if !loaded => CoinsState::Loading,
        Some(_) => CoinsState::Rows,
    }
}

/// Return a short explanation and the matching settings path. A hidden core already exists,
/// so sending the user to add another one would be misleading.
pub(super) fn no_core_text(hidden: bool) -> (String, String) {
    use rust_i18n::t;

    let (title, action) = if hidden {
        (t!("dock.coins.hidden"), t!("conn.card.preset"))
    } else {
        (
            t!("core_status.empty.no_cores_title"),
            t!("conn.add_core_btn"),
        )
    };
    let path = format!(
        "{} → {} → {action}",
        t!("settings.title"),
        t!("settings.page.cores.title")
    );
    (title.to_string(), path)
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

/// The value a numeric column sorts and prints by; `None` means "no history", shown as a dash.
/// A non-finite value is no measurement either.
pub(super) fn value(row: &ScreenerRow, key: SortKey) -> Option<f64> {
    let v = match key {
        SortKey::Coin => None,
        SortKey::D5m => row.range_5m_measured.then_some(row.d_5m),
        SortKey::D15m => row.range_15m_measured.then_some(row.d_15m),
        SortKey::D1h => row.coin_delta_1h,
        SortKey::D24h => row.coin_delta_24h,
    };
    v.filter(|v| v.is_finite())
}

/// Sort rows in place; rows without a value always sink to the bottom, in either direction.
pub(super) fn sort_rows(rows: &mut [ScreenerRow], sort: Sort) {
    rows.sort_by(|a, b| {
        if sort.key == SortKey::Coin {
            let ord = a.coin.cmp(&b.coin);
            return if sort.desc { ord.reverse() } else { ord };
        }
        match (value(a, sort.key), value(b, sort.key)) {
            (Some(x), Some(y)) => {
                let ord = x.total_cmp(&y);
                if sort.desc { ord.reverse() } else { ord }
            }
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.coin.cmp(&b.coin),
        }
    });
}

/// How a cell's text is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CellTone {
    /// Plain text: the coin and the unsigned ranges, which carry no direction.
    Neutral,
    Positive,
    Negative,
    /// The dash, and a signed value rounding to zero.
    Muted,
}

/// The printed text and tone of one cell.
pub(super) fn cell(row: &ScreenerRow, key: SortKey) -> (String, CellTone) {
    if key == SortKey::Coin {
        return (row.coin.clone(), CellTone::Neutral);
    }
    let Some(v) = value(row, key) else {
        return ("—".to_string(), CellTone::Muted);
    };
    match key {
        SortKey::D1h | SortKey::D24h => match fmt::signed_pct(v, compact_decimals(v)) {
            Some((text, sign)) => (
                text,
                match sign {
                    DeltaSign::Positive => CellTone::Positive,
                    DeltaSign::Negative => CellTone::Negative,
                    _ => CellTone::Muted,
                },
            ),
            None => ("—".to_string(), CellTone::Muted),
        },
        _ => match fmt::pct(v, compact_decimals(v)) {
            Some((text, _)) => (text, CellTone::Neutral),
            None => ("—".to_string(), CellTone::Muted),
        },
    }
}

/// Whether a row is the coin on the window's chart: the same core AND the same market.
pub(super) fn is_chart_row(row: &ScreenerRow, chart: Option<(CoreId, &str)>) -> bool {
    chart.is_some_and(|(core, market)| row.core == core && row.market == market)
}

/// What a click on a row opens: the row's own core and canonical market.
pub(super) fn click_target(row: &ScreenerRow) -> (CoreId, String) {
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

/// Decimals a percentage cell prints: one below 10%, none from 10% on, so a value keeps to five
/// glyphs («-9.9%», «+142%») and fits its column at the panel's minimum width.
pub(super) fn compact_decimals(v: f64) -> usize {
    if v.abs() >= 9.95 { 0 } else { 1 }
}
