//! The axis' report rows: every closed trade of the tuner scope, as [`Deal`]s.
//!
//! Read through `tuner_deal_sources_on` inside one `with_read_snapshot`, so the
//! "Fact" column and the tape replay describe the SAME trades — period, cores, strategies,
//! emulator and side filters included. Three kinds of row are counted rather than dropped
//! silently, and the caption and the load log print the counts: a row without a millisecond
//! stamp cannot be replayed (the tape is sub-second); a SERVICE row — funding, a liquidation, a
//! joined sell, no strategy behind it — is not a trade the tape explains ([`scope`]); and a
//! trade the tuner cannot be run on — a missing identity, a container or unresolved kind, an
//! exit by hand or by global panic sell. The "Fact" column keeps them all. This file decides
//! only what the model reads.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;

use super::hook::parse_hook_detect;
use super::scope::{is_service_row, is_tunable, sold_more_than_bought};
use super::strike::{KIND_MOONSTRIKE, parse_strike_detect};
use super::{Deal, DealId, DealKey, Deltas, Sizing};
use crate::db::analytics::{Query, QueryReadExt};
use crate::db::read_fail::read_fail_on;
use crate::db::tuner::strategy_kinds;
use crate::db::{ReadFail, ReadResult};

/// The scope's rows split into what the axis can replay and what it cannot.
#[derive(Clone, Debug, Default)]
pub struct DealsRead {
    /// Full report-scope baseline, before the stamp, service and model eligibility gates.
    pub all: crate::db::tuner::VarStats,
    /// Rows with millisecond stamps, chronological by close.
    pub deals: Vec<Deal>,
    /// Rows the scope holds that carry no millisecond stamp — older replicas, or a core that
    /// predates the stamps. In the "Fact" column, not in the replay.
    pub without_ms: usize,
    /// Service rows with stamps — funding, liquidations, joined sells, no strategy, and a sale
    /// that moved more coins than the entry bought — left out; see [`scope`].
    pub service: usize,
    /// Trades with stamps but no usable identity, or excluded by [`is_tunable`].
    pub untunable: usize,
    /// The axis the stamps were lifted on, resolved inside the read's own snapshot: a caller that
    /// remembers anything judged on these deals' windows must forget it when this moves.
    pub axis: crate::db::ReportAxis,
}

impl DealsRead {
    /// The zone of the deal's core at its entry, minutes east of UTC: what its strategies'
    /// schedules (`WorkingTime`, `WorkingWeekTime`) are read in, and what a backtest of the deal is
    /// given as its profile's zone.
    ///
    /// Off the clock offset the terminal measured on the core and lifted the deal's stamps by, to
    /// the quarter of an hour zones are cut in: an offset stored before 2026-10 carries the seconds
    /// the core's clock was off too. A core never measured reads as UTC, as its stamps do.
    pub fn zone_minutes(&self, deal: &Deal) -> i32 {
        zone_minutes_at(&self.axis, deal.core_uid, deal.buy_ms)
    }
}

/// The zone of a core at a moment, minutes east of UTC ([`DealsRead::zone_minutes`]).
///
/// Args:
///     axis: The clock offsets the terminal measured.
///     core_uid: The core.
///     at_ms: The moment, Unix ms.
pub fn zone_minutes_at(axis: &crate::db::ReportAxis, core_uid: u64, at_ms: i64) -> i32 {
    let offset_s = axis.offset_secs(core_uid, at_ms.div_euclid(1000));
    (offset_s.unwrap_or(0) + 450).div_euclid(900) * 15
}

/// The delta columns in the order [`Deltas`] is filled below; every one is a `FIELDS` column,
/// so the unified source projects it (NULL when the replica lacks it).
const DELTA_COLS: [&str; 16] = [
    "d5s",
    "d1m",
    "d5m",
    "d15m",
    "d1h",
    "d3h",
    "d24h",
    "dmark",
    "pricebug",
    "btc1hdelta",
    "btc5mdelta",
    "exchange1hdelta",
    "dbtc1m",
    "exchange24hdelta",
    "pump1h",
    "dump1h",
];

