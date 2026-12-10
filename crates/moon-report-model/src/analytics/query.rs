//! Pure Analytics filters, period guards and money projections.

use crate::report::{CoreNames, ProfitMetric, SideFilter};
use crate::report_axis::ReportAxis;
use crate::valuation::current::ValuationMode;

/// Basis used to place Summary's immediately preceding comparison window.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PreviousPeriodBasis {
    /// Shift by the selected zone's civil clock, preserving calendar-day comparisons across DST.
    #[default]
    Civil,
    /// Shift by elapsed seconds, preserving custom range duration across ambiguous picker bounds.
    Elapsed,
}

/// Selection filters shared by all Analytics tabs.
#[derive(Clone, Debug, Default)]
pub struct Query {
    /// The time axis every replicated report timestamp in this read passes through.
    ///
    /// Carries BOTH halves of the projection, and is the single authority for either: the per-core
    /// correction from the core's own wall clock to true UTC, and the user-selected zone those
    /// corrected instants are finally displayed in ([`ReportAxis::zone`]). A separate zone field
    /// beside it would be a second authority that could silently disagree across the many places a
    /// `Query` is built, which is exactly how a replica column ends up converted twice.
    ///
    /// A reader that genuinely holds an already-UTC value — `now`, or this query's own `from`/`to`
    /// bounds — asks for the zone alone and must NOT route through the correction.
    pub axis: ReportAxis,
    /// How Summary places the previous comparison window.
    pub previous_period_basis: PreviousPeriodBasis,
    /// UTC Unix seconds; `from < 0` means all history. `to` is exclusive.
    pub from: i64,
    pub to: i64,
    /// Selected cores (multi-select, as in Orders); empty means all cores. A caller holding a
    /// scope that is PRESENT but EMPTY (every named core has been filtered out) must send
    /// the reader’s no-match core sentinel rather than an empty list, or the read broadens to
    /// every core instead of returning none.
    pub cores: Vec<u64>,
    // NOTE: `period_predicate` below is the ONLY place `from`/`to` meet the replica's date column.
    // Both bounds are true UTC while the column is core-local, so they cannot be compared without
    // the axis, and adding a second comparison elsewhere would be a second axis decision.
    pub side: SideFilter,
    /// `None` means all, `Some(false)` means real, and `Some(true)` means emulated.
    /// A NULL column value counts as real, as it does in the Report window.
    pub emulator: Option<bool>,
    /// Scope: the SELECTED strategies as `(strategyid, core_uid)`. The list is split per
    /// core, so `None` in the second slot means "this strategy on any core" (a legacy key
    /// without one). Empty = every strategy.
    ///
    /// A LIST rather than one id because the tuner has Ctrl multi-select: the KPI matrix,
    /// the histogram and the sweep must all describe the SAME set the user sees highlighted
    /// and that Save writes to. Scoping to the clicked row alone was the bug where
    /// "plan vs fact" compared one strategy while N were selected.
    pub strategies: Vec<(i64, Option<u64>)>,
    /// Strategy-name query in the shared `moon_core::strategy_query` syntax, matched against the
    /// effective strategy NAME.
    ///
    /// Text that parses to an empty query adds no predicate and costs nothing. Independent of the
    /// exact keys above, so setting both narrows by their CONJUNCTION — the same rule the Report
    /// states on `ReportFilter::strategy_name_mask`, and the reason this is raw user text here:
    /// parsing and escaping happen once, in the reader’s strategy mask resolver, and matching in the shared
    /// `mt_strategy_name_match`, so Analytics and the Report cannot disagree about what "matches"
    /// means.
    pub strategy_name_mask: String,
    /// Which quantity every profit figure is measured in: absolute quote money (`Quote`) or
    /// return on spent capital (`Percent`, the report's `Profit` column). Applied once in
    /// the unified source's projected `pnl` column, so every reader below shares the choice.
    pub metric: ProfitMetric,
    /// Which conversion turns quote money into USDT: per-trade historical rates, or the latest
    /// known ones. Carried on the query rather than passed down as a parameter so every Analytics
    /// reader — summary, calendar, coin groups, the tuner source — inherits one answer; a reader
    /// that missed the parameter would render a differently converted number under the same label.
    pub valuation: ValuationMode,
    /// Convert a single-quote scope to USDT instead of reporting it in its own currency.
    ///
    /// Without this, the unit follows whatever the PERIOD happens to contain: a BTC-quoted core
    /// reads in BTC for a month that holds only its trades, and flips to USDT for a year that also
    /// holds a USDT trade — same core, same screen, two scales. Setting it pins the scale to USDT
    /// whenever every row can be valued; it cannot invent a rate, so an unpriced scope still falls
    /// back to its native quote rather than showing a converted figure that is partly guessed.
    pub prefer_usdt: bool,
    /// Current names of the configured cores, projected as `core_name` in place of the copy each
    /// trade stored when it was downloaded, so a renamed core is one name on every Analytics row.
    /// Empty serves the stored names.
    pub core_names: CoreNames,
}

/// Latest instant a persisted or picked bound may name.
pub const ANALYTICS_HORIZON_SECS: i64 = 4_102_444_800; // 2100-01-01 UTC
/// Widest period Analytics will read. Not a taste limit: the span sets the number of SQL windows
/// and the number of time buckets, and both are unbounded without it.
pub const ANALYTICS_MAX_SPAN_SECS: i64 = 1_262_304_000; // 40 years

