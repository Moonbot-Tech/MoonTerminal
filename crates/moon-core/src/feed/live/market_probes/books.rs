//! Agent book intent participates in the feed's existing market-name subscription ownership.

use std::time::{Duration, Instant};

use moonproto::{
    Event, MoonClient,
    state::{OrderBookEvent, OrderBookKind},
};
use serde_json::json;

use super::super::market_role::MarketRoleState;
use crate::automation::markets::{BookNotice, BookRequest, retained_book};

#[derive(Default)]
pub(super) struct Books {
    leases: Vec<Lease>,
}

struct Lease {
    ask: BookRequest,
    owned: bool,
    cursor: u64,
    revision: Option<String>,
}

impl Books {
    pub(super) fn queue(&mut self, ask: BookRequest) {
        if self.leases.len() >= 16 {
            ask.end("busy", false);
        } else {
            self.leases.push(Lease {
                ask,
                owned: false,
                cursor: 0,
                revision: None,
            });
        }
    }

    pub(super) fn drive(
        &mut self,
        client: &MoonClient,
        events: &[Event],
        ready: bool,
        role: &mut MarketRoleState,
        server_id: u64,
    ) {
        let now = Instant::now();
        self.leases.retain(|lease| {
            let ask = &lease.ask;
            if ask.active.strong_count() == 0 {
                return false;
            }
            let end = lease_terminal(
                || ready && ask.origin.current(client),
                now >= ask.deadline,
                lease.owned,
            );
            if let Some((status, gap)) = end {
                ask.end(status, gap);
            }
            end.is_none()
        });
        if self.leases.is_empty() && !role.has_agent_books() {
            return;
        }
        // Observe first: events queued before admission cannot satisfy this new handle.
        for lease in &mut self.leases {
            if !lease.owned {
                continue;
            }
            let ask = &lease.ask;
            let Some((full, applies)) = drained_applies(events, &ask.market, ask.kind) else {
                continue;
            };
            let Some(snapshot) = client.snapshot() else {
                continue;
            };
            if !ask.origin.matches(client, &snapshot) {
                continue;
            }
            // Only the retained book is available for this drain, even when several applies
            // matched. Count them so the continuation exposes the skipped observations.
            lease.cursor = lease.cursor.saturating_add(applies);
            let Some(market) = snapshot.markets().get(&ask.market) else {
                continue;
            };
            let Some(book) = retained_book(&snapshot, &market, ask.kind, ask.depth) else {
                continue;
            };
            let Some(revision) = book["revision"].as_str() else {
                continue;
            };
            if lease.revision.as_deref() == Some(revision) {
                continue;
            }
            lease.revision = Some(revision.to_owned());
            let at = crate::util::now_unix_ms_i64();
            (ask.notify)(BookNotice::Sample {
                cursor: lease.cursor,
                value: json!({"book":book,
                "observed_at_ms":at,"source_time_ms":null,"wire_continuity":null,"wire_gap":null,
                "source":"sdk_order_book_apply_and_retained_snapshot","latest_drained_apply":{"is_full":full},
                "coalesced_observations":applies-1,"observed_gap":applies>1}),
            });
        }
        role.set_agent_books(self.leases.iter().map(|lease| lease.ask.market.clone()));
        role.apply_if_needed(client, server_id);
        self.leases.retain_mut(|lease| {
            if lease.owned {
                return true;
            }
            if !role.book_queued(&lease.ask.market) {
                lease.ask.end("subscription_queue_refused", false);
                return false;
            }
            lease.owned = true;
            (lease.ask.notify)(BookNotice::AwaitingSample);
            true
        });
    }

    pub(super) fn connection_lost(&mut self) {
        for lease in self.leases.drain(..) {
            lease.ask.end("connection_changed", lease.owned);
        }
    }

    pub(super) fn wait(&self, now: Instant) -> Option<Duration> {
        self.leases
            .iter()
            .map(|lease| lease.ask.deadline.saturating_duration_since(now))
            .min()
    }
}

impl Drop for Books {
    fn drop(&mut self) {
        self.connection_lost();
    }
}

/// Why a live lease ends this pass, if it does: its connection changed or its deadline passed.
/// AI access switched off in a terminal reads as a changed connection; nobody is left to be told
/// the difference.
/// A revoked grant never reaches here — the AI owner drops the lease token, and the
/// `active` check above releases it.
fn lease_terminal(
    current: impl FnOnce() -> bool,
    expired: bool,
    owned: bool,
) -> Option<(&'static str, bool)> {
    if !current() {
        Some(("connection_changed", owned))
    } else if expired {
        Some(("expired", false))
    } else {
        None
    }
}

fn drained_applies(events: &[Event], market: &str, kind: OrderBookKind) -> Option<(bool, u64)> {
    let mut latest = None;
    let mut count = 0;
    for event in events {
        if let Event::OrderBook(OrderBookEvent::Apply {
            market_name: Some(name),
            kind: applied,
            is_full,
            ..
        }) = event
        {
            if name.as_ref() == market && *applied == kind {
                latest = Some(*is_full);
                count += 1;
            }
        }
    }
    latest.map(|is_full| (is_full, count))
}

#[cfg(test)]
mod tests;