/// Whether a report row carries the millisecond stamps the tape replay needs.
///
/// The one gate deciding which closed trades the tuner can replay at all; the station's tape
/// catch-up asks the same question when told to keep tape only for such trades.
///
/// Args:
///     buy_ms: The row's `BuyDateMs`, zero when absent or NULL.
///     close_ms: The row's `CloseDateMs`, zero when absent or NULL.
///
/// Returns:
///     `true` when both stamps are positive.
pub fn has_ms_stamps(buy_ms: i64, close_ms: i64) -> bool {
    buy_ms > 0 && close_ms > 0
}

/// Read the scope's closed trades as deals: the trades the tuner can be run on
/// ([`is_tunable`]), the rest counted in [`DealsRead::untunable`].
///
/// Args:
///     q: The tuner scope — period, cores, strategies, filters.
///
/// Returns:
///     The full-scope baseline, replayable deals with resolved kinds, and excluded counts; `NotReady`
///     when no report source has the schema yet.
pub fn read_deals(q: &Query) -> ReadResult<DealsRead> {
    let mut read = read_traded(q)?;
    let before = read.deals.len();
    read.deals
        .retain(|deal| is_tunable(&deal.kind, &deal.sell_reason));
    read.untunable += before - read.deals.len();
    Ok(read)
}

/// Every trade of the scope a strategy made, whatever its kind and whoever closed it: what
/// [`read_deals`] reads before it leaves out what the tuner cannot be run on.
pub fn read_traded(q: &Query) -> ReadResult<DealsRead> {
    // The scan on the tuner's own source (the metric decides `pnl`), then the USDT money of
    // every row off the USDT source in the same snapshot — the table's profit column must not
    // change unit with the scope's quote, and the scan's `profitbtc` would.
    let conn = crate::db::open_reader()?;
    let mut read = crate::db::with_read_snapshot(&conn, |conn| {
        let (q, src, usdt_src) = crate::db::tuner::tuner_deal_sources_on(conn, q)?;
        let mut read = read_on(conn, &q, &src)?;
        overlay_hook_detect(conn, &q, &mut read.deals)?;
        overlay_leverage(conn, &q, &mut read.deals)?;
        let usdt_src = usdt_src.resolve(conn, &q)?;
        match usdt_src {
            Some(usdt_src) => overlay_usdt_profit(conn, &q, &usdt_src, &mut read.deals)?,
            None => log::info!(
                target: crate::diagnostics::TICKS_AXIS_TARGET,
                "[x] ticks deals: the scope's money cannot be valued in USDT, the profit column stays empty"
            ),
        }
        Ok(read)
    })?;
    // The kind selects the entry model; resolved once per distinct strategy, off the replica's
    // snapshot, because it lives in strategies.sqlite.
    let mut pairs: Vec<(i64, u64)> = read
        .deals
        .iter()
        .map(|d| (d.strategy_id, d.core_uid))
        .collect();
    pairs.sort_unstable();
    pairs.dedup();
    let kinds = strategy_kinds(&pairs);
    for deal in &mut read.deals {
        if let Some(kind) = kinds.get(&(deal.strategy_id, deal.core_uid)) {
            deal.kind = kind.clone();
        }
    }
    keep_strike_detect_on_strikes(&mut read.deals);
    keep_drops_detect_on_drops(&mut read.deals);
    Ok(read)
}

