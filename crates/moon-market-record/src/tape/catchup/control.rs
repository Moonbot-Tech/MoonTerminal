//! Instance-owned recovery and retention switches, listing generations and progress.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use super::CatchupTrade;
use crate::settings::LiveWindow;
use crate::wire::TapeCatchup;

/// Earliest catch-up timestamp allowed by retention; forever leaves venue availability to fetching.
pub fn edge_ms(window: &LiveWindow, now_ms: i64) -> i64 {
    window.retention_edge_ms(now_ms).unwrap_or(i64::MIN)
}

/// Shared settings and progress of one recorder, visible to its scheduler and host.
pub struct Control {
    pub(super) enabled: AtomicBool,
    auto: AtomicBool,
    archives: AtomicBool,
    pub(super) record_emu: AtomicBool,
    pub(super) tuner_only: AtomicBool,
    pub(super) purge_wanted: AtomicBool,
    relist_gen: AtomicU64,
    listings: Mutex<std::collections::BTreeMap<u64, (u64, Option<u64>)>>,
    switch_gen: AtomicU64,
    pub(super) tail_final: AtomicU32,
    pub(super) required_cores: Mutex<Option<Vec<u64>>>,
    pub(super) status: Mutex<TapeCatchup>,
    phase: std::sync::atomic::AtomicU8,
    pub pacing: super::pacing::Pacing,
}

impl Default for Control {
    /// Start with the same retention and recovery defaults as the host.
    fn default() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            auto: AtomicBool::new(true),
            archives: AtomicBool::new(true),
            record_emu: AtomicBool::new(true),
            tuner_only: AtomicBool::new(false),
            purge_wanted: AtomicBool::new(false),
            relist_gen: AtomicU64::new(0),
            listings: Mutex::new(std::collections::BTreeMap::new()),
            switch_gen: AtomicU64::new(0),
            tail_final: AtomicU32::new(0),
            required_cores: Mutex::new(None),
            status: Mutex::new(TapeCatchup::default()),
            phase: std::sync::atomic::AtomicU8::new(0),
            pacing: super::pacing::Pacing::default(),
        }
    }
}

impl Control {
    /// Publish this recorder's retention phase for its host's resource line.
    pub fn publish_phase(&self, code: u8) {
        self.phase.store(code, Ordering::Relaxed);
    }

