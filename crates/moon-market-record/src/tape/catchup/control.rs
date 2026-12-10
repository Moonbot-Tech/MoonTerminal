//! Process-wide recovery and retention switches, listing generations and progress.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use super::CatchupTrade;
use crate::settings::LiveWindow;
use crate::wire::TapeCatchup;

pub(in crate::tape::catchup) static ENABLED: AtomicBool = AtomicBool::new(false);
static AUTO: AtomicBool = AtomicBool::new(true);
static ARCHIVES: AtomicBool = AtomicBool::new(true);
pub(in crate::tape::catchup) static RECORD_EMU: AtomicBool = AtomicBool::new(true);
/// Keep tape only for trades the tuner can replay; off keeps every trade, as before the switch.
pub(in crate::tape::catchup) static TUNER_ONLY: AtomicBool = AtomicBool::new(false);
pub(in crate::tape::catchup) static PURGE_WANTED: AtomicBool = AtomicBool::new(false);
static RELIST_GEN: AtomicU64 = AtomicU64::new(0);
/// Spawned and successfully completed generations, keyed by durable core identity.
static LISTINGS: Mutex<std::collections::BTreeMap<u64, (u64, Option<u64>)>> =
    Mutex::new(std::collections::BTreeMap::new());
static SWITCH_GEN: AtomicU64 = AtomicU64::new(0);
pub(in crate::tape::catchup) static TAIL_FINAL: AtomicU32 = AtomicU32::new(0);
/// Final incomplete tails in the recorder's current settings generation, for station status.
pub fn tail_final() -> u32 {
    TAIL_FINAL.load(Ordering::Relaxed)
}
/// Include offline sessions in the protection barrier, not only successful listing spawns.
pub(in crate::tape::catchup) static REQUIRED_CORES: Mutex<Option<Vec<u64>>> = Mutex::new(None);

/// Refresh the sessions whose reports can protect shared tape.
pub fn require_listings(cores: Vec<u64>) {
    *REQUIRED_CORES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(cores);
}

/// Conservative global barrier: unresolved reports can protect any shared market.
pub fn listings_complete(generation: u64) -> bool {
    let cores = REQUIRED_CORES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    cores.is_some_and(|cores| all_listed(&cores, generation))
}

/// Required cores whose listing has not completed for `generation` — what the station log names
/// when retention gives up waiting, since that barrier decides whether a pass deletes anything.
/// `None` while the session has not published its cores yet, which holds the barrier as well.
pub fn unlisted(generation: u64) -> Option<Vec<u64>> {
    let cores = REQUIRED_CORES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()?;
    let listings = LISTINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Some(
        cores
            .into_iter()
            .filter(|core| {
                listings
                    .get(core)
                    .is_none_or(|entry| entry.1 != Some(generation))
            })
            .collect(),
    )
}
pub(in crate::tape::catchup) static STATUS: Mutex<TapeCatchup> = Mutex::new(TapeCatchup {
    running: false,
    auto: None,
    archives: None,
    max_age_days: None,
    record_emulator: None,
    tuner_only: None,
    min_tail_s: None,
    tail_final: None,
    db_bytes: None,
    tape_trades: None,
    tape_ages: Vec::new(),
    catchup_rate_per_hour: None,
    purge: None,
    pending: 0,
    filled: 0,
    no_route: 0,
    out_of_reach: 0,
    failed: 0,
    last_pass_ms: None,
    archive_bytes: 0,
    failed_by: Vec::new(),
});

/// Enable recovery for the station without changing the terminal's recording settings.
pub fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
}

/// Whether this host opted into closed-trade recovery.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Apply reloadable switches atomically with respect to status readers and recorder snapshots.
pub fn set_switches(auto: bool, archives: bool) {
    let _status = STATUS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let changed = AUTO.swap(auto, Ordering::Relaxed) != auto;
    let changed = (ARCHIVES.swap(archives, Ordering::Relaxed) != archives) || changed;
    if changed {
        SWITCH_GEN.fetch_add(1, Ordering::Relaxed);
    }
}

/// Apply retention choices coherently and request a purge only when retention narrows.
pub fn set_keep(window: &LiveWindow, max_age_days: u16, record_emulator: bool) {
    let _status = STATUS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let max_age_days = crate::wire::clamp_max_age_days(max_age_days);
    let old_days = window.swap_max_age_days(max_age_days);
    let old_emulator = RECORD_EMU.swap(record_emulator, Ordering::Relaxed);
    if old_days != max_age_days || old_emulator != record_emulator {
        SWITCH_GEN.fetch_add(1, Ordering::Relaxed);
        RELIST_GEN.fetch_add(1, Ordering::Relaxed);
    }
    if (crate::wire::TapeKeep {
        max_age_days: old_days,
        record_emulator: old_emulator,
        tuner_only: None,
        min_tail_s: None,
    })
    .removes_tape(crate::wire::TapeKeep {
        max_age_days,
        record_emulator,
        tuner_only: None,
        min_tail_s: None,
    }) {
        PURGE_WANTED.store(true, Ordering::Relaxed);
    }
}

/// Whether emulator trades should contribute recorded tape.
pub fn record_emulator() -> bool {
    RECORD_EMU.load(Ordering::Relaxed)
}

/// Apply the "keep tape only for trades the tuner can use" choice like a retention change:
/// switching it on re-lists the cores and requests the same purge a narrowing retention write
/// does; switching it off deletes nothing and returns the skipped trades to the queue.
///
/// Args:
///     on: Whether catch-up and retention keep only tuner-usable trades.
pub fn set_tuner_only(on: bool) {
    let _status = STATUS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let old = TUNER_ONLY.swap(on, Ordering::Relaxed);
    if old != on {
        SWITCH_GEN.fetch_add(1, Ordering::Relaxed);
        RELIST_GEN.fetch_add(1, Ordering::Relaxed);
    }
    if !old && on {
        PURGE_WANTED.store(true, Ordering::Relaxed);
    }
}