/// Fill each deal's leverage ([`Deal::leverage`]) from the same raw report row that supplies
/// [`overlay_hook_detect`]. A source without the column contributes nothing — its trades run
/// without the liquidation guards, as before the guards were modelled.
///
/// Args:
///     conn: The snapshot the scan ran in.
///     q: The floored query the scan ran with — its period bounds are the parameters.
///     deals: The scanned deals, filled in place.
fn overlay_leverage(conn: &Connection, q: &Query, deals: &mut [Deal]) -> ReadResult<()> {
    const CTX: &str = "tuner: ticks deals (leverage)";
    if deals.is_empty() {
        return Ok(());
    }
    let wanted: HashSet<_> = deals.iter().map(Deal::key).collect();
    let mut found = HashMap::new();
    for src in crate::db::read_sources_res(conn)? {
        if !["lev", "core_uid", "closedate"]
            .iter()
            .all(|col| src.cols.contains(*col))
        {
            continue;
        }
        let sql = format!(
            "SELECT {}, r.lev FROM \"{}\" r
             WHERE \"closedate\" BETWEEN ?1 AND ?2 AND \"lev\" > 0",
            report_key_columns(&src),
            src.table
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| read_fail_on(conn, CTX, e))?;
        // The same widening as the hook detect's read: `closedate` is the core's own clock, the
        // bounds are true UTC, and the scanned keys (`wanted`) are what actually select.
        let (from, to) = widened_close_bounds(q);
        let mut rows = stmt
            .query(rusqlite::params![from, to])
            .map_err(|e| read_fail_on(conn, CTX, e))?;
        while let Some(r) = rows.next().map_err(|e| read_fail_on(conn, CTX, e))? {
            let key = report_key(conn, CTX, r)?;
            if !wanted.contains(&key) {
                continue;
            }
            let leverage = r
                .get::<_, Option<f64>>(3)
                .map_err(|e| read_fail_on(conn, CTX, e))?
                .filter(|lev| lev.is_finite() && *lev > 0.0);
            if let Some(leverage) = leverage {
                found.entry(key).or_insert(leverage);
            }
        }
    }
    for deal in deals.iter_mut() {
        deal.leverage = found.get(&deal.key()).copied();
    }
    log::info!(
        target: crate::diagnostics::TICKS_AXIS_TARGET,
        "[x] ticks deals: leverage read for {} of {} deal(s)",
        found.len(),
        deals.len()
    );
    Ok(())
}

/// Keep a parsed strike detect only for MoonStrike after kind resolution.
fn keep_strike_detect_on_strikes(deals: &mut [Deal]) {
    for deal in deals.iter_mut().filter(|d| d.kind != KIND_MOONSTRIKE) {
        deal.strike_detect = None;
    }
}

/// Discard a parsed drop header when the resolved strategy kind belongs to another detector.
fn keep_drops_detect_on_drops(deals: &mut [Deal]) {
    for deal in deals
        .iter_mut()
        .filter(|d| d.kind != super::drops::KIND_DROPS)
    {
        deal.drops_detect = None;
    }
}

