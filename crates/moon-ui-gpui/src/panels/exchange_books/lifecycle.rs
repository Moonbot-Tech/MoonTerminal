//! Order feedback inferred from the selected core's orders for one market.

#![cfg_attr(not(test), allow(dead_code))] // Consumed by the panel adapter in the next batch.

use std::collections::HashSet;

// feed/live/client_settings.rs can hold a send for two mutations, each with three 5 s waits.
const PLACE_TIMEOUT_MS: u64 = 35_000;
const STATUS_TTL_MS: u64 = 30_000;

/// The enqueued side and exchange price, using the trigger for a pending order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SentOrder {
    pub(crate) side_short: bool,
    pub(crate) pending: bool,
    pub(crate) price: f64,
    pub(crate) col_tick: f64,
}

/// The caller supplies the limit price or pending trigger for the selected core and market.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Candidate {
    pub(crate) uid: u64,
    pub(crate) short: bool,
    pub(crate) price: f64,
}

impl SentOrder {
    /// Allow a half-tick discrepancy plus the floating-point error at the submitted price.
    fn matches(self, candidate: Candidate) -> bool {
        let tolerance = self.col_tick * 0.5 + f64::EPSILON * self.price.abs();
        candidate.short == self.side_short
            && self.col_tick > 0.0
            && tolerance.is_finite()
            && (candidate.price - self.price).abs() <= tolerance
    }
}

/// Only a pending placement locks the column. A timeout does not imply a core rejection.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum OrderStatus {
    #[default]
    Idle,
    Placing {
        row_price_ticks: i64,
        sent: SentOrder,
        since_ms: u64,
        known: HashSet<u64>,
    },
    Placed {
        at_ms: u64,
    },
    NotPlaced {
        at_ms: u64,
    },
}

impl OrderStatus {
    /// Call only after successful enqueue with UIDs captured immediately before the send.
    /// A repeat click cannot replace the original price, deadline or baseline.
    pub(crate) fn begin(
        &mut self,
        row_price_ticks: i64,
        sent: SentOrder,
        now: u64,
        known_uids: impl IntoIterator<Item = u64>,
    ) -> bool {
        if self.is_locked() {
            return false;
        }
        *self = Self::Placing {
            row_price_ticks,
            sent,
            since_ms: now,
            known: known_uids.into_iter().collect(),
        };
        true
    }

    /// Any new matching order confirms placement. Multiple matches are indistinguishable
    /// because the core supplies no per-order reply.
    pub(crate) fn observe(&mut self, now: u64, candidates: impl IntoIterator<Item = Candidate>) {
        match self {
            Self::Placing {
                since_ms,
                known,
                sent,
                ..
            } => {
                let elapsed = now.saturating_sub(*since_ms);
                if elapsed <= PLACE_TIMEOUT_MS
                    && candidates
                        .into_iter()
                        .any(|candidate| !known.contains(&candidate.uid) && sent.matches(candidate))
                {
                    *self = Self::Placed { at_ms: now };
                } else if elapsed >= PLACE_TIMEOUT_MS {
                    *self = Self::NotPlaced { at_ms: now };
                }
            }
            Self::Placed { at_ms } | Self::NotPlaced { at_ms }
                if now.saturating_sub(*at_ms) >= STATUS_TTL_MS =>
            {
                self.reset();
            }
            _ => {}
        }
    }

    /// Drive both deadlines from a timer even when the orders feed is silent.
    pub(crate) fn tick(&mut self, now: u64) {
        self.observe(now, []);
    }

    /// Discard the previous coin's pending row and header feedback.
    pub(crate) fn reset(&mut self) {
        *self = Self::Idle;
    }

    /// Whether a second click would overlap the pending order.
    pub(crate) fn is_locked(&self) -> bool {
        self.placing_price().is_some()
    }

    /// The price tick to mark while the order is pending, independent of scrolling.
    pub(crate) fn placing_price(&self) -> Option<i64> {
        match self {
            Self::Placing {
                row_price_ticks, ..
            } => Some(*row_price_ticks),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
