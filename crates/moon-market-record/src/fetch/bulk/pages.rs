//! The newest hours, which no file has yet, asked of the exchange page by page.
//!
//! The walk is the one of the trade windows ([`paginate_ticks`]), a slice of time after another.
//! How long a slice is follows how busy the market is: a quiet one answers for a day at once.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use moon_tape_model::tape::Tick;

use super::read::Outlet;
use super::web::{Halt, Line, aside, nap, plain};
use super::{BulkError, Cause, Gap, Piece};
use crate::fetch::gate::{ReplayGate, absorb_page, settle_verdict};
use crate::fetch::paging::{TickAbandon, TickObserver, TickPlan, TickVerdict, paginate_ticks};
use crate::fetch::venue_caps::TradeRoute;

/// The first slice, and the bounds it moves in, ms.
const SLICE_MS: i64 = 600_000;
const LONGEST_MS: i64 = 86_400_000;
const SHORTEST_MS: i64 = 1_000;

/// Pages a slice may take; beyond it is asked again in halves, down to a second, which is taken
/// whatever it has. Gate spot refuses the 102nd page.
pub(super) const PAGES: usize = 64;
/// A slice of so few pages is made longer next time, one of more than [`MANY`] shorter.
const FEW: usize = 6;
const MANY: usize = 32;

/// How often a slice may fail before the work stops; the gate's own waits between them are half a
/// minute, a minute, two and so on.
const TRIES: u32 = 5;

/// A slice as it came out.
struct Slice {
    ticks: Vec<Tick>,
    pages: usize,
    stop: Option<TickAbandon>,
    /// What the exchange said, where it said something.
    why: String,
}

/// Read one piece from the exchange's requests into `out`.
pub(super) fn read(
    line: &Line,
    route: TradeRoute,
    market: &str,
    piece: &Piece,
    stop: &AtomicBool,
    out: &mut Outlet<'_>,
) -> Result<(), Halt> {
    let longest = route.max_query_ms().unwrap_or(LONGEST_MS).min(LONGEST_MS);
    let (mut from, mut length, mut failed) = (piece.from_ms, SLICE_MS, 0);
    // The slice's place among the requests in trouble, until one comes through.
    let mut told = None;
    while from <= piece.to_ms {
        let to = (from + length - 1).min(piece.to_ms);
        line.wait_turn(route.host(), stop, &mut told)?;
        let (walker, name) = (line.clone(), market.to_owned());
        let slice = aside(stop, move |gone| {
            Ok(walk(&walker, route, &name, (from, to), gone))
        })?;
        let lost = |cause| Gap {
            from_ms: from,
            to_ms: to,
            cause,
        };
        match slice.stop {
            None | Some(TickAbandon::Empty) => {
                out.prints(&slice.ticks, to)?;
                (failed, told) = (0, None);
                if slice.pages <= FEW {
                    length = (length * 2).min(longest);
                } else if slice.pages > MANY {
                    length = (length / 2).max(SHORTEST_MS);
                }
            }
            Some(TickAbandon::OverPageBudget) => {
                length = ((to - from + 1) / 2).max(SHORTEST_MS);
                continue;
            }
            Some(TickAbandon::OutOfRetention) => out.gap(lost(Cause::OutOfRetention))?,
            Some(TickAbandon::RateLimited) => {
                told = Some(line.troubles.put_off(route.host()));
                nap(route.page_interval(), stop)?;
                continue;
            }
            Some(TickAbandon::Transient) => {
                told = Some(line.troubles.note(route.host(), &slice.why));
                failed += 1;
                if failed == TRIES {
                    return Err(Halt::End(BulkError::Offline(plain(&slice.why))));
                }
                continue;
            }
            // Asking for the rest of the time would be answered the same.
            Some(reason) => {
                let why = match slice.why.is_empty() {
                    true => format!("{reason:?}"),
                    false => slice.why,
                };
                return Err(Halt::Refused(why));
            }
        }
        from = to + 1;
    }
    Ok(())
}

/// Ask for one slice, whole or not at all.
fn walk(
    line: &Line,
    route: TradeRoute,
    market: &str,
    (from, to): (i64, i64),
    gone: &AtomicBool,
) -> Slice {
    let plan = TickPlan {
        slices: vec![(from, to)],
        trade_len: 0,
        focus_len: 1,
    };
    let host = route.host();
    let (mut pages, mut why) = (0, String::new());
    let asked_at = Instant::now();
    let verdict = paginate_ticks(
        route,
        &plan,
        usize::MAX,
        if to - from < SHORTEST_MS {
            usize::MAX
        } else {
            line.pages
        },
        || gone.load(Ordering::Relaxed),
        |_| false,
        &mut Turn {
            gate: line.gate,
            route,
        },
        |from, to, cursor| {
            pages += 1;
            let page = line.web.page(route, market, (from, to), cursor);
            let page = absorb_page(line.gate, host, page);
            if let Err(error) = &page {
                why = error.to_string();
            }
            page
        },
    );
    settle_verdict(line.gate, host, &verdict, asked_at);
    let (mut ticks, stop) = match verdict {
        TickVerdict::Ready(harvest) => (harvest.ticks, harvest.stop),
        TickVerdict::Abandoned(reason) => (Vec::new(), Some(reason)),
    };
    // Newest first on most exchanges; trades of one millisecond keep the exchange's order.
    if matches!(&ticks[..], [first, .., last] if first.time_ms > last.time_ms) {
        ticks.reverse();
    }
    ticks.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
    Slice {
        ticks,
        pages,
        stop,
        why,
    }
}

/// Every page as background work of the shared gate.
struct Turn {
    gate: &'static ReplayGate,
    route: TradeRoute,
}

impl TickObserver for Turn {
    fn claim(&mut self, _: &str) -> Result<(), u32> {
        self.gate.claim(self.route.host(), Instant::now())
    }

    fn pace(&mut self, _: &str) {
        let (host, weight) = (self.route.host(), self.route.request_weight());
        self.gate
            .pace_weighted(host, self.route.page_interval(), weight);
    }

    fn host_closed(&mut self, _: &str) -> bool {
        self.gate.claim(self.route.host(), Instant::now()).is_err()
    }
}

#[cfg(test)]
mod tests;
