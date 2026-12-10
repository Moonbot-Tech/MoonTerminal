//! Automation's adapters for validation and the shared strategy-name matcher.

use anyhow::Result;
use moon_report_model::filter::{self, FilterError, NameMatcher, Residual};

pub use moon_report_model::filter::{DateField, Side, TradeFilter};
pub use moon_report_model::trade::Reason;

/// Prepare the residual with the strategy query shared by report readers and the UI.
pub fn residual(filter: &TradeFilter, entry_fields: &[&str]) -> Result<Residual> {
    Residual::new(filter, entry_fields, |text| {
        let query = crate::strategy_query::StrategyQuery::parse(text);
        (!query.is_empty()).then(|| Box::new(move |name: &str| query.matches(name)) as NameMatcher)
    })
    .map_err(validation_error)
}

/// Validate the required window with the Automation wire error messages.
pub fn window(filter: &TradeFilter) -> Result<(i64, i64)> {
    filter::window(filter).map_err(validation_error)
}

/// Parse report strategy ids with the Automation wire error message.
pub fn strategy_ids(filter: &TradeFilter) -> Result<Vec<i64>> {
    filter::strategy_ids(filter).map_err(validation_error)
}

/// Keep the text of validation failures stable for Automation clients.
fn validation_error(error: FilterError) -> anyhow::Error {
    match error {
        FilterError::MissingWindow => {
            anyhow::anyhow!("filter.from_ms and filter.to_ms are required")
        }
        FilterError::InvalidWindow => {
            anyhow::anyhow!("the window must be positive and at most 366 days")
        }
        FilterError::InvalidHoldBounds => {
            anyhow::anyhow!("hold_ms bounds must be nonnegative and ordered")
        }
        FilterError::UnknownEntryField(field) => {
            anyhow::anyhow!("entry field {field} is not a tuner field")
        }
        FilterError::InvalidStrategyId(id) => {
            anyhow::anyhow!("strategy id {id} is not a decimal unsigned integer")
        }
    }
}

#[cfg(test)]
mod tests;
