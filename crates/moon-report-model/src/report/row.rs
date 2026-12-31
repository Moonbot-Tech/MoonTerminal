//! Plain report cells and the two reader projections that interpret them.

pub use crate::trade::Reason;

use super::ChartTradeRecord;
use crate::quote::QuoteCurrency;
use crate::report_axis::{ReportAxis, ReportStamp};

/// One cell in a dynamic report projection, with its source storage class preserved.
#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    /// SQL NULL.
    Null,
    /// Signed integral storage.
    Int(i64),
    /// Floating-point storage.
    Real(f64),
    /// Text storage.
    Text(String),
    /// Opaque binary storage.
    Blob(Vec<u8>),
}

/// Cells in the exact order required by [the chart decoder](decode_chart_trade) or
/// [the Automation decoder](decode_automation_trade). See each decoder for slot types.
pub struct RawRow<'a>(pub &'a [Cell]);

impl Cell {
    /// Read optional text without coercing other storage classes.
    fn text(&self) -> Option<&str> {
        match self {
            Self::Text(value) => Some(value),
            _ => None,
        }
    }

    /// Chart accepts numeric text and integral reals for legacy report cells.
    fn chart_int(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            Self::Real(value) if value.is_finite() && value.fract() == 0.0 => Some(*value as i64),
            Self::Text(value) => value.parse().ok(),
            _ => None,
        }
    }

    /// Chart accepts numeric text but discards a non-finite value.
    fn chart_number(&self) -> Option<f64> {
        let value = match self {
            Self::Text(value) => value.parse().ok()?,
            _ => self.number()?,
        };
        value.is_finite().then_some(value)
    }

    /// Automation reads numeric storage as-is.
    fn number(&self) -> Option<f64> {
        match self {
            Self::Int(value) => Some(*value as f64),
            Self::Real(value) => Some(*value),
            _ => None,
        }
    }

    /// Automation preserves the numeric cast for reals and rejects numeric text.
    fn automation_int(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            Self::Real(value) => Some(*value as i64),
            _ => None,
        }
    }
}

/// Decode the chart projection. Unusable timestamps or prices omit the trade.
///
/// The projection contains exactly 23 cells. Integer-like accepts `Int`, finite integral
/// `Real`, and integer `Text`. Numeric accepts `Int`, finite `Real`, and finite numeric
/// `Text`. NULL and unsupported types leave optional values missing or use field defaults.
///
/// | Zero-based slots | Fields in order | Accepted type |
/// | --- | --- | --- |
/// | 0-1 | Record id, core id | Integer-like |
/// | 2 | Coin | Text |
/// | 3-4 | Buy seconds, close seconds | Positive integer-like |
/// | 5-6 | Buy price, sell price | Positive numeric |
/// | 7 | Quantity | Numeric |
/// | 8 | Short flag | Integer-like |
/// | 9 | Profit | Numeric |
/// | 10 | Quote ordinal | Int |
/// | 11 | Profit percent | Numeric |
/// | 12-18 | Emulator flag, buy ms, close ms, report uid, sell-set seconds, sell-set ms, buy-set ms | Integer-like |
/// | 19-20 | Corridor down, corridor up | Positive numeric pair |
/// | 21 | Strategy id | Integer-like |
/// | 22 | Strategy name | Text |
pub fn decode_chart_trade(row: RawRow<'_>) -> Option<ChartTradeRecord> {
    let [
        record_id,
        core,
        coin,
        buy_date,
        close_date,
        buy_price,
        sell_price,
        quantity,
        short,
        profit,
        quote,
        profit_pct,
        emulator,
        buy_ms,
        close_ms,
        report_uid,
        sell_set_date,
        sell_set_ms,
        buy_set_ms,
        corridor_down,
        corridor_up,
        strategy_id,
        strategy,
    ] = row.0
    else {
        return None;
    };
    let buy_date = buy_date.chart_int().filter(|date| *date > 0)?;
    let close_date = close_date.chart_int().filter(|date| *date > 0)?;
    let buy_price = buy_price.chart_number().filter(|price| *price > 0.0)?;
    let sell_price = sell_price.chart_number().filter(|price| *price > 0.0)?;
    Some(ChartTradeRecord {
        record_id: record_id.chart_int().unwrap_or_default(),
        core_uid: core.chart_int().unwrap_or_default() as u64,
        coin: coin.text().unwrap_or_default().into(),
        buy_date,
        close_date,
        buy_ms: buy_ms.chart_int(),
        close_ms: close_ms.chart_int(),
        sell_set_date: sell_set_date.chart_int().unwrap_or_default(),
        sell_set_ms: sell_set_ms.chart_int(),
        // Zero marks the unavailable field.
        buy_set_ms: buy_set_ms.chart_int().filter(|ms| *ms > 0),
        corridor: corridor_down
            .chart_number()
            .zip(corridor_up.chart_number())
            .filter(|(down, up)| *down > 0.0 && *up > 0.0),
        buy_price,
        sell_price,
        quantity: quantity.chart_number().unwrap_or_default(),
        is_short: short.chart_int().unwrap_or_default() != 0,
        // Missing and malformed emulator flags both describe real trades.
        emulator: emulator.chart_int().unwrap_or_default() != 0,
        profit: profit.chart_number(),
        quote: match quote {
            Cell::Int(ordinal) => QuoteCurrency::from_report_ordinal(*ordinal),
            _ => None,
        },
        profit_pct: profit_pct.chart_number(),
        report_uid: report_uid.chart_int().filter(|uid| *uid != 0),
        strategy_id: strategy_id.chart_int().filter(|id| *id != 0),
        // A blank name is an absence, not a name: trimmed away so the hover card states that
        // the trade carries none, rather than drawing an empty line.
        strategy: strategy
            .text()
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty()),
    })
}

