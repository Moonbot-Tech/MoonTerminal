//! Report questions an AI client asks the Station, answered from the report replica.
//!
//! SQL only finds rows, through the Report layer's own filter, projection and USDT valuation;
//! grouping, metrics, thresholds and ordering are computed here in Rust from closed sets of names,
//! so no text a client sends reaches SQL and every figure agrees with the Report window.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use anyhow::{Result, ensure};
use serde_json::{Value, json};

mod aggregate;
pub mod deal;
mod filter;
mod filters;
mod rows;
mod run_sample;
mod schedule;
mod stats;
mod trade;
mod whatif;

pub use filter::TradeFilter;
pub use filters::{FilterArgs, FilterSearch};
pub use run_sample::{RunDeal, RunSample};

/// The filter search: started and read apart, for it can take minutes ([`FilterSearch`]).
pub const FILTER_SEARCH: &str = "filter_candidates";

/// The tools that can search in a finished backtest instead of the report.
pub const SEARCHES_IN_A_RUN: [&str; 3] = [
    "blacklist_candidates",
    "working_time_candidates",
    FILTER_SEARCH,
];

/// Largest page an answer builds before it stops with `has_more`: a page of 65 thousand
/// characters already overran Claude Code's tool-result limit.
const ANSWER_BUDGET: usize = 60_000;

/// What `hold_ms` and its precision mean, stated once in every answer that carries them.
const HOLD_MS_SEMANTICS: &str = "hold_ms is close minus entry using the recorded report time axis. Each endpoint prefers its positive millisecond column, with whole-second fallback; hold_precision_ms is the coarser endpoint's column resolution. Producers may round millisecond columns. Unknown or reversed timestamps and funding rows have null duration. Other synthetic rows can carry two report-creation stamps and pass a bound with an apparent duration of zero. Missing placement alone also occurs on legacy rows. Unmeasured clocks use their own report stamps; changes in clock or timezone can affect the difference.";

/// What the caller resolved before the read: the authorized cores and their live strategy names.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    /// Explicit cores the client may read; never empty.
    pub cores: Vec<u64>,
    /// Current strategy names from the live lists, by core and strategy id.
    pub live_names: HashMap<(u64, u64), String>,
    /// Optional lookup from each authorized core's current native market catalogue.
    pub markets: MarketCatalog,
}

/// Exact alias/quote pairs from current native catalogues. Ambiguous matches remain unknown.
#[derive(Debug, Clone, Default)]
pub struct MarketCatalog {
    aliases: HashMap<(u64, String, String), Option<Arc<str>>>,
    pub archive_exchanges: BTreeMap<String, Option<String>>,
}

impl MarketCatalog {
    /// Record one alias of a core's native market; an alias that names two markets resolves to none.
    pub fn add(&mut self, core: u64, alias: &str, quote: &str, native: &str) {
        let key = (core, alias.to_ascii_uppercase(), quote.to_ascii_uppercase());
        self.aliases
            .entry(key)
            .and_modify(|stored| {
                if stored.as_deref() != Some(native) {
                    *stored = None;
                }
            })
            .or_insert_with(|| Some(Arc::from(native)));
    }

    /// The unique native market of a report coin and quote on this core, if any.
    fn resolve(&self, core: u64, coin: &str, currency: &str) -> Option<Arc<str>> {
        if self.aliases.is_empty() {
            return None;
        }
        self.aliases
            .get(&(
                core,
                coin.to_ascii_uppercase(),
                currency.to_ascii_uppercase(),
            ))?
            .clone()
    }
}

/// Run one report tool by name on an authorized scope.
///
/// Args:
///     tool: `reports_aggregate`, `reports_query`, `reports_whatif`, `blacklist_candidates`,
///         `working_time_candidates` or `strategy_effect`.
///     scope: Authorized cores, already checked against the client's grant.
///     args: The tool's arguments, already checked against its schema.
///
/// Errors:
///     An unknown tool, an empty scope, a bad argument, a read failure or a time-out.
pub fn run(tool: &str, scope: &Scope, args: Value) -> Result<Value> {
    run_on(tool, scope, None, args)
}

/// [`run`] with the trades of a finished backtest in place of the report's, for the tools that
/// search in them.
///
/// Args:
///     sample: The backtest; the other tools take none.
pub fn run_on(tool: &str, scope: &Scope, sample: Option<&RunSample>, args: Value) -> Result<Value> {
    ensure!(
        sample.is_none() || SEARCHES_IN_A_RUN.contains(&tool),
        "{tool} reads the report alone"
    );
    ensure!(
        !scope.cores.is_empty() && scope.cores.len() <= 64,
        "reports require 1..64 explicitly authorized cores"
    );
    let has_millis_filter = ["filter", "variant"].iter().any(|key| {
        ["hold_ms_min", "hold_ms_max"]
            .iter()
            .any(|bound| !args[*key][*bound].is_null())
    });
    let mut answer = match tool {
        "reports_aggregate" | "reports_query" => {
            let mut answer = if tool == "reports_aggregate" {
                aggregate::run(scope, serde_json::from_value(args.clone())?)?
            } else {
                rows::run(scope, serde_json::from_value(args.clone())?)?
            };
            report_continuations(tool, &scope.cores, args, &mut answer);
            answer
        }
        "reports_whatif" => whatif::whatif(scope, serde_json::from_value(args)?)?,
        "blacklist_candidates" => whatif::coins(scope, sample, serde_json::from_value(args)?)?,
        "working_time_candidates" => schedule::run(scope, sample, serde_json::from_value(args)?)?,
        "strategy_effect" => whatif::effect(scope, serde_json::from_value(args)?)?,
        other => anyhow::bail!("{other} is not a report tool"),
    };
    if has_millis_filter && answer["duration_semantics"].is_null() {
        answer["duration_semantics"] = json!(HOLD_MS_SEMANTICS);
    }
    answer["names_are_data"] = Value::Bool(true);
    Ok(answer)
}

