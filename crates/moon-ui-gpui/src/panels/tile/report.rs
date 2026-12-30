//! One pinned Report read supplies all five figures and their daily components.

use std::sync::atomic::Ordering;
use std::time::Instant;

use moon_core::config::presets::library::{ReportMetric, TilePeriod};
use moon_core::config::presets::sections::blocks::TableCores;
use moon_core::db::{
    self, PeriodBasis, QuoteBreakdown, QuoteCurrency, QuoteScope, ReadResult, ReportFilter,
    ReportOutcomes, ReportTotals,
};
use moon_core::util::display_time;
use rusqlite::Connection;

use super::{Gap, Number, Unit};
use crate::Backend;
use crate::analytics::profit_monitor::days_model::day_slices;
use crate::panels::common::table_scope::narrow_selection;
use crate::panels::report::{self, Period};
use crate::workspace::RetainedCoreScope;

/// Keep the writers separate so two simultaneous generation changes cannot alias one another.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Generations {
    pub reports: u64,
    pub valuation: u64,
    pub attachment: Option<u64>,
    pub rejections: Vec<(u64, u64)>,
    pub recovery: Option<usize>,
}

impl Generations {
    /// The valuation generation covers both historical conversions and current-rate publications.
    fn read(b: &Backend) -> Self {
        let mut rejections = report::row_rejection_counts(b);
        rejections.sort_unstable();
        Self {
            reports: b
                .reports
                .as_ref()
                .map_or(0, |h| h.generation.load(Ordering::Acquire)),
            valuation: b
                .valuation
                .as_ref()
                .map_or(0, |h| h.generation.load(Ordering::Acquire)),
            attachment: db::valuation::attach_epoch(),
            rejections,
            recovery: db::report_recovery::status().map(|n| std::ptr::from_ref(n) as usize),
        }
    }
}

/// A resolved query identity. Labels, placement and the chosen metric never split a read.
#[derive(Clone, Debug)]
pub(crate) struct ReportKey {
    pub(super) selection: Selection,
    pub(super) generations: Generations,
    /// Orders competing windows even when the change was a recovery notice, not a counter.
    pub(super) observed_at: Instant,
}

impl PartialEq for ReportKey {
    /// Observation time orders requests but never splits otherwise identical reads.
    fn eq(&self, other: &Self) -> bool {
        self.selection == other.selection && self.generations == other.generations
    }
}

impl Eq for ReportKey {}

/// A filter or date change replaces the series. A writer commit only refreshes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Selection {
    pub(super) filter: ReportFilter,
    day_start: i64,
    /// Sampled at admission, when the last line subscriber may already have left.
    pub(super) daily: bool,
}

impl Selection {
    /// Compare the actual calendar ranges, including partial weeks and months.
    /// Today's open end is the same for all current periods.
    pub(super) fn span(&self) -> u64 {
        let end = self.filter.date_to.unwrap_or(self.day_start);
        self.filter
            .date_from
            .map_or(u64::MAX, |start| end.abs_diff(start))
    }
}

impl ReportKey {
    /// Today and yesterday each have only one point. No line can be drawn from either.
    pub(super) fn can_draw_days(&self) -> bool {
        let selection = &self.selection;
        selection
            .filter
            .date_from
            .is_some_and(|from| from < selection.day_start)
            && selection
                .filter
                .date_to
                .is_none_or(|to| to >= selection.day_start)
    }

    /// Intersect before constructing a database filter. Empty never asks the reader for all cores.
    pub(crate) fn resolve(
        b: &Backend,
        group: &str,
        selection: &TableCores,
        period: TilePeriod,
        now: i64,
    ) -> Result<Self, Gap> {
        let universe = report::report_scope(b, group, RetainedCoreScope::All);
        let scope = narrow_selection(b, group, selection, universe);
        if scope.ids().is_empty() {
            return Err(Gap::NoCore);
        }
        // A tile has its own period and core picker. No Report toolbar can silently retarget it.
        let zone = display_time::zone_or_utc(b.header_clock_zone());
        // The workspace sorts by caption. Its aggregate depends only on the set of members.
        let mut core_uids = scope.ids().to_vec();
        core_uids.sort_unstable();
        let filter = ReportFilter {
            core_uids,
            side: db::SideFilter::All,
            emulator: Some(false),
            deleted_only: false,
            rows: report::row_scope_for(false, true),
            period_basis: report::period_basis_for(false, PeriodBasis::CloseDate),
            axis: b.report_axis(&zone),
            valuation: b.valuation_mode(),
            ..Default::default()
        };
        Self::at(filter, period, now, Generations::read(b))
    }

