//! Report table columns, cells, and headers: column descriptors, DB-value display formatting,
//! raw-schema titles, and base widths.

use super::*;
use crate::controls::coin_menu::ReportRowMenu;
use crate::controls::{CoinMenuCtx, CoinMenuOrigin};
use crate::problem_report::covers::{Alias, covered_name, covered_sum, covered_whole};
use moon_core::db::{QuoteCurrency, ReportAxis, ValueDecode};
use rust_i18n::t;

/// Report column that is redundant when a group-owned Auto workspace selects one core.
const CORE_NAME_COLUMN: &str = "core_name";

/// Per-row rendering context shared by every generic cell in one Report row.
///
/// Built ONCE at the top of [`report_data_row`] and passed by reference, so [`report_data_cell`]
/// takes four parameters instead of eight — it already sat at the `too_many_arguments` clippy
/// threshold (7, no raised limit in `clippy.toml`), and `docs/AGENT_RULES.md` rule 17 bans an
/// `#[allow]` to paper over it.
struct RowCellCtx<'a> {
    quote: Option<QuoteCurrency>,
    profit: RowProfit,
    p: MoonPalette,
    axis: &'a ReportAxis,
    core_uid: u64,
    display_zone: &'a TimeZone,
    /// Only these dates can be too narrow before the table distributes spare space.
    dates_to_fit: &'a [&'static str],
}

/// Report date columns whose complete text carries seconds (#1391).
///
/// The two stamps a trader reads to tell fills apart inside one minute, and the two MoonBot's own
/// report prints with seconds. `sellsetdate` and `last_update_at` stay on minutes: nobody asked
/// for them, and seconds would only make two more columns wider.
pub(super) const SECOND_DATE_COLUMNS: [&str; 2] = ["buydate", "closedate"];

/// How much of its clock one Report date cell prints.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DateForm {
    /// The column's complete text: `YYYY-MM-DD HH:MM:SS` for [`SECOND_DATE_COLUMNS`],
    /// `YYYY-MM-DD HH:MM` for every other date column. What the cell paints when it has the room,
    /// what the hover always says, and what the exports and the clipboard copy carry.
    Full,
    /// `YYYY-MM-DD HH:MM` for every date column: what a cell too narrow for its seconds paints
    /// instead of an ellipsis running through them.
    Minute,
}

/// Format one Report date column's stored value in the requested form.
///
/// The single place the grid, the natural-width measurement, CSV, XLSX and the clipboard copy
/// turn a stored stamp into text, so none of them can disagree about the zone, the missing-close
/// sentinel, or which columns carry seconds.
///
/// Args:
///     col: Runtime report column name.
///     v: Database value from the row.
///     axis: Time axis for the replicated columns.
///     core_uid: The row's owning core, needed by the axis conversion.
///     display_zone: User-selected zone for the terminal-authored column.
///     form: Complete text, or the minute form of a narrow cell.
///
/// Returns:
///     The formatted stamp; empty for a non-date column, an unreadable value, a missing close or a
///     non-positive instant.
pub(super) fn date_text(
    col: &str,
    v: &Value,
    axis: &ReportAxis,
    core_uid: u64,
    display_zone: &TimeZone,
    form: DateForm,
) -> String {
    let Some((secs, zone)) = date_cell_instant(col, v, axis, core_uid, display_zone) else {
        return String::new();
    };
    if form == DateForm::Full && SECOND_DATE_COLUMNS.contains(&col) {
        moon_core::util::display_time::format_second(secs, zone)
    } else {
        moon_core::util::display_time::format_minute(secs, zone)
    }
}

/// Exact Report row identity needed to open its chart and durable history.
pub(super) struct ReportCoinTarget {
    /// Core that recorded the displayed row.
    core_uid: u64,
    /// Shared published filter snapshot, copied into an owned request only on activation.
    published_filter: Arc<ReportFilter>,
    /// Keep the full identity for selection, even when several rows share a coin.
    key: Option<selection::ReportRowKey>,
    /// A replacement replica can reuse the same record number for another trade.
    epoch: Option<i32>,
}

impl ReportCoinTarget {
    /// Capture the trade shown in the frame that owns the click handler.
    pub(super) fn from_row(data: &ReportData, row: usize) -> Self {
        let core_uid = data.core_uids.get(row).copied().unwrap_or_default();
        Self {
            core_uid,
            published_filter: data.filter.clone(),
            key: data.row_keys.get(row).copied().flatten(),
            epoch: data.epochs.get(&core_uid).copied(),
        }
    }

    /// The chart takes a record number within the captured core.
    fn focus_record_id(&self) -> Option<i64> {
        self.key.map(|key| match key {
            selection::ReportRowKey::Replicated { rec_id, .. } => rec_id,
            selection::ReportRowKey::Legacy { db_id, .. } => db_id,
        })
    }

    /// A refresh between painting and clicking may have reordered or removed the trade.
    pub(super) fn current_row(&self, data: &ReportData) -> Option<usize> {
        let key = self.key?;
        if matches!(key, selection::ReportRowKey::Replicated { .. })
            && self.epoch != data.epochs.get(&self.core_uid).copied()
        {
            return None;
        }
        data.row_keys.iter().position(|row| *row == Some(key))
    }
}

/// Report-only context surrounding one row's shared coin menu.
pub(super) struct ReportCoinMenuScope {
    /// Exact row target and published query identity.
    pub(super) target: ReportCoinTarget,
    /// Cores represented by bulk menu actions in the current panel scope.
    pub(super) selected_cores: Vec<u64>,
    /// Group that owns workspace navigation, or `None` for standalone Report.
    pub(super) workspace_group: Option<String>,
}

/// Return whether one runtime column is available in the current display context.
///
/// Args:
///     column: Runtime Report column name.
///     hide_core_name: Whether the group-owned AutoCore lens suppresses `core_name`.
///
/// Returns:
///     `false` only for contextually hidden `core_name`; raw saved preferences are untouched.
pub(super) fn column_is_available(column: &str, hide_core_name: bool) -> bool {
    !(hide_core_name && column == CORE_NAME_COLUMN)
}

/// Iterate runtime columns available in the current display context.
///
/// Args:
///     cols: Complete runtime Report schema.
///     hide_core_name: Whether the group-owned AutoCore lens suppresses `core_name`.
///
/// Returns:
///     Source index and column reference pairs in runtime-schema order.
pub(super) fn available_columns(
    cols: &[String],
    hide_core_name: bool,
) -> impl Iterator<Item = (usize, &String)> {
    cols.iter()
        .enumerate()
        .filter(move |(_, column)| column_is_available(column, hide_core_name))
}

