//! Plan and execute closed-trade tape recovery without opening the terminal's tape store.

mod executor;
mod state;

#[cfg(test)]
use std::borrow::Borrow;
#[cfg(test)]
use std::collections::HashMap;
use std::sync::RwLock;

use super::Cmd;
#[cfg(test)]
use super::TradeId;
use crate::market::source::ReplayAddress;
#[cfg(test)]
use crate::market::trade_replay::Coverage;
use crate::market::trade_replay::live_window;
#[cfg(test)]
use crate::market::trade_replay::venue_caps::{self, ArchiveRoute, TradeRoute};
use crate::station_api::TapeCatchup;
#[cfg(test)]
use crate::venue::Venue;
pub(super) use control::listing_applied;
#[cfg(test)]
use control::skipped;
pub use control::{
    all_listed, enable, enabled, record_emulator, relist_gen, set_switches, set_tuner_only,
    tail_final, take_purge_wanted, tuner_only,
};
pub(crate) use control::{
    listing_generation, listing_started, note_no_route, require_listings, window_changed,
};
use moon_market_record::tape;
pub(super) use tape::catchup::Shape;
#[cfg(test)]
pub(super) use tape::catchup::needed;
#[cfg(test)]
use tape::catchup::{Latch, PlanningWindow};
use tape::catchup::{Source, control, pacing};

pub(crate) use crate::market::source::ARCHIVE_WAIT;
pub(crate) use executor::CoreSpanFetch;
pub(super) use executor::PassResult;
pub(super) use state::{RecorderCatchup, new_recorder_catchup};

/// Wake CPU pacing promptly when the recorder host is shutting down.
pub(super) fn stop_worker() {
    pacing::stop();
}

/// Closed trade paired with the host's captured core archive address.
pub type CatchupTrade = tape::catchup::CatchupTrade<ReplayAddress>;
type CatchupJob = tape::catchup::CatchupJob<ReplayAddress>;
#[cfg(test)]
type CatchupPlan = tape::catchup::CatchupPlan<ReplayAddress>;

impl tape::catchup::ArchiveAddress for ReplayAddress {
    /// Report just the exchange key for this captured core address.
    fn exchange_key(&self) -> &str {
        &self.exchange_key
    }
}

/// Capture one consistent set of settings for recording and retention.
pub(super) fn current_shape() -> Shape {
    let window = crate::market::trade_replay::window_settings();
    let margin_ms = window.margin_ms();
    Shape {
        margin_ms,
        long_ms: window.long_position_ms(),
        tail_ms: window.tail_for_margin_ms(margin_ms),
    }
}

/// Exercise the production fetch pipeline through page and archive function seams.
pub(crate) fn run_job(
    job: &CatchupJob,
    fetch_rest: executor::FetchRest,
    fetch_archive: executor::FetchArchive,
) -> executor::JobOutcome {
    executor::run_job_at(
        job,
        crate::util::now_unix_ms_i64(),
        crate::market::trade_replay::gate::shared(),
        fetch_rest,
        fetch_archive,
    )
}

static CORE_FETCH: RwLock<Option<CoreSpanFetch>> = RwLock::new(None);

/// Install the session's archive reader; the catch-up worker invokes it outside this lock.
pub(crate) fn set_core_fetch(fetch: CoreSpanFetch) {
    *CORE_FETCH
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(fetch);
}

/// Queue completion after every submitted page so purge planning cannot outrun known trades.
pub fn listed(core: u64, generation: u64) {
    super::send(Cmd::Listed { core, generation });
}

/// Queue resolved rows on the recorder, which owns all reads and writes of its tape cache.
pub fn submit(trades: Vec<CatchupTrade>) {
    if enabled() && !trades.is_empty() {
        super::send(Cmd::Catchup(trades));
    }
}

/// Apply host retention limits to the recorder's shared settings.
pub fn set_keep(max_age_days: u16, record_emulator: bool) {
    control::set_keep(live_window(), max_age_days, record_emulator);
}

/// Effective retention limit in days.
pub fn max_age_days() -> u16 {
    live_window().max_age_days()
}

/// Earliest catch-up timestamp allowed by retention.
pub fn edge_ms(now_ms: i64) -> i64 {
    control::edge_ms(live_window(), now_ms)
}

/// Earliest retained timestamp for deletion, with no age deletion under keep forever.
pub fn retention_edge_ms(now_ms: i64) -> Option<i64> {
    live_window().retention_edge_ms(now_ms)
}

/// Read the latest progress snapshot without touching either tape database.
pub fn status() -> TapeCatchup {
    control::status(live_window())
}

/// Prefer expiring REST-only tape, omit held or latched rows, and leave live tails alone.
#[cfg(test)]
pub(super) fn plan(
    trades: &[CatchupTrade],
    held: impl Fn(&CatchupTrade) -> Coverage,
    latched: &HashMap<TradeId, Latch>,
    now_ms: i64,
    shape: &Shape,
) -> CatchupPlan {
    plan_with(trades, held, latched, now_ms, shape, true)
}

/// Plan an owned slice for tests and callers that already hold one.
#[cfg(test)]
pub(super) fn plan_with(
    trades: &[CatchupTrade],
    held: impl Fn(&CatchupTrade) -> Coverage,
    latched: &HashMap<TradeId, Latch>,
    now_ms: i64,
    shape: &Shape,
    archives: bool,
) -> CatchupPlan {
    let borrowed: Vec<_> = trades.iter().collect();
    plan_refs(&borrowed, held, latched, now_ms, shape, archives)
}

/// Capture the host's retention and filtering choices for a pure planning pass.
#[cfg(test)]
fn plan_refs<H: Borrow<Coverage>>(
    trades: &[&CatchupTrade],
    held: impl Fn(&CatchupTrade) -> H,
    latched: &HashMap<TradeId, Latch>,
    now_ms: i64,
    shape: &Shape,
    archives: bool,
) -> CatchupPlan {
    tape::catchup::plan_refs(
        trades,
        held,
        latched,
        shape,
        PlanningWindow {
            now_ms,
            edge: edge_ms(now_ms),
            archives,
        },
        skipped,
    )
}

#[cfg(test)]
pub(crate) mod tests;
