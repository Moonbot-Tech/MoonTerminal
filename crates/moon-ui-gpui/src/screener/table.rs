//! Screener table columns and rows: schema, value formatting, sorting, and `MoonDataRow` rendering.

use std::collections::HashSet;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{MoonDataCell, MoonDataRow, MoonPalette, MoonTheme, MoonTone};
use rust_i18n::t;

use moon_core::config::{TableSortPreference, WindowLayout};
use moon_core::market::{DayMove, DayShape, SharedScreenerRow};
use moon_core::session::CoreId;
use moon_core::util::fmt::{self, DeltaSign};

use crate::controls::{CoinMenuCtx, CoinMenuOrigin};
use crate::design;
use crate::display_text::{flatten_lines, plural_key};
use crate::panels::common::text_tooltip_with_detail;
use crate::panels::num;
use crate::problem_report::covers::{Alias, Kind, private_cell};

use super::grouped::{LevSummary, Mode, aggregate};
use super::prepared::{Prepared, SelectedRow, account, leverage_order};
use super::view::ScreenerView;

pub(super) use crate::design::{moon, moon_alpha};

mod widths;

pub(super) use widths::{declared_width, window_columns};

/// Column definition: key, title, width, and whether the contents are right-aligned.
pub(crate) type ColDef = (&'static str, &'static str, f32, bool);

/// Table columns using untranslated Moonbot field labels, consistent with Orders and Report.
pub(crate) const COLS: &[ColDef] = &[
    ("market", "Market", 92.0, false),
    // The coin's cross-exchange identity (`ScreenerRow::identity`): `BONK` beside a Market cell
    // that reads `1kBONK` on one exchange and `1000BONK` on another. Sorting by it lines one coin
    // up across every exchange. Not a Moonbot column — Moonbot shows one exchange at a time.
    (COIN_KEY, "Coin", 70.0, false),
    // Three columns about WHERE the row is, none of them Moonbot's — Moonbot shows one exchange,
    // so it has nothing to say here. `exchange` is the venue caption every core list uses, `type`
    // the market kind of that venue, and `listed` whether the coin trades on both kinds of this
    // exchange or on this one alone, in the words of Moonbot's `ListedType` strategy filter.
    (EXCHANGE_KEY, "Exchange", 124.0, false),
    ("core", "Core", 76.0, false),
    (TYPE_KEY, "Type", 64.0, false),
    (LISTED_KEY, "Listed", 92.0, false),
    ("vol24", "Vol.", 66.0, true),
    ("hvol", "H.vol", 66.0, true),
    ("vol1m", "1m vol", 62.0, true),
    ("vol3m", "3m vol", 62.0, true),
    ("vol5m", "5m vol", 62.0, true),
    ("ask", "ASK", 88.0, true),
    ("high1h", "H.High", 88.0, true),
    ("maxord", "Max.Order", 68.0, true),
    ("d24h", "24h Delta", 68.0, true),
    // The day's change with its sign and the way the price went (`DayMove`). Not a Moonbot column:
    // its `24h Delta` beside it is the size of the day's range alone.
    (DAY_MOVE_KEY, "24h Move", 98.0, true),
    ("d3h", "3h.Delta", 62.0, true),
    ("d1h", "h.Delta", 62.0, true),
    ("d15m", "15m Delta", 68.0, true),
    ("d1m", "1m Delta", 62.0, true),
    ("d72h", "72h Delta", 66.0, true),
    ("funding", "Funding", 66.0, true),
    ("markd", "MarkPrice", 68.0, true),
    ("lev", "Leverage", 104.0, false),
    ("step", "PriceStep", 92.0, true),
    ("orders", "Orders", 54.0, true),
    // Two profit counters, named as MoonBot names them. `pnl` is the core's `TotalProfitB/L/S`
    // (the last figure the exchange pushed for the instrument); `session_profit` is the counter
    // the markets table's "Reset Session" clears. The first was titled "Session" and KEYED
    // `session` until 2026-09-12; that key is retired (see `LEGACY_SESSION_KEY`), never reused.
    ("pnl", "PnL", 76.0, true),
    ("session_profit", "Session", 76.0, true),
    ("pos", "Pos", 66.0, true),
];

/// The table column one `COLS` entry declares, headed by `title`.
///
/// One builder for the window and its layout test, so the test draws the columns the window does.
/// Columns stretch to fill a wide window and scale down in a narrow one (the table's Fit policy). The
/// header of the 24h Move says what each of its arrows means.
///
/// Args:
///     def: The column's schema entry.
///     title: Its header caption: the entry's own, or a shorter one where the table is narrow.
///
/// Returns:
///     The sortable MoonUI column, Market pinned to the left edge.
pub(crate) fn table_column(def: &ColDef, title: SharedString) -> moon_ui::MoonDataTableColumn {
    let &(key, _, width, right) = def;
    let col = moon_ui::MoonDataTableColumn::new(key, title, width).sortable(true);
    let col = if right { col.right() } else { col };
    match key {
        "market" => col.fixed_left(),
        DAY_MOVE_KEY => col.tooltip(day_move_tip()),
        _ => col,
    }
}

/// Visible columns in the default view, in source order: what a trader sees the first time, and what
/// "Default view" brings back.
pub(super) const DEFAULT_COLS: &[&str] = &[
    "market",
    "core",
    "vol24",
    "vol1m",
    "d24h",
    DAY_MOVE_KEY,
    "lev",
    "pnl",
];

/// The default view until 2026-12-22, in source order. A trader who had opened the Screener by then
/// keeps the columns he had.
const FORMER_COLS: &[&str] = &[
    "market",
    EXCHANGE_KEY,
    "core",
    "vol24",
    "hvol",
    "vol5m",
    "ask",
    "d24h",
    DAY_MOVE_KEY,
    "d1h",
    "d15m",
    "funding",
    "lev",
    "orders",
    "pnl",
    "pos",
];

/// Default sort as (key, descending).
pub(super) const DEFAULT_SORT: (&str, bool) = ("vol24", true);

/// The least volume the table ships with, as [`parse_vol`] reads it.
pub(super) const DEFAULT_MIN_VOL: &str = "1m";