/// Iterate saved-visible runtime columns after applying the contextual display lens.
///
/// Args:
///     cols: Complete runtime Report schema.
///     visible: Raw user-saved visible-column names.
///     hide_core_name: Whether the group-owned AutoCore lens suppresses `core_name`.
///
/// Returns:
///     Effectively visible source index and column reference pairs in runtime-schema order.
pub(super) fn effective_visible_columns<'a>(
    cols: &'a [String],
    visible: &'a HashSet<String>,
    hide_core_name: bool,
) -> impl Iterator<Item = (usize, &'a String)> + 'a {
    available_columns(cols, hide_core_name).filter(|(_, column)| visible.contains(column.as_str()))
}

/// Return whether every contextually available runtime column is saved as visible.
///
/// Args:
///     cols: Complete runtime Report schema.
///     visible: Raw user-saved visible-column names.
///     hide_core_name: Whether the group-owned AutoCore lens suppresses `core_name`.
///
/// Returns:
///     `true` only when at least one column is available and all available columns are visible.
pub(super) fn all_available_columns_visible(
    cols: &[String],
    visible: &HashSet<String>,
    hide_core_name: bool,
) -> bool {
    let mut available = available_columns(cols, hide_core_name).map(|(_, column)| column);
    available
        .next()
        .is_some_and(|first| visible.contains(first.as_str()))
        && available.all(|column| visible.contains(column.as_str()))
}

/// Toggle all contextually available columns while preserving unavailable saved preferences.
///
/// Args:
///     cols: Complete runtime Report schema.
///     visible: Raw user-saved visible-column names.
///     hide_core_name: Whether the group-owned AutoCore lens suppresses `core_name`.
///
/// Returns:
///     Replacement saved set. Turning an all-on context off retains its first available column;
///     unavailable columns such as dormant `core_name` are copied through unchanged.
pub(super) fn toggled_all_columns(
    cols: &[String],
    visible: &HashSet<String>,
    hide_core_name: bool,
) -> HashSet<String> {
    let all_on = all_available_columns_visible(cols, visible, hide_core_name);
    let mut next = visible.clone();
    if all_on {
        let mut available = available_columns(cols, hide_core_name).map(|(_, column)| column);
        let Some(first) = available.next() else {
            return next;
        };
        next.remove(first.as_str());
        for column in available {
            next.remove(column.as_str());
        }
        next.insert(first.clone());
    } else {
        next.extend(available_columns(cols, hide_core_name).map(|(_, column)| column.clone()));
    }
    next
}

/// Build sortable table descriptors for visible indices in the cached schema.
///
/// Args:
///     cols: Complete runtime Report schema.
///     vis: Visible source-column indices in render order.
///     natural_widths: Content-derived bases keyed by column name.
///
/// Returns:
///     Sortable descriptors aligned and sized for the current result.
pub(super) fn report_columns(
    cols: &[String],
    vis: &[usize],
    natural_widths: &std::collections::HashMap<String, f32>,
) -> Vec<MoonDataTableColumn> {
    vis.iter()
        .map(|&i| {
            let col = cols[i].as_str();
            // Measured returns can move the next header even behind a fixed-width plate.
            let width = if crate::problem_report::covers::active() && is_return_column(col) {
                width_for(col)
            } else {
                natural_widths
                    .get(col)
                    .copied()
                    .unwrap_or_else(|| width_for(col))
            };
            let label = header_label(col);
            let raw = header_for(col);
            // The raw schema name rides the header tooltip whenever the title was relabelled,
            // so the wire name a support chat quotes stays one hover away.
            let mut column =
                MoonDataTableColumn::new(col.to_string(), label.clone(), width).sortable(true);
            if label != raw {
                column = column.tooltip(raw);
            }
            if is_numeric_report_column(col) {
                column.right()
            } else {
                column
            }
        })
        .collect()
}

/// Build one report row; missing values render empty while coin and core cells retain actions.
///
/// Args:
///     ri: Visible source-row index.
///     cols: Runtime report schema in source order.
///     data: Current report result containing the row and core identity.
///     vis: Visible source-column indices in render order.
///     backend: Shared backend used by interactive cells.
///     view: Owning Report panel entity.
///     selected: Whether the controlled selection contains this row.
///     p: Active Moon palette.
///     axis: Time axis for REPLICATED timestamp columns, whose stored seconds are the core's own
///         wall clock rather than UTC.
///     display_zone: User-selected zone for columns this terminal wrote itself.
///     dates_to_fit: Date columns whose drawn width decides whether seconds fit.
///
/// Returns:
///     A MoonDataTable row whose highlight mirrors the controlled selection.
#[allow(clippy::too_many_arguments)]
pub(super) fn report_data_row(
    ri: usize,
    cols: &[String],
    data: &ReportData,
    vis: &[usize],
    backend: &Entity<Backend>,
    view: &Entity<ReportPanel>,
    selected: bool,
    p: MoonPalette,
    axis: &ReportAxis,
    display_zone: &TimeZone,
    dates_to_fit: &[&'static str],
) -> MoonDataRow {
    let mut cells = Vec::with_capacity(vis.len());
    if let Some(r) = data.rows.get(ri) {
        let core_uid = data.core_uids.get(ri).copied().unwrap_or(0);
        // Resolved from the whole row, not from the visible set: money precision must not change
        // because the user hid the currency column.
        let quote = row_quote(cols, r);
        let ctx = RowCellCtx {
            quote,
            profit: ProfitColumns::new(cols).read(r, quote, Some(vis)),
            p,
            axis,
            core_uid,
            display_zone,
            dates_to_fit,
        };
        for &i in vis {
            let cname = cols[i].as_str();
            let val = r.get(i).unwrap_or(&Value::Null);
            if cname == "coin" {
                cells.push(coin_cell(
                    ri,
                    val,
                    ReportCoinTarget::from_row(data, ri),
                    backend,
                    view,
                    p,
                ));
            } else if cname == "core_name" {
                cells.push(core_cell(ri, val, core_uid, view, p));
            } else if cname == "deleted" {
                cells.push(deleted_cell(ri, val));
            } else if cname == "isshort" {
                cells.push(side_cell(ri, val, p));
            } else {
                cells.push(report_data_cell(ri, cname, val, &ctx));
            }
        }
    }
    MoonDataRow::new(cells).selected(selected)
}

/// Build the shared coin-menu context for one report row.
///
/// The row, not the coin cell, is what the menu now belongs to: every cell opens the same one, so
/// the context is resolved once per right-click from the row's values. The token written into the
/// coin blacklists is read with the CORE's own exchange rules, because the core matches it against
/// that core's `market_currency`.
///
/// Args:
///     values: The row's cell values, parallel to `cols`.
///     cols: Runtime report schema in source order.
///     scope: Exact row target plus menu selection and workspace authority.
///     report: Trade actions and the filter captured from this Report row.
///     backend: Shared backend read for market, core, and strategy names.
///     cx: Application context.
///
/// Returns:
///     The context to hand to [`crate::controls::open_coin_menu`].
pub(super) fn row_coin_menu_ctx(
    values: &[Value],
    cols: &[String],
    scope: ReportCoinMenuScope,
    report: Option<ReportRowMenu>,
    backend: &Entity<Backend>,
    cx: &App,
) -> CoinMenuCtx {
    let ReportCoinMenuScope {
        target,
        selected_cores,
        workspace_group,
    } = scope;
    let core_uid = target.core_uid;
    let column = |name: &str| {
        cols.iter()
            .position(|col| col == name)
            .and_then(|ix| values.get(ix))
    };
    let coin = row_coin_text(values, cols);
    let strat_id = column("strategyid")
        .and_then(|value| match value {
            Value::Integer(id) => Some(*id as u64),
            _ => None,
        })
        .filter(|id| *id != 0);
    let b = backend.read(cx);
    // An empty coin still yields the Report's trade actions.
    let market = if coin.is_empty() {
        String::new()
    } else {
        resolve_market(b, core_uid, &coin).unwrap_or_default()
    };
    let coin_base = if market.is_empty() {
        String::new()
    } else {
        b.session
            .market_source()
            .market_label(core_uid, &market)
            .coin
    };
    let core_name = b
        .session
        .sessions()
        .iter()
        .find(|s| s.id == core_uid)
        .map(|s| s.name.clone())
        .unwrap_or_default();
    let strat_name = strat_id.and_then(|sid| {
        b.session
            .store()
            .core(core_uid)
            .and_then(|cd| cd.strategies.iter().find(|s| s.id == sid))
            .map(|s| s.name.clone())
    });
    CoinMenuCtx {
        core: core_uid,
        core_name,
        market,
        coin: coin_base,
        selected_cores,
        strat_id,
        strat_name,
        order: None,
        workspace_group,
        side: None,
        short: false,
        origin: CoinMenuOrigin::OrderTable,
        history: Some(report_chart_history(
            (*target.published_filter).clone(),
            coin,
            target.focus_record_id(),
        )),
        report,
        screener_copy: Vec::new(),
    }
}

/// Read one report row's coin column as printed, or an empty string when the row has none.
///
/// Args:
///     values: The row's cell values, parallel to `cols`.
///     cols: Runtime report schema in source order.
///
/// Returns:
///     The stored coin identity (`PAID`, sometimes a full market such as `VINEUSDT`).
pub(super) fn row_coin_text(values: &[Value], cols: &[String]) -> String {
    cols.iter()
        .position(|col| col == "coin")
        .and_then(|ix| values.get(ix))
        .map(value_to_string)
        .unwrap_or_default()
}

/// Build a full-cell clickable coin cell.
///
/// Left-click selects the trade and opens its market in Main without activating Main.
/// The right-click menu is not here: it belongs to the ROW, so that every cell opens the same one.
///
/// Args:
///     ri: Visible row index used to make the cell identity stable.
///     val: Report coin value rendered by this cell.
///     target: Exact core, published filter, and stable row identity.
///     backend: Shared backend used to resolve and queue the market.
///     view: Owning Report panel used to distinguish group and standalone authority.
///     p: Active Moon palette.
///
/// Returns:
///     A clickable data cell whose delayed navigation revalidates the current Auto scope.
fn coin_cell(
    ri: usize,
    val: &Value,
    target: ReportCoinTarget,
    backend: &Entity<Backend>,
    view: &Entity<ReportPanel>,
    p: MoonPalette,
) -> MoonDataCell {
    let core_uid = target.core_uid;
    let coin = value_to_string(val);
    let backend = backend.clone();
    let view = view.clone();
    let tip: SharedString = coin.clone().into();
    let el = div()
        .id(SharedString::from(format!("rep-coin-{ri}")))
        .w_full()
        .h_full()
        .flex()
        .items_center()
        .min_w_0()
        .truncate()
        .cursor_pointer()
        // Tone and weight make the scanned coin column the row's visual anchor.
        .text_color(rgb(MoonTone::Accent.color(p)))
        .font_weight(FontWeight::BOLD)
        .child(coin.clone())
        .when(!tip.is_empty(), |d| {
            d.tooltip(crate::panels::common::text_tooltip(tip))
        })
        .on_click(move |event, window, app| {
            // Let the row handle range and toggle gestures. A plain click must not bubble:
            // the row handler would toggle the newly selected trade off again.
            let modifiers = window.modifiers();
            if modifiers.shift || modifiers.secondary() {
                return;
            }
            app.stop_propagation();
            // Opening the comment pane may move another trade under the second press (#1598).
            if event.click_count() > 1 || coin.is_empty() {
                return;
            }
            // The report DB may store `coin` as a base (`M`) or a full market (`VINEUSDT`).
            // The chart expects an exact full key, so resolve it using the core quote and
            // market universe.
            let market = backend.read(app);
            let Some(market) = resolve_market(market, core_uid, &coin) else {
                window.push_notification(
                    MoonNotification::warning(t!("coin_menu.view_trades_not_ready").to_string()),
                    app,
                );
                return;
            };
            let workspace_group = {
                let panel = view.read(app);
                (!panel.standalone).then(|| panel.group.clone())
            };
            backend.update(app, |b, bcx| {
                if b.open_report_on_main_if_authorized(
                    workspace_group.as_deref(),
                    (core_uid, market.clone()),
                    report_chart_history(
                        (*target.published_filter).clone(),
                        coin.clone(),
                        target.focus_record_id(),
                    ),
                    false,
                ) {
                    bcx.notify();
                    view.update(bcx, |panel, cx| {
                        if let Some(ri) =
                            panel.data.data().and_then(|data| target.current_row(data))
                        {
                            panel.keep_report_row_selected(ri, cx);
                        }
                    });
                }
            });
        });
    MoonDataCell::element(el)
}

/// Build the Report-only history intent shared by direct coin clicks and row context menus.
///
/// Args:
///     filter: Published filter that produced the displayed row.
///     exact_coin: Raw historical coin identity from that row.
///     focus_record_id: Stable row identity for initial viewport focus.
///
/// Returns:
///     Report-refined history scope for the shared atomic Main request.
fn report_chart_history(
    filter: ReportFilter,
    exact_coin: String,
    focus_record_id: Option<i64>,
) -> crate::backend::ChartHistoryScope {
    crate::backend::ChartHistoryScope::Report {
        filter,
        exact_coin,
        focus_record_id,
    }
}

/// The catalog-verified market for the core from the DB `coin` value.
///
/// The rule itself lives in `moon_core::market::source::MarketDataSource::resolve_market`, where
/// the session's own trade-print capture uses it too; this only supplies the core's quote
/// setting from the configuration.
///
/// Args:
///     b: Backend containing the exact core's configuration and market catalog.
///     core: Core that recorded the Report row.
///     coin: Historical base coin or full market value from that row.
///
/// Returns:
///     Catalog-verified market, or `None` while the selected core cannot resolve it.
pub(in crate::panels) fn resolve_market(b: &Backend, core: u64, coin: &str) -> Option<String> {
    let quote = b
        .config
        .servers
        .iter()
        .find(|s| s.id == core)
        .map(|s| s.market.as_str())
        .unwrap_or_default();
    b.session.market_source().resolve_market(core, quote, coin)
}

/// Build a full-cell core cell with the shared muted tone.
///
/// In standalone or Classic mode, clicking filters to this core and a repeat click clears the sole
/// selection. In group Auto mode, clicking is ignored because only the Shell rail selects cores;
/// the retained Classic filter is never changed.
fn core_cell(
    ri: usize,
    val: &Value,
    core_uid: u64,
    view: &Entity<ReportPanel>,
    p: MoonPalette,
) -> MoonDataCell {
    let name = value_to_string(val);
    let view = view.clone();
    let tip: SharedString = name.clone().into();
    let el = div()
        .id(SharedString::from(format!("rep-core-{ri}")))
        .w_full()
        .h_full()
        .flex()
        .items_center()
        .min_w_0()
        .truncate()
        .cursor_pointer()
        .text_color(rgb(cell_color("core_name", p)))
        .child(covered_name(Alias::Core(core_uid), name))
        .when(!tip.is_empty(), |d| {
            d.tooltip(crate::panels::common::text_tooltip(tip))
        })
        .on_click(move |_, window, app| {
            // Changing the Classic filter, or consuming an ignored Auto shortcut, is the whole
            // gesture; see the coin cell above for why a plain click must not also reach the row
            // handler, and why a modified one must.
            let modifiers = window.modifiers();
            if modifiers.shift || modifiers.secondary() {
                return;
            }
            app.stop_propagation();
            view.update(app, |t, c| t.filter_to_core(core_uid, c));
        });
    MoonDataCell::element(el)
}

/// The `deleted` soft-delete flag as a checkbox.
///
/// The checkbox is display-only; row mutation belongs to the controlled commands in the totals row.
///
/// Args:
///     ri: Visible row index used to give the checkbox a stable element id.
///     val: Database value whose nonzero integer state means deleted.
///
/// Returns:
///     A disabled checkbox cell that communicates state without offering inline mutation.
fn deleted_cell(ri: usize, val: &Value) -> MoonDataCell {
    let checked = as_i64(val).unwrap_or(0) != 0;
    let cb = MoonCheckbox::new(SharedString::from(format!("rep-del-{ri}")))
        .checked(checked)
        .disabled(true);
    MoonDataCell::element(
        div()
            .w_full()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .child(cb),
    )
}

/// The `isshort` long/short direction cell, drawn as the shared [`side_badge`] rather than text.
///
/// No click handler: the row click and its right-click context menu must keep working exactly as
/// they do on every other cell, and a plain child never intercepts either.
///
/// Args:
///     ri: Visible row index used to give the hover target a stable identity.
///     val: Database value; `Some(1)`/`Some(0)` render the badge, anything else an empty cell —
///         matching `cell()`'s own third `isshort` arm.
///     p: Active palette.
///
/// Returns:
///     Table cell hosting the badge with a full-word tooltip, or an empty cell.
fn side_cell(ri: usize, val: &Value, p: MoonPalette) -> MoonDataCell {
    let is_short = match as_i64(val) {
        Some(1) => true,
        Some(0) => false,
        _ => return MoonDataCell::element(div().w_full().h_full()),
    };
    let side = if is_short {
        SideFilter::Short
    } else {
        SideFilter::Long
    };
    let el = div()
        .id(SharedString::from(format!("rep-side-{ri}")))
        .w_full()
        .h_full()
        .flex()
        .items_center()
        .child(crate::panels::common::side_badge(is_short, p))
        .tooltip(crate::panels::common::text_tooltip(
            crate::panels::common::side_label(side),
        ));
    MoonDataCell::element(el)
}

/// Render one Report value with column-specific formatting, alignment, and hover affordances.
///
/// Every non-empty cell now truncates and tooltips its complete text, not only the free-text
/// columns: `.truncate()` in this pinned GPUI fork already draws the ellipsis for any clipped
/// cell (`MoonUI crates/moon-gpui/src/styled.rs:149-151`), so the ellipsis was never missing —
/// only the tooltip coverage was. A date column shows its full dated form in the cell itself (the
/// owner rejected a today-collapsed clock form) and repeats it in the tooltip like every other
/// column. The tooltip repeats the CELL text, so a market delta hovers in its two-place form too
/// (#1338); its stored value is in the export and the clipboard copy.
///
/// A date that cannot fit seconds in its drawn cell keeps them in the hover. A shortened
/// turnover (`hvol`/`hvolf`/`dvol`, #1390) paints `188.8 m` and hovers with the stored figure.
///
/// Args:
///     row: Visible row index used to give the hover target a stable identity.
///     col: Runtime report column name.
///     val: SQLite value from the row.
///     ctx: Per-row rendering context shared by every generic cell in this row.
///
/// Returns:
///     Table cell with ellipsis and full-text hover affordances for every non-empty value.
fn report_data_cell(row: usize, col: &str, val: &Value, ctx: &RowCellCtx<'_>) -> MoonDataCell {
    // Clip formatted content to the column's actual width. Alignment matches the column, while
    // MoonDataTable also protects cell boundaries at the container level. Every other column's
    // font styling comes from the cell style through MoonUI cascading.
    let right = is_numeric_report_column(col);
    // The full label doubles as the hover, even when the date paints only whole minutes.
    let (text, color) = ctx.profit.display(col, ctx.p).unwrap_or_else(|| {
        cell(
            col,
            val,
            ctx.quote,
            ctx.p,
            ctx.axis,
            ctx.core_uid,
            ctx.display_zone,
        )
    });
    let color = color.unwrap_or_else(|| cell_color(col, ctx.p));
    let full: SharedString = text.into();
    // A shortened turnover (`188.8 m`) hovers with the stored figure, the one export and the row
    // copy carry (#1390): the cell is the only place left on screen that could show it.
    let tooltip = (!full.is_empty()).then(|| match col {
        "hvol" | "hvolf" | "dvol" => SharedString::from(cell_display_text(val)),
        _ => full.clone(),
    });
    let inner = div()
        .id(SharedString::from(format!("report-cell-{row}-{col}")))
        .flex()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .truncate()
        .when(right, |d| d.justify_end())
        .text_color(rgb(color))
        .font_weight(cell_weight(col))
        .when_some(tooltip, |cell, tip| {
            cell.tooltip(crate::panels::common::text_tooltip(tip))
        });
    if let Some(&key) = ctx.dates_to_fit.iter().find(|&&key| key == col) {
        let minute = date_text(
            key,
            val,
            ctx.axis,
            ctx.core_uid,
            ctx.display_zone,
            DateForm::Minute,
        );
        MoonDataCell::element(inner.h_full().child(fitted_date(key, full, minute.into())))
    } else {
        let missing = full.is_empty() || &*full == "—";
        let display = full;
        #[cfg(test)]
        let display = tests::track_stamp(col, display);
        MoonDataCell::element(inner.child(match col {
            key if is_return_column(key) => {
                if missing {
                    display.into_any_element()
                } else {
                    covered_sum(display)
                }
            }
            "quantity"
            | "boughtq"
            | "spentbtc"
            | "gainedbtc"
            | "profitbtc"
            | db::VALUATION_PROFIT_COLUMN => covered_sum(display),
            "id"
            | "taskid"
            | "buydate"
            | "closedate"
            | "sellsetdate"
            | "last_update_at"
            | "buyprice"
            | "sellprice"
            | "lev"
            | "emulator"
            | "basecurrency"
            | "hvol"
            | "hvolf"
            | "dvol"
            | "takeprofitlag"
            | db::VALUATION_RATE_COLUMN
            | db::VALUATION_SOURCE_COLUMN => display.into_any_element(),
            delta if is_delta_report_column(delta) => display.into_any_element(),
            // Legacy replicas can append arbitrary columns, including new money fields.
            _ => covered_whole(display),
        }))
    }
}

/// Both replica spellings describe realized returns, unlike market deltas.
fn is_return_column(col: &str) -> bool {
    matches!(col, db::PROFIT_PERCENT_COLUMN | db::PROFIT_ABS_COLUMN)
}

/// Choose and place the stamp in one pass. The canvas spans the padded content box even
/// when the viewport clips it. Neither the chosen text nor scrolling can change that box.
fn fitted_date(_key: &'static str, full: SharedString, minute: SharedString) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let label = |text: SharedString| {
                #[cfg(test)]
                let text = tests::track_stamp(_key, text);
                text.into_any_element()
            };
            let mut stamp = label(full);
            let unconstrained = size(AvailableSpace::MaxContent, AvailableSpace::MaxContent);
            let mut extent = stamp.layout_as_root(unconstrained, window, cx);
            if extent.width > bounds.size.width {
                stamp = label(minute);
                extent = stamp.layout_as_root(bounds.size.into(), window, cx);
            }
            let top = bounds.top() + window.pixel_snap((bounds.size.height - extent.height) / 2.);
            stamp.prepaint_at(point(bounds.left(), top), window, cx);
            stamp
        },
        |_, mut stamp, window, cx| stamp.paint(window, cx),
    )
    .size_full()
}

