//! Opening the trade-detail window from a REPLICA RECORD — the Report row, the tuner's deal
//! row, any list that names a trade by its core, coin and one of the replica's two identities
//! ([`RecordKey`]).
//!
//! The row the user clicked carries only DISPLAY cells, so the typed trade has to be read back
//! from the durable replica. That read is the SAME one the main chart's trade markers already
//! make — same reader, same snapshot, same projection — rather than a second query with its own
//! opinion about what a trade is. One opener for every list, so a second list cannot grow a
//! second opinion either.

use gpui::*;
use moon_core::db::{self, ChartTradeRecord, ReportFilter};
use std::collections::HashMap;

use crate::Backend;
use crate::chartdx::trade_history_sync::{PreparedTradeHistory, TradeExits};

/// SQLite's largest positive limit, reserving the history reader's truncation probe row.
/// A trade window must retain the whole period, including a clicked row older than 1,000 trades.
const HISTORY_LIMIT: usize = (i64::MAX - 1) as usize;

#[cfg(test)]
mod tests;

/// The most recent pending standalone open for each record.
#[derive(Default)]
struct RecordOpenGeneration {
    next: u64,
    pending: HashMap<(u64, RecordKey), u64>,
}

impl Global for RecordOpenGeneration {}

impl RecordOpenGeneration {
    /// Supersede an older request for this record and return the new request's token.
    fn next(&mut self, key: (u64, RecordKey)) -> u64 {
        self.next = self.next.wrapping_add(1);
        self.pending.insert(key, self.next);
        self.next
    }

    /// Consume the newest request even if its read failed or the owning backend disappeared.
    fn complete(&mut self, key: (u64, RecordKey), generation: u64) -> bool {
        if self.pending.get(&key) != Some(&generation) {
            return false;
        }
        self.pending.remove(&key);
        true
    }
}

/// A report needs only the dock address. Editor previews contain UI-thread state
/// that cannot travel in the background reader's trade result.
#[derive(Clone)]
pub(crate) struct ReportSource {
    pub(crate) group: String,
    pub(crate) name: String,
}

/// Everything the opener needs from the clicked row, resolved on the UI thread.
///
/// RESOLVED EAGERLY and then carried, never re-resolved from a row index later. A Report refresh
/// runs in the background and republishes the row ordering when it lands, so a retained index is
/// a promise about a table that may no longer exist — a context menu left open across a refresh
/// would then act on whichever trade now occupies that position.
#[derive(Clone)]
pub(crate) struct RecordTarget {
    /// Private dock identity stays on the UI side of the replica read.
    pub(crate) report_source: Option<ReportSource>,
    /// Stable uid of the core that produced the row.
    pub(crate) core: u64,
    /// The coin as the replica spells it.
    pub(crate) coin: String,
    /// Which row of the replica: see [`RecordKey`].
    pub(crate) record: RecordKey,
    /// Exchange-native market the window's chart and tape are keyed by.
    pub(crate) market: String,
    /// The scope the window's neighbours are read under: its non-period predicates as they
    /// are, its period applied to either endpoint ([`period_history`]).
    pub(crate) filter: ReportFilter,
}

/// The identity a caller names a replica row by. The two are DIFFERENT counters and never stand
/// in for each other ([`ChartTradeRecord::report_uid`] says so): the Report table addresses its
/// rows by the replica's own `newrecid`/row id, the tuner's deal table by the core's `ReportUID`,
/// the key the order traces and the tape coverage are filed under.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RecordKey {
    /// Published Report rows retain the discriminator and task that the chart projection drops.
    Published(i64, crate::controls::coin_menu::ReportDetails),
    /// [`ChartTradeRecord::record_id`].
    RecordId(i64),
    /// [`ChartTradeRecord::report_uid`]; a row replicated without one can never match.
    ReportUid(i64),
}

impl RecordKey {
    /// Only a published row can certify that its local number was a replica key.
    pub(crate) fn details(self) -> Option<crate::controls::coin_menu::ReportDetails> {
        match self {
            Self::Published(_, details) => Some(details),
            Self::RecordId(_) | Self::ReportUid(_) => None,
        }
    }

