//! Closed trades drawn as Moonbot's order lines on a LIVE chart.
//!
//! The "Trades: Moonbot lines" style replaces the entry/exit arrows with what the core archived
//! when each trade finalized — its buy and sell lines with their repricing paths and stop markers
//! — drawn through the very geometry a live closed order takes. The panel resolves the lines
//! (`backend::traces`, the process's one resolver) and hands this engine a map by `ReportUID`;
//! this module turns that map plus the pane's own trade history into an `OrderLineStore` the
//! order pass draws as a SECOND source beside the session's live store, never in its place.
//!
//! The EXIT line never waits for the archive: the report row already states where the exit order
//! was placed, at what price and when it filled, so every closed trade draws its exit as a line
//! from the first frame, and the core's archived exit — with its repricing path — replaces that
//! straight line when it arrives. The ENTRY does the same where the row dates its placement
//! (`buysetdatems`, filed since 2026-09-21): the core archives an entry line only once the order
//! moved, so one that stood at its price is drawn straight from the placement to the fill. An
//! older row states no placement, and an entry the core archived no line for keeps its arrow.
//!
//! Which trades to resolve is this engine's call too: the ones nearest the pane's right edge,
//! because a market's history runs to a thousand rows and the core is asked about at most a few
//! dozen at a time. The panel asks, the engine says what for.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use moon_core::config::TradeHistoryStyle;
use moon_core::db::ChartTradeRecord;
use moon_core::feed::{ArchivedLineKind, ArchivedOrderTrace};
use moon_core::session::CoreId;
use moon_core::session::order_lines::{
    ArchivedOrdersInput, OrderLineStore, ReportEntry, ReportExit,
};

use super::ChartDataState;
use super::trade_history_sync::trade_kind_visible;

impl ChartDataState {
    /// Whether the effective graphics draw closed trades as lines rather than arrows.
    pub(super) fn draws_trade_lines(&self) -> bool {
        self.chart_graphics.trade_history_style == TradeHistoryStyle::MoonbotLines
    }

    /// Whether a FROZEN engine draws its archived store at all.
    ///
    /// The trade window's viewer holds its archived lines in its own store and never runs the live
    /// chart's archived pass, so the trade style has to be answered for it separately — and it
    /// used to be answered by nobody: the store drew in every style and the arrows pass, told
    /// nothing, drew both arrows of every trade beside the lines. Now the store draws only in the
    /// lines style, and `orders::sync` then hands the arrows pass the store's close instants
    /// ([`Self::frozen_closes`]) so it keeps only the arrow of an end that has no line.
    pub(super) fn frozen_store_drawn(&self) -> bool {
        frozen_store_drawn(self.draws_trade_lines())
    }

    /// The close instants of every trade a frozen store draws, for the arrows pass.
    ///
    /// The frozen twin of [`Self::live_twin_closes`], WITHOUT the closed-order cap: a frozen store
    /// draws whole (`orders::sync` lifts the cap for it), so every order in it counts. What the
    /// arrows pass does with the list differs too — see [`Self::archived_line_ends`].
    pub(super) fn frozen_closes(&self, market: &str, store: &OrderLineStore) -> Vec<f64> {
        store
            .market_draw_orders(market, usize::MAX)
            .into_iter()
            .filter_map(|order| order.closed_ms)
            .collect()
    }

    /// The graphics inputs the archived store is shaped by, packed for the per-pane cache key:
    /// the style and the two trade-kind switches.
    pub(super) fn archived_graphics_bits(&self) -> u64 {
        (self.draws_trade_lines() as u64)
            | ((self.chart_graphics.show_real_trades as u64) << 1)
            | ((self.chart_graphics.show_emulator_trades as u64) << 2)
    }

    /// Which ends of this trade the lines pass draws — `(entry, exit)` — so the arrows pass
    /// draws the arrow of the end that has none. The entry when the core archived its own line, or
    /// when the row dates the entry's placement before its fill — the builders then draw the line
    /// from the report ([`ReportEntry`]); a market entry typically has neither. The exit: on a live chart always, from the archive or from the row (see the module
    /// doc), because the live archived store is built from the whole history; on a frozen viewer
    /// only when the store actually holds the trade — the trade window's store carries the
    /// subject and a capped set of neighbours while its arrows draw the whole published history,
    /// and a trade outside the store must keep both arrows or its exit would show nothing.
    ///
    /// The frozen test is by CLOSE INSTANT against `drawn` — the store's own closes — and not by
    /// `ReportUID` membership of the map: a row without a uid (an older replica's) is in the
    /// store, with its exit line from the row, but can never be in a map keyed by uid.
    ///
    /// Args:
    ///     record: The trade.
    ///     drawn: On a frozen viewer, the close instants of the trades its store draws; on a live
    ///         chart, the live twins — which this reads only through the caller's own twin test.
    ///         Sorted once for the refresh.
    pub(super) fn archived_line_ends(
        &self,
        record: &ChartTradeRecord,
        drawn: &LiveTwinIndex,
    ) -> (bool, bool) {
        // The same predicate `orders::sync` picks its frozen branch by, so the two passes agree
        // on which rule applies — a store not yet built is still a frozen viewer, whose exits are
        // then lined by nothing.
        match self.draws_live_market() {
            true => line_ends(
                record,
                &self.archived_lines,
                ReportEntry::of_record(record, &self.report_axis).is_some(),
            ),
            false => self.frozen_archived_line_ends(record, self.is_live_twin(record, drawn)),
        }
    }