/// Resolve the UTC instant and zone one Report date column paints from its stored value.
///
/// **Load-bearing, do not flatten**: `buydate`/`closedate`/`sellsetdate` are replicated from the
/// core on the core's OWN wall clock, so `axis` owns both halves of that projection — converting
/// the stored seconds to UTC AND choosing the zone. `last_update_at` is a freshness marker THIS
/// terminal wrote itself (see `strat_db::stats`), already true UTC, so it takes the user's selected
/// `display_zone` directly instead. Applying `display_zone` on top of the axis for the first three
/// would silently double-convert them.
/// An absent close time is a position-state sentinel, so reject it before correcting the clock.
///
/// Args:
///     col: Runtime report column name.
///     v: Database value from the row.
///     axis: Time axis for the replicated columns.
///     core_uid: The row's owning core, needed by the axis conversion.
///     display_zone: User-selected zone for the terminal-authored column.
///
/// Returns:
///     `(UTC seconds, zone to render in)`, or `None` for a non-date column or an unreadable value.
pub(super) fn date_cell_instant<'a>(
    col: &str,
    v: &Value,
    axis: &'a ReportAxis,
    core_uid: u64,
    display_zone: &'a TimeZone,
) -> Option<(i64, &'a TimeZone)> {
    match col {
        "buydate" | "closedate" | "sellsetdate" => as_i64(v)
            .filter(|secs| col != "closedate" || *secs > 0)
            .map(|secs| (axis.to_utc(secs, core_uid), axis.zone())),
        "last_update_at" => as_i64(v).map(|secs| (secs, display_zone)),
        _ => None,
    }
}

