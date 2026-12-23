//! The trade an automation order became, read from the report replica by its entry's creation.
//!
//! The row is found by its exact key ([`crate::db::traced_entry`]) and then shown through
//! `reports_query`'s own projection, so its profit, currency and times read exactly as the same
//! trade does in every other report answer.

use anyhow::Result;
use serde_json::{Map, Value};

use super::Scope;
use super::filter::{DateField, Side, TradeFilter};
use crate::automation::order_trace::SAME_INSTANT_MS;
use crate::station_api::mcp::TracedOrder;

/// What the replica says about a traced order.
#[derive(Clone, Debug, PartialEq)]
pub enum ReportDeal {
    /// One row is this order's trade.
    Found(ReportTrade),
    /// No row carries this entry creation: the entry never filled, or the replica has not caught
    /// up with the trade yet.
    NotFound,
    /// The key cannot decide, for the reason given.
    Unknown(String),
}

/// The report row of a traced order.
#[derive(Clone, Debug, PartialEq)]
pub struct ReportTrade {
    /// `new_rec_id` and `report_uid` of `reports_query`.
    pub new_rec_id: i64,
    pub report_uid: Option<i64>,
    /// Whether the trade has closed; an open row is a position the core still holds.
    pub closed: bool,
    pub bought_quantity: Option<f64>,
    /// The closed trade as `reports_query` shows it; `None` for an open row, and for a closed one
    /// the report leaves out.
    pub trade: Option<Map<String, Value>>,
}

/// Find the report row of `trace` on `scope`'s single core.
///
/// Args:
///     coins: The spellings the report may use for the traced market.
///
/// Errors:
///     A replica read failure or time-out.
pub fn traced(scope: &Scope, trace: &TracedOrder, coins: &[String]) -> Result<ReportDeal> {
    let Some(&core) = scope.cores.first() else {
        return Ok(ReportDeal::Unknown("no readable core".into()));
    };
    let Some(created) = trace.entry_created_ms else {
        return Ok(ReportDeal::Unknown(
            "the entry was never seen placed on the exchange, so no report row can be told apart"
                .into(),
        ));
    };
    let Some(offset) = trace.core_offset_secs else {
        return Ok(ReportDeal::Unknown(
            "the core clock offset was not measured, so the report's core-local entry time cannot be matched".into(),
        ));
    };
    let offset_ms = i64::from(offset) * 1000;
    let rows = crate::db::traced_entry::rows_by_entry_creation(
        core,
        coins,
        trace.short,
        created + offset_ms,
        SAME_INSTANT_MS,
    )
    .map_err(|error| anyhow::anyhow!("report replica read failed: {error}"))?;
    let Some(rows) = rows else {
        return Ok(ReportDeal::Unknown(
            "the report replica does not carry entry creation times".into(),
        ));
    };
    let row = match rows.as_slice() {
        [] => return Ok(ReportDeal::NotFound),
        [row] => row,
        many => {
            return Ok(ReportDeal::Unknown(format!(
                "{} report rows share this entry creation",
                many.len()
            )));
        }
    };
    let mut found = ReportTrade {
        new_rec_id: row.new_rec_id,
        report_uid: row.report_uid,
        closed: row.closed,
        bought_quantity: row.bought_quantity,
        trade: None,
    };
    if !row.closed {
        return Ok(ReportDeal::Found(found));
    }
    let entry_utc_ms = row.buy_ms.unwrap_or(row.buy_s * 1000) - offset_ms;
    let mut fields: Vec<String> = super::rows::DEFAULT_FIELDS
        .iter()
        .map(|field| field.to_string())
        .collect();
    fields.extend(["new_rec_id", "report_uid", "sellreason"].map(String::from));
    let args = super::rows::Args {
        filter: TradeFilter {
            cores: vec![core.to_string()],
            from_ms: Some(entry_utc_ms - 1000),
            to_ms: Some(entry_utc_ms + 1001),
            date_field: DateField::Buy,
            coins: coins.to_vec(),
            side: Some(if trace.short { Side::Short } else { Side::Long }),
            include_emulator: true,
            ..TradeFilter::default()
        },
        fields,
        sort: Vec::new(),
        limit: Some(50),
        offset: 0,
    };
    let page = super::rows::run(scope, args)?;
    let new_rec_id = row.new_rec_id.to_string();
    found.trade = page["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|cells| {
            let columns = page["columns"].as_array()?;
            let position = columns.iter().position(|c| c == "new_rec_id")?;
            (cells[position].as_str() == Some(&new_rec_id)).then(|| {
                columns
                    .iter()
                    .zip(cells.as_array()?)
                    .map(|(name, cell)| Some((name.as_str()?.to_owned(), cell.clone())))
                    .collect::<Option<Map<String, Value>>>()
            })?
        });
    Ok(ReportDeal::Found(found))
}

#[cfg(test)]
mod tests;