impl Query {
    /// Clamp this query's period to the readable range, refusing what it cannot safely read
    /// rather than silently narrowing or emptying it.
    ///
    /// Deliberately does NOT floor `from`: a floor here would turn a replica whose rows all
    /// predate the floor into a query with no rows and a SUCCESSFUL empty result — the exact
    /// "nothing happened" standing in for "your data is unreadable" this whole goal exists to
    /// close. `to` is capped to [`ANALYTICS_HORIZON_SECS`], and the resulting SPAN is capped at
    /// [`ANALYTICS_MAX_SPAN_SECS`] — refused, not narrowed, because silently pulling `from`
    /// forward to fit the cap is the same silent-empty trap: it would drop real rows and report
    /// success. A span that wide is never something a preset or the date picker can produce, so
    /// refusing it loses no genuine user intent.
    ///
    /// Deliberately does NOT bound `to` against the wall clock either — an earlier revision
    /// capped it at `now + 1 day`, and that turned a period lying WHOLLY in the future (a user
    /// picking `from 01.01.2027 to 01.02.2027` before that date) into a rejected read instead of
    /// the empty one it must be: SQL simply finds no future rows, and there is nothing left to
    /// bound anyway once `to` is already capped by the horizon and the span by
    /// `ANALYTICS_MAX_SPAN_SECS`. Reading real wall-clock time here would also make every caller
    /// time-dependent: a future period would first be rejected until a moving cap reached its
    /// start, then silently narrowed before eventually receiving its full range. A read must not
    /// change that way merely because time passed.
    ///
    /// Returns:
    ///     Whether the clamped period can be read.
    pub fn clamp_readable_period(&mut self) -> bool {
        self.to = self.to.min(ANALYTICS_HORIZON_SECS);
        self.to > self.from && self.to.saturating_sub(self.from) <= ANALYTICS_MAX_SPAN_SECS
    }

    /// Resolve the "all history" sentinel: a negative `from` means the whole replica, which
    /// every single-scan tuner reader (the KPI matrix, the histogram, the sweep, the coin
    /// groups) represents as `from = 1` — the earliest possible second, distinct from the
    /// `min_closedate` floor the summary and calendar use. ONE definition of the sentinel so
    /// the coin table and the KPI matrix beside it cannot resolve "all history" to two spans.
    pub fn floor_all_history(&mut self) {
        if self.from < 0 {
            self.from = 1;
        }
    }

    /// Split the selected strategies into any-core ids and per-core ids.
    ///
    /// A core-specific id shadowed by the same any-core id is dropped, and without a `core_uid`
    /// column no per-core id is kept at all.
    ///
    /// Args:
    ///     has_core_uid: Whether the physical source carries `core_uid`.
    ///
    /// Returns:
    ///     The any-core id set and the per-core id sets, both ordered.
    pub fn strategy_scopes(
        &self,
        has_core_uid: bool,
    ) -> (
        std::collections::BTreeSet<i64>,
        std::collections::BTreeMap<u64, std::collections::BTreeSet<i64>>,
    ) {
        let mut any_core = std::collections::BTreeSet::new();
        for &(want, core) in &self.strategies {
            if core.is_none() {
                any_core.insert(want);
            }
        }
        let mut by_core: std::collections::BTreeMap<u64, std::collections::BTreeSet<i64>> =
            std::collections::BTreeMap::new();
        if has_core_uid {
            for &(want, core) in &self.strategies {
                if let Some(core) = core.filter(|_| !any_core.contains(&want)) {
                    by_core.entry(core).or_default().insert(want);
                }
            }
        }
        (any_core, by_core)
    }
}

/// Money projection resolved by quote coverage before one analytical scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectionMode {
    /// Preserve native report money for comparable scopes and lens-neutral subgroup scans.
    Native,
    /// Replace profit, spend, quote identity, and active PnL with historical USDT values.
    Usdt,
    /// The same replacement, but every trade converted at the latest known rate.
    UsdtCurrent,
    /// Use per-trade return on spent capital without historical FX.
    Percent,
}

impl ProjectionMode {
    /// Which conversion this projection applies, if it converts at all.
    ///
    /// Every decision downstream asks this rather than comparing against one variant, so adding a
    /// conversion cannot silently fall through to native money in a branch nobody updated.
    ///
    /// Returns:
    ///     The valuation mode to build SQL for, or `None` for a projection that converts nothing.
    pub const fn valuation(self) -> Option<ValuationMode> {
        match self {
            Self::Usdt => Some(ValuationMode::Historical),
            Self::UsdtCurrent => Some(ValuationMode::Current),
            Self::Native | Self::Percent => None,
        }
    }

    /// Whether this projection reports money in USDT.
    ///
    /// Returns:
    ///     True for either conversion.
    pub const fn is_usdt(self) -> bool {
        self.valuation().is_some()
    }

    /// The USDT projection matching one requested valuation mode.
    ///
    /// Args:
    ///     mode: Conversion the caller asked for.
    ///
    /// Returns:
    ///     The projection that applies it.
    pub const fn usdt_for(mode: ValuationMode) -> Self {
        match mode {
            ValuationMode::Historical => Self::Usdt,
            ValuationMode::Current => Self::UsdtCurrent,
        }
    }
}
