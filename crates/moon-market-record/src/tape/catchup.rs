//! Closed trade data, recovery planning and scheduling primitives.

pub mod control;
pub mod executor;
mod known;
pub mod pacing;
pub mod state;

use std::borrow::Borrow;
use std::collections::HashMap;

use crate::fetch::venue_caps::{self, ArchiveRoute, Fetchable, TradeRoute};
use crate::ids::{CORE_ARCHIVE_RETENTION_MS, TradeId};
use crate::venue::Venue;
use moon_tape_model::coverage::Coverage;
use moon_tape_model::ticks::tail::focus_with_tail;
use moon_tape_model::window::ReplayWindow;

/// One resolved closed trade supplied by the session, with true-UTC entry and exit stamps.
#[derive(Clone)]
pub struct CatchupTrade<A = ()> {
    pub id: TradeId,
    pub exchange: String,
    pub market: String,
    pub venue: Option<Venue>,
    /// Captured exchange identity for the core archive fallback.
    pub core: Option<A>,
    pub open_ms: i64,
    pub close_ms: i64,
    /// Whether this listed trade was emulated.
    pub emulator: bool,
    /// Whether the Entry/Exit tuner can replay this trade: its report row carries millisecond
    /// stamps. Live closes always can.
    pub tunable: bool,
}

/// Describe a core archive address without exposing its worker handles.
pub trait ArchiveAddress {
    /// Exchange key reported in catch-up diagnostics.
    fn exchange_key(&self) -> &str;
}

impl ArchiveAddress for () {
    /// Pure planning fixtures do not carry a printable archive address.
    fn exchange_key(&self) -> &str {
        ""
    }
}

impl<A: ArchiveAddress> std::fmt::Debug for CatchupTrade<A> {
    /// Describe the trade without formatting the address's worker handles.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatchupTrade")
            .field("id", &self.id)
            .field("exchange", &self.exchange)
            .field("market", &self.market)
            .field("venue", &self.venue)
            .field(
                "core",
                &self.core.as_ref().map(ArchiveAddress::exchange_key),
            )
            .field("open_ms", &self.open_ms)
            .field("close_ms", &self.close_ms)
            .field("emulator", &self.emulator)
            .field("tunable", &self.tunable)
            .finish()
    }
}

/// Sources available for the job's missing focus stretches.
#[derive(Clone, Copy, Debug)]
pub enum Source {
    Core,
    Rest(TradeRoute),
    Archive(ArchiveRoute),
    Both(TradeRoute, ArchiveRoute),
}

/// One bounded recovery request, ordered by the first missing REST stretch's expiry.
#[derive(Clone)]
pub struct CatchupJob<A = ()> {
    pub trade: CatchupTrade<A>,
    pub missing: Coverage,
    pub expires_at_ms: i64,
    pub source: Source,
    /// Captured boundary distinguishes a missing tuner tail from an ordinary focus gap.
    pub tail_start_ms: i64,
}

impl<A: ArchiveAddress> std::fmt::Debug for CatchupJob<A> {
    /// Include the trade and requested spans without exposing its worker handles.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatchupJob")
            .field("trade", &self.trade)
            .field("missing", &self.missing)
            .field("expires_at_ms", &self.expires_at_ms)
            .field("source", &self.source)
            .field("tail_start_ms", &self.tail_start_ms)
            .finish()
    }
}

/// One immutable window shape shared by live catch-up planning and retention.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub margin_ms: i64,
    pub long_ms: i64,
    pub tail_ms: i64,
}

/// A pure planning pass and the reasons trades did not require a request.
pub struct CatchupPlan<A = ()> {
    pub jobs: Vec<CatchupJob<A>>,
    pub complete: u32,
    pub no_route: u32,
    pub out_of_reach: u32,
    pub too_fresh: u32,
    /// Fresh tails wait for their exact recording deadline without another coverage read.
    pub too_fresh_ids: Vec<(TradeId, i64)>,
    /// IDs let the recorder settle a whole planning batch without planning each row again.
    pub complete_ids: Vec<TradeId>,
    pub permanent_ids: Vec<TradeId>,
    pub tail_final_ids: Vec<TradeId>,
}

