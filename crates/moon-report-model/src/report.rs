//! Typed report data, name lookups and filter semantics.

use std::collections::BTreeMap;

pub mod row;

use crate::quote::{OpenPositions, QuoteBreakdown, QuoteCurrency};
use crate::report_axis::{ReportAxis, ReportStamp};
use crate::valuation::current::ValuationMode;

/// Current display name of every configured core, keyed by its runtime uid.
///
/// Empty means "no configuration known": every read then serves the stored names unchanged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CoreNames(BTreeMap<u64, String>);

impl CoreNames {
    /// Build the map from `(uid, name)` pairs; a blank name keeps the stored one for that core.
    ///
    /// Args:
    ///     pairs: Configured cores as `(runtime uid, current name)`.
    ///
    /// Returns:
    ///     The name map.
    pub fn from_pairs<I, S>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (u64, S)>,
        S: Into<String>,
    {
        Self(
            pairs
                .into_iter()
                .map(|(uid, name)| (uid, name.into().trim().to_string()))
                .filter(|(_, name)| !name.is_empty())
                .collect(),
        )
    }

    /// Return the name to display for one row.
    ///
    /// Args:
    ///     uid: The row's `core_uid`.
    ///     stored: The row's stored `core_name`.
    ///
    /// Returns:
    ///     The configured name, or `stored` when the core is not configured.
    pub fn resolve<'a>(&'a self, uid: u64, stored: &'a str) -> &'a str {
        self.0.get(&uid).map_or(stored, String::as_str)
    }

    /// Iterate over names in ascending core order for deterministic projections.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (u64, &str)> + '_ {
        self.0.iter().map(|(&uid, name)| (uid, name.as_str()))
    }
}

/// Everything one Report totals read states: realized money, and the open positions beside it.
///
/// The two are separate FIELDS rather than one merged figure because they answer different
/// questions and must never be added together — [`Self::quotes`] is settled history, while
/// [`Self::open`] is what the market is showing right now and will change before it is a fact.
/// They also live here rather than as a field on [`QuoteBreakdown`], which Analytics builds for
/// its own surfaces and would carry an eternally empty open tally.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReportTotals {
    /// Realized profit per known currency over CLOSED rows only, plus traded volume, entry-spend
    /// subtotals, and coverage.
    pub quotes: QuoteBreakdown,
    /// Unrealized money on the positions still running, counted apart from every figure above.
    pub open: OpenPositions,
}