    /// Whether `record` is the row this key names.
    fn matches(self, record: &ChartTradeRecord) -> bool {
        match self {
            Self::Published(id, details) => {
                record.record_id == id
                    && details
                        .report_uid
                        .is_none_or(|uid| record.report_uid == Some(uid))
            }
            Self::RecordId(id) => record.record_id == id,
            Self::ReportUid(uid) => record.report_uid == Some(uid),
        }
    }
}

/// Render one reconciled chart instant in the caller's zone at its reported precision.
///
/// Args:
///     axis: Report axis supplying the display zone.
///     utc_ms: Instant used by the chart marker.
///     stamp: Source of the precision for this end.
///
/// Returns:
///     `YYYY-MM-DD HH:MM:SS` or `YYYY-MM-DD HH:MM:SS.mmm`, or a dash for an unusable stamp.
fn stamp(axis: &db::ReportAxis, utc_ms: i64, stamp: db::ReportStamp) -> String {
    let Some(moment) = moon_core::util::display_time::at_millis(utc_ms, axis.zone()) else {
        return "-".to_string();
    };
    match stamp {
        db::ReportStamp::Seconds(_) => moment.strftime("%Y-%m-%d %H:%M:%S"),
        db::ReportStamp::Millis(_) => moment.strftime("%Y-%m-%d %H:%M:%S%.3f"),
    }
    .to_string()
}

/// Keep the window's captions on the same pair of instants as its replay and markers.
pub(super) fn trade_stamps(record: &ChartTradeRecord, axis: &db::ReportAxis) -> (String, String) {
    let (buy, close) = super::utc_stamps_ms(record, axis);
    (
        stamp(axis, buy, record.buy_stamp()),
        stamp(axis, close, record.close_stamp()),
    )
}

/// Open the window for a target resolved EARLIER, or focus the one already open on it.
///
/// Silent when the replica cannot resolve the record — a double-click has nowhere to put a
/// reason, which is why a row MENU beside it carries the same action with a disabled arm that
/// states one.
///
/// Args:
///     backend: The application backend the window binds to.
///     axis: Time axis the window's captions render on — BOTH halves: the offset that lifts a
///         core-local second to true UTC, and only then the zone it renders in. Taking the zone
///         alone is what once let this window disagree with the very row that opened it.
///     target: The already-resolved row.
///     cx: Application context.
pub(crate) fn open_trade_record(
    backend: &Entity<Backend>,
    axis: db::ReportAxis,
    target: RecordTarget,
    cx: &mut App,
) {
    let key = (target.core, target.record);
    let generation = cx.default_global::<RecordOpenGeneration>().next(key);
    let source = backend.read(cx).session.market_source();
    let backend = backend.downgrade();
    resolve_trade_record(axis, target, source, cx, move |seed, cx| {
        if cx
            .default_global::<RecordOpenGeneration>()
            .complete(key, generation)
            && let (Some(backend), Some(seed)) = (backend.upgrade(), seed)
        {
            super::open_trade_window(&backend, seed, cx);
        }
    });
}

/// Read a target's trade off the replica, off the UI thread, and hand it to `done` on it — the
/// one read both the window and the tuner's trade pane are built from.
///
/// Args:
///     axis: Time axis the captions render on; see [`open_trade_record`].
///     target: The already-resolved row.
///     cx: Application context.
///     done: Called once on the UI thread with the resolved trade, or `None` when the replica
///         could not resolve it.
pub(crate) fn resolve_trade_record(
    axis: db::ReportAxis,
    target: RecordTarget,
    source: moon_core::market::MarketDataSource,
    cx: &mut App,
    done: impl FnOnce(Option<super::TradeSeed>, &mut App) + 'static,
) {
    let RecordTarget {
        report_source,
        core,
        coin,
        record,
        market,
        filter,
    } = target;
    // The durable read is SQLite and belongs off the UI thread, exactly as the chart's own
    // trade-history read is.
    cx.spawn(async move |cx| {
        let executor = cx.update(|cx| cx.background_executor().clone());
        let seed = executor
            .spawn(async move { load_trade(core, coin, record, filter, market, axis, source) })
            .await;
        cx.update(|cx| {
            let mut seed = seed;
            if let Some(trade) = &mut seed {
                trade.report_source = report_source;
            }
            done(seed, cx)
        });
    })
    .detach();
}