/// Return the displayed title for a Screener column key.
///
/// The control bar's filters resolve their labels through the same schema as the header so the two surfaces
/// cannot drift back to different Moonbot terminology.
pub(super) fn column_title(key: &str) -> &'static str {
    COLS.iter()
        .find(|column| column.0 == key)
        .map_or("", |column| column.1)
}

/// The column key a layout saved before 2026-09-12 spelled as `session`.
///
/// That column printed the core's PnL counter under the title "Session". The key is RETIRED, not
/// reassigned: the real Session column is `session_profit`, so a saved `session` can only ever mean
/// the PnL column, and the rewrite below needs no guess about when the layout was written. Had the
/// new column taken the old key, a layout saved afterwards with PnL hidden and Session shown would
/// be indistinguishable from a pre-rename one, and every reopen would swap the two.
const LEGACY_SESSION_KEY: &str = "session";
const PNL_KEY: &str = "pnl";

/// Map a saved column key to its current spelling.
///
/// Read-side only — the visible-column list, the sort preference and the width map all pass their
/// keys through here on load, and the next write stores current keys.
///
/// Args:
///     key: A column key as it was stored.
///
/// Returns:
///     `pnl` for the retired `session` key; every other key unchanged.
pub(super) fn current_key(key: &str) -> &str {
    if key == LEGACY_SESSION_KEY {
        PNL_KEY
    } else {
        key
    }
}

/// Rewrite the retired `session` key of a saved column list to `pnl`.
///
/// Args:
///     keys: The saved visible-column keys, in whatever order they were stored.
///
/// Returns:
///     The same keys with the retired entry renamed.
pub(super) fn migrate_legacy_keys(keys: Vec<String>) -> Vec<String> {
    keys.into_iter()
        .map(|key| current_key(&key).to_string())
        .collect()
}

/// Rewrite a saved sort on the retired `session` key to `pnl`.
///
/// Args:
///     preference: The saved sort, if any.
///
/// Returns:
///     The preference with its column key brought current.
pub(super) fn migrate_legacy_sort(
    preference: Option<moon_core::config::TableSortPreference>,
) -> Option<moon_core::config::TableSortPreference> {
    preference.map(|mut p| {
        p.column = current_key(&p.column).to_string();
        p
    })
}

/// Rewrite the retired `session` key of a saved width map to `pnl`.
///
/// A width saved for the old PnL column stays with the PnL column; a layout that somehow carries
/// both keys keeps the current one, since that width was set after the rename.
///
/// Args:
///     widths: Column widths as they were stored.
///
/// Returns:
///     The map with the retired key renamed, or unchanged when it is absent.
pub(super) fn migrate_legacy_widths(
    mut widths: std::collections::HashMap<String, f32>,
) -> std::collections::HashMap<String, f32> {
    if let Some(width) = widths.remove(LEGACY_SESSION_KEY) {
        widths.entry(PNL_KEY.to_string()).or_insert(width);
    }
    widths
}

/// Key of the cross-exchange coin column.
const COIN_KEY: &str = "coin";
/// Key of the exchange column: the venue caption with its logo.
const EXCHANGE_KEY: &str = "exchange";
/// Key of the column with the day's change and its shape.
const DAY_MOVE_KEY: &str = "move24h";
/// Key of the market-kind column.
const TYPE_KEY: &str = "type";
/// Key of the cross-listing column.
const LISTED_KEY: &str = "listed";

/// How "nothing answers" is written, in the Type and Listed cells and in the lists that filter
/// them: a question mark rather than the dash, which elsewhere in this table means "nothing to
/// show". One constant, so a cell and the choice that selects it cannot be spelled differently.
pub(super) const UNKNOWN_CHOICE: &str = "?";

/// How a Listed answer that is still on its way is written: the donor that will give it has not
/// been connected for its warm-up yet. Not the question mark — that one stays for good, this one
/// turns into an answer within the minute.
const PENDING_MARK: &str = "…";

/// The last version of the stored Screener view.
///
/// Below [`CURATED_VIEW`] a stored view is thrown away for the default one. Above it a raise only adds
/// what a version ships new, and only to a view nobody changed ([`migrate_layout`]). A column that is
/// retired does not need it: its key is dropped as the stored columns, order and sort are read,
/// everything beside it stays, and a build that still has the column finds a view it need not reset.
/// The auto-figures column (`auto_figures`, retired 2026-12-21 for the Levels tab) went that way.
pub(super) const COLUMNS_MIGRATION: u32 = 5;
/// The version that installed the curated view.
const CURATED_VIEW: u32 = 4;
/// Which of [`FORMER_COLS`] came after [`CURATED_VIEW`].
const ADDED_COLS: &[&str] = &[DAY_MOVE_KEY];

/// Replace the saved view for this table and release widths and order to the column schema.
pub(super) fn reset_layout_to_default(layout: &mut WindowLayout, id: &str) {
    reset_layout_to(layout, id, DEFAULT_COLS);
}

/// [`reset_layout_to_default`], showing `cols`.
fn reset_layout_to(layout: &mut WindowLayout, id: &str, cols: &[&str]) {
    layout.table_visible_columns.insert(
        id.to_string(),
        cols.iter().map(|&key| key.to_string()).collect(),
    );
    layout.screener_columns = None;
    layout.table_sorts.insert(
        id.to_string(),
        TableSortPreference {
            column: DEFAULT_SORT.0.to_string(),
            ascending: !DEFAULT_SORT.1,
        },
    );
    layout.table_column_widths.remove(id);
    layout.table_column_order.remove(id);
}

/// Whether the Screener has been opened with this layout: every opening since the version was first
/// stored leaves it, and one before that left the window's place or a choice of columns.
fn opened_before(layout: &WindowLayout, id: &str) -> bool {
    layout.screener_columns_migration.is_some()
        || layout.screener_window.is_some()
        || layout.screener_columns.is_some()
        || layout.table_visible_columns.contains_key(id)
}

