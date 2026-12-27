//! Drive the same state machine with a local window, cache and injected transports.

use super::*;

pub(super) static CONTROL: LazyLock<Arc<Control>> = LazyLock::new(|| Arc::new(Control::default()));

static WINDOW: LazyLock<LiveWindow> = LazyLock::new(|| {
    LiveWindow::new(600, 60, 30, crate::wire::DEFAULT_MAX_AGE_DAYS, || {
        CONTROL.window_changed()
    })
});

/// Provide no-op host services so tests cannot reach live storage, feeds, or logs.
pub(super) fn fixture_state() -> RecorderCatchup {
    RecorderCatchup::new(Host {
        window: WINDOW.clone(),
        control: CONTROL.clone(),
        line: |_| {},
        memory_now: String::new,
        apply_price_keep: |_| {},
        db_path: std::path::PathBuf::new,
        start_worker: || None,
    })
}

/// Expose the local window through the same units as the host settings.
pub(super) mod replay {
    use super::WINDOW;

    /// Read the effective lead and margin in milliseconds.
    pub(crate) fn margin_ms() -> i64 {
        WINDOW.margin_ms()
    }
    /// Set an already normalized recording margin.
    pub(crate) fn set_margin_s(value: u32) {
        WINDOW.set_margin_s(value);
    }
    /// Read the effective long-trade threshold in milliseconds.
    pub(crate) fn long_position_ms() -> i64 {
        WINDOW.long_position_ms()
    }
    /// Set an already normalized long-trade threshold.
    pub(crate) fn set_long_position_min(value: u32) {
        WINDOW.set_long_position_min(value);
    }
    /// Read the tail floor in seconds.
    pub(crate) fn min_tail_s() -> u32 {
        WINDOW.min_tail_s()
    }
    /// Update the tail floor through the real invalidation callback.
    pub(crate) fn set_min_tail_s(value: u32) {
        WINDOW.set_min_tail_s(value);
    }
    /// Read the effective recorded tail in milliseconds.
    pub(crate) fn record_tail_ms() -> i64 {
        WINDOW.record_tail_ms()
    }
}

/// Bind recovery and retention settings to the test window.
pub(super) mod catchup {
    use super::*;
    pub(crate) use tape::{Shape, Source, needed};

    /// Read the fixture's current retention horizon.
    pub(crate) fn max_age_days() -> u16 {
        WINDOW.max_age_days()
    }
    /// Read progress with the fixture's current settings.
    pub(crate) fn status() -> crate::wire::TapeCatchup {
        CONTROL.status(&WINDOW)
    }
    /// Apply retention choices through the same switches as the host.
    pub(crate) fn set_keep(days: u16, emulator: bool) {
        CONTROL.set_keep(&WINDOW, days, emulator);
    }

    pub(in crate::tape::catchup::state::tests) fn enable() {
        CONTROL.enable()
    }
    pub(in crate::tape::catchup::state::tests) fn enabled() -> bool {
        CONTROL.enabled()
    }
    pub(in crate::tape::catchup::state::tests) fn listing_applied(core: u64, generation: u64) {
        CONTROL.listing_applied(core, generation)
    }
    pub(in crate::tape::catchup::state::tests) fn listing_started(core: u64, generation: u64) {
        CONTROL.listing_started(core, generation)
    }
    pub(in crate::tape::catchup::state::tests) fn record_emulator() -> bool {
        CONTROL.record_emulator()
    }
    pub(in crate::tape::catchup::state::tests) fn relist_gen() -> u64 {
        CONTROL.relist_gen()
    }
    pub(in crate::tape::catchup::state::tests) fn require_listings(cores: Vec<u64>) {
        CONTROL.require_listings(cores)
    }
    pub(in crate::tape::catchup::state::tests) fn set_switches(auto: bool, archives: bool) {
        CONTROL.set_switches(auto, archives)
    }
    pub(in crate::tape::catchup::state::tests) fn switches() -> (u64, bool, bool) {
        CONTROL.switches()
    }
    pub(in crate::tape::catchup::state::tests) fn tail_final() -> u32 {
        CONTROL.tail_final()
    }
    pub(in crate::tape::catchup::state::tests) fn take_purge_wanted() -> bool {
        CONTROL.take_purge_wanted()
    }
    pub(in crate::tape::catchup::state::tests) fn window_changed() {
        CONTROL.window_changed()
    }

    /// Plan owned fixture rows against the same filters and retention horizon as the scheduler.
    pub(crate) fn plan(
        trades: &[CatchupTrade],
        held: impl Fn(&CatchupTrade) -> Coverage,
        latched: &HashMap<TradeId, Latch>,
        now_ms: i64,
        shape: &Shape,
    ) -> CatchupPlan {
        tape::plan_refs(
            &trades.iter().collect::<Vec<_>>(),
            |trade| Some(held(trade)),
            latched,
            shape,
            PlanningWindow {
                now_ms,
                edge: control::edge_ms(&WINDOW, now_ms),
                archives: true,
            },
            |trade| CONTROL.skipped(trade),
        )
    }
}

/// Supply the injected transport combinations without the application session callback.
pub(super) fn run_job(
    job: &CatchupJob,
    now: i64,
    gate: &gate::ReplayGate,
    rest: executor::FetchRest,
    archive: executor::FetchArchive,
) -> executor::JobOutcome {
    executor::run_job_at(job, now, gate, rest, archive, None)
}

/// Model the host pass with no registered core fetcher.
pub(super) fn run_pass(
    jobs: Vec<CatchupJob>,
    now: impl Fn() -> i64,
    gate: &gate::ReplayGate,
    transports: (executor::FetchRest, executor::FetchArchive),
    already_downloaded: u64,
    run: impl Fn(
        &CatchupJob,
        i64,
        &gate::ReplayGate,
        executor::FetchRest,
        executor::FetchArchive,
    ) -> executor::JobOutcome,
    file: impl FnMut(&CatchupJob, &executor::JobOutcome),
) -> PassResult {
    executor::run_pass_with_core(
        jobs,
        now,
        gate,
        (transports.0, transports.1, None),
        already_downloaded,
        run,
        file,
    )
}

/// Address a fixture core whose answers are supplied by the injected transport.
pub(super) fn test_archive(exchange_key: &str) -> executor::CoreArchive {
    executor::CoreArchive {
        key: crate::ids::ArchiveKey {
            venue: None,
            exchange_key: exchange_key.into(),
        },
        read: Arc::new(|_, _| (None, false)),
    }
}
