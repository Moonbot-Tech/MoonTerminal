//! chart items for report reads.

use moon_report_model::report::row::{RawRow, decode_chart_trade};

use super::*;
use crate::db::report_cell::report_cell;

/// Chart trade history needs `strat` for name masks and liquidation attribution
/// and never references the `valuation` schema, so it does not pay for it.
pub const CHART_TRADE_HISTORY_ATTACH: crate::db::AttachSet = crate::db::AttachSet::STRATEGIES_ONLY;

/// Read a bounded newest-first closed-trade history for one exact chart market on an explicit
/// core set.
///
/// `core_uids` is the chart's own core first, then every other core the caller admitted. An empty
/// slice means no core and is mapped to [`crate::config::NO_MATCH_CORE_UID`], not to every core:
/// [`ReportFilter::core_uids`] empty means the whole fleet, so a present-but-empty set must name
/// the sentinel or the read widens.
///
/// The caller may provide a published Report filter to retain its date, side, emulator, deletion,
/// and strategy predicates. This boundary always overwrites the core, substring coin, exact coin,
/// and row-scope fields so a stale or global filter cannot widen the chart scope. The row scope in
/// particular must keep being overwritten now that a published Report filter admits open positions
/// by default: chart history draws closed trades and nothing else.
///
/// Args:
///     conn: Open report reader or pinned snapshot.
///     core_uids: Explicit runtime cores, the chart's own core first. Empty matches nothing.
///     exact_coins: Case-insensitive stored coin identities accepted for the canonical market.
///     filter: Optional published Report scope; `None` selects all durable closed trades.
///     limit: Maximum returned records; one additional row detects truncation.
///
/// Returns:
///     Parsed chart records and whether older matches were truncated.
///
/// Errors:
///     Propagates replica readiness, schema, SQL, and row-conversion failures.
pub fn query_chart_trade_history_for_cores(
    conn: &Connection,
    core_uids: &[u64],
    exact_coins: &[String],
    filter: Option<&ReportFilter>,
    limit: usize,
) -> ReadResult<ChartTradeHistory> {
    let _money = super::super::pin_money_read(conn);
    const CONTEXT: &str = "reports: chart trade history";
    const REQUIRED_COLUMNS: &[&str] = &[
        "core_uid",
        "coin",
        "buydate",
        "closedate",
        "buyprice",
        "sellprice",
        "quantity",
        "isshort",
    ];
    let mut scope = filter.cloned().unwrap_or_default();
    scope.core_uids = if core_uids.is_empty() {
        vec![crate::config::NO_MATCH_CORE_UID]
    } else {
        core_uids.to_vec()
    };
    scope.coin.clear();
    scope.exact_coins = Some(exact_coins.to_vec());
    scope.rows = RowScope::Closed;

    let requested = limit.saturating_add(1);
    let meta =
        report_strategy_meta(conn, &scope).map_err(|error| read_fail_on(conn, CONTEXT, error))?;
    // Whether liquidation rows can be attributed to their owner strategy, decided once as the
    // Report's trade pass decides it (`stream.rs`): by the strategy database being attached.
    let strategies_attached = crate::db::analytics::strategies_attached(conn);
    let mut compatible_source = false;
    let mut records = Vec::new();
    for source in read_sources_res(conn)? {
        if !REQUIRED_COLUMNS
            .iter()
            .all(|column| source.cols.contains(*column))
        {
            continue;
        }
        compatible_source = true;
        let (where_sql, mut params) = build_where(&scope, &source.cols, &meta);
        let record_id = record_identity_expr(&source);
        // Money is OPTIONAL here, deliberately: `REQUIRED_COLUMNS` names none of these columns, so
        // a source that cannot produce a figure still returns every trade and the chart still draws
        // it. Both legs go through `settled_amount_expr` — the same correction the Report grid and
        // its footer apply — or a COIN-M liquidation would be off by its own entry price.
        let (profit_sql, percent_sql) = if source.cols.contains("profitbtc") {
            let profit = crate::db::quote::settled_amount_expr("r", &source.cols, "profitbtc");
            let percent = if source.cols.contains("spentbtc") {
                let spent = crate::db::quote::settled_amount_expr("r", &source.cols, "spentbtc");
                // Settled over settled, so the ratio is unit-free even where the two would have
                // needed different corrections. Same definition as the Report's percent column.
                format!("CASE WHEN {spent} > 0 THEN {profit} / {spent} * 100.0 END")
            } else {
                "NULL".to_string()
            };
            (profit, percent)
        } else {
            ("NULL".to_string(), "NULL".to_string())
        };
        // The currency the amount above is IN. Not derivable from the coin — a COIN-M row spells
        // its coin like a USD-M one while settling in BTC — so it travels with the amount.
        let quote_sql = crate::db::quote::effective_ordinal_expr("r", &source.cols);
        // OPTIONAL exactly like the money columns above, and for the same reason: `REQUIRED_COLUMNS`
        // does not name it, so a source predating the column must still return every trade. It falls
        // back to 0 = REAL, which is the recoverable direction — hiding real trades on old data
        // would not be.
        let emulator_sql = if source.cols.contains("emulator") {
            "COALESCE(r.emulator, 0)"
        } else {
            "0"
        };
        // OPTIONAL exactly like `emulator` above: a replica whose table predates these columns, and the
        // legacy `closed_sell_reports` source which never has them, project NULL and fall back to the
        // seconds columns. `REQUIRED_COLUMNS` must NOT name them, or such a source would return no
        // trades at all.
        let buy_ms_sql = if source.cols.contains("buydatems") {
            "r.buydatems"
        } else {
            "NULL"
        };
        let close_ms_sql = if source.cols.contains("closedatems") {
            "r.closedatems"
        } else {
            "NULL"
        };
        let report_uid_sql = if source.cols.contains("reportuid") {
            "r.reportuid"
        } else {
            "NULL"
        };
        // The exit order's creation, optional the same way: a source without it reads as `0`, and
        // the record then dates the exit's placement at the entry.
        let sell_set_sql = if source.cols.contains("sellsetdate") {
            "r.sellsetdate"
        } else {
            "0"
        };
        let sell_set_ms_sql = if source.cols.contains("sellsetdatems") {
            "r.sellsetdatems"
        } else {
            "NULL"
        };
        // The entry order's creation and its saved corridor, optional the same way: cores file
        // them since 2026-09-21, nothing backfills them, and a source without them reads NULL.
        let optional = |column: &'static str| {
            if source.cols.contains(column) {
                format!("r.{column}")
            } else {
                "NULL".to_string()
            }
        };
        let buy_set_ms_sql = optional("buysetdatems");
        let corridor_down_sql = optional("buycorridordown");
        let corridor_up_sql = optional("buycorridorup");
        // The strategy that made the trade, optional the same way: its current colours paint the
        // trade's archived lines, and a source without the column draws them in the theme's.
        // Through the same attribution the Report's own rows take, so a liquidation the Report
        // credits to its owner strategy is painted in that strategy's colours too.
        let strategy_id_sql = if source.cols.contains("strategyid") {
            crate::db::analytics::effective_sid_expr("r", &source.cols, strategies_attached)
        } else {
            "NULL".to_string()
        };
        // The CURRENT name of whichever strategy the id above resolved to.
        //
        // Keyed on `strategy_id_sql`, NOT on the stored `strategyid`: that expression is where
        // attribution happens, so a liquidation credited to its owner is NAMED by that owner --
        // the name the card prints and the colours the archived lines are drawn in then come
        // from one id. Keyed on the raw column instead, such a trade read `0`, matched no row,
        // and the card said "no strategy" over a mark painted in the owner's colours.
        //
        // No `deleted` filter: a strategy the core has removed keeps its row and its name, and
        // `archive_strategy_names` and `head_status_on` both return it, so the Report names
        // those old trades. Filtering here would leave the chart alone in calling them unnamed.
        //
        // A correlated subquery, not a JOIN: a join against `strat.strategies` would multiply
        // rows if the store ever held two rows for one pair, and the row cap is applied by this
        // very statement -- duplicated rows would silently evict older trades from the chart.
        //
        // Optional on BOTH counts, like `emulator` above: a source without `strategyid`, and a
        // connection with no readable strategy store, each read NULL and leave every mark
        // unnamed. A stored `0` that attribution leaves as `0` matches nothing and reads NULL
        // too -- there the caption is right, because no strategy owns the trade.
        // `strategies_attached` is read once above, for the id expression as well.
        let strategy_sql = if source.cols.contains("strategyid") && strategies_attached {
            // Alias `sn`, not `st`: `effective_sid_expr` uses `st` in subqueries of its own,
            // and nesting it here would shadow the outer one.
            format!(
                "(SELECT sn.name FROM strat.strategies sn \
                 WHERE sn.core_uid = r.core_uid AND sn.strategy_id = ({strategy_id_sql}) \
                 LIMIT 1)"
            )
        } else {
            "NULL".to_string()
        };
        let sql = format!(
            "SELECT {record_id}, r.core_uid, r.coin, r.buydate, r.closedate, \
             r.buyprice, r.sellprice, r.quantity, r.isshort, \
             {profit_sql}, {quote_sql}, {percent_sql}, {emulator_sql}, \
             {buy_ms_sql}, {close_ms_sql}, {report_uid_sql}, {sell_set_sql}, {sell_set_ms_sql}, \
             {buy_set_ms_sql}, {corridor_down_sql}, {corridor_up_sql}, {strategy_id_sql}, \
             {strategy_sql} \
             FROM {} r{where_sql} \
             ORDER BY r.closedate DESC, {record_id} DESC LIMIT ?",
            source.table
        );
        params.push(Box::new(requested as i64));
        let mut statement = conn
            .prepare(&sql)
            .map_err(|error| read_fail_on(conn, CONTEXT, error))?;
        let rows = statement
            .query_map(rusqlite::params_from_iter(&params), |row| {
                let cell = |column| row.get::<_, Value>(column).map(report_cell);
                Ok([
                    cell(0)?,
                    cell(1)?,
                    cell(2)?,
                    cell(3)?,
                    cell(4)?,
                    cell(5)?,
                    cell(6)?,
                    cell(7)?,
                    cell(8)?,
                    cell(9)?,
                    cell(10)?,
                    cell(11)?,
                    cell(12)?,
                    cell(13)?,
                    cell(14)?,
                    cell(15)?,
                    cell(16)?,
                    cell(17)?,
                    cell(18)?,
                    cell(19)?,
                    cell(20)?,
                    cell(21)?,
                    cell(22)?,
                ])
            })
            .map_err(|error| read_fail_on(conn, CONTEXT, error))?;
        for cells in rows {
            let cells = cells.map_err(|error| read_fail_on(conn, CONTEXT, error))?;
            records.extend(decode_chart_trade(RawRow(&cells)));
        }
    }
    if !compatible_source {
        return Err(crate::db::ReadFail::NotReady);
    }
    records.sort_by(|left, right| {
        right
            .close_date
            .cmp(&left.close_date)
            .then_with(|| right.record_id.cmp(&left.record_id))
            .then_with(|| right.buy_date.cmp(&left.buy_date))
            .then_with(|| right.coin.cmp(&left.coin))
    });
    let truncated = records.len() > limit;
    records.truncate(limit);
    Ok(ChartTradeHistory { records, truncated })
}

/// Single-core form of [`query_chart_trade_history_for_cores`]: one chart core, not a set.
///
/// Args:
///     conn: Open report reader or pinned snapshot.
///     core_uid: Exact runtime core that owns the chart.
///     exact_coins: Case-insensitive stored coin identities accepted for the canonical market.
///     filter: Optional published Report scope; `None` selects all durable closed trades.
///     limit: Maximum returned records; one additional row detects truncation.
///
/// Returns:
///     Parsed chart records and whether older matches were truncated.
///
/// Errors:
///     Propagates replica readiness, schema, SQL, and row-conversion failures.
pub fn query_chart_trade_history(
    conn: &Connection,
    core_uid: u64,
    exact_coins: &[String],
    filter: Option<&ReportFilter>,
    limit: usize,
) -> ReadResult<ChartTradeHistory> {
    query_chart_trade_history_for_cores(conn, &[core_uid], exact_coins, filter, limit)
}