/// One durable closed trade projected for an exact chart core and market.
#[derive(Debug, Clone, PartialEq)]
pub struct ChartTradeRecord {
    /// Stable report-replica record identity.
    pub record_id: i64,
    /// Runtime core identity that owns this trade.
    pub core_uid: u64,
    /// Coin identity stored by the originating core.
    pub coin: String,
    /// Entry timestamp, in seconds on the CORE's own wall clock — NOT true UTC. Lift it through
    /// `ReportAxis::to_utc(secs, core_uid)` before treating it as a Unix instant; see the
    /// `report_axis` module for why.
    pub buy_date: i64,
    /// Close timestamp, same core-local caveat as `buy_date` above.
    pub close_date: i64,
    /// Raw `buydatems` as the core stored it: core-local MILLISECONDS, same clock and same
    /// caveat as `buy_date` above.
    ///
    /// `None` when the source predates the column or the cell is NULL — never derived from
    /// `buy_date`, because an absence is the wire's own statement that the core had no
    /// millisecond to give. Resolve it against the seconds column with
    /// [`ReportStamp::resolve`]; never read it directly.
    pub buy_ms: Option<i64>,
    /// Raw `closedatems`, same caveats as [`Self::buy_ms`].
    ///
    /// A stored `0` is the wire's "this row is STILL OPEN" sentinel, not an instant;
    /// [`ReportStamp::resolve`] is what keeps it from being read as 1970.
    pub close_ms: Option<i64>,
    /// When the EXIT order was created (`SellSetDate`) — not when it filled, that is
    /// [`Self::close_date`]. Same core-local seconds and the same caveat as `buy_date`. Where the
    /// exit line of this trade begins when the core archived none: the line was placed here and
    /// filled at the close, and a line that never moved is still a line. `0` when the source
    /// predates the column, and the exit is then taken to have been placed at the entry.
    pub sell_set_date: i64,
    /// Raw `sellsetdatems`, same caveats as [`Self::buy_ms`].
    pub sell_set_ms: Option<i64>,
    /// Raw `buysetdatems` — when the core CREATED the entry order, core-local milliseconds like
    /// [`Self::buy_ms`]. Filed by cores since 2026-09-21 and never backfilled: `None` for an older
    /// row, a zero, or a source without the column. Where the entry line of this trade begins
    /// when the core archived none — it archives an entry line only once the order moved, so an
    /// order that stood at its price from creation has no line but still has a placement.
    pub buy_set_ms: Option<i64>,
    /// `buycorridordown` / `buycorridorup` — the entry corridor the core last saved for a MoonShot
    /// (or managed MoonHook) order, as absolute prices under their own names, whatever their
    /// numeric order. `None` unless both are positive prices: zero is the column's "unavailable".
    pub corridor: Option<(f64, f64)>,
    /// Entry price.
    pub buy_price: f64,
    /// Exit price.
    pub sell_price: f64,
    /// Filled quantity reported by the core.
    pub quantity: f64,
    /// Whether the trade is short.
    pub is_short: bool,
    /// Whether an EMULATOR order made this trade, rather than a live one.
    ///
    /// Carried per row so the chart's trade-kind checkboxes can hide marks at DRAWING time. The
    /// alternative — narrowing the query itself — would make a display toggle decide which rows were
    /// read, and since the row cap is applied after the filter, hiding emulator trades would free
    /// slots and surface OLDER REAL trades that had been truncated away. A checkbox must not change
    /// what the history contains.
    ///
    /// OPTIONAL at the source, exactly like [`Self::profit`]: a replica whose table predates the
    /// `emulator` column reports every trade as REAL. That direction is deliberate — hiding real
    /// trades on old data is the unrecoverable error, while showing an emulated one as real is
    /// visible and recoverable. On such a replica the "emulator trades" checkbox appears inert,
    /// which is the correct failure.
    pub emulator: bool,
    /// Name of the strategy that made this trade, or `None` when it cannot be named.
    ///
    /// The name of whichever strategy [`Self::strategy_id`] resolved to — NOT of the row's stored
    /// `strategyid`. Attribution runs first (`effective_sid_expr`), so a liquidation the core
    /// filed with `strategyid = 0` is named by the owner strategy it is credited to, and the
    /// caption agrees with the colours its archived lines are drawn in. Read from the strategy
    /// store, so it is the name the strategy carries NOW, not one archived with the trade: a
    /// renamed strategy reads under its current name on old trades too, and a head the core has
    /// REMOVED still names its own, as the Report's own rows do.
    ///
    /// OPTIONAL at the source like [`Self::emulator`], and absent when: the source has no
    /// `strategyid` column, the strategy store is not attached, attribution left a stored `0` as
    /// `0` (no strategy owns the trade), or the resolved id names a strategy the store has never
    /// seen. A name is never invented for any of them: the reader is told the trade carries none,
    /// which is the honest answer.
    pub strategy: Option<String>,
    /// Realized profit as the row SETTLED it, or `None` when this source carries no profit column.
    ///
    /// Read through `quote::settled_amount_expr`, the same correction the Report grid and the
    /// footer apply, so a COIN-M liquidation is not off by its own entry price. An absence is
    /// never a zero: a legacy source without `profitbtc` still returns every trade, and the hover
    /// card says the figure is unknown rather than printing a profit of nothing.
    pub profit: Option<f64>,
    /// Currency [`Self::profit`] is denominated in, decided by `quote::effective_ordinal_expr`.
    ///
    /// The ONE place a row's currency is decided, and it is not derivable from the coin: COIN-M
    /// rows share a coin spelling with USD-M while settling in BTC. Carried beside the amount
    /// because a bare number labelled with the wrong ticker is worse than no number.
    pub quote: Option<QuoteCurrency>,
    /// Realized profit as a PERCENTAGE of the amount spent, or `None` when either leg is missing.
    ///
    /// Both legs are settled amounts, so a COIN-M liquidation divides like for like — the exact
    /// definition the Report's own profit-percent column already uses. Unitless, and therefore
    /// readable even where [`Self::quote`] could not be resolved.
    pub profit_pct: Option<f64>,
    /// The row's `ReportUID`: the core's own immutable identity for this trade, which survives a
    /// database copy and is the key its archived order traces are filed under.
    ///
    /// OPTIONAL at the source like [`Self::emulator`]: a replica whose table predates the column,
    /// a core too old to send it, or a row replicated before the core reported it (stored as 0,
    /// the replica's local default) all yield `None` — the honest answer "this trade cannot be
    /// asked about", never a zero to be sent as a key. Neither [`Self::record_id`] nor an order
    /// uid may stand in for it.
    pub report_uid: Option<i64>,
    /// Delphi-signed `strategyid` of the strategy that made the trade, or `None` when the row
    /// carries none.
    ///
    /// The chart paints the trade's archived order lines in that strategy's CURRENT colours when
    /// its "use own colours" box is on (#1597), so the id travels and the colour does not: a
    /// repaint of the strategy repaints old trades, and a rename keeps the id and the colour.
    /// The EFFECTIVE id the Report shows: a liquidation row, stored with `0`, is credited to the
    /// owner strategy it names when the strategy database is attached (`effective_sid_expr`).
    /// OPTIONAL at the source like [`Self::report_uid`]; zero is the replica's "no strategy" and
    /// reads as `None`. The trade-detail window names its strategy from this field too, so its
    /// caption and strategy block agree with the Report and with these colours.
    pub strategy_id: Option<i64>,
}

