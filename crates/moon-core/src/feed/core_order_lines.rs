//! The order lines a core still keeps on one market's chart (MoonBot 7.73 N5+).
//!
//! MoonProto's `orders().request_lines(market)` answers with a snapshot of both chart layers the
//! core holds for that market: the horizontal main segment of each order leg, and the price-move
//! figure drawn beside it. The core keeps them with the market across its own restarts and trims
//! them to its own count (50 buys and 50 sells once a side passes 70), so they cover hours this
//! terminal was not running, including a buy that was moved and then cancelled with no trade. This
//! is not a history the terminal keeps: each answer replaces the previous one for its market.

use std::sync::Arc;

use super::report_traces::{ArchivedLineKind, ArchivedOrderTrace, line_from_proto};

/// The main horizontal segment of one order leg, as the core's chart keeps it.
#[derive(Debug, Clone, PartialEq)]
pub struct CoreLineSegment {
    /// The live MoonProto order this leg belongs to, when the core still links it to one.
    pub order_uid: Option<u64>,
    /// The core's own order-leg id, present on every segment and figure; it pairs a figure with
    /// its segment within one market and order type.
    pub native_order_id: i64,
    pub kind: ArchivedLineKind,
    /// `false` for a leg that is still working: the live order stream draws it already.
    pub closed: bool,
    /// The leg was cancelled rather than filled.
    pub canceled: bool,
    pub is_short: bool,
    /// Unix UTC milliseconds.
    pub create_ms: f64,
    /// Unix UTC milliseconds; `None` while the leg is open.
    pub close_ms: Option<f64>,
    /// The leg's average price, where the core draws the segment.
    pub price: f64,
}

/// One price-move figure, as the core's chart keeps it.
#[derive(Debug, Clone, PartialEq)]
pub struct CoreLineFigure {
    pub order_uid: Option<u64>,
    pub native_order_id: i64,
    /// The figure's geometry, in the same layout as a closed trade's archived line.
    pub trace: ArchivedOrderTrace,
}

/// Everything one answer held for one market.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CoreOrderLines {
    pub market: String,
    pub segments: Vec<CoreLineSegment>,
    pub figures: Vec<CoreLineFigure>,
}

impl CoreOrderLines {
    /// Total figure points, for the log line that measures what one market costs.
    pub fn point_count(&self) -> usize {
        self.figures.iter().map(|f| f.trace.points.len()).sum()
    }
}

/// Project one MoonProto answer into the terminal's own snapshot.
///
/// A leg of a type the chart does not draw (anything but an entry or an exit) and a figure with
/// no usable point are dropped, as the closed-trade archive drops them.
///
/// Args:
///     market: The market the request named.
///     lines: The figures MoonProto parsed.
///     segments: The main segments; `None` when the core sent figures only.
///
/// Returns:
///     The snapshot, shared because the store and every chart pane read the same one.
pub fn core_order_lines_from_proto(
    market: &str,
    lines: &[moonproto::OrderLine],
    segments: Option<&[moonproto::OrderLineSegment]>,
) -> Arc<CoreOrderLines> {
    let figures = lines
        .iter()
        .filter(|line| line.market == market)
        .filter_map(|line| {
            let trace = line_from_proto(
                true,
                line.order_type,
                line.stop_price,
                line.stop_time,
                &line.points,
            )?;
            Some(CoreLineFigure {
                order_uid: line.order_uid,
                native_order_id: line.native_order_id,
                trace,
            })
        })
        .collect();
    let segments = segments
        .unwrap_or_default()
        .iter()
        .filter(|segment| segment.market == market)
        .filter_map(|segment| {
            let kind = match segment.order_type {
                moonproto::OrderType::Sell => ArchivedLineKind::Exit,
                moonproto::OrderType::Buy
                | moonproto::OrderType::BuyStop
                | moonproto::OrderType::BuyLimit => ArchivedLineKind::Entry,
                _ => return None,
            };
            let create_ms = segment.create_time.unix_millis() as f64;
            let close_ms = segment
                .close_time
                .map(|time| time.unix_millis() as f64)
                .filter(|ms| *ms > 1.0);
            (create_ms > 1.0 && segment.mean_price.is_finite() && segment.mean_price > 0.0)
                .then_some(CoreLineSegment {
                    order_uid: segment.order_uid,
                    native_order_id: segment.native_order_id,
                    kind,
                    closed: segment.is_closed,
                    canceled: segment.canceled,
                    is_short: segment.is_short,
                    create_ms,
                    close_ms,
                    price: segment.mean_price,
                })
        })
        .collect();
    Arc::new(CoreOrderLines {
        market: market.to_string(),
        segments,
        figures,
    })
}

#[cfg(test)]
mod tests;