/// Return the font weight a GENERIC Report data cell's text is drawn — and MEASURED — with.
///
/// The profit result columns carry the numbers the table exists to be read for, so they are
/// weighted above the rest of the row. Their sibling `profitbtc` shares the same sign colouring but
/// not the weight: weighting every numeric column would flatten the emphasis back out. `spentbtc`
/// and `gainedbtc` carry neither — they are amounts, not results.
///
/// The coin column is deliberately not part of this rule. It renders through the specialized
/// `coin_cell` element at `BOLD`; this predicate governs generic Report cells and the corresponding
/// natural-width measurement change only.
///
/// `SEMIBOLD` specifically, not `MEDIUM` or `BOLD`: `design::MonoBodyFontSignature` encodes only the
/// normal and semibold `FontId`s, and that signature keys the natural-width cache. A third weight's
/// resolved font would sit outside the key, so a theme change altering only that weight's resolution
/// would leave stale widths cached with nothing to invalidate them.
///
/// Args:
///     col: Runtime report column name.
///
/// Returns:
///     The weight for that column's body text.
pub(super) fn cell_weight(col: &str) -> FontWeight {
    match col {
        db::VALUATION_PROFIT_COLUMN | db::PROFIT_PERCENT_COLUMN | db::PROFIT_ABS_COLUMN => {
            FontWeight::SEMIBOLD
        }
        _ => FontWeight::NORMAL,
    }
}