impl ChartTradeRecord {
    /// The strategy id as the session's strategy store keys it, `0` when the row carries none.
    ///
    /// `as u64` because the store keys strategies by the same bits the wire carries — the
    /// conversion every other id-bearing lookup in the terminal makes — and `0` because that is
    /// what an order without a strategy carries in `RetainedOrder::strat_id`.
    pub fn strategy_wire_id(&self) -> u64 {
        self.strategy_id.map_or(0, |id| id as u64)
    }

    /// The entry stamp to use, preferring the millisecond column when the core supplied one.
    ///
    /// Returns:
    ///     The typed core-local stamp for this row's entry.
    pub fn buy_stamp(&self) -> ReportStamp {
        ReportStamp::resolve(self.buy_date, self.buy_ms)
    }

    /// The exit stamp to use, preferring the millisecond column when the core supplied one.
    ///
    /// Returns:
    ///     The typed core-local stamp for this row's exit.
    pub fn close_stamp(&self) -> ReportStamp {
        ReportStamp::resolve(self.close_date, self.close_ms)
    }

    /// The stamp of the exit order's CREATION, preferring the millisecond column when the core
    /// supplied one, and falling back to the entry when the source has no `SellSetDate` at all.
    ///
    /// Returns:
    ///     The typed core-local stamp for the moment this row's exit order was placed.
    pub fn sell_set_stamp(&self) -> ReportStamp {
        if self.sell_set_date > 0 {
            ReportStamp::resolve(self.sell_set_date, self.sell_set_ms)
        } else {
            self.buy_stamp()
        }
    }

    /// The stamp of the entry order's CREATION, when the core filed one (`buysetdatems`). No
    /// seconds counterpart exists, so there is nothing to fall back on: `None` means the row does
    /// not say where its entry was placed.
    ///
    /// Returns:
    ///     The typed core-local stamp, or `None` for a row without the column's value.
    pub fn buy_set_stamp(&self) -> Option<ReportStamp> {
        self.buy_set_ms
            .filter(|ms| *ms > 0)
            .map(ReportStamp::Millis)
    }
}

