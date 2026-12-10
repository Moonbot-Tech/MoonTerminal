//! Old application paths compared with the shared pinned consumer snapshot.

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

/// Compare the old application paths with the snapshot shared by both consumers.
#[test]
fn report_consumer_matches_application_paths() {
    assert_eq!(fixture::render(), include_str!("expected.txt"));
}
