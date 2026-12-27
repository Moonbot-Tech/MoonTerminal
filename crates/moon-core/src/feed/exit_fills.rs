//! Per-connection exit observations and conservative matching to the report's signed UID.

use std::collections::{HashMap, VecDeque};

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use moonproto::state::{Order, OrderEvent};
use moonproto::{ReportFieldKind, ReportRow, ReportSchema, ReportValue};

use crate::db::exit_fills::{FillEvent, Identity, LegState, OrderKey, Resume, StoredFill};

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

/// Retry until the writer binds this order or confirms the report already has sales.
struct Link {
    report_uid: i64,
    committed: Arc<AtomicBool>,
}

/// Last known entry and sell-leg cost for one incarnation.
struct Tracked {
    key: OrderKey,
    identity: Identity,
    previous_entry: Option<(f64, f64)>,
    leg: Option<LegState>,
    next_seq: u32,
    link: Option<Link>,
    retired: bool,
}

impl Tracked {
    /// Capture the first partial at observation time. After a restart a nonempty
    /// sequence already accounts for the baseline, so never replay it.
    fn update(&mut self, order: Observation<'_>, now_ms: i64, out: &mut Vec<FillEvent>) {
        if order.entry_price > 0.0
            && order.entry_qty > 0.0
            && (order.entry_price != self.identity.entry_price
                || order.entry_qty != self.identity.entry_qty)
        {
            self.previous_entry = Some((self.identity.entry_price, self.identity.entry_qty));
            self.identity.entry_price = order.entry_price;
            self.identity.entry_qty = order.entry_qty;
            out.push(FillEvent::EntryChanged {
                key: self.key,
                price: order.entry_price,
                qty: order.entry_qty,
            });
        }
        let leg = order.leg;
        if !(leg.quantity > 0.0 && (0.0..=leg.quantity).contains(&leg.remaining)) {
            return;
        }
        let fallback = if order.actual_price > 0.0 {
            order.actual_price
        } else {
            order.sell_price
        };
        let (before, prior_value) = match self.leg {
            Some(previous) if previous.id == leg.id => (previous.remaining, previous.value),
            None if self.next_seq != 0 => {
                // Older v1 files did not store the leg baseline. Do not replay old executions.
                let value = if leg.mean_price > 0.0 {
                    leg.value()
                } else {
                    fallback * (leg.quantity - leg.remaining)
                };
                self.leg = Some(LegState {
                    id: leg.id,
                    remaining: leg.remaining,
                    value,
                });
                return;
            }
            _ => (leg.quantity, 0.0),
        };
        let qty = before - leg.remaining;
        if qty <= 0.0 {
            self.leg = Some(LegState {
                id: leg.id,
                remaining: leg.remaining,
                value: prior_value,
            });
            return;
        }
        let price = if leg.mean_price > 0.0 {
            (leg.value() - prior_value) / qty
        } else {
            fallback
        };
        let state = LegState {
            id: leg.id,
            remaining: leg.remaining,
            value: prior_value + price * qty,
        };
        self.leg = Some(state);
        let fill = StoredFill {
            seq: self.next_seq,
            t_ms: now_ms,
            qty,
            price,
        };
        self.next_seq = self.next_seq.saturating_add(1);
        out.push(FillEvent::Fill {
            key: self.key,
            identity: self.identity.clone(),
            report_uid: self
                .link
                .as_ref()
                .filter(|link| link.committed.load(Ordering::Acquire))
                .map(|link| link.report_uid),
            leg: state,
            fill,
        });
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

    /// Sparse closes may still carry the price and quantity from before the entry grew.
    fn matches(&self, order: &Tracked) -> bool {
        let Some(short) = self.short else {
            return false;
        };
        if order
            .link
            .as_ref()
            .is_some_and(|link| link.report_uid == self.report_uid)
        {
            return true;
        }
        let identity = &order.identity;
        identity.matches(&self.coin, short, self.price, self.qty)
            || order.previous_entry.is_some_and(|(price, qty)| {
                self.coin == identity.coin
                    && short == identity.is_short
                    && Identity::near(self.price, price)
                    && Identity::near(self.qty, qty)
            })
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

    /// The SDK will still emit the old removal images before the new orders.
    /// Keep their last execution for End, but stop matching them to new reports.
    pub(super) fn server_restarted(&mut self) {
        self.removed.clear();
        for order in self.orders.values_mut() {
            order.retired = true;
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
                crate::db::exit_fills::resume,
            );
        }
        out
    }

    /// A failed read leaves the order unseen so the next snapshot retries the lookup.
    fn track_order(
        &mut self,
        order: Observation<'_>,
        removed: bool,
        now_ms: i64,
        out: &mut Vec<FillEvent>,
        lookup: impl FnOnce(u64, u64, &Identity) -> crate::db::ReadResult<Option<Resume>>,
    ) {
        if order.entry_filled {
            let tracked = match self.orders.entry(order.uid) {
                std::collections::hash_map::Entry::Occupied(slot) => slot.into_mut(),
                std::collections::hash_map::Entry::Vacant(slot) => {
                    let identity = Identity {
                        coin: order.coin.to_owned(),
                        is_short: order.is_short,
                        entry_price: order.entry_price,
                        entry_qty: order.entry_qty,
                    };
                    let saved = match lookup(self.core_uid, order.uid, &identity) {
                        Ok(saved) => saved,
                        Err(error) => {
                            log::warn!("exit fills: cannot resume order: {error}");
                            return;
                        }
                    };
                    let Resume {
                        key,
                        next_seq,
                        report_uid,
                        leg,
                    } = saved.unwrap_or_else(|| {
                        let key = OrderKey {
                            core_uid: self.core_uid,
                            order_uid: order.uid,
                            opened_ms: now_ms,
                        };
                        out.push(FillEvent::OrderOpened {
                            key,
                            identity: identity.clone(),
                        });
                        Resume {
                            key,
                            next_seq: 0,
                            report_uid: None,
                            leg: None,
                        }
                    });
                    slot.insert(Tracked {
                        key,
                        identity,
                        previous_entry: None,
                        leg,
                        next_seq,
                        retired: false,
                        link: report_uid.map(|report_uid| Link {
                            report_uid,
                            committed: Arc::new(AtomicBool::new(true)),
                        }),
                    })
                }
            };
            tracked.update(order, now_ms, out);
        }
        if removed {
            if let Some(tracked) = self.orders.remove(&order.uid) {
                if tracked.next_seq > 0 && tracked.leg.is_some_and(|leg| leg.remaining > 0.0) {
                    out.push(FillEvent::End {
                        key: tracked.key,
                        last_seq: tracked.next_seq - 1,
                    });
                }
                if !tracked.retired {
                    self.removed.push_back((now_ms, tracked));
                }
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

    /// A pending request retains the original unique match across sparse close upserts.
    /// Keep counting committed orders too, so another trade cannot steal an ambiguous row.
    pub(super) fn on_report_row(&mut self, row: &ReportRow, now_ms: i64) -> Option<FillEvent> {
        let fields = self.fields?;
        self.expire(now_ms);
        self.remember(fields, row);
        let entry = self.entries.get(&row.rec_id)?;
        if entry.report_uid == 0 {
            return None;
        }
        let mut candidates = self
            .orders
            .values_mut()
            .chain(self.removed.iter_mut().map(|(_, order)| order))
            .filter(|order| !order.retired && entry.matches(order));
        let (Some(order), None) = (candidates.next(), candidates.next()) else {
            return None;
        };
        let link = order.link.get_or_insert_with(|| Link {
            report_uid: entry.report_uid,
            committed: Arc::new(AtomicBool::new(false)),
        });
        if link.report_uid != entry.report_uid {
            return None;
        }
        if link.committed.load(Ordering::Acquire) {
            self.forget_row(row.rec_id);
            return None;
        }
        Some(FillEvent::Link {
            key: order.key,
            report_uid: link.report_uid,
            committed: link.committed.clone(),
        })
    }
}

#[cfg(test)]
mod tests;
