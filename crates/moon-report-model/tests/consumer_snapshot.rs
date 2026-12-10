//! Model APIs compared with the shared pinned consumer snapshot.

use moon_report_model::quote::{QuoteBreakdown, QuoteCurrency, ValuationPart};
use moon_report_model::report_axis::{OffsetSegment, ReportAxis, ReportStamp};
use moon_report_model::stats::{GroupKey, group_stats};
use moon_report_model::strategy_query::StrategyQuery;
use moon_report_model::trade::{Reason, TradeFacts};
use moon_report_model::valuation::{
    coverage::CoverageAggregate,
    rates::{TradeInput, TradeSource, value_trade_usdt},
    resolver::resolve_historical_rate,
    source::{FetchFailure, SpotCandle, SpotRateSource},
};

#[path = "../../moon-core/tests/report_consumer_parity/fixture.rs"]
mod fixture;

/// Compare the standalone model APIs with the snapshot shared by both consumers.
#[test]
fn report_consumer_matches_model_paths() {
    assert_eq!(
        fixture::render(),
        include_str!("../../moon-core/tests/report_consumer_parity/expected.txt")
    );
}
