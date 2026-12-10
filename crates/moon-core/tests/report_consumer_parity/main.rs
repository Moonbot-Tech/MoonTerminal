//! Standalone report consumer parity through the application compatibility paths.

use moon_core::db::{
    OffsetSegment, QuoteBreakdown, QuoteCurrency, ReportAxis, ReportStamp, ValuationPart,
};
use moon_core::strategy_query::StrategyQuery;
use moon_report_model::stats::{GroupKey, group_stats};
use moon_report_model::trade::{Reason, TradeFacts};
use moon_report_model::valuation::{
    coverage::CoverageAggregate,
    rates::{TradeInput, TradeSource, value_trade_usdt},
    resolver::resolve_historical_rate,
    source::{FetchFailure, SpotCandle, SpotRateSource},
};

mod fixture;

/// Keep the model-only binary and the old application paths on the same pinned fixture.
#[test]
fn report_consumer_matches_application_paths() {
    assert_eq!(fixture::render(), include_str!("expected.txt"));
}