/// The scan itself, inside the pinned snapshot. Ordered in memory by the millisecond close —
/// the unified source has no total order to ask SQL for.
///
/// Every stamp leaves on TRUE UTC, lifted through the report axis resolved in this same
/// snapshot: the report columns are the core machine's wall clock, while everything a deal is
/// held against — the tape (terminal capture, station, venue), the archived order lines, klines,
/// `now` and the strategy version boundaries — is true UTC. Lifted here, once, so no consumer
/// can mix the two clocks; a core measured on UTC, or never measured, reads as stored.
fn read_on(conn: &Connection, q: &Query, src: &str) -> ReadResult<DealsRead> {
    const CTX: &str = "tuner: ticks deals";
    let axis = q.resolved_axis(conn)?;
    let deltas = DELTA_COLS
        .iter()
        .map(|c| format!("o.\"{c}\""))
        .collect::<Vec<_>>()
        .join(", ");
    // The execution cost is the Calendar's own expression, NULL wherever quantity × price is not
    // money; the notional beside it is that expression's gross leg over the entry price, and is
    // read only where the cost is not NULL.
    let cost_sql = crate::db::analytics::FEE_ROW;
    let sql = format!(
        "SELECT o.\"reportuid\", o.\"core_uid\", o.\"strategyid\", o.\"coin\",
                o.\"buydatems\", o.\"closedatems\", o.\"buyprice\", o.\"sellprice\",
                o.\"spentbtc\", o.\"isshort\", o.\"sellreason\", COALESCE(o.pnl, 0), {deltas},
                o.\"core_name\", o.\"quantity\", o.\"boughtq\",
                o.\"buysetdatems\", o.\"buycorridordown\", o.\"buycorridorup\",
                {cost_sql}, o.\"boughtq\" * o.\"buyprice\" * o.quote_rate, o.record_id
         FROM {src}"
    );
    let pnl_pct = q.metric == crate::db::ProfitMetric::Percent;
    let mut stmt = conn.prepare(&sql).map_err(|e| read_fail_on(conn, CTX, e))?;
    let mut rows = stmt
        .query(rusqlite::params![q.from, q.to])
        .map_err(|e| read_fail_on(conn, CTX, e))?;
    let mut out = DealsRead {
        all: crate::db::tuner::variant_stats_from_source(
            conn,
            q,
            src,
            &[crate::db::tuner::Variant::default()],
        )?
        .pop()
        .unwrap_or_default(),
        ..Default::default()
    };
    while let Some(r) = rows.next().map_err(|e| read_fail_on(conn, CTX, e))? {
        let fail = |e: rusqlite::Error| -> ReadFail { read_fail_on(conn, CTX, e) };
        let num = |i: usize| -> Result<f64, ReadFail> {
            Ok(r.get::<_, Option<f64>>(i)
                .map_err(fail)?
                .filter(|v| v.is_finite())
                .unwrap_or(0.0))
        };
        let int = |i: usize| -> Result<i64, ReadFail> {
            Ok(r.get::<_, Option<i64>>(i).map_err(fail)?.unwrap_or(0))
        };
        let raw_buy_ms = int(4)?;
        let raw_close_ms = int(5)?;
        if !has_ms_stamps(raw_buy_ms, raw_close_ms) {
            out.without_ms += 1;
            continue;
        }
        let strategy_id = int(2)?;
        let sell_reason = r
            .get::<_, Option<String>>(10)
            .map_err(fail)?
            .unwrap_or_default();
        // Counted after the stamp gate on purpose: the caption's "without stamps" is the
        // scope's whole unreplayable history, the service count only what the stamps would
        // otherwise have admitted.
        if is_service_row(strategy_id, &sell_reason) {
            out.service += 1;
            continue;
        }
        // A sale the core topped up from the wallet balance moved coins this trade never
        // bought, so its price is an average of something else — counted with the service rows
        // rather than replayed (`scope::sold_more_than_bought`).
        let name_at = 12 + DELTA_COLS.len();
        if sold_more_than_bought(num(name_at + 1)?, num(name_at + 2)?) {
            out.service += 1;
            continue;
        }
        let report_uid = int(0)?;
        let record_id = int(name_at + 8)?;
        if report_uid == 0 && record_id == 0 {
            // Still counted in the scope's money. No replay or correction can target it safely.
            out.untunable += 1;
            continue;
        }
        let mut deltas = Deltas::default();
        let slots: [&mut f64; 16] = [
            &mut deltas.d5s,
            &mut deltas.d1m,
            &mut deltas.d5m,
            &mut deltas.d15m,
            &mut deltas.d1h,
            &mut deltas.d3h,
            &mut deltas.d24h,
            &mut deltas.dmark,
            &mut deltas.pricebug,
            &mut deltas.btc1h,
            &mut deltas.btc5m,
            &mut deltas.market1h,
            &mut deltas.btc1m,
            &mut deltas.market24h,
            &mut deltas.pump1h,
            &mut deltas.dump1h,
        ];
        for (offset, slot) in slots.into_iter().enumerate() {
            *slot = num(12 + offset)?;
        }
        let core_uid = int(1)? as u64;
        // The same lift the station's recorder applies when it files this trade's tape.
        let (buy_ms, close_ms) = axis.stamp_pair_to_utc_ms(
            crate::db::ReportStamp::Millis(raw_buy_ms),
            crate::db::ReportStamp::Millis(raw_close_ms),
            core_uid,
        );
        // Zero, NULL and a creation after the fill all read as "not filed" (`Deal::buy_set_ms`).
        // Judged on the core's own clock, then moved by the entry's own shift: the creation and
        // the fill are one clock, and lifting each separately could split them across an offset
        // segment boundary.
        let buy_set_ms = Some(int(name_at + 3)?)
            .filter(|&set| set > 0 && set <= raw_buy_ms)
            .map(|set| set + (buy_ms - raw_buy_ms));
        let corridor = Some((num(name_at + 4)?, num(name_at + 5)?))
            .filter(|&(down, up)| down > 0.0 && up > 0.0);
        let cost = r
            .get::<_, Option<f64>>(name_at + 6)
            .map_err(fail)?
            .filter(|v| v.is_finite());
        let spent = num(8)?;
        let fact_pnl = num(11)?;
        let is_short = int(9)? != 0;
        let (buy_price, sell_price) = (num(6)?, num(7)?);
        let calendar = match cost {
            Some(cost) => Some(num(name_at + 7)?)
                .filter(|&notional| notional > 0.0)
                .map(|notional| Sizing { notional, cost }),
            None => None,
        };
        // Where the Calendar's expression gives no cost (quantity × price is not money, or no
        // bought quantity), the fact's own result prices it; `pnl` is a per cent of the spend
        // under the percent metric, money otherwise.
        let fact_money = if pnl_pct {
            fact_pnl / 100.0 * spent
        } else {
            fact_pnl
        };
        let sizing = calendar
            .or_else(|| Sizing::on_spend(buy_price, sell_price, is_short, spent, fact_money));
        out.deals.push(Deal {
            report_uid,
            record_id,
            core_uid,
            core_name: r
                .get::<_, Option<String>>(name_at)
                .map_err(fail)?
                .unwrap_or_default(),
            strategy_id,
            kind: String::new(),
            coin: r
                .get::<_, Option<String>>(3)
                .map_err(fail)?
                .unwrap_or_default(),
            buy_ms,
            buy_set_ms,
            corridor,
            close_ms,
            buy_price,
            sell_price,
            spent,
            sizing,
            pnl_pct,
            is_short,
            sell_reason,
            fact_pnl,
            // Filled by `overlay_usdt_profit` off the USDT source, when there is one.
            profit: None,
            deltas,
            // Filled by the caller that holds the tape (`deltas::track_for`).
            delta_track: None,
            quotes: None,
            bars: None,
            tick: None,
            pre_spike_ask: None,
            archived_take: None,
            fact_modifier: None,
            // Filled with the model inputs, once the archive is in (`record::prepare_deal`).
            entry_placed: None,
            gap: None,
            // Filled by `overlay_hook_detect` off the raw report row's comment.
            hook_depth_pct: None,
            drops_detect: None,
            hook_stated_take_pct: None,
            strike_detect: None,
            step_lag_ms: 0.0,
            ticker_phase: None,
            round_trip_ms: None,
            // Filled by `overlay_leverage` off the raw report row's `lev`.
            leverage: None,
            // Filled with the model inputs, once the archive and the parameters are in.
            stop_anchor: None,
            own_entry: None,
        });
    }
    // Keep the historical close/UID order, then resolve ties across cores and incomplete rows.
    // Sort compact keys and permute the deals in place without cloning their strings.
    out.deals
        .sort_by_cached_key(|d| (d.close_ms, d.report_uid, d.core_uid, d.record_id));
    out.axis = axis;
    Ok(out)
}