/// Bring a stored view up to [`COLUMNS_MIGRATION`] once: a pre-curated one is reset, and one that
/// still lists the default columns of its time gets the ones added since. A list the user made his
/// own stays as he made it. A first opening stores the default view.
///
/// Returns:
///     Whether the caller must save the layout.
pub(super) fn migrate_layout(layout: &mut WindowLayout, id: &str) -> bool {
    let version = layout.screener_columns_migration.unwrap_or(0);
    if version >= COLUMNS_MIGRATION {
        return false;
    }
    if version < CURATED_VIEW {
        let cols = match opened_before(layout, id) {
            true => FORMER_COLS,
            false => DEFAULT_COLS,
        };
        reset_layout_to(layout, id, cols);
    } else if let Some(keys) = layout.table_visible_columns.get_mut(id) {
        let visible = restore_visible_columns(Some(keys.clone()));
        let shipped = FORMER_COLS.iter().filter(|key| !ADDED_COLS.contains(key));
        if visible.len() == shipped.clone().count() && shipped.clone().all(|k| visible.contains(*k))
        {
            keys.extend(ADDED_COLS.iter().map(|key| key.to_string()));
        }
    }
    layout.screener_columns_migration = Some(COLUMNS_MIGRATION);
    true
}

/// Recover the visible set from saved keys, using the curated view if none remain valid.
pub(super) fn restore_visible_columns(saved: Option<Vec<String>>) -> HashSet<String> {
    let keys: HashSet<_> = saved
        .into_iter()
        .flatten()
        .filter(|key| COLS.iter().any(|column| column.0 == key))
        .collect();
    if keys.is_empty() {
        DEFAULT_COLS.iter().map(|&key| key.to_string()).collect()
    } else {
        keys
    }
}

/// Restore a visible Screener sort as `(key, descending)`.
///
/// The historical Vol.-descending default remains preferred while that column is visible. If it is
/// hidden, the first visible canonical column becomes the descending fallback so sorting can never
/// remain active behind a header the user cannot click.
pub(super) fn restore_sort(
    preference: Option<moon_core::config::TableSortPreference>,
    visible: &HashSet<String>,
) -> (String, bool) {
    preference
        .filter(|preference| {
            visible.contains(&preference.column)
                && COLS.iter().any(|column| column.0 == preference.column)
        })
        .map(|preference| (preference.column, !preference.ascending))
        .unwrap_or_else(|| {
            let key = if visible.contains(DEFAULT_SORT.0) {
                DEFAULT_SORT.0
            } else {
                COLS.iter()
                    .find(|column| visible.contains(column.0))
                    .map_or(DEFAULT_SORT.0, |column| column.0)
            };
            (key.to_string(), DEFAULT_SORT.1)
        })
}

/// Screener row data plus the displayed name of its core, `row.core`, which is also the core a
/// click opens the chart on.
pub(crate) struct Entry {
    pub(crate) row: SharedScreenerRow,
    pub(super) core_name: SharedString,
    /// Normalized search text, leaving the market's display and chart identity intact.
    pub(super) market_uc: std::sync::Arc<str>,
    /// Normalized coin text shared by all filter comparisons for this entry.
    pub(super) coin_uc: std::sync::Arc<str>,
    /// Where the row's core is connected, for the Exchange and Type columns and the Type list.
    pub(super) venue: EntryVenue,
}

impl Entry {
    /// One member in Coins needs no grouped search index or per-provider filter cache.
    pub(crate) fn single(
        row: SharedScreenerRow,
        core_name: SharedString,
        venue: EntryVenue,
    ) -> Self {
        Self {
            market_uc: row.market.to_uppercase().into(),
            coin_uc: row.coin.to_uppercase().into(),
            row,
            core_name,
            venue,
        }
    }

    /// Keep unavailable numbers behind measurements regardless of the dock's sort direction.
    pub(crate) fn missing_number(&self, key: &str) -> bool {
        (key == "d15m" && !self.row.range_15m_measured)
            || (key == DAY_MOVE_KEY && self.row.day_move.is_none())
            || !num_key(self, key).is_finite()
    }
}

/// What the table shows about the exchange a row's core is connected to.
///
/// Resolved once per core on the UI thread, where the session's venue map and the translator
/// live, and copied onto that core's rows: the caption is the same text every core list in the
/// terminal prints for it. The default — no caption, no brand, no kind — is a core the session has
/// not identified yet.
#[derive(Clone, Default)]
pub(crate) struct EntryVenue {
    /// Market-data identity, independent of its caption or whether it can be named.
    pub(super) id: Option<moon_core::feed::ExchangeId>,
    /// Retain the caption provenance with the cached text across provider changes.
    pub(super) private: bool,
    /// The venue caption, such as `Binance Futures`; empty until the core is identified.
    pub(super) label: SharedString,
    /// The brand whose logo stands beside the caption; `None` for a platform this build cannot
    /// name, which then shows its own caption and no logo.
    pub(super) brand: Option<moon_core::venue::Brand>,
    /// The venue's market kind; `None` wherever the brand is.
    pub(super) kind: Option<moon_core::venue::MarketKind>,
}

/// Where a market kind sorts in the Type column: spot, then perpetuals, then coin-margined, with
/// an unidentified exchange last in ascending order.
fn kind_rank(kind: Option<moon_core::venue::MarketKind>) -> u8 {
    use moon_core::venue::MarketKind;
    match kind {
        Some(MarketKind::Spot) => 0,
        Some(MarketKind::Futures) => 1,
        Some(MarketKind::Quarterly) => 2,
        None => 3,
    }
}

/// Read the coin table's own least volume, as it was typed into a box before the exchanges had each
/// its number (`super::volumes`): `500`, `500k` or `2m`.
pub(super) fn parse_vol(s: &str) -> f64 {
    if s.is_empty() {
        return 0.0;
    }
    let lower = s.to_lowercase();
    let (num_part, mult) = match lower.strip_suffix(['k', 'к']) {
        Some(n) => (n, 1_000.0),
        None => match lower.strip_suffix(['m', 'м']) {
            Some(n) => (n, 1_000_000.0),
            None => (lower.as_str(), 1.0),
        },
    };
    num_part
        .trim()
        .replace(',', ".")
        .parse::<f64>()
        .unwrap_or(0.0)
        * mult
}