/// Whether only trades the tuner can replay keep and fetch tape.
pub fn tuner_only() -> bool {
    TUNER_ONLY.load(Ordering::Relaxed)
}

/// Whether the current choices leave `trade` out of catch-up: an emulator trade while emulator
/// recording is off, or a trade the tuner cannot replay while only tuner-usable trades are kept.
///
/// Args:
///     trade: A listed closed trade.
///
/// Returns:
///     `true` when the trade must not enter the fetch queue.
pub fn skipped<A>(trade: &CatchupTrade<A>) -> bool {
    (trade.emulator && !record_emulator()) || (!trade.tunable && tuner_only())
}

/// Generation of trade listings requested by retention changes.
pub fn relist_gen() -> u64 {
    RELIST_GEN.load(Ordering::Relaxed)
}

/// Remember the generation captured by a successfully spawned listing, including stale ones.
pub fn listing_started(core: u64, generation: u64) {
    LISTINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(core)
        .and_modify(|entry| entry.0 = generation)
        .or_insert((generation, None));
}

/// Last spawned generation; a mismatch retries after any older listing exits.
pub fn listing_generation(core: u64) -> Option<u64> {
    LISTINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&core)
        .map(|entry| entry.0)
}

/// Apply a successful completion only when its retention generation is still current.
pub fn listing_applied(core: u64, generation: u64) {
    let _status = STATUS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if generation == relist_gen() {
        LISTINGS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(core)
            .and_modify(|entry| entry.1 = Some(generation))
            .or_insert((generation, Some(generation)));
    }
}

/// Whether every required core completed a listing for the still-current generation.
pub fn all_listed(cores: &[u64], generation: u64) -> bool {
    let _status = STATUS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let listings = LISTINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    generation == relist_gen()
        && cores.iter().all(|core| {
            listings
                .get(core)
                .is_some_and(|entry| entry.1 == Some(generation))
        })
}

/// Consume the request to purge tape after a narrower retention choice.
pub fn take_purge_wanted() -> bool {
    PURGE_WANTED.swap(false, Ordering::Relaxed)
}

/// Earliest catch-up timestamp allowed by retention; forever leaves venue availability to fetching.
pub fn edge_ms(window: &LiveWindow, now_ms: i64) -> i64 {
    window.retention_edge_ms(now_ms).unwrap_or(i64::MIN)
}

/// Invalidate settled source decisions when the effective tape window changes.
pub fn window_changed() {
    let _status = STATUS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    SWITCH_GEN.fetch_add(1, Ordering::Relaxed);
}

/// Read one coherent generation and its choices under the shared status mutex.
pub(super) fn switches() -> (u64, bool, bool) {
    let _status = STATUS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    (
        SWITCH_GEN.load(Ordering::Relaxed),
        AUTO.load(Ordering::Relaxed),
        ARCHIVES.load(Ordering::Relaxed),
    )
}

/// Read the latest progress snapshot without touching either tape database.
pub fn status(window: &LiveWindow) -> TapeCatchup {
    let snapshot = STATUS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut status = snapshot.clone();
    status.auto = Some(AUTO.load(Ordering::Relaxed));
    status.archives = Some(ARCHIVES.load(Ordering::Relaxed));
    status.max_age_days = Some(window.max_age_days());
    status.record_emulator = Some(record_emulator());
    status.tuner_only = Some(tuner_only());
    status.min_tail_s = Some(window.min_tail_s());
    status.tail_final = Some(tail_final());
    status
}

/// Count a session-latched unknown coin without creating an unresolved recorder job.
pub fn note_no_route() {
    let mut status = STATUS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    status.no_route = status.no_route.saturating_add(1);
}

/// Reinstate a purge request while an earlier retention pass is still active.
pub(super) fn request_purge() {
    PURGE_WANTED.store(true, Ordering::Relaxed);
}

/// Check whether another maintenance pass was requested before publishing completion.
pub(super) fn purge_wanted() -> bool {
    PURGE_WANTED.load(Ordering::Relaxed)
}

/// Replace enablement for an isolated host test and return its previous value.
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub fn swap_enabled_for_test(enabled: bool) -> bool {
    ENABLED.swap(enabled, Ordering::Relaxed)
}

/// Save the listing barrier across an isolated host test.
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub fn required_cores_for_test() -> Option<Vec<u64>> {
    REQUIRED_CORES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Restore the listing barrier after an isolated host test.
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub fn restore_required_cores_for_test(cores: Option<Vec<u64>>) {
    *REQUIRED_CORES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = cores;
}

/// Save a pending purge across an isolated host test.
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub fn purge_wanted_for_test() -> bool {
    purge_wanted()
}

/// Restore an earlier purge request after an isolated host test.
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub fn restore_purge_wanted_for_test(wanted: bool) {
    PURGE_WANTED.store(wanted, Ordering::Relaxed);
}

/// Read the coherent switch generation for the host's reload fixtures.
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub fn generation_for_test() -> u64 {
    switches().0
}

/// Restore the progress fields after an isolated host retention fixture.
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub fn restore_progress_for_test(progress: TapeCatchup) {
    TAIL_FINAL.store(progress.tail_final.unwrap_or_default(), Ordering::Relaxed);
    *STATUS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = progress;
}