/// Fill the detect numbers of every deal the core wrote a detect for, out of the report row's
/// `comment`: a hook's [`Deal::hook_depth_pct`] and [`Deal::hook_stated_take_pct`],
/// [`Deal::drops_detect`] and [`Deal::strike_detect`] (kept on matching kinds only, by
/// [`keep_drops_detect_on_drops`] and [`keep_strike_detect_on_strikes`]
/// once the kinds resolve — the bare `Depth:` of a strike is read without the hook's per-cent
/// guard, so another kind's comment must not lend it one).
///
/// Read from the RAW report tables rather than through the unified source: `comment` is a long
/// text column, the unified projection is what every other axis scans, and widening it for one
/// rule of one kind would put that text into every analytics query. The scan is bounded by the
/// same period the deals were read with and by the `Depth:` / `DropsDetection:` markers. Only
/// keys already scanned are kept. A report UID is local to one core, and two incomplete rows
/// on that same core can both have no UID. [`Deal::key`] keeps their detects separate.
/// A source without a comment contributes no depth, so the model leaves the take rule unknown.
///
/// Args:
///     conn: The snapshot the scan ran in.
///     q: The floored query the scan ran with — its period bounds are the parameters.
///     deals: The scanned deals, filled in place.
fn overlay_hook_detect(conn: &Connection, q: &Query, deals: &mut [Deal]) -> ReadResult<()> {
    const CTX: &str = "tuner: ticks deals (hook detect)";
    if deals.is_empty() {
        return Ok(());
    }
    let wanted: HashSet<_> = deals.iter().map(Deal::key).collect();
    let mut found = HashMap::new();
    let mut strikes = HashMap::new();
    let mut drops = HashMap::new();
    for src in crate::db::read_sources_res(conn)? {
        if !["comment", "core_uid", "closedate"]
            .iter()
            .all(|col| src.cols.contains(*col))
        {
            continue;
        }
        let sql = format!(
            "SELECT {}, r.comment FROM \"{}\" r
             WHERE \"closedate\" BETWEEN ?1 AND ?2 AND (\"comment\" LIKE '%Depth:%' OR \"comment\" LIKE '%DropsDetection:%')",
            report_key_columns(&src),
            src.table
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| read_fail_on(conn, CTX, e))?;
        // `closedate` is the core's own clock and the bounds are true UTC: widened by the widest
        // offset any core can carry, so a trade the scan admitted near a period edge is never
        // cut here. The scanned keys (`wanted`) are what actually select.
        let (from, to) = widened_close_bounds(q);
        let mut rows = stmt
            .query(rusqlite::params![from, to])
            .map_err(|e| read_fail_on(conn, CTX, e))?;
        while let Some(r) = rows.next().map_err(|e| read_fail_on(conn, CTX, e))? {
            let key = report_key(conn, CTX, r)?;
            if !wanted.contains(&key) {
                continue;
            }
            let comment = r
                .get::<_, Option<String>>(3)
                .map_err(|e| read_fail_on(conn, CTX, e))?
                .unwrap_or_default();
            if let Some(detect) = super::drops::parse_comment(&comment) {
                drops.entry(key).or_insert(detect);
            }
            if let Some(detect) = parse_hook_detect(&comment) {
                found.entry(key).or_insert(detect);
            }
            if let Some(detect) = parse_strike_detect(&comment) {
                strikes.entry(key).or_insert(detect);
            }
        }
    }
    for deal in deals.iter_mut() {
        let key = deal.key();
        if let Some(detect) = found.get(&key) {
            deal.hook_depth_pct = Some(detect.depth_pct);
            deal.hook_stated_take_pct = detect.stated_take_pct;
        }
        // Kind resolution later discards a strike detect from unrelated kinds.
        deal.strike_detect = strikes.get(&key).copied();
        deal.drops_detect = drops.get(&key).copied();
    }
    log::info!(
        target: crate::diagnostics::TICKS_AXIS_TARGET,
        "[x] ticks deals: hook detect read for {} of {} deal(s)",
        found.len(),
        deals.len()
    );
    Ok(())
}