    /// The day also invalidates a current-week or current-month line whose lower edge did not move.
    pub(super) fn at(
        mut filter: ReportFilter,
        period: TilePeriod,
        now: i64,
        generations: Generations,
    ) -> Result<Self, Gap> {
        let zone = filter.axis.zone();
        let day_start = Period::Today
            .range_at(now, zone)
            .0
            .ok_or(Gap::InvalidPeriod)?;
        let preset = match period {
            TilePeriod::Today => Period::Today,
            TilePeriod::Yesterday => Period::Yesterday,
            TilePeriod::CurWeek => Period::CurWeek,
            TilePeriod::CurMonth => Period::CurMonth,
            TilePeriod::Days7 => Period::Days7,
            TilePeriod::Days30 => Period::Days30,
            TilePeriod::Days365 => Period::Days365,
        };
        (filter.date_from, filter.date_to) = preset.range_at(now, zone);
        if filter.date_from.is_none()
            || (period == TilePeriod::Yesterday && filter.date_to.is_none())
        {
            return Err(Gap::InvalidPeriod);
        }
        Ok(Self {
            selection: Selection {
                filter,
                day_start,
                daily: true,
            },
            generations,
            observed_at: Instant::now(),
        })
    }
}

/// The period's denomination also applies to every day drawn beneath it.
#[derive(Clone, Copy, Debug)]
enum Money {
    Native(QuoteCurrency),
    Unified,
}

impl Money {
    /// The first bucket of an incomplete split footer is never a total.
    fn for_period(quotes: &QuoteBreakdown) -> Result<Self, Gap> {
        match quotes.scope() {
            QuoteScope::Empty => Err(Gap::NoTrades),
            QuoteScope::Single(quote) => Ok(Self::Native(quote)),
            QuoteScope::Mixed | QuoteScope::Unknown => report::footer_valuation(quotes)
                .1
                .map(|_| Self::Unified)
                .ok_or(Gap::Unpriced),
        }
    }

    /// A single-currency day inside a mixed scope still needs the period's conversion.
    fn profit(self, quotes: &QuoteBreakdown) -> Result<Number, Gap> {
        let (amount, quote) = match self {
            Self::Native(quote) => {
                let total = quotes
                    .totals
                    .iter()
                    .find(|total| total.currency == quote)
                    .ok_or(Gap::Unpriced)?;
                (total.profit, quote)
            }
            Self::Unified => (
                quotes.unified_usdt().ok_or(Gap::Unpriced)?.profit,
                QuoteCurrency::usdt(),
            ),
        };
        Number::new(amount, Unit::Money(quote))
    }

    /// Use the Report's positive settled spend denominator and preserve excluded-row coverage.
    fn average(self, quotes: &QuoteBreakdown) -> Result<Number, Gap> {
        let spend = &quotes.entry_spend;
        if spend.counted_orders == 0 {
            return Err(Gap::NoOrders);
        }
        let (amount, currency) = match self {
            Self::Native(_) => {
                let ret = quotes.average_order_return().ok_or(Gap::Unpriced)?;
                (ret.avg_order, ret.currency)
            }
            Self::Unified => {
                let (spent, _) = spend.unified().ok_or(Gap::Unpriced)?;
                (spent / spend.counted_orders as f64, QuoteCurrency::usdt())
            }
        };
        let mut number = Number::new(amount, Unit::Money(currency))?;
        number.excluded_orders = quotes.orders - spend.counted_orders;
        Ok(number)
    }
}

/// Closed rows determine the headline. Open money remains the Report's separate companion fact.
#[derive(Debug)]
pub(crate) struct Point {
    pub totals: ReportTotals,
    pub outcomes: ReportOutcomes,
}