/// Stable index sorting preserves the source order within equal keys without moving row data.
pub(crate) fn sort_indices(entries: &[Entry], order: &mut [usize], key: &str, desc: bool) {
    let direction = |ord: std::cmp::Ordering| if desc { ord.reverse() } else { ord };
    match key {
        "market" => {
            order.sort_by(|&a, &b| direction(entries[a].row.market.cmp(&entries[b].row.market)))
        }
        "core" => {
            order.sort_by(|&a, &b| direction(entries[a].core_name.cmp(&entries[b].core_name)))
        }
        COIN_KEY => {
            order.sort_by(|&a, &b| direction(entries[a].row.identity.cmp(&entries[b].row.identity)))
        }
        EXCHANGE_KEY => {
            order.sort_by(|&a, &b| direction(entries[a].venue.label.cmp(&entries[b].venue.label)))
        }
        TYPE_KEY => order.sort_by(|&a, &b| {
            direction(kind_rank(entries[a].venue.kind).cmp(&kind_rank(entries[b].venue.kind)))
        }),
        LISTED_KEY => {
            order.sort_by(|&a, &b| direction(entries[a].row.listing.cmp(&entries[b].row.listing)))
        }
        "lev" => {
            let values: Vec<_> = entries.iter().map(lev_sort).collect();
            order.sort_by(|&a, &b| direction(values[a].cmp(&values[b])));
        }
        _ => {
            let values: Vec<_> = entries
                .iter()
                .map(|entry| float_sort_key(num_key(entry, key)))
                .collect();
            order.sort_by(|&a, &b| direction(values[a].cmp(&values[b])));
        }
    }
}

/// The signed integer ordering used by `f64::total_cmp`, including NaN payloads and signed zero.
fn float_sort_key(value: f64) -> i64 {
    let bits = value.to_bits() as i64;
    bits ^ (((bits >> 63) as u64 >> 1) as i64)
}

/// One row's Leverage key, by the rule the grouped view sorts with: a row is a group of one.
fn lev_sort(e: &Entry) -> (i32, i32) {
    leverage_order(aggregate([account(&e.row)]).lev)
}

fn num_key(e: &Entry, key: &str) -> f64 {
    let r = &e.row;
    match key {
        "vol24" => r.vol_24h,
        "hvol" => r.vol_1h,
        "vol1m" => r.vol_1m,
        "vol3m" => r.vol_3m,
        "vol5m" => r.vol_5m,
        "ask" => r.ask,
        "high1h" => r.high_1h,
        "maxord" => r.max_order,
        "d24h" => r.d_24h,
        "d3h" => r.d_3h,
        "d1h" => r.d_1h,
        "d15m" => r.d_15m,
        "d1m" => r.d_1m,
        "d72h" => r.d_72h,
        "funding" => r.funding_pct,
        "markd" => r.mark_delta_pct.unwrap_or(0.0),
        // Among the zeros too, by the rule `session_profit` states below.
        DAY_MOVE_KEY => r.day_move.map_or(0.0, |day| day.change_pct),
        "step" => r.price_step,
        "orders" => f64::from(r.orders),
        "pnl" => r.core_pnl,
        // An unstated counter sorts with the zeros, as `markd` does above: there is no order among
        // "unknown", and pinning it to either end would push a whole older core to the top.
        "session_profit" => r.session.unwrap_or(0.0),
        "pos" => r.pos_size,
        _ => 0.0,
    }
}

/// Signed-percentage cell for values whose direction is semantically meaningful.
///
/// A value rounding to zero renders unsigned and muted: a raw `{:+.1}` prints "-0.0%" for any
/// small negative, which reads as a decline that is not there.
fn signed_pct_cell(v: f64) -> MoonDataCell {
    pct_cell(fmt::signed_pct(v, 1))
}

/// Render a formatted percentage with the standard sign→tone mapping.
fn pct_cell(formatted: Option<(String, DeltaSign)>) -> MoonDataCell {
    let (text, tone) = pct_parts(formatted);
    MoonDataCell::text(text).tone(tone)
}

/// A percentage cell that also explains itself on hover.
///
/// An ELEMENT cell rather than [`pct_cell`]'s text cell, because MoonUI's table drops a text
/// cell's own tooltip and shows only the cell's text when it overflows (the reason
/// `panels/core_status/table.rs::api_key_cell` is built the same way). The tone still reaches the
/// text through the cell's style cascade, so the two read identically until hovered.
///
/// Args:
///     formatted: The value as [`pct_cell`] takes it.
///     tip: The hover text.
fn pct_cell_with_tip(formatted: Option<(String, DeltaSign)>, tip: String) -> MoonDataCell {
    let (text, tone) = pct_parts(formatted);
    MoonDataCell::element(div().child(text))
        .tone(tone)
        .tooltip(tip)
}

/// The text and tone [`pct_cell`] and [`pct_cell_with_tip`] both print: one copy of the sign rule.
fn pct_parts(formatted: Option<(String, DeltaSign)>) -> (String, MoonTone) {
    match formatted {
        Some((text, sign)) => (
            text,
            sign.pick(MoonTone::Positive, MoonTone::Danger, MoonTone::Muted),
        ),
        None => ("—".to_string(), MoonTone::Muted),
    }
}

/// The arrows of a day's shape.
fn day_arrows(shape: DayShape) -> &'static str {
    match shape {
        DayShape::Flat => "↔",
        DayShape::Up => "↑",
        DayShape::Down => "↓",
        DayShape::UpAndBack => "↑↓",
        DayShape::DownAndBack => "↓↑",
    }
}

/// Characters of a 24h Move cell: two for the arrows, a space, and `+123.4%`.
const DAY_MOVE_CHARS: usize = 10;