/// Fill [`Deal::profit`] of every deal with the row's `profitbtc` off the USDT-valued source
/// (`tuner_source_usdt_on`), keyed by [`Deal::key`]. A deal the USDT source does not carry —
/// a row that joined the replica between the two scans of one snapshot cannot exist, so this
/// is a source that projects the row differently — stays unpriced and is counted in the log.
///
/// Args:
///     conn: The snapshot the scan ran in.
///     q: The floored query the scan ran with (its period bounds are the parameters).
///     usdt_src: The USDT `FROM` source.
///     deals: The scanned deals, filled in place.
fn overlay_usdt_profit(
    conn: &Connection,
    q: &Query,
    usdt_src: &str,
    deals: &mut [Deal],
) -> ReadResult<()> {
    const CTX: &str = "tuner: ticks deals (USDT money)";
    let sql = format!(
        "SELECT o.core_uid, o.reportuid, o.record_id, COALESCE(o.profitbtc, 0) FROM {usdt_src}"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| read_fail_on(conn, CTX, e))?;
    let mut rows = stmt
        .query(rusqlite::params![q.from, q.to])
        .map_err(|e| read_fail_on(conn, CTX, e))?;
    let mut money = HashMap::new();
    while let Some(r) = rows.next().map_err(|e| read_fail_on(conn, CTX, e))? {
        let key = report_key(conn, CTX, r)?;
        let profit = r
            .get::<_, Option<f64>>(3)
            .map_err(|e| read_fail_on(conn, CTX, e))?
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);
        money.insert(key, profit);
    }
    let mut unpriced = 0usize;
    for deal in deals.iter_mut() {
        deal.profit = money.get(&deal.key()).copied();
        if deal.profit.is_none() {
            unpriced += 1;
        }
    }
    if unpriced > 0 {
        log::warn!(
            target: crate::diagnostics::TICKS_AXIS_TARGET,
            "[x] ticks deals: {unpriced} of {} deal(s) missing from the USDT source, profit left empty",
            deals.len()
        );
    }
    Ok(())
}