    /// Suppress a frozen trade's arrows only when its close matches an order in the store.
    pub(super) fn frozen_archived_line_ends(
        &self,
        record: &ChartTradeRecord,
        stored: bool,
    ) -> (bool, bool) {
        if !stored {
            return (false, false);
        }
        let placed = ReportEntry::of_record(record, &self.report_axis).is_some();
        frozen_line_ends(record, &self.archived_lines, placed, true)
    }

    /// Replace the resolved lines and wake the order pass.
    ///
    /// Args:
    ///     lines: Archived lines by `ReportUID`, one entry per trade the resolver answered with
    ///         lines. A trade without an entry still draws its exit line, from its row.
    ///
    /// Returns:
    ///     Whether the map changed.
    pub(super) fn set_archived_lines(
        &mut self,
        lines: Rc<HashMap<i64, Arc<[ArchivedOrderTrace]>>>,
    ) -> bool {
        if Rc::ptr_eq(&self.archived_lines, &lines) {
            return false;
        }
        self.archived_lines = lines;
        self.archived_lines_rev = self.archived_lines_rev.wrapping_add(1);
        self.mark_view_dirty();
        true
    }

    /// The closed trades worth resolving now: the ones whose exit is nearest a pane's right edge.
    /// See [`rank_wanted`].
    ///
    /// Ranks whatever the style: the panel decides whether to ask, from ITS effective graphics —
    /// this engine's copy lags a style flip until the next render, and the flip is exactly when
    /// the first ask has to go out.
    ///
    /// Args:
    ///     cap: Most uids to return.
    pub(super) fn wanted_trace_uids(&self, cap: usize) -> Vec<i64> {
        if cap == 0 {
            return Vec::new();
        }
        let container = self.container.borrow();
        let edges: Vec<(CoreId, f64)> = container
            .panes()
            .iter()
            .map(|pane| (pane.core, pane.view.right_time_ms))
            .collect();
        rank_wanted(
            &self.trade_history,
            &edges,
            &self.chart_graphics,
            &self.report_axis,
            cap,
        )
    }

    /// The archived store one pane draws, or `None` when the style is arrows or the pane has no
    /// closed trade to draw. See [`archived_store`].
    ///
    /// Args:
    ///     core: The pane's core.
    ///     market: The pane's exchange-native market, which is what the draw side files under.
    ///     live: The session's live store for the core, whose closed orders already draw the
    ///         trades that closed this session.
    pub(super) fn archived_store_for_pane(
        &self,
        core: CoreId,
        market: &str,
        live_closed_ms: &[f64],
    ) -> Option<OrderLineStore> {
        if !self.draws_trade_lines() {
            return None;
        }
        let mut store = archived_store(
            &self.trade_history,
            &self.archived_lines,
            core,
            market,
            live_closed_ms,
            &self.chart_graphics,
            &self.report_axis,
        )?;
        store.rev = self.archived_lines_rev.max(1);
        Some(store)
    }

    /// Close instants of the live closed orders the live pass DRAWS on this market — the trades
    /// that closed this session and still draw both their lines from the session store. Past the
    /// tab's closed-order cap the live line is gone, and the archive has to take over.
    ///
    /// Args:
    ///     market: The pane's market.
    ///     live: The session's live store for the pane's core.
    pub(super) fn live_twin_closes(&self, market: &str, live: &OrderLineStore) -> Vec<f64> {
        live.market_draw_orders(market, self.orders.max_closed_orders as usize)
            .into_iter()
            .filter_map(|order| order.closed_ms)
            .collect()
    }

    /// Whether a record's close sits within [`LIVE_TWIN_TOLERANCE_MS`] of a live closed order's:
    /// the same trade, drawn — both lines — by the live store.
    ///
    /// Args:
    ///     record: One durable row.
    ///     twins: The pane's live closes, sorted once for this refresh.
    pub(super) fn is_live_twin(&self, record: &ChartTradeRecord, twins: &LiveTwinIndex) -> bool {
        let (_, close_ms) = record_utc_ms(record, &self.report_axis);
        twins.contains(close_ms)
    }
}