/// Direction of the selected trades.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SideFilter {
    #[default]
    All,
    Long,
    Short,
}

/// Which quantity every profit figure in the Analytics window is measured in.
///
/// `Quote` uses raw `profitbtc` only when every contributing row has one known quote.
/// `Percent` measures each trade as `profitbtc / spentbtc * 100` — the exact formula of the
/// MoonBot report's `Profit` column: return on the capital spent, independent of order size.
/// The choice is a per-`Query` lens, applied once in the source projection (see
/// `analytics::unified_from`), so every aggregation and the tuner sweep read the same metric.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProfitMetric {
    /// Absolute money in one exact quote currency.
    #[default]
    Quote,
    /// Return on spent capital in percent — the report's `Profit` column.
    Percent,
}

/// Which trades one report query returns: closed, open, or both.
///
/// A trade is CLOSED once it carries a usable positive `closedate`, and OPEN until then. The two
/// are not the same kind of fact and that is why this is an enum rather than a pair of flags: a
/// closed trade is a historical event that a date window can contain, while an open one is the
/// present state of a position and belongs to no window at all. Representing both as booleans
/// would admit the meaningless "closed only, but include the open ones" state.
///
/// The default is [`Self::ClosedAndOpen`], which is what an unset filter has always meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RowScope {
    /// Only trades with a usable positive `closedate` — Analytics' closed-trade universe.
    ///
    /// Every boundary that publishes durable history takes this arm: chart trade history, the
    /// strategy purge scan, and the Analytics-owned scoped Report window.
    Closed,
    /// Closed trades inside the date window, plus every open position regardless of the window.
    #[default]
    ClosedAndOpen,
    /// Only trades still running. The date window never applies to them.
    ///
    /// Reached through the Report's second row pass and its totals aggregate; a caller asking for
    /// the present state alone would set it too.
    Open,
    /// Closed trades inside the window, plus open positions only where the window still reaches
    /// the present ON THAT CORE'S OWN CLOCK.
    ///
    /// This is an INTENT, not a resolved answer, and it is a separate variant because the answer
    /// is no longer single-valued. `date_to` is compared against a CORE-LOCAL column while "now"
    /// is this machine's true UTC, so one window can have demonstrably ended for a core running
    /// four hours behind and still be current for one running three ahead. Resolving it in the UI
    /// — as this scope's predecessor did — forces one verdict onto a fleet that does not share
    /// one, which is why the decision moved down to the reader’s row-scope predicate, the one place that
    /// knows both the axis and which cores are in play.
    ///
    /// The asymmetry that governs the per-group decision is unchanged: admitting an open row into
    /// a window that had already ended shows a position the user can see is still running, while
    /// DROPPING one silently removes money from a report that still looks complete.
    ClosedAndOpenIfCurrent,
    /// The OPEN half of [`Self::ClosedAndOpenIfCurrent`], for the two-pass row query alone.
    ///
    /// The row query runs open and closed as separate passes so the open block can carry its own
    /// newest-first order and its own guaranteed slots. That split needs a scope meaning "open
    /// rows, but only from the cores whose window still reaches the present" — which plain
    /// [`Self::Open`] cannot say, since it deliberately ignores the window entirely. No caller
    /// outside that splitter sets this.
    OpenIfCurrent,
}

/// Which timestamp a bounded Report period is measured against.
///
/// The default is [`Self::CloseDate`], which is what every Report query has always meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PeriodBasis {
    /// The period bounds apply to `closedate`; open positions are admitted by the "window still
    /// reaches the present" rule of [`RowScope::ClosedAndOpenIfCurrent`].
    #[default]
    CloseDate,
    /// The period bounds apply to `buydate` for every row, open positions included: a position
    /// enters the window by when it was opened, like any closed trade.
    OpenDate,
}

