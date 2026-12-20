//! Order feedback inferred from the selected core's orders for one market and side.

#![cfg_attr(not(test), allow(dead_code))] // Consumed by the panel adapter in the next batch.

use std::collections::HashSet;

// feed/live/client_settings.rs can hold a send for two mutations, each with three 5 s waits.
const PLACE_TIMEOUT_MS: u64 = 35_000;
const STATUS_TTL_MS: u64 = 30_000;

/// Only a pending placement locks the column. A timeout does not imply a core rejection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum OrderStatus {
    #[default]
    Idle,
    Placing {
        row: i64,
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
    /// Snapshot matching order UIDs once, ignoring repeat clicks until the lock clears.
    pub(crate) fn begin(
        &mut self,
        row: i64,
        now: u64,
        known_uids: impl IntoIterator<Item = u64>,
    ) -> bool {
        if self.is_locked() {
            return false;
        }
        *self = Self::Placing {
            row,
            since_ms: now,
            known: known_uids.into_iter().collect(),
        };
        true
    }

    /// Check only matching UIDs, then age either header result from when it first appeared.
    pub(crate) fn observe(&mut self, now: u64, current_uids: impl IntoIterator<Item = u64>) {
        match self {
            Self::Placing {
                since_ms, known, ..
            } => {
                let elapsed = now.saturating_sub(*since_ms);
                if elapsed <= PLACE_TIMEOUT_MS
                    && current_uids.into_iter().any(|uid| !known.contains(&uid))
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

    /// Discard the previous coin's pending row and header feedback.
    pub(crate) fn reset(&mut self) {
        *self = Self::Idle;
    }

    /// Whether a second click would overlap the pending order.
    pub(crate) fn is_locked(&self) -> bool {
        self.placing_row().is_some()
    }

    /// The price tick to mark while the order is pending, independent of scrolling.
    pub(crate) fn placing_row(&self) -> Option<i64> {
        match self {
            Self::Placing { row, .. } => Some(*row),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