/// See [`ChartDataState::frozen_store_drawn`].
fn frozen_store_drawn(draws_lines: bool) -> bool {
    draws_lines
}

/// [`line_ends`] for a FROZEN viewer: the entry from the map as on a live chart, the exit only
/// when the store holds the trade (`stored`, decided by close instant by the caller).
///
/// See [`ChartDataState::archived_line_ends`] for why the two rules differ.
fn frozen_line_ends(
    record: &ChartTradeRecord,
    lines: &HashMap<i64, Arc<[ArchivedOrderTrace]>>,
    placed: bool,
    stored: bool,
) -> (bool, bool) {
    let (entry, exit) = line_ends(record, lines, placed);
    (entry && stored, exit && stored)
}

/// See [`ChartDataState::archived_line_ends`]; `lines` is the resolver's map by `ReportUID`,
/// `placed` whether the row dates its entry's placement ([`ReportEntry::of_record`]).
fn line_ends(
    record: &ChartTradeRecord,
    lines: &HashMap<i64, Arc<[ArchivedOrderTrace]>>,
    placed: bool,
) -> (bool, bool) {
    // The same test `ReportExit::of_record` makes: a row with no exit price places no line.
    let exit = record.sell_price > 0.0;
    let archived = record
        .report_uid
        .and_then(|uid| lines.get(&uid))
        .is_some_and(|lines| {
            lines
                .iter()
                .any(|line| line.own && line.kind == ArchivedLineKind::Entry)
        });
    (archived || placed, exit)
}

/// One number for the live twins a store was built against, for the per-pane cache key: the
/// live store's revision moves on every order message of the core, the set of closed instants
/// only when an order closes or leaves the ring — and only the latter reshapes the store.
pub(super) fn twins_signature(live_closed_ms: &[f64]) -> u64 {
    live_closed_ms.iter().fold(0u64, |acc, ms| {
        acc.wrapping_mul(0x100_0000_01b3).wrapping_add(ms.to_bits())
    })
}

/// Sorted close instants of the live store, so each durable row is one lookup.
///
/// A hash of the raw instants cannot answer [`LIVE_TWIN_TOLERANCE_MS`]: two stamps of the same
/// trade differ by up to that window. Non-finite instants never pass the absolute-difference
/// test, so they are dropped while the index is built.
pub(super) struct LiveTwinIndex {
    sorted: Vec<f64>,
}

impl LiveTwinIndex {
    /// Sort one refresh's closed instants. Call once, then [`Self::contains`] per row.
    ///
    /// Args:
    ///     live_closed_ms: Close instants of the live store's closed orders, in any order.
    pub(super) fn from_closes(live_closed_ms: &[f64]) -> Self {
        let mut sorted: Vec<f64> = live_closed_ms
            .iter()
            .copied()
            .filter(|instant| instant.is_finite())
            .collect();
        sorted.sort_by(|left, right| left.total_cmp(right));
        Self { sorted }
    }

    /// Whether `close_ms` sits within [`LIVE_TWIN_TOLERANCE_MS`] of any retained close.
    ///
    /// Args:
    ///     close_ms: The row's close, already lifted onto the chart's UTC.
    ///
    /// Returns:
    ///     `true` when the linear scan of the same instants would have matched.
    pub(super) fn contains(&self, close_ms: i64) -> bool {
        let close = close_ms as f64;
        if !close.is_finite() {
            return false;
        }
        // Sorted finite instants are partitioned into "strictly below the window" and then
        // everything else. The first instant that is not strictly below is inside the window
        // or past it; one absolute-difference check tells those apart.
        let at = self.sorted.partition_point(|live| {
            (*live - close).abs() > LIVE_TWIN_TOLERANCE_MS && *live < close
        });
        at < self.sorted.len() && (self.sorted[at] - close).abs() <= LIVE_TWIN_TOLERANCE_MS
    }
}

/// How far apart a report row's close and a live closed order's close may sit and still be one
/// trade. The row's stamp is the core's report clock lifted through the axis, the order's is the
/// wire's own instant; they agree to a second or two, and no market closes two trades this close
/// together often enough to matter — and when it does, the live twin still draws the lines.
const LIVE_TWIN_TOLERANCE_MS: f64 = 15_000.0;