impl Point {
    /// Ratios require complete inputs and a nonzero denominator.
    fn number(&self, metric: ReportMetric, unit: Result<Money, Gap>) -> Result<Number, Gap> {
        let quotes = &self.totals.quotes;
        if quotes.orders == 0 {
            return Err(Gap::NoTrades);
        }
        match metric {
            ReportMetric::Profit => unit?.profit(quotes),
            ReportMetric::Deals => Number::new(quotes.orders as f64, Unit::Count),
            ReportMetric::AverageOrder => unit?.average(quotes),
            ReportMetric::WinRate | ReportMetric::ProfitFactor
                if self.outcomes.closed != quotes.orders =>
            {
                Err(Gap::Incomplete)
            }
            ReportMetric::WinRate => Number::new(
                db::metrics::winrate(self.outcomes.wins, self.outcomes.closed),
                Unit::Percent,
            ),
            ReportMetric::ProfitFactor => {
                unit?;
                let (gains, losses) = self.outcomes.gains_losses().ok_or(Gap::Unpriced)?;
                if losses == 0.0 {
                    return Err(Gap::NoLosses);
                }
                Number::new(db::metrics::profit_factor(gains, losses), Unit::Ratio)
            }
        }
    }
}

/// One point per calendar day, including empty days and DST transitions.
#[derive(Debug)]
pub(crate) struct Series {
    pub total: Point,
    pub days: Vec<Point>,
}

impl Series {
    /// Resolve the headline directly from the whole-period read.
    pub(crate) fn number(&self, metric: ReportMetric) -> Result<Number, Gap> {
        self.total
            .number(metric, Money::for_period(&self.total.totals.quotes))
    }

    /// Keep a gap rather than drawing a zero on a day without a denominator.
    pub(crate) fn line(&self, metric: ReportMetric) -> Option<Vec<Option<f64>>> {
        let unit = Money::for_period(&self.total.totals.quotes);
        self.total.number(metric, unit).ok()?;
        let points: Vec<_> = self
            .days
            .iter()
            .map(|day| day.number(metric, unit).ok().map(|n| n.value))
            .collect();
        (points.iter().flatten().count() >= 2).then_some(points)
    }
}

/// This entry point runs on the background executor, with the Report's rate and money pins.
pub(super) fn read(key: &Selection) -> ReadResult<Series> {
    let reader = db::open_tile_reader()?;
    let _rates = db::valuation::pin_current_rates();
    let snapshot = db::read_snapshot(&reader)?;
    read_on(&snapshot, key)
}

/// All queries borrow the same snapshot. Keep the unbounded last day of a current period:
/// clipping at the local wall clock can drop rows from a core whose clock is ahead.
pub(super) fn read_on(conn: &Connection, key: &Selection) -> ReadResult<Series> {
    let f = &key.filter;
    let (dates, slices) = if key.daily {
        let from = f.date_from.ok_or(db::ReadFail::PeriodOutOfRange)?;
        let to = f.date_to.unwrap_or(key.day_start);
        let (dates, mut slices): (Vec<_>, Vec<_>) =
            day_slices(from, to, f.axis.zone()).into_iter().unzip();
        let last = slices.last_mut().ok_or(db::ReadFail::PeriodOutOfRange)?;
        last.date_to = f.date_to;
        (dates, slices)
    } else {
        (Vec::new(), Vec::new())
    };
    let (totals, mut per_day) = db::query_totals_and_slices(conn, f, slices)?;
    let mut outcomes = db::query_report_outcomes(conn, f, &totals.quotes, key.daily)?;
    let mut combined = ReportOutcomes::default();
    for day in outcomes.values() {
        combined.merge(*day);
    }
    // The last slice owns every later row accepted by an unbounded Report, even on a clock skew.
    if key.daily && f.date_to.is_none() {
        let tail = outcomes.split_off(&key.day_start);
        let last = outcomes.entry(key.day_start).or_default();
        for day in tail.values() {
            last.merge(*day);
        }
    }
    // The footer reads floating positions once, outside its closed-date bounds.
    // Put that snapshot on the last day only.
    if let Some(last) = per_day.last_mut() {
        last.open.clone_from(&totals.open);
    }
    let days = dates
        .iter()
        .zip(per_day)
        .map(|(&date, totals)| {
            let outcomes = display_time::day_start(date, f.axis.zone())
                .and_then(|start| outcomes.remove(&start))
                .unwrap_or_default();
            Point { totals, outcomes }
        })
        .collect();
    Ok(Series {
        total: Point {
            totals,
            outcomes: combined,
        },
        days,
    })
}