/// Fallback text colour for a generic Report cell that carries no sign colour of its own.
///
/// Colour, not weight, carries this table's identity-recedes hierarchy. This is deliberately
/// OUTSIDE `design::MonoBodyFontSignature` (the natural-width
/// cache key, documented above `cell_weight`): colour never resolves a different `FontId`, only
/// weight does, so a third weight would strand stale widths with nothing to invalidate them, while
/// an extra colour arm here is always cache-safe to add.
///
/// Args:
///     col: Runtime report column name.
///     p: Active palette.
///
/// Returns:
///     `p.text_muted` for the two identity columns, otherwise the table's default text tone.
pub(super) fn cell_color(col: &str, p: MoonPalette) -> u32 {
    match col {
        "core_name" | "channelname" => p.text_muted,
        _ => MoonTone::Default.color(p),
    }
}

/// Return whether a Report column uses right-aligned numeric presentation.
pub(crate) fn is_numeric_report_column(col: &str) -> bool {
    matches!(
        col,
        "quantity"
            | "boughtq"
            | "buyprice"
            | "sellprice"
            | "spentbtc"
            | "gainedbtc"
            | "profitbtc"
            | "profitpct"
            | db::PROFIT_ABS_COLUMN
            | "valuation_profit_usdt"
            | "valuation_rate"
            | "lev"
            | "id"
            | "newrecid"
            | "taskid"
    ) || col.ends_with("delta")
        || col.ends_with("ratio")
}

