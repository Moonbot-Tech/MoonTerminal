//! Per-connection exit observations and conservative matching to the report's signed UID.

use std::collections::{HashMap, VecDeque};

use moonproto::state::{Order, OrderEvent};
use moonproto::{ReportFieldKind, ReportRow, ReportSchema, ReportValue};

use crate::db::exit_fills::{FillEvent, OrderKey, StoredFill};

const GRACE_MS: i64 = 10 * 60 * 1000;
const MAX_OPEN_ROWS: usize = 20_000;

/// The sell leg is the exit for both directions. A replacement has its own starting size.
#[derive(Clone, Copy)]
struct Leg {
    id: i64,
    quantity: f64,
    remaining: f64,
    mean_price: f64,
}

impl Leg {
    /// The leg mean covers all executions so far, not just the latest drop.
    fn value(self) -> f64 {
        self.mean_price * (self.quantity - self.remaining)
    }
}

/// Event-time facts, before a later packet changes the retained order snapshot.
#[derive(Clone, Copy)]
struct Observation<'a> {
    uid: u64,
    coin: &'a str,
    is_short: bool,
    entry_filled: bool,
    entry_price: f64,
    entry_qty: f64,
    leg: Leg,
    actual_price: f64,
    sell_price: f64,
}

impl<'a> From<&'a Order> for Observation<'a> {
    /// Use the same executed entry quantity the report calls BoughtQ.
    fn from(order: &'a Order) -> Self {
        let buy = &order.buy_order;
        let sell = &order.sell_order;
        Self {
            uid: order.uid,
            coin: crate::symbol::coin_of_market(&order.market_name),
            is_short: order.is_short,
            entry_filled: super::order_entry_filled(order),
            entry_price: buy.mean_price,
            entry_qty: if buy.actual_q > 0.0 {
                buy.actual_q
            } else {
                buy.quantity - buy.quantity_remaining
            },
            leg: Leg {
                id: sell.int_id,
                quantity: sell.quantity,
                remaining: sell.quantity_remaining,
                mean_price: sell.mean_price,
            },
            actual_price: sell.actual_price,
            sell_price: order.sell_price,
        }
    }
}

/// One order's entry identity and the last usable exit baseline.
struct Tracked {
    key: OrderKey,
    coin: String,
    is_short: bool,
    entry_price: f64,
    entry_qty: f64,
    leg: Option<Leg>,
    next_seq: u32,
    linked: bool,
}

impl Tracked {
    /// Count only observed drops. A part-filled first snapshot establishes the baseline.
    fn update(&mut self, order: Observation<'_>, now_ms: i64) -> Option<FillEvent> {
        // A partial entry can grow before the report receives its final price and quantity.
        self.entry_price = order.entry_price;
        self.entry_qty = order.entry_qty;
        let leg = order.leg;
        if !(leg.quantity > 0.0 && (0.0..=leg.quantity).contains(&leg.remaining)) {
            return None;
        }
        let previous = self.leg.replace(leg)?;
        let (before, prior_value) = if previous.id == leg.id {
            (previous.remaining, previous.value())
        } else if leg.remaining == 0.0 {
            // A replacement may execute completely between two live updates.
            (leg.quantity, 0.0)
        } else {
            return None;
        };
        let qty = before - leg.remaining;
        if qty <= 0.0 {
            return None;
        }
        let price = if leg.mean_price > 0.0 {
            (leg.value() - prior_value) / qty
        } else if order.actual_price > 0.0 {
            order.actual_price
        } else {
            order.sell_price
        };
        let fill = StoredFill {
            seq: self.next_seq,
            t_ms: now_ms,
            qty,
            price,
        };
        self.next_seq += 1;
        Some(FillEvent::Fill {
            key: self.key,
            fill,
        })
    }
}

/// Column indices resolved once per revision. Missing fields disable linking only.
#[derive(Clone, Copy)]
struct Fields {
    uid: u16,
    coin: u16,
    short: u16,
    price: u16,
    qty: u16,
    close: Option<u16>,
}

