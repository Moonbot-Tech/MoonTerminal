//! Current-rate valuation: an in-memory quote-to-USDT snapshot and the SQL that applies it.
//!
//! The historical path answers "what was this trade worth when it closed". This one answers "what
//! would the same quote amount be worth right now", which is a different question and never a
//! substitute: it is opt-in, it is labelled separately everywhere it renders, and it is **never
//! persisted**. A stored "current" rate is a stale rate wearing a fresh rate's label, and the
//! derived cache cannot hold it anyway — `ALGORITHM_VERSION` sits inside both primary keys and
//! every join predicate, so the two conversions could not share a row.
//!
//! Freshness is explicit rather than implied. A rate the worker fetched and could not refresh
//! stops counting as current after [`FRESHNESS_MS`](super::FRESHNESS_MS), at which point its quote falls back to
//! uncovered and the total honestly splits by currency — the same degradation the historical path
//! already shows for a partially valued scope.

use std::sync::{Arc, RwLock};

use super::{CoverageSql, CurrentRates, PerRowSql};

/// The one published snapshot, replaced whole by the worker and read by every query.
///
/// A process-wide cell rather than a field threaded through every reader: the worker is a
/// singleton, the readers reach SQL through `&Connection` alone, and the alternative — carrying an
/// `Arc` inside `ReportFilter` and `Query` — would put a live handle inside two value types that
/// are cloned and compared for equality all over the UI.
static CURRENT_RATES: RwLock<Option<Arc<CurrentRates>>> = RwLock::new(None);

/// Publish a new snapshot, replacing the previous one whole.
///
/// Args:
///     rates: Replacement snapshot after a completed refresh pass or stale-rate retirement.
pub(super) fn publish_current_rates(rates: CurrentRates) {
    if let Ok(mut slot) = CURRENT_RATES.write() {
        *slot = Some(Arc::new(rates));
    }
}

thread_local! {
    /// One snapshot AND the instant it is judged fresh at, held for a multi-statement read.
    ///
    /// The clock is pinned with the snapshot, not left to each statement: freshness is a function
    /// of both, so a batch straddling the cutoff would otherwise include a rate in its first
    /// statement and exclude it from the next while holding the very same snapshot.
    static PINNED_RATES: std::cell::RefCell<Option<(Arc<CurrentRates>, i64)>> =
        const { std::cell::RefCell::new(None) };
}

/// Guard holding one rate snapshot and its freshness clock fixed for a whole read batch.
///
/// The rate half of what `db::read_snapshot` does for the rows: a Report batch runs `query_reports`
/// and then `query_totals`, and Analytics runs a preflight and then its scan — each of them a
/// separate statement, each building its own SQL. Without a pin, a worker publication landing
/// between two of those calls embeds different rates in one visible answer, and the rows stop
/// summing to the footer below them.
///
/// Not `Send`: it pins the thread it was taken on, which is the thread the batch runs on.
pub struct RatePin {
    /// Whatever was pinned before, restored on drop so nesting is harmless.
    previous: Option<(Arc<CurrentRates>, i64)>,
    /// Keeps the guard thread-bound, matching the thread-local it controls.
    _not_send: std::marker::PhantomData<*const ()>,
}

impl Drop for RatePin {
    /// Restore the enclosing pin, or clear it at the outermost level.
    fn drop(&mut self) {
        let previous = self.previous.take();
        PINNED_RATES.with(|slot| *slot.borrow_mut() = previous);
    }
}

/// Fix one snapshot and freshness clock for every current-rate projection built on this thread
/// until the guard drops.
///
/// Returns:
///     A guard that restores the previous pin when dropped.
pub fn pin_current_rates() -> RatePin {
    let pinned = (published_rates(), crate::util::now_unix_ms_i64());
    let previous = PINNED_RATES.with(|slot| slot.borrow_mut().replace(pinned));
    RatePin {
        previous,
        _not_send: std::marker::PhantomData,
    }
}

/// Read whatever the worker last published, ignoring any pin.
///
/// Returns:
///     The latest snapshot, or an empty one before the worker's first publication.
fn published_rates() -> Arc<CurrentRates> {
    CURRENT_RATES
        .read()
        .ok()
        .and_then(|slot| slot.clone())
        .unwrap_or_default()
}

/// Read the snapshot and the instant every projection on this thread must agree on.
///
/// Returns:
///     The pinned pair while a [`RatePin`] is held, otherwise the latest published snapshot and
///     the current clock.
pub(super) fn current_rates_at() -> (Arc<CurrentRates>, i64) {
    PINNED_RATES
        .with(|slot| slot.borrow().clone())
        .unwrap_or_else(|| (published_rates(), crate::util::now_unix_ms_i64()))
}

/// Format one rate as a SQL literal that round-trips exactly.
///
/// `{:?}` on `f64` emits Rust's shortest round-trip form, which SQLite parses back to the same
/// double. A fixed-precision format here would silently round every BTC rate and the totals would
/// drift by thousands.
///
/// Args:
///     rate: Price to embed.
///
/// Returns:
///     A SQL numeric literal.
fn rate_literal(rate: f64) -> String {
    format!("{rate:?}")
}