/// The way the price went over the day and its signed change: a column too narrow for both cuts the end
/// of the number, never the arrows.
///
/// Args:
///     in_line: Whether the arrows of different rows stand under one another. That takes places a narrow
///         dock has no room for: there the number would be cut for them.
fn day_move_cell(day: Option<DayMove>, in_line: bool) -> MoonDataCell {
    let change = day.and_then(|day| Some((day.shape, fmt::signed_pct(day.change_pct, 1)?)));
    pct_cell(change.map(|(shape, (change, sign))| {
        let text = match in_line {
            true => day_move_text(shape, &change),
            false => format!("{}\u{a0}{change}", day_arrows(shape)),
        };
        (text, sign)
    }))
}

/// The arrows and the number, each in its own places of the table's fixed-width face, so that both stay
/// in line from row to row.
fn day_move_text(shape: DayShape, change: &str) -> String {
    let places = DAY_MOVE_CHARS - 3;
    format!("{:<2} {change:>places$}", day_arrows(shape)).replace(' ', "\u{a0}")
}

/// What the 24h Move shows, and what each of its arrows means.
fn day_move_tip() -> String {
    let ways = [
        (DayShape::Up, t!("screener.move.up")),
        (DayShape::Down, t!("screener.move.down")),
        (DayShape::UpAndBack, t!("screener.move.up_and_back")),
        (DayShape::DownAndBack, t!("screener.move.down_and_back")),
        (DayShape::Flat, t!("screener.move.flat")),
    ];
    let ways = ways.map(|(shape, words)| format!("{} {words}", day_arrows(shape)));
    format!("{}\n{}", t!("screener.level.change_tip"), ways.join("\n"))
}

/// Signed dollar cell for a profit counter, at the two fixed places a money column lines up on.
///
/// Sign and tone come from the ROUNDED value, through the shared rule: a loss of a tenth of a cent
/// would otherwise print `-0.00$` in red, a minus wearing a zero. A value that is not a number
/// prints the dash.
fn money_cell(v: f64) -> MoonDataCell {
    match fmt::signed_fixed(v, 2) {
        Some((text, sign)) => private_cell(Kind::Sum, format!("{text}$")).tone(sign.pick(
            MoonTone::Positive,
            MoonTone::Danger,
            MoonTone::Muted,
        )),
        None => MoonDataCell::text("—").tone(MoonTone::Muted),
    }
}

/// Edge of the bell after a coin's name and the gap before it, in design units.
const ALERT_BELL: (f32, f32) = (10.0, 4.0);
/// Edge of an exchange logo and the gap after it, in design units.
const EXCHANGE_LOGO: (f32, f32) = (13.0, 5.0);

/// What every row of one frame shares: the translated captions and the logo geometry.
///
/// Resolved once per table build on the UI thread — the row closure runs per visible row per
/// frame, and a dictionary lookup and a theme read in each of them would be paid forty times for
/// values that cannot differ between rows.
pub(crate) struct RowStyle {
    /// Whether the exchange logos have been rasterized; until then the cell draws its caption
    /// alone rather than decoding an image inside a frame.
    pub(super) logos_ready: bool,
    /// Edge of a logo and the gap after it, already in theme pixels.
    pub(super) logo_px: Pixels,
    pub(super) logo_gap: Pixels,
    /// Edge of the bell after the name of a coin with an alert and the gap before it, in theme pixels.
    pub(super) bell_px: Pixels,
    pub(super) bell_gap: Pixels,
    /// What the tooltip of a coin's name says when it takes a double click to open the coin; `None` when
    /// one click does.
    pub(super) double_click_hint: Option<SharedString>,
    /// Base font size passed to MoonDataCell to render the exchange caption.
    pub(super) exchange_font_base: f32,
    /// Rendered ellipsis width at the exchange caption's font size.
    pub(super) exchange_ellipsis: Pixels,
    /// Captions of the three market kinds, in [`kind_rank`] order.
    pub(super) kinds: [SharedString; 3],
    pub(super) both: SharedString,
    pub(super) spot_only: SharedString,
    pub(super) futures_only: SharedString,
}

impl RowStyle {
    /// Resolve common captions and geometry once per table instead of once per row.
    pub(crate) fn new(cx: &App, logos_ready: bool) -> Self {
        let [both, spot_only, futures_only] = short_listed_captions();
        let (exchange_font_base, exchange_ellipsis) = exchange_caption_metrics(cx);
        Self {
            logos_ready,
            logo_px: design::ui_px(cx, EXCHANGE_LOGO.0),
            logo_gap: design::ui_px(cx, EXCHANGE_LOGO.1),
            bell_px: design::ui_px(cx, ALERT_BELL.0),
            bell_gap: design::ui_px(cx, ALERT_BELL.1),
            double_click_hint: None,
            exchange_font_base,
            exchange_ellipsis,
            kinds: short_kind_captions(),
            both,
            spot_only,
            futures_only,
        }
    }
}

/// Localized Type cell captions in the same order as `kind_rank`.
pub(super) fn short_kind_captions() -> [SharedString; 3] {
    [
        t!("screener.kind_short_spot").to_string().into(),
        t!("screener.kind_short_futures").to_string().into(),
        t!("screener.kind_short_quarterly").to_string().into(),
    ]
}

/// Localized Listed cell captions for Both, Spot Only, and Futures Only.
pub(super) fn short_listed_captions() -> [SharedString; 3] {
    [
        t!("screener.listed_short_both").to_string().into(),
        t!("screener.listed_short_spot_only").to_string().into(),
        t!("screener.listed_short_futures_only").to_string().into(),
    ]
}

/// Exchange captions sit half a design pixel below the terminal body text.
const EXCHANGE_FONT_STEP: f32 = -0.5;

/// Resolve the cell's base font size and measure its ellipsis at the same density-tier size.
pub(super) fn exchange_caption_metrics(cx: &App) -> (f32, Pixels) {
    let text = cx.text_system();
    let font = text.resolve_font(&font(MoonTheme::active_tokens(cx).font_family(true)));
    let size = design::t_body_step_px(cx, EXCHANGE_FONT_STEP);
    let ellipsis = text.layout_width(font, size, '…').ceil();
    (design::body_font_base(cx, EXCHANGE_FONT_STEP), ellipsis)
}