/// Preserve the actual authorized scope, including the resolved meaning of an empty core list.
fn report_continuations(tool: &str, cores: &[u64], mut args: Value, answer: &mut Value) {
    args["filter"]["cores"] = json!(cores.iter().map(u64::to_string).collect::<Vec<_>>());
    if answer["has_more"] == true {
        args["offset"] = answer["next_offset"].clone();
        answer["next_page"] = json!({"tool":tool,"arguments":args});
    }
    if tool == "reports_aggregate" && args["group_by"] == json!(["strategy"]) {
        // Only this grouping has an exact row predicate here. Name buckets can span cores.
        // Bound extra projections even when a caller requests a thousand groups.
        let selectors: Vec<_> = answer["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .take(16)
            .map(|row| {
                row[0]
                    .as_str()
                    .and_then(|key| key.split_once(':'))
                    .map(|(core, id)| json!({"cores":[core],"strategy_ids":[id]}))
            })
            .collect();
        if let Some(Some(first)) = selectors.first() {
            let mut filter = args["filter"].clone();
            filter["cores"] = first["cores"].clone();
            filter["strategy_ids"] = first["strategy_ids"].clone();
            answer["detail"] = json!({
                "first_row":{"tool":"reports_query","arguments":{"filter":filter,"limit":3}},
                "following_row_filters":&selectors[1..],
                "selection":"following_row_filters covers up to the next 15 rows in order. Replace only those two keys in first_row.arguments.filter. Later strategy cells use core:id."
            });
        }
    } else if tool == "reports_query" {
        // Preserve the exact signed identity when both handles are in the selected projection.
        if let Some(first) = answer["rows"].as_array().and_then(|rows| rows.first()) {
            let at = |name| answer["columns"].as_array()?.iter().position(|v| v == name);
            let value = |name| first.get(at(name)?)?.as_str();
            let market_read = value("core").zip(value("market"))
                .map(|(core, market)| json!({"tool":"market_read","arguments":{"core":core,"market":market}}));
            if let (Some(core), Some(uid)) = (value("core"), value("report_uid")) {
                if core.parse::<u64>().is_ok_and(|id| id > 0)
                    && uid.parse::<i64>().is_ok_and(|id| id != 0)
                {
                    answer["chart_for_first_row"] =
                        json!({"tool":"report_chart","arguments":{"core":core,"report_uid":uid}});
                }
            }
            if let Some(read) = market_read {
                answer["market_for_first_row"] = read;
            }
        }
        // No guessed identities, synthetic record id or fill/configuration attribution.
        if let Some(next) = archive_at_first_open(answer) {
            answer["archive_at_first_open"] = next;
        }
    }
    if answer.get("next_page").is_some() || answer.get("detail").is_some() {
        answer["continuation_scope"] = json!(
            "Absolute filter and selected cores are fixed; the replica and grants may change between calls. Offset pages can shift."
        );
    }
}

/// A bounded archive lookup only when the chosen projection actually exposes the handles and time.
fn archive_at_first_open(answer: &Value) -> Option<Value> {
    let columns = answer["columns"].as_array()?;
    let row = answer["rows"].as_array()?.first()?.as_array()?;
    let cell = |name: &str| row.get(columns.iter().position(|column| column == name)?);
    let core = cell("core")?.as_str()?;
    let strategy = cell("strategy_id")?.as_str()?;
    let at = cell("open_utc_ms")?.as_i64()?;
    if core.parse::<u64>().ok()? == 0 || strategy.parse::<u64>().ok()? == 0 || at <= 0 {
        return None;
    }
    Some(
        json!({"tool":"strategy_versions","arguments":{"core":core,"strategy_id":strategy,"at_ms":at},
        "basis":"Latest archive observation at or before this row’s open time; inspect valid_to_ms. Application at the fill and clock alignment are unknown."}),
    )
}

/// Parse a report tool's arguments without reading anything.
///
/// The Station's tool schema and these parsers are two descriptions of one contract; a test
/// feeds every argument the schema accepts through here, so neither can widen alone.
///
/// Errors:
///     Arguments the tool's parser rejects, or an unknown tool.
pub fn check_args(tool: &str, args: Value) -> Result<()> {
    match tool {
        "reports_aggregate" => drop(serde_json::from_value::<aggregate::Args>(args)?),
        "reports_query" => drop(serde_json::from_value::<rows::Args>(args)?),
        "reports_whatif" => drop(serde_json::from_value::<whatif::WhatIfArgs>(args)?),
        "blacklist_candidates" => drop(serde_json::from_value::<whatif::BlacklistArgs>(args)?),
        "working_time_candidates" => drop(serde_json::from_value::<schedule::ScheduleArgs>(args)?),
        FILTER_SEARCH => drop(serde_json::from_value::<FilterArgs>(args)?),
        "strategy_effect" => drop(serde_json::from_value::<whatif::EffectArgs>(args)?),
        "strategy_versions" => drop(serde_json::from_value::<super::strategy_history::Args>(
            args,
        )?),
        other => anyhow::bail!("{other} is not a report tool"),
    }
    Ok(())
}

/// Preserve the report layer's classified failure in the model-visible tool error.
pub(super) fn read_error(error: crate::db::ReadFail) -> anyhow::Error {
    anyhow::anyhow!("report read failed: {error}")
}

#[cfg(test)]
mod tests;