/// Whether the Report coin field asks for an exact ticker rather than a substring.
///
/// A raw value ending in a space means "the ticker ends here": it matches that ticker and its
/// contract tails only. Only a TRAILING space counts; the check runs on the untrimmed value.
///
/// Args:
///     raw: The coin field exactly as typed, before any trim.
///
/// Returns:
///     `true` when the value names an exact ticker.
pub fn report_coin_is_exact(raw: &str) -> bool {
    raw.ends_with(' ') && !raw.trim().is_empty()
}

/// Complete filter shared by Report rows, totals, export, and strategy discovery.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReportFilter {
    /// Selected cores for the multi-select filter; empty means all cores. A caller holding a
    /// scope that is PRESENT but EMPTY (every named core has been filtered out) must send
    /// the reader’s no-match core sentinel rather than an empty list, or the read broadens to
    /// every core instead of returning none.
    pub core_uids: Vec<u64>,
    pub date_from: Option<i64>,
    pub date_to: Option<i64>,
    /// Report coin field as typed; a trailing space asks for an exact ticker
    /// ([`report_coin_is_exact`]), otherwise a substring match.
    pub coin: String,
    /// Exact case-insensitive coin identities used by chart history.
    ///
    /// `None` keeps the Report substring filter above. `Some` replaces it with an exact set;
    /// an explicit empty set matches no rows so a lost market identity cannot widen the query.
    pub exact_coins: Option<Vec<String>>,
    pub side: SideFilter,
    /// Emulator orders: `None` selects all, `Some(false)` only real orders, and
    /// `Some(true)` only emulator orders. A NULL column value counts as real.
    pub emulator: Option<bool>,
    /// Soft-deleted trades (the core-supplied `deleted` column): `false` hides them,
    /// `true` shows ONLY them. A NULL column value counts as not deleted, matching
    /// the analytics filter; a source without the column holds no soft-deleted rows.
    pub deleted_only: bool,
    /// Which trades this query returns — see [`RowScope`].
    pub rows: RowScope,
    /// Which timestamp the period bounds apply to — see [`PeriodBasis`].
    pub period_basis: PeriodBasis,
    /// Time axis the replicated date columns are read on.
    ///
    /// Carried on the filter rather than loaded inside each query for the same reason
    /// [`Self::valuation`] is: the rows, the totals, the export and the RENDERED cell all take
    /// this one value, so a window built on one axis can never disagree with a timestamp printed
    /// on another. A default-constructed axis is the identity, which is what every caller that
    /// has not yet been given one already means.
    pub axis: ReportAxis,
    /// Exact strategy identities; `None` selects all strategies, while `Some` remains constrained.
    ///
    /// The core is part of every key because strategy ids repeat across cores. An explicit empty
    /// collection intentionally matches no rows so a lost/stale selection cannot broaden a query.
    pub strategies: Option<Vec<ReportStrategyKey>>,
    /// Strategy-name query in the shared `moon_core::strategy_query` syntax (comma = OR, space =
    /// AND, `!word` = exclude, Unicode caseless), matched against the effective strategy name.
    ///
    /// Text that parses to an empty query adds no predicate. This stays independent of the exact
    /// strategy keys above, so using both filters narrows by their conjunction.
    pub strategy_name_mask: String,
    /// Keep only trades of strategies whose checkbox is on on the core TODAY and whose head is not
    /// deleted — the "Enabled only" meaning of Analytics' strategy tuning, read from the same
    /// strategies replica by the same `(core, strategy id)` join.
    ///
    /// The mark is the checkbox now, not on the day of the trade. Manual rows (effective strategy
    /// id 0) always stay. A core whose strategies replica has not arrived keeps every row, because
    /// nothing can say which of its strategies are enabled; the reader reports that case
    /// separately rather than silently emptying the report. `false` (the default) adds no
    /// predicate.
    pub enabled_strategies_only: bool,
    /// Which conversion the three USDT columns and the totals row apply.
    ///
    /// Carried on the filter rather than passed as a parameter because rows, totals and export all
    /// already receive this one value: a mode that reached the rows but not the totals would print
    /// a footer that does not sum the column above it.
    pub valuation: ValuationMode,
    /// Current names of the configured cores; the `core_name` column shows these and sorts by them.
    ///
    /// Carried on the filter for the reason [`Self::valuation`] is: the rows and the export both
    /// read this one value, so the file cannot name a core differently from the grid. Empty serves
    /// the stored names, which is what a caller without the configuration means.
    pub core_names: CoreNames,
}