impl Fields {
    /// Match schema names without case, as the report replica does.
    fn from_schema(schema: &ReportSchema) -> Option<Self> {
        use ReportFieldKind::{Float, Integer, Text};
        let index = |name: &str, kind| {
            schema
                .fields()
                .iter()
                .find(|f| f.name.eq_ignore_ascii_case(name) && f.kind == kind)
                .map(|f| f.index)
        };
        Some(Self {
            uid: index("ReportUID", Integer)?,
            coin: index("Coin", Text)?,
            short: index("IsShort", Integer)?,
            price: index("BuyPrice", Float)?,
            qty: index("BoughtQ", Float)?,
            close: index("CloseDate", Integer),
        })
    }

    /// A sync page contains historical trades, which cannot identify a live order.
    fn closed(self, row: &ReportRow) -> bool {
        matches!(self.close.and_then(|i| row.value(i)), Some(ReportValue::Integer(v)) if *v != 0)
    }
}

/// Live upserts may carry only the fields changed since placement.
#[derive(Default)]
struct Entry {
    report_uid: i64,
    coin: String,
    short: Option<bool>,
    price: f64,
    qty: f64,
}

impl Entry {
    /// Keep known columns when a partial upsert omits them.
    fn merge(&mut self, fields: Fields, row: &ReportRow) {
        if let Some(ReportValue::Integer(uid)) = row.value(fields.uid) {
            self.report_uid = *uid;
        }
        if let Some(ReportValue::Text(coin)) = row.value(fields.coin) {
            self.coin.clone_from(coin);
        }
        if let Some(ReportValue::Integer(short)) = row.value(fields.short) {
            self.short = Some(*short != 0);
        }
        if let Some(ReportValue::Float(price)) = row.value(fields.price) {
            self.price = *price;
        }
        if let Some(ReportValue::Float(qty)) = row.value(fields.qty) {
            self.qty = *qty;
        }
    }

    /// Relative tolerance preserves discrimination between small token prices.
    fn matches(&self, order: &Tracked) -> bool {
        let near = |a: f64, b: f64| {
            a.is_finite() && b.is_finite() && (a - b).abs() <= 1e-6 * a.abs().max(b.abs())
        };
        if self.short != Some(order.is_short) || self.coin != order.coin {
            return false;
        }
        let matched = near(self.price, order.entry_price) && near(self.qty, order.entry_qty);
        if !matched {
            log::debug!(
                "exit fills: report price={} qty={} vs order price={} qty={}",
                self.price,
                self.qty,
                order.entry_price,
                order.entry_qty
            );
        }
        matched
    }
}

/// Only orders from this core connection can answer one of its report upserts.
#[derive(Default)]
pub(super) struct ExitFillTracker {
    core_uid: u64,
    orders: HashMap<u64, Tracked>,
    removed: VecDeque<(i64, Tracked)>,
    fields: Option<Fields>,
    entries: HashMap<i64, Entry>,
}

impl ExitFillTracker {
    /// Start an independent order namespace for this connection.
    pub(super) fn new(core_uid: u64) -> Self {
        Self {
            core_uid,
            ..Self::default()
        }
    }

