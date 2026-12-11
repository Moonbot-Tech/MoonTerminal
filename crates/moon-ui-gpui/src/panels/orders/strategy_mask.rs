//! The Orders toolbar's strategy-name mask: which rows a typed strategy query keeps.
//!
//! The mask is the shared [`StrategyQuery`] syntax the Report's «Strategy mask», Analytics and the
//! Strategies tree use (comma = any, space = every word, `!word` drops, case-insensitive pieces), so
//! one text selects the same names in every window. It reads exactly the text the Name column
//! shows, so a filtered table never disagrees with the cells the trader sees.

use moon_core::feed::OrderRow;
use moon_core::strategy_query::StrategyQuery;

/// The strategy name the Name column shows for an order, or `""` when it shows a dash.
///
/// A hand order with no strategy (`strat_id == 0`) and a strategy whose snapshot carried no name
/// both render as a dash. The cell and the mask read this one function, so the mask can neither
/// keep a row by a name the cell hides nor drop one by a name the cell does not show. The name is
/// the one captured when the row was built: after a rename the cell keeps the old text until the
/// core's next order event, and the mask deliberately follows the cell rather than a fresher name.
///
/// Args:
///     row: The order row as the feed built it.
///
/// Returns:
///     The displayed strategy name; empty when the cell shows a dash.
pub(super) fn shown_strat_name(row: &OrderRow) -> &str {
    if row.strat_id == 0 {
        ""
    } else {
        &row.strat_name
    }
}

/// Whether an order row survives the strategy mask.
///
/// An empty query keeps every row. A positive word drops a row with no displayed name; an
/// exclusion-only query (`!test`) keeps such a row, because the shared query keeps every name that
/// does not contain the excluded word, a blank one included. No second rule for blank names.
///
/// Args:
///     row: The order row as the feed built it.
///     query: The parsed mask; parsed once per edit, not per row.
///
/// Returns:
///     `true` when the row stays in the table.
pub(super) fn matches_strategy_mask(row: &OrderRow, query: &StrategyQuery) -> bool {
    query.matches(shown_strat_name(row))
}

#[cfg(test)]
mod tests;