/// Rank the closed trades by how far their exit sits from a pane's right edge and name the
/// first `cap`, nearest first.
///
/// Every pane contributes its own core's trades against its own edge, so the resolver's ask goes
/// to what is on screen or about to be. Trades without a `ReportUID` cannot be asked about and
/// are skipped, as are the kinds the tab hides. A uid appears once however many panes rank it.
///
/// Args:
///     records: The chart's durable history.
///     edges: `(core, right_time_ms)` per pane.
///     graphics: The tab's effective graphics, for the trade-kind switches.
///     axis: The engine's report axis, which lifts the exit onto the chart's UTC.
///     cap: Most uids to return.
fn rank_wanted(
    records: &[ChartTradeRecord],
    edges: &[(CoreId, f64)],
    graphics: &moon_core::config::ChartGraphicsCfg,
    axis: &moon_core::db::ReportAxis,
    cap: usize,
) -> Vec<i64> {
    // Lifted ONCE per record: the axis walk is the expensive half, and every pane's edge ranks
    // the same instants.
    let askable: Vec<(CoreId, i64, f64)> = records
        .iter()
        .filter(|record| trade_kind_visible(graphics, record.emulator))
        .filter_map(|record| {
            let uid = record.report_uid?;
            let (_, close_ms) = record_utc_ms(record, axis);
            Some((record.core_uid, uid, close_ms as f64))
        })
        .collect();
    let mut ranked: Vec<(f64, i64)> = Vec::new();
    for &(core, right_ms) in edges {
        for &(record_core, uid, close_ms) in &askable {
            if record_core == core {
                ranked.push(((close_ms - right_ms).abs(), uid));
            }
        }
    }
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<i64> = Vec::with_capacity(cap.min(ranked.len()));
    for (_, uid) in ranked {
        if out.len() >= cap {
            break;
        }
        if !out.contains(&uid) {
            out.push(uid);
        }
    }
    out
}

/// Every trade of `core` the tab admits, as bright closed orders on `market` — the same builder
/// the trade window's neighbours take. Each gets whatever the resolver answered with, and its
/// exit line from the row where the answer holds none (or has not come yet). `None` when no
/// trade qualifies, so the caller draws nothing extra rather than an empty store. The caller
/// stamps `rev`.
///
/// A trade whose order closed THIS session is still in the live store's closed ring and draws
/// from there as any closed order does — under the tab's closed-order settings, with the local
/// repricing history the archive lacks; its archived twin is skipped (matched by close instant,
/// [`LIVE_TWIN_TOLERANCE_MS`]) so nothing is drawn twice. Once the ring evicts the order, the
/// cap hides it, or on the next start, the archive takes over. Known gap: an order the store
/// closed by its own backstop after a feed gap carries the last-seen instant, minutes off the
/// row's, and draws twice until the ring lets it go.
///
/// Args:
///     records: The chart's durable history.
///     lines: Resolved lines by `ReportUID`.
///     core: The pane's core.
///     market: The pane's exchange-native market.
///     live_closed_ms: Close instants of the live store's closed orders on this market.
///     graphics: The tab's effective graphics, for the trade-kind switches.
///     axis: The engine's report axis.
fn archived_store(
    records: &[ChartTradeRecord],
    lines: &HashMap<i64, Arc<[ArchivedOrderTrace]>>,
    core: CoreId,
    market: &str,
    live_closed_ms: &[f64],
    graphics: &moon_core::config::ChartGraphicsCfg,
    axis: &moon_core::db::ReportAxis,
) -> Option<OrderLineStore> {
    let mut store = OrderLineStore::default();
    let mut drawn = 0usize;
    let twins = LiveTwinIndex::from_closes(live_closed_ms);
    for record in records {
        if record.core_uid != core || !trade_kind_visible(graphics, record.emulator) {
            continue;
        }
        let (buy_ms, close_ms) = record_utc_ms(record, axis);
        if twins.contains(close_ms) {
            continue;
        }
        // No answer yet, or an empty one: the builder still draws the row's own exit line.
        let archived: &[ArchivedOrderTrace] = record
            .report_uid
            .and_then(|uid| lines.get(&uid))
            .map_or(&[], |lines| lines.as_ref());
        store.append_archived(
            ArchivedOrdersInput {
                market,
                is_short: record.is_short,
                quantity: record.quantity as f32,
                entry_fill_ms: Some(buy_ms as f64),
                close_ms: close_ms as f64,
                exit: ReportExit::of_record(record, axis),
                entry: ReportEntry::of_record(record, axis),
                // Moonbot draws its closed trades' lines in full colour; so does this style.
                bright: true,
                // Painted in the strategy's current colours where it asks for its own (#1597).
                strategy_id: record.strategy_wire_id(),
            },
            archived,
        );
        drawn += 1;
    }
    (drawn > 0).then_some(store)
}

/// A record's entry and exit lifted onto true UTC through the report axis — the same lift its
/// arrows take, so a line ends where the arrow would have been.
fn record_utc_ms(record: &ChartTradeRecord, axis: &moon_core::db::ReportAxis) -> (i64, i64) {
    axis.stamp_pair_to_utc_ms(record.buy_stamp(), record.close_stamp(), record.core_uid)
}

#[cfg(test)]
mod tests;
