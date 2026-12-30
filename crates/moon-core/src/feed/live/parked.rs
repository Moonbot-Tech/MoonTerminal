//! Feed-only observations of the order replica for problem reports.

use moonproto::state::{OrderEvent, ParkedOrder};
use moonproto::{Event, MoonClient};
use std::sync::Arc;

use crate::problem_report::history::MAX_EVENTS;
use crate::problem_report::input::{Waiting, WaitingOrder};

/// One confirmed list, plus the gap flag only on the first read of this client.
pub(crate) struct Observation {
    pub waiting: Waiting,
    pub initial_gap: Option<bool>,
    has_data: bool,
}

impl Observation {
    /// Count all live rows even when the history cannot retain every identity.
    pub(crate) fn new(rows: &[ParkedOrder], initial_gap: Option<bool>) -> Self {
        let mut waiting = Waiting::default();
        for row in rows.iter().filter(|row| !row.is_terminal) {
            waiting.count += 1;
            waiting.emulator += usize::from(row.emulator_mode);
            if waiting.orders.len() < MAX_EVENTS {
                waiting.orders.push(WaitingOrder {
                    uid: row.uid,
                    coin: Arc::from(row.market_name.as_str()),
                });
            }
        }
        Self {
            waiting,
            initial_gap,
            has_data: !rows.is_empty() || initial_gap == Some(true),
        }
    }
}

/// The same client keeps its replica through a transport reconnect.
#[derive(Default)]
pub(super) enum Reader {
    #[default]
    First,
    AwaitingOrders,
    Current,
    Pending {
        first: bool,
    },
}

impl Reader {
    /// A startup snapshot can be blank before any order data has arrived.
    pub(super) fn read(&mut self, client: &MoonClient, events: &[Event]) -> Option<Observation> {
        self.update(events, |first| {
            let snapshot = client.snapshot()?;
            let orders = snapshot.orders();
            let mut sample =
                Observation::new(orders.parked(), first.then(|| orders.has_known_gaps()));
            sample.has_data |= !orders.is_empty();
            Some(sample)
        })
    }

    /// Coalesce changes within a drain and retry a missing snapshot without releasing rows.
    fn update(
        &mut self,
        events: &[Event],
        read: impl FnOnce(bool) -> Option<Observation>,
    ) -> Option<Observation> {
        let changed = events.iter().any(|event| match event {
            Event::Order(OrderEvent::ParkedChanged) => true,
            Event::Order(_) => matches!(self, Self::First | Self::AwaitingOrders),
            _ => false,
        });
        if changed && !matches!(self, Self::Pending { .. }) {
            *self = Self::Pending {
                first: !matches!(self, Self::Current),
            };
        }
        let first = match self {
            Self::First => true,
            Self::Pending { first } => *first,
            Self::Current | Self::AwaitingOrders => return None,
        };
        let sample = read(first)?;
        if matches!(self, Self::First) && !sample.has_data {
            *self = Self::AwaitingOrders;
            return None;
        }
        *self = Self::Current;
        Some(sample)
    }
}

#[cfg(test)]
mod tests;