/// Escape one provenance string for embedding as a SQL text literal.
///
/// Args:
///     text: Provider or symbol text.
///
/// Returns:
///     The text with embedded quotes doubled.
fn text_literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// Build current-rate valuation SQL for one physical report source.
///
/// The shape is deliberately [`CoverageSql`], identical to the historical builder, so that every
/// downstream consumer — the aggregate columns, the Report projection, the sort expression and the
/// three per-row columns — stays untouched and cannot treat the two modes differently by accident.
///
/// It joins nothing. The rates live in memory, so they enter as literals in a `CASE` over the quote
/// ordinal. Literals rather than bound parameters because the produced string is reused as a `FROM`
/// fragment by callers that bind only their own date range: there is no placeholder budget to spend.
///
/// Args:
///     alias: Qualified report-row alias used by the caller.
///     columns: Discovered physical source columns.
///     rates: Published snapshot.
///     now_ms: Current wall clock, for the freshness cutoff.
///
/// Returns:
///     Coverage fragments carrying no joins at all.
pub(crate) fn current_rate_sql(
    alias: &str,
    columns: &std::collections::HashSet<String>,
    rates: &CurrentRates,
    now_ms: i64,
) -> CoverageSql {
    current_rate_sql_with_inputs(
        alias,
        columns,
        rates,
        now_ms,
        &super::CoverageInputs::report(alias, columns),
    )
}

/// Build current coverage over explicit normalized values, retaining raw-cell storage checks.
pub(super) fn current_rate_sql_with_inputs(
    alias: &str,
    columns: &std::collections::HashSet<String>,
    rates: &CurrentRates,
    now_ms: i64,
    inputs: &super::CoverageInputs,
) -> CoverageSql {
    let has_quote = columns.contains("basecurrency");
    let has_profit = columns.contains("profitbtc");
    // The same guards the historical builder applies, from the one place that states them.
    let super::SourcePredicates {
        quote_known,
        numeric_profit,
        spent_value,
    } = super::source_predicates_with_inputs(alias, columns, inputs);

    // Without a quote column there is nothing to switch on, and naming it in an unreachable arm
    // would still fail at prepare time — so the arms are not even built.
    let (rate_case, source_case) = if has_quote {
        // Identity USDT is always convertible and needs no provider, so its arm is emitted whether
        // or not the worker has fetched anything. Without it, a USDT-only scope would remain blank
        // for no reason.
        let mut rate_arms = String::from(" WHEN 1 THEN 1.0");
        let mut source_arms = String::from(" WHEN 1 THEN 'identity'");
        for (ordinal, rate) in rates.fresh(now_ms) {
            if ordinal == 1 || !rate.rate_usdt.is_finite() || rate.rate_usdt <= 0.0 {
                continue;
            }
            rate_arms.push_str(&format!(
                " WHEN {ordinal} THEN {}",
                rate_literal(rate.rate_usdt)
            ));
            source_arms.push_str(&format!(
                " WHEN {ordinal} THEN {}",
                text_literal(&format!("current {} {}", rate.provider, rate.symbol))
            ));
        }
        // Switched on the EFFECTIVE ordinal, like every other quote reference: a COIN-M row is
        // denominated in BTC, so it must pick the BTC arm rather than the identity one.
        let quote = &inputs.quote;
        (
            format!("(CASE ({quote}){rate_arms} END)"),
            format!("(CASE ({quote}){source_arms} END)"),
        )
    } else {
        ("NULL".to_string(), "NULL".to_string())
    };

    let eligible = format!("({quote_known})");
    let valued = format!("({eligible} AND {numeric_profit} AND {rate_case} IS NOT NULL)");
    let unroutable: Vec<String> = rates.missing().map(|ordinal| ordinal.to_string()).collect();
    // Absent from both maps means "not fetched yet", which is progress, not a permanent gap. Only a
    // quote whose every route came back permanently missing counts as unavailable.
    let unavailable = if has_quote && !unroutable.is_empty() {
        format!(
            "({eligible} AND {numeric_profit} AND {rate_case} IS NULL
              AND ({quote}) IN ({}))",
            unroutable.join(","),
            quote = inputs.quote
        )
    } else {
        "0".to_string()
    };
    let profit_usdt = if has_profit {
        format!(
            "CASE WHEN {valued} THEN ({settled}) * {rate_case} END",
            settled = inputs.profit
        )
    } else {
        "NULL".to_string()
    };
    let spent_usdt = format!("CASE WHEN {valued} THEN ({spent_value}) * {rate_case} END");
    CoverageSql {
        joins: String::new(),
        per_row: PerRowSql {
            joins: String::new(),
            rate: format!("CASE WHEN {valued} THEN {rate_case} END"),
            quote_rate: format!("CASE WHEN {eligible} THEN {rate_case} END"),
            source: format!("CASE WHEN {valued} THEN {source_case} END"),
        },
        eligible,
        valued,
        unavailable,
        profit_usdt,
        spent_usdt,
    }
}

#[cfg(test)]
mod tests;