    /// Consume every captured order image in packet order, including the final removal image.
    pub(super) fn observe<'a>(
        &mut self,
        orders: impl Iterator<Item = &'a OrderEvent>,
        now_ms: i64,
    ) -> Vec<FillEvent> {
        let mut out = Vec::new();
        self.expire(now_ms);
        for event in orders {
            let (order, removed) = match event {
                OrderEvent::Created(order) | OrderEvent::Updated(order) => (order, false),
                OrderEvent::Removed(order) => (order, true),
                _ => continue,
            };
            self.track_order(
                order.as_ref().into(),
                removed,
                now_ms,
                &mut out,
                crate::db::exit_fills::unlinked_key,
            );
        }
        out
    }

    /// Resume an unlinked order once or emit its opening before the first execution.
    fn track_order(
        &mut self,
        order: Observation<'_>,
        removed: bool,
        now_ms: i64,
        out: &mut Vec<FillEvent>,
        lookup: impl FnOnce(u64, u64) -> crate::db::ReadResult<Option<(OrderKey, u32)>>,
    ) {
        if order.entry_filled {
            let tracked = self.orders.entry(order.uid).or_insert_with(|| {
                let saved = lookup(self.core_uid, order.uid).unwrap_or_else(|error| {
                    log::warn!("exit fills: cannot resume order: {error}");
                    None
                });
                let (key, next_seq) = saved.unwrap_or_else(|| {
                    let key = OrderKey {
                        core_uid: self.core_uid,
                        order_uid: order.uid,
                        opened_ms: now_ms,
                    };
                    out.push(FillEvent::OrderOpened {
                        key,
                        coin: order.coin.to_owned(),
                        is_short: order.is_short,
                        entry_price: order.entry_price,
                        entry_qty: order.entry_qty,
                    });
                    (key, 0)
                });
                Tracked {
                    key,
                    coin: order.coin.to_owned(),
                    is_short: order.is_short,
                    entry_price: order.entry_price,
                    entry_qty: order.entry_qty,
                    leg: None,
                    next_seq,
                    linked: false,
                }
            });
            if let Some(fill) = tracked.update(order, now_ms) {
                out.push(fill);
            }
        }
        if removed {
            if let Some(tracked) = self.orders.remove(&order.uid) {
                self.removed.push_back((now_ms, tracked));
            }
        }
    }

    /// Expire late-report candidates even if no further order changed.
    fn expire(&mut self, now_ms: i64) {
        while self
            .removed
            .front()
            .is_some_and(|(time, _)| now_ms.saturating_sub(*time) >= GRACE_MS)
        {
            self.removed.pop_front();
        }
    }

    /// Refresh the field map without losing entries on append-only schema changes.
    pub(super) fn set_schema(&mut self, schema: &ReportSchema) {
        self.fields = Fields::from_schema(schema);
    }

    /// Seed open rows from catch-up without matching historical rows to today's orders.
    pub(super) fn on_page_row(&mut self, row: &ReportRow) {
        if let Some(fields) = self.fields {
            if fields.close.is_some() && !fields.closed(row) {
                self.remember(fields, row);
            }
        }
    }

    /// Keep only open or incomplete entries, bounded like the trade capture tracker.
    fn remember(&mut self, fields: Fields, row: &ReportRow) {
        if self.entries.len() >= MAX_OPEN_ROWS && !self.entries.contains_key(&row.rec_id) {
            self.entries.clear();
        }
        self.entries
            .entry(row.rec_id)
            .or_default()
            .merge(fields, row);
    }

    /// A deleted report record cannot supply columns to any subsequent upsert.
    pub(super) fn forget_row(&mut self, rec_id: i64) {
        self.entries.remove(&rec_id);
    }

    /// Link only a unique live or recently removed order. A previous link still counts
    /// towards ambiguity and cannot be reassigned by a later edit to a similar report.
    pub(super) fn on_report_row(&mut self, row: &ReportRow, now_ms: i64) -> Option<FillEvent> {
        let fields = self.fields?;
        self.expire(now_ms);
        self.remember(fields, row);
        let closed = fields.closed(row);
        let entry = self.entries.get(&row.rec_id)?;
        let mut candidates = self
            .orders
            .values_mut()
            .chain(self.removed.iter_mut().map(|(_, order)| order))
            .filter(|order| entry.matches(order));
        let link = match (candidates.next(), candidates.next()) {
            (Some(order), None)
                if !order.linked
                    && entry.report_uid != 0
                    && !entry.coin.is_empty()
                    && entry.price > 0.0
                    && entry.qty > 0.0 =>
            {
                order.linked = true;
                Some(FillEvent::Link {
                    key: order.key,
                    report_uid: entry.report_uid,
                })
            }
            _ => None,
        };
        if closed || link.is_some() {
            self.forget_row(row.rec_id);
        }
        link
    }
}

#[cfg(test)]
mod tests;