/// Keep the caption on the first line even when the logo has to wrap out of sight.
fn exchange_cell(venue: &EntryVenue, style: &RowStyle) -> MoonDataCell {
    let logo = style
        .logos_ready
        .then_some(venue.brand)
        .flatten()
        .and_then(crate::media::exchange_logos::exchange_logo);
    let (logo_px, logo_gap) = (style.logo_px, style.logo_gap);
    let minimum_caption = style.exchange_ellipsis;
    let inset = if logo.is_some() {
        logo_px + logo_gap
    } else {
        px(0.0)
    };
    MoonDataCell::element(
        div()
            .min_w_0()
            .w_full()
            .h_full()
            .overflow_hidden()
            // The caption is the first flex item, so wrapping keeps it and clips the logo.
            .flex()
            .flex_row_reverse()
            .flex_wrap()
            .content_start()
            .items_center()
            .gap(logo_gap)
            .child(
                div()
                    .flex_1()
                    .min_w(minimum_caption)
                    .h_full()
                    .flex()
                    .items_center()
                    .child(crate::problem_report::covers::covered_if(
                        venue.private,
                        div().min_w_0().truncate().child(venue.label.clone()),
                    )),
            )
            .when_some(logo, |cell, logo| {
                cell.child(
                    div()
                        .debug_selector(|| "screener-exchange-logo".to_string())
                        .flex_none()
                        .size(logo_px)
                        .child(img(logo).size_full()),
                )
            }),
    )
    .font_size(style.exchange_font_base)
    .overflow_tooltip_with_inset(venue.label.clone(), inset, minimum_caption)
}

/// Format a leverage summary with a compact suffix for its known margin modes.
pub(super) fn lev_text(lev: LevSummary) -> String {
    let suffix = |mode| match mode {
        Mode::I => " I",
        Mode::C => " C",
        Mode::Mixed => " I/C",
        Mode::Unknown => "",
    };
    match lev {
        LevSummary::None => "—".into(),
        LevSummary::Max(max) => max.to_string(),
        LevSummary::Same { x, max, mode } => format!("{x} / {max}{}", suffix(mode)),
        LevSummary::Range { lo, hi, max, mode } => format!("{lo}–{hi} / {max}{}", suffix(mode)),
    }
}

/// Show the lead name for a singleton and a localized count for a multi-member group.
fn core_label(name: &SharedString, n: usize) -> SharedString {
    if n < 2 {
        name.clone()
    } else {
        let key = plural_key("screener.core_group", n as u64);
        t!(key.as_str(), n = n).to_string().into()
    }
}

/// List at most eight visible members, with their own leverage and PnL.
fn core_tooltip(entries: &[Entry], members: &[usize]) -> String {
    const LIMIT: usize = 8;
    let mut lines: Vec<_> = members
        .iter()
        .take(LIMIT)
        .map(|&index| {
            let entry = &entries[index];
            let name = flatten_lines(&entry.core_name);
            let lev = lev_text(aggregate([account(&entry.row)]).lev);
            let pnl = fmt::signed_fixed(entry.row.core_pnl, 2)
                .map_or_else(|| "—".into(), |(text, _)| format!("{text}$"));
            format!("{name} · {lev} · {pnl}")
        })
        .collect();
    if members.len() > LIMIT {
        let n = members.len() - LIMIT;
        let key = plural_key("screener.core_group_more", n as u64);
        lines.push(t!(key.as_str(), n = n).to_string());
    }
    lines.join("\n")
}

/// Truncate the core count above its dotted underline and build its breakdown on hover.
fn core_cell(
    e: &Entry,
    row: &SelectedRow,
    prepared: &Arc<Prepared>,
    p: MoonPalette,
) -> MoonDataCell {
    let label = core_label(
        &e.core_name,
        row.group.as_ref().map_or(1, |group| group.members.len()),
    );
    let Some(group) = row.group.as_ref().filter(|group| group.members.len() > 1) else {
        return private_cell(Kind::Name(Alias::Core(e.row.core)), label).tone(MoonTone::Muted);
    };
    let members = group.members.clone();
    let prepared = prepared.clone();
    let color = rgb(MoonTone::Accent.color(p));
    MoonDataCell::element(
        div()
            .id(SharedString::from(format!(
                "scr-cores-{}-{}",
                e.row.core, e.row.market
            )))
            .relative()
            .min_w_0()
            .text_color(color)
            .child(div().min_w_0().truncate().child(label))
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(1.0))
                    .bg(checkerboard(color, 1.0)),
            )
            .tooltip(move |window, cx| {
                let text = core_tooltip(&prepared.entries, &members);
                crate::panels::common::tooltip_face(text, true, Some(440.0))(window, cx)
            }),
    )
}

/// Render market columns from the lead and account columns from its visible group.
///
/// Args:
///     belled: Whether an alert stands on the coin.
pub(super) fn screener_row(
    row: &SelectedRow,
    prepared: &Arc<Prepared>,
    view: &WeakEntity<ScreenerView>,
    p: MoonPalette,
    cols: &[&ColDef],
    style: &RowStyle,
    belled: bool,
) -> MoonDataRow {
    let e = &prepared.entries[row.lead];
    let r = &e.row;
    let acct = row
        .group
        .as_ref()
        .map_or_else(|| aggregate([account(r)]), |group| group.agg);
    market_row(e, acct, cols, style, Some((row, prepared, view, p, belled)))
}

/// Render a single-core row without the Screener window's grouped tooltips and market menu.
pub(crate) fn coins_row(e: &Entry, cols: &[&ColDef], style: &RowStyle) -> MoonDataRow {
    market_row(e, aggregate([account(&e.row)]), cols, style, None)
}

/// Only the Screener host has grouped rows, a market context menu and a bell on a coin with an alert.
type ScreenerCells<'a> = (
    &'a SelectedRow,
    &'a Arc<Prepared>,
    &'a WeakEntity<ScreenerView>,
    MoonPalette,
    bool,
);