/// Locate the two profit amounts in the complete schema, independent of hidden columns.
pub(super) struct ProfitColumns {
    native: Option<usize>,
    converted: Option<usize>,
}

impl ProfitColumns {
    /// Resolve indices once before measuring a batch of rows.
    pub(super) fn new(cols: &[String]) -> Self {
        Self {
            native: cols.iter().position(|name| name == "profitbtc"),
            converted: cols
                .iter()
                .position(|name| name == db::VALUATION_PROFIT_COLUMN),
        }
    }

    /// A native amount with an unknown unit can support a percentage in its own column,
    /// but must never appear under USDT. Width measurement passes no visibility mask so it
    /// reserves room for the percentage even if the native column becomes visible later.
    pub(super) fn read(
        &self,
        row: &[Value],
        quote: Option<QuoteCurrency>,
        visible: Option<&[usize]>,
    ) -> RowProfit {
        let amount = |index: Option<usize>| {
            index
                .and_then(|i| row.get(i))
                .and_then(as_f64)
                .filter(|n| n.is_finite())
        };
        if amount(self.converted).is_some() {
            RowProfit::Converted
        } else if let (Some(index), Some(value)) = (self.native, amount(self.native)) {
            match quote {
                Some(currency) => RowProfit::Native(value, currency),
                None if visible.is_none_or(|columns| columns.contains(&index)) => {
                    RowProfit::Separate
                }
                None => RowProfit::Missing,
            }
        } else {
            RowProfit::Missing
        }
    }
}

/// Display fallback shared by the grid and its natural widths. Exports keep the raw values.
pub(super) enum RowProfit {
    Converted,
    Native(f64, QuoteCurrency),
    Separate,
    Missing,
}

impl RowProfit {
    /// Override only missing valuations and percentages that have no corresponding money.
    pub(super) fn display(&self, col: &str, p: MoonPalette) -> Option<(String, Option<u32>)> {
        match (self, col) {
            (Self::Native(value, currency), db::VALUATION_PROFIT_COLUMN) => {
                let decimals = currency.display_decimals();
                Some((
                    format!("{value:+.decimals$} {}", currency.ticker()),
                    profit_color(*value, p),
                ))
            }
            (Self::Separate, db::VALUATION_PROFIT_COLUMN)
            | (Self::Missing, db::VALUATION_PROFIT_COLUMN | "profitpct" | db::PROFIT_ABS_COLUMN) => {
                Some(("—".to_string(), Some(p.text_soft)))
            }
            _ => None,
        }
    }
}

/// Use the same signed colour for native and converted money and percentage returns.
fn profit_color(value: f64, p: MoonPalette) -> Option<u32> {
    if value > 0.0 {
        Some(p.green)
    } else if value < 0.0 {
        Some(p.red)
    } else {
        None
    }
}

/// Decimals one money cell prints, resolved from the ROW's own quote currency.
///
/// Stated once because two money arms read it: a second copy would let `spent` and `profit` drift
/// apart on the same row, which is exactly the mismatch this column's formatting exists to remove.
/// A row naming no quote falls back to two decimals, matching the totals row's own fallback.
///
/// Args:
///     quote: The row's quote currency, or `None` when the schema carries none.
///
/// Returns:
///     Fractional digit count for that row's money cells.
fn money_decimals(quote: Option<QuoteCurrency>) -> usize {
    quote.map_or(2, |currency| currency.display_decimals())
}