/// The typed portion of an Automation row. Requested source cells remain with the reader.
pub struct AutomationTrade<'a> {
    /// Market symbol recorded by the core.
    pub coin: &'a str,
    /// Whether the trade opened a short position.
    pub short: bool,
    /// Reported leverage, zero when absent.
    pub lev: f64,
    /// Entry time in UTC milliseconds, when known.
    pub open_ms: Option<i64>,
    /// Entry timestamp resolution in milliseconds, when known.
    pub open_precision_ms: Option<u16>,
    /// Close time in UTC milliseconds.
    pub close_ms: i64,
    /// Close timestamp resolution in milliseconds.
    pub close_precision_ms: u16,
    /// Nonnegative holding time in reported whole seconds, when supported by both stamps.
    pub hold_sec: Option<i64>,
    /// Ticker of the effective native money quote, when recognized.
    pub currency: Option<&'static str>,
    /// Profit in the native money quote.
    pub profit_native: Option<f64>,
    /// Profit after USDT valuation, when available.
    pub profit_usdt: Option<f64>,
    /// Reported percentage profit.
    pub profit_pct: Option<f64>,
    /// Entry volume converted to USDT, when both inputs are available.
    pub volume_usdt: Option<f64>,
    /// Entry notional before applying the valuation rate.
    pub volume_native: Option<f64>,
    /// Normalized reason the trade closed.
    pub reason: Reason,
    /// Current strategy name or its historical label or id fallback.
    pub name: String,
    /// Strategy name parsed from the original channel text.
    pub name_at_trade: Option<&'a str>,
    /// Entry price in the price quote.
    pub buy_price: Option<f64>,
    /// Exit price in the price quote.
    pub sell_price: Option<f64>,
    /// Report record id when present.
    pub record_id: Option<i64>,
    /// Original sell reason when raw text was requested.
    pub sell_reason: Option<&'a str>,
    /// Original channel name when raw text was requested.
    pub channel_name: Option<&'a str>,
    /// Original comment when raw text was requested.
    pub comment: Option<&'a str>,
    /// Numeric entry-condition values in projection order.
    pub entry: Vec<Option<f64>>,
}