/// Read the focused trade, its metadata, and every neighbour on one durable snapshot.
///
/// The history query preserves the published non-period predicates and exact core/coin scope.
/// Its usual exit-only period is applied here to either endpoint instead. Metadata failure still
/// degrades to empty captions, as before; history failure prevents opening a misleading window.
///
/// Args:
///     core: Core that recorded the row.
///     coin: Exact stored coin token.
///     record: Clicked record identity.
///     filter: Published filter, including its time axis.
///     market: Canonical chart symbol from the clicked column.
///     axis: Axis for stamps and the camera-independent chart projection.
///
/// Returns:
///     Focus, metadata, full period history and prepared trace neighbours, or `None` when the
///     replica cannot resolve the focus. All history-sized shaping happens on this reader task.
fn load_trade(
    core: u64,
    coin: String,
    record: RecordKey,
    filter: ReportFilter,
    market: String,
    axis: db::ReportAxis,
    source: moon_core::market::MarketDataSource,
) -> Option<super::TradeSeed> {
    let conn = db::open_reader_with(db::CHART_TRADE_HISTORY_ATTACH).ok()?;
    let snapshot = db::read_snapshot(&conn).ok()?;
    let history = period_history(&snapshot, core, &coin, &filter).ok()?;
    let report_details = record.details();
    let record = history.iter().find(|row| record.matches(row))?.clone();
    let meta = db::query_trade_meta(&snapshot, &record)
        .ok()
        .flatten()
        .unwrap_or_default();
    drop(snapshot);
    drop(conn);
    let stamps = trade_stamps(&record, &axis);
    let exits = TradeExits::load(&history, &axis, &source, &market, &TradeExits::default());
    let (neighbours, prepared) = prepare_history(&history, &record, axis, exits);
    Some(super::TradeSeed {
        report_source: None,
        report_details,
        record,
        meta,
        history,
        prepared,
        neighbours,
        market,
        stamps,
        ticker: None,
    })
}

/// Prepare the bounded trace neighbours and the full marker source from one snapshot.
fn prepare_history(
    history: &[ChartTradeRecord],
    record: &ChartTradeRecord,
    axis: db::ReportAxis,
    exits: std::sync::Arc<TradeExits>,
) -> (Vec<ChartTradeRecord>, PreparedTradeHistory) {
    (
        super::traces::select_neighbours(history, record),
        PreparedTradeHistory::new(history, record.core_uid, axis, exits),
    )
}

/// Read all matching closed trades and retain those with either endpoint in the filter's period.
///
/// Uses the same current per-core offset and inclusive seconds bounds as the Report SQL. Keeping
/// selection outside the shared reader leaves the Main chart's exit-only history unchanged.
fn period_history(
    snapshot: &rusqlite::Connection,
    core: u64,
    coin: &str,
    filter: &ReportFilter,
) -> db::ReadResult<Vec<ChartTradeRecord>> {
    let mut scope = filter.clone();
    scope.date_from = None;
    scope.date_to = None;
    let history = db::query_chart_trade_history(
        snapshot,
        core,
        &[coin.to_owned()],
        Some(&scope),
        HISTORY_LIMIT,
    )?;
    let now = moon_core::util::now_unix_ms_i64().div_euclid(1_000);
    let offset = filter.axis.offset_secs(core, now).unwrap_or(0);
    let from = filter
        .date_from
        .map(|bound| db::ReportAxis::shift_bound(bound, offset));
    let to = filter
        .date_to
        .map(|bound| db::ReportAxis::shift_bound(bound, offset));
    let inside = |stamp| from.is_none_or(|from| stamp >= from) && to.is_none_or(|to| stamp <= to);
    Ok(history
        .records
        .into_iter()
        .filter(|record| inside(record.buy_date) || inside(record.close_date))
        .collect())
}