/// Formats a database value and optional text color for display in a report cell.
///
/// Generic text values are trimmed and folded to one line. Report exports bypass this
/// presentation formatting and use raw database values.
///
/// Args:
///     col: Runtime Report column key.
///     v: Database value to format.
///     quote: The row's quote currency, which decides money precision; `None` when the row does not
///         name one, and the cell then falls back to two decimals.
///     p: Active palette used for signed coloring.
///     axis: Time axis for REPLICATED columns, whose stored seconds are the core's own wall clock.
///     core_uid: The row's owning core. The axis is per-core, so dropping this would silently
///         convert every row by whatever the first core's offset happened to be.
///     display_zone: User-selected zone for columns this terminal wrote itself, which are already
///         true UTC and must not travel through the axis.
///
/// Returns:
///     Display text and optional text color.
pub(crate) fn cell(
    col: &str,
    v: &Value,
    quote: Option<QuoteCurrency>,
    p: MoonPalette,
    axis: &ReportAxis,
    core_uid: u64,
    display_zone: &TimeZone,
) -> (String, Option<u32>) {
    match col {
        // Replicated columns are on the CORE's own wall clock (the axis owns both halves of that
        // projection) while `last_update_at` is genuine UTC this terminal wrote itself — see
        // `date_cell_instant`'s docstring for why the two must never share a zone step.
        // Always the FULL form, seconds included where the column carries them: this is the text
        // `widths.rs::natural_width` measures, so the column is sized for its seconds. Only the
        // render path may fall back to minutes, when the drawn cell cannot hold the full stamp.
        "buydate" | "closedate" | "sellsetdate" | "last_update_at" => (
            date_text(col, v, axis, core_uid, display_zone, DateForm::Full),
            None,
        ),
        // The badge word, not the localized word: this is what `side_cell`'s badge actually paints, and
        // `widths.rs` measures this same text, so it must measure what is actually painted. The
        // translated word now lives only in the badge's tooltip, via `side_label`.
        "isshort" => match as_i64(v) {
            Some(1) => (
                crate::panels::common::side_word(true).to_string(),
                Some(p.red),
            ),
            Some(0) => (
                crate::panels::common::side_word(false).to_string(),
                Some(p.green),
            ),
            _ => (String::new(), Some(p.text_soft)),
        },
        "emulator" => match as_i64(v) {
            Some(1) => (t!("report.cell.emu").to_string(), Some(p.text_soft)),
            _ => (String::new(), None),
        },
        "basecurrency" => (basecurrency_text(v), None),
        // The market-delta family prints at most two places, as MoonBot's report does (#1338);
        // the generic path's eight places made these the widest columns on the table. A text
        // value keeps the generic path.
        _ if is_delta_report_column(col) && as_f64(v).is_some() => {
            (as_f64(v).map(delta_text).unwrap_or_default(), None)
        }
        // The coin's hourly, fast-hourly and daily turnover at entry, shortened to thousands and
        // millions the way MoonBot's report SELECT prints them (#1390): `12.3 k`, `188.8 m`. The
        // generic path's `188790000` was the widest cell of the row. Table text only — sort,
        // CSV, Excel and the row copy keep the stored number, as the delta columns do, because a
        // column of `12.3 k` cannot be summed and sorts `9.0 k` after `10.0`. A text value keeps
        // the generic path.
        "hvol" | "hvolf" | "dvol" if as_f64(v).is_some() => (
            as_f64(v)
                .map(|x| moon_core::util::fmt::short(x, moon_core::util::fmt::Form::Column))
                .unwrap_or_default(),
            None,
        ),
        // `valuation_rate` deliberately has no arm: applied rates span roughly 1e5 (BTC) down to
        // 1e-2 (IDR), and the generic numeric path already answers that with eight significant
        // digits, where the two decimals the profit cells use would flatten most rates to `0.00`.
        // `spent` and `gained` are AMOUNTS, not results: they carry no sign and no profit/loss
        // colour, but they are money and need the same per-quote precision the profit cells
        // resolve. Without an arm of their own they fall through to the generic path, where
        // `value_to_string` prints eight raw decimals — `98.9518728` beside `profit USDT`'s
        // `+2.12`. No thousands grouping, because no other money cell in this table groups and one
        // pretty column reads as an inconsistency rather than as polish.
        "spentbtc" | "gainedbtc" => {
            let decimals = money_decimals(quote);
            let text = as_f64(v)
                .map(|x| format!("{x:.decimals$}"))
                .unwrap_or_default();
            (text, None)
        }
        "profitbtc" | "profitpct" | db::PROFIT_ABS_COLUMN | "valuation_profit_usdt" => {
            let n = as_f64(v);
            let color = n.and_then(|value| profit_color(value, p));
            // Profit cells carry no currency marker — the totals row owns it for the aggregate —
            // so precision comes from the ROW's quote, exactly as the totals resolve theirs. Two
            // decimals on every column would print a whole BTC-denominated core as `-0.00`: those
            // rows live in the fourth decimal and below (`-0.00041380`), which is the precision
            // MoonBot's own report shows them at. Percent and the USDT conversion are fixed at two:
            // one is a ratio, the other is always USDT whatever the row is denominated in.
            let decimals = match col {
                "profitpct" | db::PROFIT_ABS_COLUMN | db::VALUATION_PROFIT_COLUMN => 2,
                _ => money_decimals(quote),
            };
            let text = n
                .map(|x| {
                    if matches!(col, "profitpct" | db::PROFIT_ABS_COLUMN) {
                        format!("{x:+.2}%")
                    } else {
                        format!("{x:+.decimals$}")
                    }
                })
                .unwrap_or_default();
            (text, color)
        }
        _ => (cell_display_text(v), None),
    }
}

/// Whether a Report column is one of the core's market deltas, the snapshot figures MoonBot's own
/// report rounds to two places.
///
/// Prices, quantities, money, the valuation rate and the hourly/daily volumes are NOT here: two
/// places would print a real `0.00001234` price or a `-0.00041380` BTC profit as zero, and the
/// volumes are shortened with `k` / `m` in MoonBot rather than cut to two places — they have an
/// arm of their own in [`cell`], the column form.
///
/// Args:
///     col: Runtime report column name.
///
/// Returns:
///     `true` for the delta family.
fn is_delta_report_column(col: &str) -> bool {
    matches!(
        col,
        "btc1hdelta"
            | "exchange1hdelta"
            | "btc24hdelta"
            | "exchange24hdelta"
            | "btc5mdelta"
            | "bvsvratio"
            | "pump1h"
            | "dump1h"
            | "d24h"
            | "d3h"
            | "d1h"
            | "d15m"
            | "d5m"
            | "d1m"
            | "dbtc1m"
            | "vd1m"
            | "pricebug"
            | "d5s"
            | "da1m"
            | "dmark"
    )
}

/// Display text of one market-delta cell: at most two places, trailing zeros dropped.
///
/// A move under `0.005` prints as `0`, the same cut MoonBot's report makes, and never as `-0`:
/// a sign with no digit after it reads as a loss that is not there. Export, the clipboard and
/// sorting keep the stored number.
///
/// Args:
///     x: The stored delta.
///
/// Returns:
///     `424.19`, `0.3`, `-0.01`, `0`.
fn delta_text(x: f64) -> String {
    let text = moon_core::util::fmt::compact(x, 2);
    match text.strip_prefix('-') {
        Some("0") => "0".to_string(),
        _ => text,
    }
}

/// Resolve the quote currency one report row's money is denominated in.
///
/// The read layer already publishes the EFFECTIVE ordinal in this column, so a COIN-M row arrives
/// as BTC and this stays a plain decode rather than a second place stating the correction.
///
/// Args:
///     cols: Complete runtime Report schema, in row order.
///     row: The row's values, parallel to `cols`.
///
/// Returns:
///     The row's currency, or `None` when the schema omits it or the value is untrusted.
pub(crate) fn row_quote(cols: &[String], row: &[Value]) -> Option<QuoteCurrency> {
    let index = cols.iter().position(|column| column == "basecurrency")?;
    QuoteCurrency::from_report_value(row.get(index)?)
}

/// Resolve one row's owning core from the runtime schema.
///
/// Width measurement formats through the very same path the renderer does, so it must resolve the
/// same core: measuring a row under a different offset would size the column for text that is
/// never painted. A source that cannot name a core yields `0`, matching the axis's own treatment
/// of an unidentifiable row.
///
/// Args:
///     cols: Complete runtime Report schema.
///     row: One result row in schema order.
///
/// Returns:
///     The row's core uid, or `0` when the schema carries none.
/// Format a persisted MoonBot base-currency ordinal as its exact quote ticker.
///
/// Args:
///     value: Runtime Report value carrying the persisted ordinal.
///
/// Returns:
///     Known quote ticker, or the original cell text when the identity is untrusted.
fn basecurrency_text(value: &Value) -> String {
    moon_core::db::QuoteCurrency::from_report_value(value)
        .map(|currency| currency.ticker().to_string())
        .unwrap_or_else(|| cell_display_text(value))
}