/// Resolve one Automation projection, including the entry-condition cells following its header.
///
/// The reader supplies live and archived strategy names in that order. The raw channel name
/// remains the source for the historical label and is the fallback before the strategy id.
///
/// The projection contains a 19-cell header followed by any entry cells. Numeric accepts
/// `Int` and `Real`. Integer-cast uses those same storage classes and casts `Real` to an
/// integer. NULL and unsupported types leave optional values missing or use field defaults.
///
/// | Zero-based slots | Fields in order | Accepted type |
/// | --- | --- | --- |
/// | 0-1 | Close seconds, buy seconds | Positive integer-cast. Close is required. |
/// | 2 | Coin | Text |
/// | 3 | Short flag | Integer-cast |
/// | 4 | Leverage | Numeric |
/// | 5-6 | Channel name, sell reason | Text |
/// | 7 | Quote ordinal | Integer-cast |
/// | 8-12 | Native profit, USDT profit, profit percent, buy price, sell price | Numeric |
/// | 13 | Record id | Integer-cast |
/// | 14 | Comment | Text |
/// | 15-16 | Native entry volume, USDT rate | Numeric |
/// | 17-18 | Buy ms, close ms | Positive integer-cast |
/// | 19 onward | Entry conditions | Numeric |
pub fn decode_automation_trade<'a>(
    row: RawRow<'a>,
    axis: &ReportAxis,
    core: u64,
    sid: u64,
    names: [Option<&str>; 2],
    keep_text: bool,
) -> Option<AutomationTrade<'a>> {
    let [
        close,
        open,
        coin,
        short,
        lev,
        channel,
        sell_reason,
        currency,
        profit_native,
        profit_usdt,
        profit_pct,
        buy_price,
        sell_price,
        record_id,
        comment,
        volume,
        rate,
        buy_ms,
        sell_ms,
        entry @ ..,
    ] = row.0
    else {
        return None;
    };
    let close = close.automation_int().filter(|seconds| *seconds > 0)?;
    let open = open.automation_int().filter(|seconds| *seconds > 0);
    let close_stamp = ReportStamp::resolve(close, sell_ms.automation_int());
    let open_stamp = open.map(|seconds| ReportStamp::resolve(seconds, buy_ms.automation_int()));
    // Automation windows and durations use each recorded endpoint at its own precision.
    let open_ms = open_stamp.map(|stamp| axis.stamp_to_utc_ms(stamp, core));
    let close_ms = axis.stamp_to_utc_ms(close_stamp, core);
    let precision = |stamp| match stamp {
        ReportStamp::Seconds(_) => 1000,
        ReportStamp::Millis(_) => 1,
    };
    let channel_name = channel.text();
    let name_at_trade = channel_name.and_then(name_in_channel);
    let sell_reason = sell_reason.text().unwrap_or_default();
    let [live_name, archive_name] = names;
    let name = live_name
        .or(archive_name)
        .or(name_at_trade)
        .map_or_else(|| format!("#{sid}@{core}"), str::to_owned);
    Some(AutomationTrade {
        coin: coin.text().unwrap_or_default(),
        short: short.automation_int().is_some_and(|value| value != 0),
        lev: lev.number().unwrap_or(0.0),
        open_ms,
        open_precision_ms: open_stamp.map(precision),
        close_ms,
        close_precision_ms: precision(close_stamp),
        // A mixed same-second inversion cannot establish a duration.
        hold_sec: open
            .zip(open_ms)
            .filter(|(_, millis)| *millis <= close_ms)
            .map(|(seconds, _)| close - seconds)
            .filter(|hold| *hold >= 0),
        currency: currency
            .automation_int()
            .and_then(QuoteCurrency::from_report_ordinal)
            .map(|quote| quote.ticker()),
        profit_native: profit_native.number(),
        profit_usdt: profit_usdt.number(),
        profit_pct: profit_pct.number(),
        volume_native: volume.number(),
        volume_usdt: volume
            .number()
            .zip(rate.number())
            .map(|(native, rate)| native * rate),
        reason: Reason::classify(sell_reason),
        name,
        name_at_trade,
        buy_price: buy_price.number(),
        sell_price: sell_price.number(),
        record_id: record_id.automation_int(),
        sell_reason: keep_text.then_some(sell_reason),
        channel_name: channel_name.filter(|_| keep_text),
        comment: comment.text().filter(|_| keep_text),
        entry: entry.iter().map(Cell::number).collect(),
    })
}

/// The strategy name a row's `channelname` recorded.
///
/// Two shapes are known, `(strategy <NAME>)` on 99.9 % of a year's rows and `JoinKey: 17 <NAME>`.
/// Both are anchored on the text around the brackets, because a name may hold `<` or `>` itself.
/// Any other text gives its last `<…>`.
pub fn name_in_channel(channel: &str) -> Option<&str> {
    let name = channel
        .rsplit_once("(strategy <")
        .and_then(|(_, tail)| Some(tail.split_once(">)")?.0))
        .or_else(|| {
            let (_, tail) = channel.strip_prefix("JoinKey:")?.split_once('<')?;
            tail.trim_end().strip_suffix('>')
        })
        .or_else(|| Some(channel.rsplit_once('<')?.1.split_once('>')?.0))?
        .trim();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests;
