//! Plan and execute closed-trade tape recovery without opening the terminal's tape store.

mod executor;
mod state;

#[cfg(test)]
use std::borrow::Borrow;
#[cfg(test)]
use std::collections::HashMap;

use super::Cmd;
#[cfg(test)]
use super::TradeId;
#[cfg(test)]
use crate::market::trade_replay::Coverage;
use crate::market::trade_replay::live_window;
#[cfg(test)]
use crate::market::trade_replay::venue_caps::{self, ArchiveRoute, TradeRoute};
use crate::station_api::TapeCatchup;
#[cfg(test)]
use crate::venue::Venue;
use moon_market_record::tape;
pub(super) use tape::catchup::Shape;
#[cfg(test)]
use tape::catchup::Source;
use tape::catchup::control::{self, Control};
#[cfg(test)]
pub(super) use tape::catchup::needed;
#[cfg(test)]
use tape::catchup::{Latch, PlanningWindow};

pub(crate) use crate::market::source::ARCHIVE_WAIT;
pub(super) use executor::PassResult;
pub(super) use state::{RecorderCatchup, new_recorder_catchup};

/// Access the control plane of the host's one recorder without starting its queues.
pub(super) fn control() -> &'static Control {
    &super::INSTANCE.control
}

/// Whether every required core completed a listing for the still-current generation.
pub fn all_listed(cores: &[u64], generation: u64) -> bool {
    control().all_listed(cores, generation)
}

/// Enable recovery for the station without changing the terminal's recording settings.
pub fn enable() {
    control().enable()
}

/// Whether this host opted into closed-trade recovery.
pub fn enabled() -> bool {
    control().enabled()
}

/// Whether emulator trades should contribute recorded tape.
pub fn record_emulator() -> bool {
    control().record_emulator()
}

/// Generation of trade listings requested by retention changes.
pub fn relist_gen() -> u64 {
    control().relist_gen()
}

/// Apply reloadable switches atomically with respect to status readers and recorder snapshots.
pub fn set_switches(auto: bool, archives: bool) {
    control().set_switches(auto, archives)
}

/// Keep and recover tape only for trades the tuner can replay when enabled.
pub fn set_tuner_only(on: bool) {
    control().set_tuner_only(on)
}

/// Final incomplete tails in the recorder's current settings generation, for station status.
pub fn tail_final() -> u32 {
    control().tail_final()
}

/// Consume the request to purge tape after a narrower retention choice.
pub fn take_purge_wanted() -> bool {
    control().take_purge_wanted()
}

/// Whether only trades the tuner can replay keep and fetch tape.
pub fn tuner_only() -> bool {
    control().tuner_only()
}

/// Last spawned generation; a mismatch retries after any older listing exits.
pub(crate) fn listing_generation(core: u64) -> Option<u64> {
    control().listing_generation(core)
}

/// Remember the generation captured by a successfully spawned listing, including stale ones.
pub(crate) fn listing_started(core: u64, generation: u64) {
    control().listing_started(core, generation)
}

/// Count a session-latched unknown coin without creating an unresolved recorder job.
pub(crate) fn note_no_route() {
    control().note_no_route()
}

/// Refresh the sessions whose reports can protect shared tape.
pub(crate) fn require_listings(cores: Vec<u64>) {
    control().require_listings(cores)
}

/// Invalidate settled source decisions when the effective tape window changes.
pub(crate) fn window_changed() {
    control().window_changed()
}

/// Apply a successful completion only when its retention generation is still current.
pub(super) fn listing_applied(core: u64, generation: u64) {
    control().listing_applied(core, generation)
}

/// Wake CPU pacing promptly when the recorder host is shutting down.
pub(super) fn stop_worker() {
    control().pacing.stop();
}

use tape::catchup::CatchupJob;
#[cfg(test)]
use tape::catchup::CatchupPlan;
pub use tape::catchup::CatchupTrade;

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
    control().set_keep(live_window(), max_age_days, record_emulator);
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
    control().status(live_window())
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
        |trade| control().skipped(trade),
    )
}

#[cfg(test)]
pub(crate) mod tests;