    /// Retention phase in progress, if any.
    pub fn phase_name(&self) -> Option<&'static str> {
        crate::tape::retention::phase_name(self.phase.load(Ordering::Relaxed))
    }

    /// Final incomplete tails in the recorder's current settings generation, for station status.
    pub fn tail_final(&self) -> u32 {
        self.tail_final.load(Ordering::Relaxed)
    }

    /// Refresh the sessions whose reports can protect shared tape.
    pub fn require_listings(&self, cores: Vec<u64>) {
        *self
            .required_cores
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(cores);
    }

    /// Conservative global barrier: unresolved reports can protect any shared market.
    pub fn listings_complete(&self, generation: u64) -> bool {
        let cores = self
            .required_cores
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        cores.is_some_and(|cores| self.all_listed(&cores, generation))
    }

    /// Required cores whose listing has not completed for `generation` — what the station log names
    /// when retention gives up waiting, since that barrier decides whether a pass deletes anything.
    /// `None` while the session has not published its cores yet, which holds the barrier as well.
    pub fn unlisted(&self, generation: u64) -> Option<Vec<u64>> {
        let cores = self
            .required_cores
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()?;
        let listings = self
            .listings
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

    /// Enable recovery for the station without changing the terminal's recording settings.
    pub fn enable(&self) {
        self.enabled.store(true, Ordering::Relaxed);
    }

    /// Whether this host opted into closed-trade recovery.
    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Apply reloadable switches atomically with respect to status readers and recorder snapshots.
    ///
    /// These switches have process-wide scope with one recorder per process, as enforced by the
    /// headless facade guard and the application's singleton recorder.
    pub fn set_switches(&self, auto: bool, archives: bool) {
        let _status = self
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let changed = self.auto.swap(auto, Ordering::Relaxed) != auto;
        let changed = (self.archives.swap(archives, Ordering::Relaxed) != archives) || changed;
        if changed {
            self.switch_gen.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Apply retention choices coherently and request a purge only when retention narrows.
    pub fn set_keep(&self, window: &LiveWindow, max_age_days: u16, record_emulator: bool) {
        let _status = self
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let max_age_days = crate::wire::clamp_max_age_days(max_age_days);
        let old_days = window.swap_max_age_days(max_age_days);
        let old_emulator = self.record_emu.swap(record_emulator, Ordering::Relaxed);
        if old_days != max_age_days || old_emulator != record_emulator {
            self.switch_gen.fetch_add(1, Ordering::Relaxed);
            self.relist_gen.fetch_add(1, Ordering::Relaxed);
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
            self.purge_wanted.store(true, Ordering::Relaxed);
        }
    }

    /// Whether emulator trades should contribute recorded tape.
    pub fn record_emulator(&self) -> bool {
        self.record_emu.load(Ordering::Relaxed)
    }

    /// Apply the "keep tape only for trades the tuner can use" choice like a retention change:
    /// switching it on re-lists the cores and requests the same purge a narrowing retention write
    /// does; switching it off deletes nothing and returns the skipped trades to the queue.
    ///
    /// Args:
    ///     on: Whether catch-up and retention keep only tuner-usable trades.
    pub fn set_tuner_only(&self, on: bool) {
        let _status = self
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let old = self.tuner_only.swap(on, Ordering::Relaxed);
        if old != on {
            self.switch_gen.fetch_add(1, Ordering::Relaxed);
            self.relist_gen.fetch_add(1, Ordering::Relaxed);
        }
        if !old && on {
            self.purge_wanted.store(true, Ordering::Relaxed);
        }
    }

    /// Whether only trades the tuner can replay keep and fetch tape.
    pub fn tuner_only(&self) -> bool {
        self.tuner_only.load(Ordering::Relaxed)
    }

    /// Whether the current choices leave `trade` out of catch-up: an emulator trade while emulator
    /// recording is off, or a trade the tuner cannot replay while only tuner-usable trades are kept.
    ///
    /// Args:
    ///     trade: A listed closed trade.
    ///
    /// Returns:
    ///     `true` when the trade must not enter the fetch queue.
    pub fn skipped(&self, trade: &CatchupTrade) -> bool {
        (trade.emulator && !self.record_emulator()) || (!trade.tunable && self.tuner_only())
    }

    /// Generation of trade listings requested by retention changes.
    pub fn relist_gen(&self) -> u64 {
        self.relist_gen.load(Ordering::Relaxed)
    }

    /// Remember the generation captured by a successfully spawned listing, including stale ones.
    pub fn listing_started(&self, core: u64, generation: u64) {
        self.listings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(core)
            .and_modify(|entry| entry.0 = generation)
            .or_insert((generation, None));
    }

    /// Last spawned generation; a mismatch retries after any older listing exits.
    pub fn listing_generation(&self, core: u64) -> Option<u64> {
        self.listings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&core)
            .map(|entry| entry.0)
    }

    /// Apply a successful completion only when its retention generation is still current.
    pub fn listing_applied(&self, core: u64, generation: u64) {
        let _status = self
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if generation == self.relist_gen() {
            self.listings
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(core)
                .and_modify(|entry| entry.1 = Some(generation))
                .or_insert((generation, Some(generation)));
        }
    }

    /// Whether every required core completed a listing for the still-current generation.
    pub fn all_listed(&self, cores: &[u64], generation: u64) -> bool {
        let _status = self
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let listings = self
            .listings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        generation == self.relist_gen()
            && cores.iter().all(|core| {
                listings
                    .get(core)
                    .is_some_and(|entry| entry.1 == Some(generation))
            })
    }

    /// Consume the request to purge tape after a narrower retention choice.
    pub fn take_purge_wanted(&self) -> bool {
        self.purge_wanted.swap(false, Ordering::Relaxed)
    }

    /// Invalidate settled source decisions when the effective tape window changes.
    pub fn window_changed(&self) {
        let _status = self
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.switch_gen.fetch_add(1, Ordering::Relaxed);
    }

    /// Read one coherent generation and its choices under the shared status mutex.
    pub(super) fn switches(&self) -> (u64, bool, bool) {
        let _status = self
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (
            self.switch_gen.load(Ordering::Relaxed),
            self.auto.load(Ordering::Relaxed),
            self.archives.load(Ordering::Relaxed),
        )
    }

    /// Read the latest progress snapshot without touching either tape database.
    pub fn status(&self, window: &LiveWindow) -> TapeCatchup {
        let snapshot = self
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut status = snapshot.clone();
        status.auto = Some(self.auto.load(Ordering::Relaxed));
        status.archives = Some(self.archives.load(Ordering::Relaxed));
        status.max_age_days = Some(window.max_age_days());
        status.record_emulator = Some(self.record_emulator());
        status.tuner_only = Some(self.tuner_only());
        status.min_tail_s = Some(window.min_tail_s());
        status.tail_final = Some(self.tail_final());
        status
    }

    /// Count a session-latched unknown coin without creating an unresolved recorder job.
    pub fn note_no_route(&self) {
        let mut status = self
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        status.no_route = status.no_route.saturating_add(1);
    }

    /// Reinstate a purge request while an earlier retention pass is still active.
    pub(super) fn request_purge(&self) {
        self.purge_wanted.store(true, Ordering::Relaxed);
    }

    /// Check whether another maintenance pass was requested before publishing completion.
    pub(super) fn purge_wanted(&self) -> bool {
        self.purge_wanted.load(Ordering::Relaxed)
    }

    /// Replace enablement for an isolated host test and return its previous value.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn swap_enabled_for_test(&self, enabled: bool) -> bool {
        self.enabled.swap(enabled, Ordering::Relaxed)
    }

    /// Save the listing barrier across an isolated host test.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn required_cores_for_test(&self) -> Option<Vec<u64>> {
        self.required_cores
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Restore the listing barrier after an isolated host test.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn restore_required_cores_for_test(&self, cores: Option<Vec<u64>>) {
        *self
            .required_cores
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = cores;
    }

    /// Save a pending purge across an isolated host test.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn purge_wanted_for_test(&self) -> bool {
        self.purge_wanted()
    }

    /// Restore an earlier purge request after an isolated host test.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn restore_purge_wanted_for_test(&self, wanted: bool) {
        self.purge_wanted.store(wanted, Ordering::Relaxed);
    }

    /// Read the coherent switch generation for the host's reload fixtures.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn generation_for_test(&self) -> u64 {
        self.switches().0
    }

    /// Restore the progress fields after an isolated host retention fixture.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn restore_progress_for_test(&self, progress: TapeCatchup) {
        self.tail_final
            .store(progress.tail_final.unwrap_or_default(), Ordering::Relaxed);
        *self
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = progress;
    }
}