/// The `closedate` bounds a raw report-table overlay scans: the query's true-UTC period widened
/// by the widest offset any core's clock can carry ([`crate::db::report_axis::MIN_OFFSET_SECS`]
/// ..=[`crate::db::report_axis::MAX_OFFSET_SECS`]), since `closedate` is the core's own clock.
///
/// Args:
///     q: The floored query the scan ran with.
///
/// Returns:
///     The `(from, to)` pair bound as `?1` and `?2`.
fn widened_close_bounds(q: &Query) -> (i64, i64) {
    (
        q.from
            .saturating_add(i64::from(crate::db::report_axis::MIN_OFFSET_SECS)),
        q.to.saturating_add(i64::from(crate::db::report_axis::MAX_OFFSET_SECS)),
    )
}

/// Project the same identity as the unified analytics source from a raw table aliased `r`.
/// Some replicas have usable record IDs before the report UID column arrives.
fn report_key_columns(src: &crate::db::ReadSource) -> String {
    let uid = if src.cols.contains("reportuid") {
        "r.reportuid"
    } else {
        "NULL"
    };
    let record = crate::db::report_read::record_identity_expr(src);
    format!("r.core_uid, {uid}, {record}")
}

/// Read the core, report UID and replica record ID at the start of any overlay projection.
///
/// Args:
///     conn: The snapshot the row was read in, for the read failure.
///     ctx: The calling overlay's read-failure context.
///     r: The row.
///
/// Returns:
///     The key, or the read failure of the first column that could not be read.
fn report_key(conn: &Connection, ctx: &'static str, r: &rusqlite::Row<'_>) -> ReadResult<DealKey> {
    let int = |i: usize| {
        r.get::<_, Option<i64>>(i)
            .map(|value| value.unwrap_or(0))
            .map_err(|e| read_fail_on(conn, ctx, e))
    };
    Ok((int(0)? as u64, DealId::from_row(int(1)?, int(2)?)))
}

#[cfg(test)]
mod tests;