/// Share all numeric cells and venue labels while leaving window-specific actions to the host.
fn market_row(
    e: &Entry,
    acct: super::grouped::Aggregate,
    cols: &[&ColDef],
    style: &RowStyle,
    screener: Option<ScreenerCells<'_>>,
) -> MoonDataRow {
    use moon_core::market::listing::Listing;
    let r = &e.row;
    // Every Screener delta is an unsigned retained-range magnitude. One formatter keeps all six
    // periods free of a misleading forced sign while preserving the shared zero rounding.
    let delta_cell = |v: f64| pct_cell(fmt::pct(v, 1));
    // Volumes are lone figures beside a coin, MoonBot's markets-table spelling: the label form,
    // the same one the detect cards print the same volume in.
    let vol_cell = |v: f64| {
        if v > 0.0 {
            MoonDataCell::text(fmt::short(v, fmt::Form::Label))
        } else {
            MoonDataCell::text("0").tone(MoonTone::Muted)
        }
    };
    let cells: Vec<MoonDataCell> = cols
        .iter()
        .map(|&&(key, ..)| match key {
            _ if screener.is_none() && e.missing_number(key) => {
                MoonDataCell::text("—").tone(MoonTone::Muted)
            }
            "market" => match screener {
                Some((row, prepared, view, p, belled)) => {
                    market_cell(row, prepared, view, p, style, belled)
                }
                None => MoonDataCell::text(r.market.clone()),
            },
            COIN_KEY => match r.identity.is_empty() {
                true => MoonDataCell::text("—").tone(MoonTone::Muted),
                false => MoonDataCell::text(r.identity.clone()),
            },
            "core" => match screener {
                Some((row, prepared, _, p, _)) => core_cell(e, row, prepared, p),
                None => private_cell(Kind::Name(Alias::Core(r.core)), e.core_name.clone())
                    .tone(MoonTone::Muted),
            },
            EXCHANGE_KEY => match e.venue.label.is_empty() {
                true => MoonDataCell::text("—").tone(MoonTone::Muted),
                false => exchange_cell(&e.venue, style),
            },
            TYPE_KEY => match e.venue.kind {
                Some(kind) => {
                    MoonDataCell::text(style.kinds[usize::from(kind_rank(Some(kind)))].clone())
                }
                None => MoonDataCell::text(UNKNOWN_CHOICE).tone(MoonTone::Muted),
            },
            // The one-sided answers are the reason the column exists, so they carry the accent;
            // `Both` is the unremarkable case, unknown is the muted question mark and an answer
            // still on its way the muted ellipsis.
            LISTED_KEY => match r.listing {
                Listing::Pending => MoonDataCell::text(PENDING_MARK).tone(MoonTone::Muted),
                Listing::Both => MoonDataCell::text(style.both.clone()).tone(MoonTone::Muted),
                Listing::SpotOnly => {
                    MoonDataCell::text(style.spot_only.clone()).tone(MoonTone::Accent)
                }
                Listing::FuturesOnly => {
                    MoonDataCell::text(style.futures_only.clone()).tone(MoonTone::Accent)
                }
                Listing::Unknown => MoonDataCell::text(UNKNOWN_CHOICE).tone(MoonTone::Muted),
            },
            "vol24" => vol_cell(r.vol_24h),
            "hvol" => vol_cell(r.vol_1h),
            "vol1m" => vol_cell(r.vol_1m),
            "vol3m" => vol_cell(r.vol_3m),
            "vol5m" => vol_cell(r.vol_5m),
            "ask" => MoonDataCell::text(num(r.ask)),
            "high1h" => {
                if r.high_1h > 0.0 {
                    MoonDataCell::text(num(r.high_1h))
                } else {
                    MoonDataCell::text("—").tone(MoonTone::Muted)
                }
            }
            "maxord" => vol_cell(r.max_order),
            "d24h" => delta_cell(r.d_24h),
            DAY_MOVE_KEY => day_move_cell(r.day_move, screener.is_some()),
            "d3h" => delta_cell(r.d_3h),
            "d1h" => delta_cell(r.d_1h),
            "d15m" => delta_cell(r.d_15m),
            "d1m" => delta_cell(r.d_1m),
            // A Compact core retains about 25 hours of candles, so its "72h" range covers that
            // much: the value stays as Moonbot prints it, and the tooltip says what it covers.
            "d72h" if r.compact_history => pct_cell_with_tip(
                fmt::pct(r.d_72h, 1),
                t!("screener.d72h_compact_tip").to_string(),
            ),
            "d72h" => delta_cell(r.d_72h),
            // Moonbot convention: negative funding is green and positive funding is orange; the
            // first two arguments are swapped to express that inverted sign mapping.
            "funding" => match fmt::signed_pct(r.funding_pct, 2) {
                Some((text, sign)) => MoonDataCell::text(text).tone(sign.pick(
                    MoonTone::Negative,
                    MoonTone::Positive,
                    MoonTone::Muted,
                )),
                None => MoonDataCell::text("—").tone(MoonTone::Muted),
            },
            "markd" => match r.mark_delta_pct {
                Some(v) => signed_pct_cell(v),
                None => MoonDataCell::text("—").tone(MoonTone::Muted),
            },
            "lev" => MoonDataCell::text(lev_text(acct.lev)).tone(match acct.lev {
                LevSummary::Same { .. } | LevSummary::Range { .. } => MoonTone::Default,
                LevSummary::None | LevSummary::Max(_) => MoonTone::Muted,
            }),
            "step" => {
                // Show the price step as a percentage of ask and as an absolute value, matching
                // Moonbot's `0.01% / 0.001` format.
                if r.price_step > 0.0 && r.ask > 0.0 {
                    MoonDataCell::text(format!(
                        "{:.2}% / {}",
                        r.price_step / r.ask * 100.0,
                        num(r.price_step)
                    ))
                    .tone(MoonTone::Muted)
                } else {
                    MoonDataCell::text("—").tone(MoonTone::Muted)
                }
            }
            "orders" => {
                if acct.orders > 0 {
                    MoonDataCell::text(acct.orders.to_string()).tone(MoonTone::Accent)
                } else {
                    MoonDataCell::text("0").tone(MoonTone::Muted)
                }
            }
            "pnl" => money_cell(acct.pnl),
            // The amount is absent only when every visible member leaves it unstated.
            "session_profit" => match acct.session {
                Some(v) => money_cell(v),
                None => MoonDataCell::text("—").tone(MoonTone::Muted),
            },
            "pos" => {
                if acct.pos != 0.0 {
                    private_cell(Kind::Sum, num(acct.pos))
                } else {
                    private_cell(Kind::Sum, "0").tone(MoonTone::Muted)
                }
            }
            _ => MoonDataCell::text(""),
        })
        .collect();
    MoonDataRow::new(cells)
}