impl<A> Default for CatchupPlan<A> {
    /// Start a planning pass with no jobs or settled trades.
    fn default() -> Self {
        Self {
            jobs: Vec::new(),
            complete: 0,
            no_route: 0,
            out_of_reach: 0,
            too_fresh: 0,
            too_fresh_ids: Vec::new(),
            complete_ids: Vec::new(),
            permanent_ids: Vec::new(),
            tail_final_ids: Vec::new(),
        }
    }
}

/// Terminal refusals stay closed; recoverable failures wait for the next hourly pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Latch {
    Permanent,
    RetryAfter(i64),
    /// A live tail is not fetchable until its recording deadline; settings changes clear this latch.
    Fresh(i64),
}

/// Shape exactly the same focus as live recording, using the settings of this planning pass.
pub fn needed<A>(trade: &CatchupTrade<A>, shape: &Shape) -> Coverage {
    let margin = shape.margin_ms.max(0);
    let window = ReplayWindow {
        from_ms: trade.open_ms.saturating_sub(margin),
        to_ms: trade.close_ms.saturating_add(margin),
        open_ms: trade.open_ms,
        close_ms: trade.close_ms,
        margin_ms: margin,
        long_position_ms: shape.long_ms,
        over_budget: false,
    };
    focus_with_tail(&window, shape.tail_ms)
}

/// Whether every missing span starts strictly beyond the recorded margin.
pub fn tail_only(missing: &Coverage, tail_start_ms: i64) -> bool {
    missing
        .spans()
        .iter()
        .all(|&(from, _)| from > tail_start_ms)
}

/// Time, age cutoff and archive availability captured for one planning pass.
pub struct PlanningWindow {
    pub now_ms: i64,
    pub edge: i64,
    pub archives: bool,
}