/// Reads a database value as a whole number, or `None` when it holds something else.
///
/// A core writes identifiers and dates as integers, but a value can arrive as a real from an older
/// or hand-repaired database. Text is NOT accepted here: the cells this serves render a text value
/// as text on purpose, and only the trade log wants a text-stored number read as one — it parses at
/// its own call site.
pub(super) fn as_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Integer(i) => Some(*i),
        Value::Real(r) => Some(*r as i64),
        _ => None,
    }
}
fn as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Real(r) => Some(*r),
        Value::Integer(i) => Some(*i as f64),
        _ => None,
    }
}

/// Converts a database value to a string without display-only text normalization.
///
/// Text is returned verbatim because coin and core callers use it as an identity.
pub(super) fn value_to_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Integer(i) => i.to_string(),
        Value::Real(r) => moon_core::util::fmt::compact(*r, 8),
        Value::Text(t) => t.clone(),
        Value::Blob(_) => "<blob>".into(),
    }
}

/// Converts a database value to display text for a generic report cell.
///
/// Text values are trimmed and folded because report rows are fixed-height single-line
/// surfaces. Non-text values retain [`value_to_string`] formatting.
fn cell_display_text(v: &Value) -> String {
    match v {
        Value::Text(t) => crate::display_text::flatten_lines(t.trim()),
        other => value_to_string(other),
    }
}

/// Return the raw DB column name as the export and clipboard header, without i18n.
///
/// This makes dynamically added core fields available automatically. The legacy Moonbot
/// `profitbtc`, `spentbtc`, and `gainedbtc` names are the exception: their `btc` suffix is
/// historical, while values are denominated in each row's quote currency. Neutral `profit`,
/// `spent`, and `gained` headers avoid implying BTC on non-BTC pairs.
///
/// This is the raw name feeding `export.rs:204` (CSV), `export.rs:347` (XLSX) and
/// `selection.rs:324` (the TSV clipboard copy) — those three output contracts are UNCHANGED by
/// [`header_label`], which is the TABLE-only, translated header.
pub(super) fn header_for(col: &str) -> String {
    match col {
        "profitbtc" => "profit".to_string(),
        "profitpct" => "profit %".to_string(),
        "spentbtc" => "spent".to_string(),
        "gainedbtc" => "gained".to_string(),
        "valuation_profit_usdt" => "profit USDT".to_string(),
        "valuation_rate" => "rate".to_string(),
        "valuation_rate_source" => "rate src".to_string(),
        _ => col.to_string(),
    }
}

/// Report columns carrying a `report.col.<name>` translation in `locales/<lang>/report.<lang>.yml`.
///
/// `t!` does not fall back to a default on a missing key — it returns the literal
/// `"report.col.<name>"` string — and the runtime schema genuinely carries columns outside this
/// set (`DISPLAY_COLUMNS`' six deliberately-untranslated technical names, `fname`, and any
/// dynamically added core field), so [`header_label`] must test membership here rather than trying
/// `t!` on every column and hoping for the best.
/// **Kept in sync with `locales/<lang>/report.<lang>.yml` by hand — one decision in two places.**
fn is_keyed_report_header(col: &str) -> bool {
    matches!(
        col,
        "buydate"
            | "closedate"
            | "core_name"
            | "coin"
            | "isshort"
            | "quantity"
            | "boughtq"
            | "buyprice"
            | "sellprice"
            | "spentbtc"
            | "gainedbtc"
            | "profitbtc"
            | "valuation_profit_usdt"
            | "profitpct"
            | "profitabs"
            | "valuation_rate"
            | "valuation_rate_source"
            | "lev"
            | "source"
            | "channel"
            | "channelname"
            | "signaltype"
            | "emulator"
            | "status"
            | "sellreason"
            | "comment"
            | "btc1hdelta"
            | "exchange1hdelta"
            | "btc24hdelta"
            | "exchange24hdelta"
            | "btc5mdelta"
            | "bvsvratio"
            | "pump1h"
            | "dump1h"
            | "d24h"
            | "d3h"
            | "d1h"
            | "d15m"
            | "d5m"
            | "d1m"
            | "dbtc1m"
            | "vd1m"
            | "pricebug"
            | "hvol"
            | "hvolf"
            | "dvol"
            | "takeprofitlag"
            | "last_update_at"
    )
}

/// Localized Report TABLE header, falling back to [`header_for`]'s raw name for a column with no
/// `report.col.*` key.
///
/// Args:
///     col: Runtime report column name.
///
/// Returns:
///     Translated label for a keyed column, otherwise the raw DB name.
pub(crate) fn header_label(col: &str) -> String {
    if is_keyed_report_header(col) {
        t!(format!("report.col.{col}")).to_string()
    } else {
        header_for(col)
    }
}

/// Columns menu label: the translated header plus the raw schema name, so the Columns menu stays
/// the one place in the UI where the raw name is still reachable once headers are relabelled.
///
/// The header itself carries the raw name as a tooltip (`report_columns`); the menu keeps it
/// inline so the mapping is readable without hovering each column.
///
/// Args:
///     col: Runtime report column name.
///
/// Returns:
///     `"{label} — {raw}"` when the translated label differs from the raw name, otherwise the raw
///     name alone (no redundant `"x — x"`).
pub(super) fn column_menu_label(col: &str) -> String {
    let label = header_label(col);
    let raw = header_for(col);
    if label == raw {
        raw
    } else {
        format!("{label} — {raw}")
    }
}

pub(crate) fn width_for(col: &str) -> f32 {
    match col {
        "buydate" | "closedate" => 120.0,
        "sellsetdate" | "last_update_at" => 116.0,
        "comment" => 280.0,
        "sellreason" => 170.0,
        "channelname" | "signaltype" | "fname" | "exorderid" => 110.0,
        "core_name" | "coin" => 88.0,
        "profitbtc"
        | "profitpct"
        | db::PROFIT_ABS_COLUMN
        | "gainedbtc"
        | "spentbtc"
        | "valuation_profit_usdt"
        | "valuation_rate" => 96.0,
        "valuation_rate_source" => 130.0,
        "lev" | "emulator" => 52.0,
        // The narrowest this column can legitimately be: the Tiny badge holding `SHORT` (five
        // caption-size caps, ~32 design units, plus 2 x pad_x 4, MoonUI `badge.rs:301-308`) plus
        // MoonDataTable's own cell padding (12 + 8 = 20, MoonUI `table.rs:36-37`) = 60.
        //
        // It is a FLOOR, not the width the column usually takes. `widths.rs::natural_width`
        // measures the localized HEADER at SEMIBOLD, and every locale's word for "side" is wider
        // than the badge, so the natural width normally lands above this and clamps toward the
        // ceiling instead. The floor still earns its place: it is what the column falls back to
        // when no natural width has been measured yet.
        "isshort" => 60.0,
        _ => 82.0,
    }
}

#[cfg(test)]
mod tests;