/// Keep the visible lead's copy identity alongside the chart member and group menu scope.
pub(super) struct MarketTarget {
    lead_core: CoreId,
    core: CoreId,
    market: String,
    coin: String,
    members: Option<Vec<CoreId>>,
}

impl MarketTarget {
    /// Capture the clicked row's lead and resolve navigation and blacklist targets.
    pub(super) fn new(row: &SelectedRow, entries: &[Entry]) -> Self {
        let lead = &entries[row.lead].row;
        let chart = &row.chart_entry(entries).row;
        Self {
            lead_core: lead.core,
            core: chart.core,
            market: chart.market.clone(),
            coin: chart.coin.clone(),
            members: row.group.as_ref().map(|group| {
                group
                    .members
                    .iter()
                    .map(|&index| entries[index].row.core)
                    .collect()
            }),
        }
    }

    /// Limit grouped menu actions to cores represented by the clicked row.
    pub(super) fn admits_core(&self, core: CoreId) -> bool {
        self.members
            .as_ref()
            .is_none_or(|members| members.contains(&core))
    }

    /// Identify the displayed row for copy, even when a different member owns the chart.
    pub(super) fn copy_identity(&self) -> (CoreId, &str) {
        (self.lead_core, &self.market)
    }
}

/// Open the shared menu for the chart member, intersecting group members with the live scope.
fn open_screener_coin_menu(
    target: &MarketTarget,
    view: &Entity<ScreenerView>,
    pos: Point<Pixels>,
    window: &mut Window,
    app: &mut App,
) {
    app.stop_propagation();
    let core = target.core;
    let panel = view.read(app);
    let backend = panel.backend.clone();
    let (selected_cores, core_name) = {
        let b = backend.read(app);
        let preset = b.display_preset(crate::workspace::DisplayOwner::Singleton);
        let sessions = b.session.sessions();
        let venues = b.session.core_venues();
        let selected: Vec<CoreId> = sessions
            .iter()
            .map(|session| session.id)
            .filter(|&id| b.core_displayed(preset, id) && panel.source_admits(id, venues))
            .filter(|&id| target.admits_core(id))
            .collect();
        let name = sessions
            .iter()
            .find(|session| session.id == core)
            .map(|session| session.name.clone())
            .unwrap_or_default();
        (selected, name)
    };
    let screener_copy = super::coin_copy::copy_items(panel.coin_lists(target.copy_identity()));
    let ctx = CoinMenuCtx {
        core,
        core_name,
        market: target.market.clone(),
        coin: target.coin.clone(),
        selected_cores,
        strat_id: None,
        strat_name: None,
        order: None,
        workspace_group: None,
        side: None,
        short: false,
        origin: CoinMenuOrigin::OrderTable,
        history: None,
        report: None,
        screener_copy,
    };
    crate::controls::open_coin_menu(ctx, backend, pos, window, app);
}

/// Open the preferred member's chart on a click on the name and the group's menu on a right click
/// anywhere in the cell. The room right of the name is the row's, and so is every click on a name that
/// opens with a double one: the row chooses with one click and opens with two already.
///
/// Args:
///     belled: Whether an alert stands on the coin. The bell is a part of the name: a press on it is a
///         press on the name, and a name too long gives way to it.
fn market_cell(
    row: &SelectedRow,
    prepared: &Arc<Prepared>,
    view: &WeakEntity<ScreenerView>,
    p: MoonPalette,
    style: &RowStyle,
    belled: bool,
) -> MoonDataCell {
    let lead = &prepared.entries[row.lead].row;
    let id = SharedString::from(format!("scr-mkt-{}-{}", lead.core, lead.market));
    let label = SharedString::from(lead.coin.as_str());
    let row = row.clone();
    let prepared = prepared.clone();
    let view = view.clone();
    let row_menu = row.clone();
    let prepared_menu = prepared.clone();
    let view_menu = view.clone();
    let name = div()
        .id(id)
        .debug_selector(|| format!("screener-name:{label}"))
        .min_w_0()
        .h_full()
        .flex()
        .items_center()
        .cursor_pointer()
        .text_color(rgb(MoonTone::Accent.color(p)))
        .child(div().min_w_0().truncate().child(label.clone()))
        .when(belled, |name| {
            name.child(
                svg()
                    .debug_selector(|| "screener-alert-bell".into())
                    .path("icons/bell.svg")
                    .flex_none()
                    .size(style.bell_px)
                    .ml(style.bell_gap)
                    .text_color(moon(p.yellow)),
            )
        });
    let name = match style.double_click_hint.clone() {
        // The table's tooltip of a name cut short stands under this one, so the name is in both.
        Some(hint) => name.tooltip(text_tooltip_with_detail(label.clone(), hint)),
        None => name.on_click(move |_, _window, app| {
            let chart = &row.chart_entry(&prepared.entries).row;
            let _ = view.update(app, |this, cx| {
                this.open_coin(chart.core, chart.market.clone(), cx);
            });
        }),
    };
    MoonDataCell::element(
        div()
            .min_w_0()
            .w_full()
            .h_full()
            .flex()
            .child(name)
            .on_mouse_down(
                MouseButton::Right,
                move |event: &MouseDownEvent, window, app| {
                    if let Some(view) = view_menu.upgrade() {
                        let target = MarketTarget::new(&row_menu, &prepared_menu.entries);
                        open_screener_coin_menu(&target, &view, event.position, window, app);
                    }
                },
            ),
    )
    .weight(500.0)
    .overflow_tooltip_with_inset(
        label,
        match belled {
            true => style.bell_px + style.bell_gap,
            false => px(0.0),
        },
        px(0.0),
    )
}

#[cfg(test)]
pub(super) mod tests;