/// Plan borrowed rows against shared coverage and the choices captured for this pass.
pub fn plan_refs<A: Clone, H: Borrow<Coverage>>(
    trades: &[&CatchupTrade<A>],
    held: impl Fn(&CatchupTrade<A>) -> H,
    latched: &HashMap<TradeId, Latch>,
    shape: &Shape,
    window: PlanningWindow,
    skipped: impl Fn(&CatchupTrade<A>) -> bool,
) -> CatchupPlan<A> {
    let PlanningWindow {
        now_ms,
        edge,
        archives,
    } = window;
    let mut result = CatchupPlan::default();
    for &trade in trades {
        if skipped(trade) {
            continue;
        }
        if latched.get(&trade.id).is_some_and(|latch| match latch {
            Latch::Permanent => true,
            Latch::RetryAfter(at) | Latch::Fresh(at) => now_ms < *at,
        }) {
            continue;
        }
        if trade.close_ms < edge {
            result.out_of_reach += 1;
            result.permanent_ids.push(trade.id);
            continue;
        }
        let focus = needed(trade, shape).clip(&Coverage::one((edge, i64::MAX)));
        let mut missing = focus.minus(held(trade).borrow());
        if missing.is_empty() {
            result.complete += 1;
            result.complete_ids.push(trade.id);
            continue;
        }
        let tail_start_ms = trade.close_ms.saturating_add(shape.margin_ms.max(0));
        let tail_only = tail_only(&missing, tail_start_ms);
        let fetch_at =
            super::plan::tail_settles_at_ms(trade.close_ms, shape.margin_ms, shape.tail_ms);
        if fetch_at > now_ms {
            result.too_fresh += 1;
            result.too_fresh_ids.push((trade.id, fetch_at));
            continue;
        }
        let Some((from, to)) = focus.hull() else {
            continue;
        };
        // Unlisted exchanges recover every retained gap; known venues supplement tails only.
        let core_tail = (trade.venue.is_none() || tail_only)
            && trade.core.is_some()
            && if trade.venue.is_none() {
                missing
                    .spans()
                    .iter()
                    .any(|&(_, to)| to >= now_ms.saturating_sub(CORE_ARCHIVE_RETENTION_MS))
            } else {
                missing
                    .spans()
                    .iter()
                    .all(|&(from, _)| from >= now_ms.saturating_sub(CORE_ARCHIVE_RETENTION_MS))
            };
        if core_tail
            && matches!(
                venue_caps::fetchable_with(
                    trade.venue,
                    &trade.market,
                    missing.hull().expect("nonempty missing tail").0,
                    now_ms,
                    archives,
                ),
                Fetchable::NoRoute | Fetchable::OutOfRetention
            )
        {
            result.jobs.push(CatchupJob {
                trade: trade.clone(),
                missing,
                expires_at_ms: trade.close_ms.saturating_add(CORE_ARCHIVE_RETENTION_MS),
                source: Source::Core,
                tail_start_ms,
            });
            continue;
        }
        let Some(venue) = trade.venue else {
            // No retained core coverage remains; do not retry expired gaps.
            result.permanent_ids.push(trade.id);
            if tail_only {
                result.no_route += 1;
                result.tail_final_ids.push(trade.id);
            }
            continue;
        };
        let rest = venue_caps::trade_route(venue);
        let archive = archives
            .then(|| venue_caps::archive_route(venue, &trade.market))
            .flatten();
        match venue_caps::fetchable_with(Some(venue), &trade.market, from, now_ms, archives) {
            Fetchable::NoRoute => {
                result.no_route += 1;
                result.permanent_ids.push(trade.id);
                if tail_only {
                    result.tail_final_ids.push(trade.id);
                }
                continue;
            }
            Fetchable::OutOfRetention => {
                // A REST-only window crossing the edge may still recover its reachable exit.
                if venue_caps::fetchable_with(Some(venue), &trade.market, to, now_ms, archives)
                    != Fetchable::Rest
                {
                    result.out_of_reach += 1;
                    result.permanent_ids.push(trade.id);
                    if tail_only {
                        result.tail_final_ids.push(trade.id);
                    }
                    continue;
                }
                let earliest = rest
                    .and_then(|route| route.retention_ms())
                    .map(|retention| {
                        now_ms
                            .saturating_sub(retention)
                            .saturating_add(venue_caps::RETENTION_SAFETY_MS)
                    });
                if let Some(earliest) = earliest {
                    missing = missing.clip(&Coverage::one((earliest, i64::MAX)));
                }
                if missing.is_empty() {
                    result.out_of_reach += 1;
                    result.permanent_ids.push(trade.id);
                    continue;
                }
            }
            Fetchable::Rest | Fetchable::Archive => {}
        }
        let source = match (rest, archive) {
            (Some(rest), Some(archive)) => Source::Both(rest, archive),
            (Some(rest), None) => Source::Rest(rest),
            (None, Some(archive)) => Source::Archive(archive),
            (None, None) => unreachable!("fetchable source has a route"),
        };
        let expires_at_ms = match source {
            Source::Rest(route) => route.retention_ms().map_or(i64::MAX, |retention| {
                missing
                    .hull()
                    .expect("nonempty missing tape")
                    .0
                    .saturating_add(retention)
            }),
            Source::Both(route, _) => route.retention_ms().map_or(i64::MAX, |retention| {
                missing
                    .clip(&Coverage::one((
                        now_ms
                            .saturating_sub(retention)
                            .saturating_add(venue_caps::RETENTION_SAFETY_MS),
                        i64::MAX,
                    )))
                    .hull()
                    .map_or(i64::MAX, |(from, _)| from.saturating_add(retention))
            }),
            Source::Archive(_) | Source::Core => i64::MAX,
        };
        result.jobs.push(CatchupJob {
            trade: trade.clone(),
            missing,
            expires_at_ms,
            source,
            tail_start_ms,
        });
    }
    result.jobs.sort_by(|a, b| {
        a.expires_at_ms
            .cmp(&b.expires_at_ms)
            .then_with(|| b.trade.close_ms.cmp(&a.trade.close_ms))
    });
    result
}