/// Exact report strategy identity across all connected cores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ReportStrategyKey {
    /// Runtime core identity stored by the report replica.
    pub core_uid: u64,
    /// Delphi-signed strategy id stored in reports and `strategies.sqlite`.
    pub strategy_id: i64,
}

/// Strategy option shown by the Report filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportStrategy {
    /// Exact database identity used by the filter.
    pub key: ReportStrategyKey,
    /// Strategy name from `strategies.sqlite`, or the numeric id when metadata is unavailable.
    pub name: String,
}

/// Decide whether a report period reaches the present, and therefore admits open positions.
///
/// An open position has no `closedate`, so no date window can contain it as an event. What
/// decides its membership is whether the window reaches NOW: a period ending in the past is a
/// retrospective, where a still-running position would be a statement about a time it did not
/// hold. The period's LOWER bound is deliberately not consulted — a position opened last week and
/// still running belongs in "today" precisely because it is present state rather than history.
///
/// # Why the comparison is deliberately slack
///
/// `date_to` is resolved on the axis of the column it filters — the CORE's own wall clock — while
/// `now` is this machine's true UTC. `offset_secs` is what makes them comparable: the group's
/// cores read `now` as `now + offset_secs` on their own clocks, so that is the instant the bound
/// is tested against. A group with no measured offset passes `0` and lands exactly on the naive
/// comparison, which is correct for it.
///
/// This replaced a version that widened the comparison by the widest real time-zone offset in
/// BOTH directions, because it could not tell which core a row came from. That was deliberately
/// generous — the two ways to be wrong are not symmetric, since admitting an open row into a
/// window that had already ended shows a position the user can see is still running, while
/// DROPPING one silently removes money from a report that still looks complete. With the offset
/// known per group the generosity is no longer needed, and the slack it cost goes away.
///
/// Args:
///     date_to: Inclusive upper bound of the period, or `None` for an unbounded one.
///     now: Current Unix timestamp in seconds, on this machine's true UTC.
///     offset_secs: Seconds east of UTC on the clock of every core in this group.
///
/// Returns:
///     [`RowScope::ClosedAndOpen`] for a period still reaching the present on that clock,
///     [`RowScope::Closed`] for one that has demonstrably already ended there.
pub fn open_rows_for_bound(date_to: Option<i64>, now: i64, offset_secs: i32) -> RowScope {
    let ended = now.saturating_add(i64::from(offset_secs));
    match date_to {
        Some(to) if to < ended => RowScope::Closed,
        _ => RowScope::ClosedAndOpen,
    }
}

/// One slice of a totals read: the base filter narrowed to some cores and some period.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TotalsSlice {
    /// Cores the slice covers, as [`ReportFilter::core_uids`] states them; `None` keeps the base
    /// filter's own scope.
    pub core_uids: Option<Vec<u64>>,
    /// Lower bound, true-UTC seconds, inclusive.
    pub date_from: Option<i64>,
    /// Upper bound, true-UTC seconds, inclusive.
    pub date_to: Option<i64>,
}

impl TotalsSlice {
    /// The complete filter this slice stands for.
    pub fn filter(&self, base: &ReportFilter) -> ReportFilter {
        ReportFilter {
            core_uids: self
                .core_uids
                .clone()
                .unwrap_or_else(|| base.core_uids.clone()),
            date_from: self.date_from,
            date_to: self.date_to,
            ..base.clone()
        }
    }
}
