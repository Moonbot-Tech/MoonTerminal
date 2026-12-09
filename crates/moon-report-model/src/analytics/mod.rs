//! Analytics selections, projections and report payloads.

mod calendar;
mod groups;
mod payload;
mod profit_monitor;
mod query;
mod rounding;
pub mod summary_fold;

pub use calendar::{CalendarPeriod, CellTotals, DayCell, HourStat};
pub use groups::{GroupStat, TopTrade, group_quote_scope};
pub use payload::{CoreSeries, DayPoint, PeriodStats, StrategyBase, Summary, UndatedCloses};
pub use profit_monitor::{
    ProfitMonitorCore, ProfitMonitorCurrency, ProfitMonitorSnapshot, ProfitMonitorSummary,
};
pub use query::{
    ANALYTICS_HORIZON_SECS, ANALYTICS_MAX_SPAN_SECS, PreviousPeriodBasis, ProjectionMode, Query,
};
pub use rounding::round_to;
