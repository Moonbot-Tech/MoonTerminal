use super::*;
use crate::venue::{Brand, MarketKind};

const DAY: i64 = 86_400_000;
const NOW: i64 = 500 * DAY;

/// The unlisted branch must leave Binance futures' REST plan and settlement fields unchanged.
#[test]
fn known_binance_futures_plan_snapshot() {
    let _lock = SWITCH_LOCK.lock().unwrap();
    let row = trade(206, Brand::Binance, MarketKind::Futures, DAY);
    let shape = Shape {
        margin_ms: 0,
        long_ms: DAY,
        tail_ms: 0,
    };
    let plan = plan_with(
        &[row],
        |_| Coverage::none(),
        &HashMap::new(),
        NOW,
        &shape,
        false,
    );
    let snapshot: Vec<_> = plan
        .jobs
        .iter()
        .map(|job| {
            (
                job.trade.id.rec_id,
                format!("{:?}", job.source),
                job.missing
                    .spans()
                    .iter()
                    .map(|&(from, to)| (from - NOW, to - NOW))
                    .collect::<Vec<_>>(),
                job.expires_at_ms - NOW,
                job.tail_start_ms - NOW,
            )
        })
        .collect();
    assert_eq!(
        format!("{snapshot:?}"),
        "[(206, \"Rest(BinanceUsdMAggTrades)\", [(-86460000, -86400000)], 86340000, -86400000)]"
    );
    assert_eq!(
        (
            plan.complete,
            plan.no_route,
            plan.out_of_reach,
            plan.too_fresh
        ),
        (0, 0, 0, 0)
    );
    assert!(
        plan.complete_ids.is_empty()
            && plan.permanent_ids.is_empty()
            && plan.tail_final_ids.is_empty()
    );
}

/// Restricting core recovery to tails would strand recent in-trade gaps on unlisted exchanges.
#[test]
fn unlisted_core_recovers_full_gap_and_finalizes_expired_remainder() {
    let _lock = SWITCH_LOCK.lock().unwrap();
    let hour = 3_600_000;
    let mut row = trade(205, Brand::Binance, MarketKind::Futures, 10 * hour);
    row.venue = None;
    row.exchange = crate::fixture::unlisted::EXCHANGE_KEY.into();
    row.core = Some(test_archive(crate::fixture::unlisted::EXCHANGE_KEY));
    let shape = Shape {
        margin_ms: 0,
        long_ms: 100 * DAY,
        tail_ms: 0,
    };
    let recent = (row.open_ms, row.close_ms);
    let planned = plan(
        &[row.clone()],
        |_| Coverage::none(),
        &HashMap::new(),
        NOW,
        &shape,
    );
    assert_eq!(planned.jobs.len(), 1);
    assert!(matches!(planned.jobs[0].source, Source::Core));
    assert_eq!(planned.jobs[0].missing.spans(), &[recent]);
    let result = executor::run_pass_with_core(
        planned.jobs,
        || NOW,
        &gate::ReplayGate::new(),
        (
            no_rest,
            no_archive,
            Some(std::sync::Arc::new(move |ask| {
                assert_eq!((ask.span.from_ms, ask.span.to_ms), recent);
                (
                    Some(crate::market::source::CoreReplayTicks {
                        ticks: vec![],
                        covered: recent,
                        archive_answered: true,
                    }),
                    false,
                )
            })),
        ),
        0,
        executor::run_job_at,
        |_, _| {},
    );
    assert_eq!(result.finished[0].filed.spans(), &[recent]);

    row.open_ms = NOW - 49 * hour;
    row.close_ms = NOW - hour;
    let split = Shape {
        margin_ms: 1_000,
        long_ms: hour,
        tail_ms: 2_000,
    };
    let focus = needed(&row, &split);
    let recent = *focus.spans().last().unwrap();
    let mixed = plan(
        &[row.clone()],
        |_| Coverage::none(),
        &HashMap::new(),
        NOW,
        &split,
    );
    assert_eq!(mixed.jobs.len(), 1);
    assert_eq!(mixed.jobs[0].missing, focus);
    assert!(
        mixed.permanent_ids.is_empty(),
        "the recent gap must finish before latching the row"
    );
    let expired = plan(
        &[row.clone()],
        |_| Coverage::one(recent),
        &HashMap::new(),
        NOW,
        &split,
    );
    assert!(expired.jobs.is_empty());
    assert_eq!(expired.permanent_ids, vec![row.id]);
    let latched = HashMap::from([(row.id, Latch::Permanent)]);
    assert!(
        plan(
            &[row.clone()],
            |_| Coverage::one(recent),
            &latched,
            NOW,
            &split
        )
        .jobs
        .is_empty()
    );

    row.close_ms = NOW - 49 * hour;
    row.open_ms = row.close_ms - 60_000;
    let old = plan(
        &[row.clone()],
        |_| Coverage::one((row.open_ms - 1_000, row.close_ms + 1_000)),
        &HashMap::new(),
        NOW,
        &split,
    );
    assert!(old.jobs.is_empty());
    assert_eq!(old.permanent_ids, vec![row.id]);
    assert_eq!(old.tail_final_ids, vec![row.id]);
}

/// A skipped second core ask is a budget deferral rather than a second failed network attempt.
#[test]
fn stopped_core_defers_without_a_failed_attempt() {
    let _lock = SWITCH_LOCK.lock().unwrap();
    let mut first = job(203, Brand::Bybit, MarketKind::Futures);
    first.source = Source::Core;
    first.tail_start_ms = NOW - 100_000;
    first.missing = Coverage::one((NOW - 90_000, NOW - 60_000));
    first.trade.core = Some(test_archive("CORE_A"));
    let mut second = first.clone();
    second.trade.id.rec_id += 1;
    let result = executor::run_pass_with_core(
        vec![first, second],
        || NOW,
        &gate::ReplayGate::new(),
        (
            no_rest,
            no_archive,
            Some(std::sync::Arc::new(|_| (None, false))),
        ),
        0,
        executor::run_job_at,
        |_, _| {},
    );
    assert!(result.finished[0].attempted);
    assert!(!result.finished[1].attempted);
    let fault = result.finished[1].fault.as_ref().unwrap();
    assert_eq!(fault.reason, crate::station_api::CatchupFailReason::Other);
    assert_eq!(fault.detail, "core stopped earlier this pass");
}

/// A span crossing the archive edge must recover its retained suffix instead of dropping it all.
#[test]
fn core_archive_clips_a_span_crossing_retention() {
    let _lock = SWITCH_LOCK.lock().unwrap();
    let edge = NOW - crate::market::source::CORE_ARCHIVE_RETENTION_MS;
    let mut row = job(204, Brand::Bybit, MarketKind::Futures);
    row.source = Source::Core;
    row.trade.venue = None;
    row.tail_start_ms = NOW;
    row.missing = Coverage::one((edge - 100, edge + 100));
    row.trade.core = Some(test_archive(crate::fixture::unlisted::EXCHANGE_KEY));
    let result = executor::run_pass_with_core(
        vec![row],
        || NOW,
        &gate::ReplayGate::new(),
        (
            no_rest,
            no_archive,
            Some(std::sync::Arc::new(move |ask| {
                assert_eq!((ask.span.from_ms, ask.span.to_ms), (edge, edge + 100));
                (
                    Some(crate::market::source::CoreReplayTicks {
                        ticks: vec![],
                        covered: (ask.span.from_ms, ask.span.to_ms),
                        archive_answered: true,
                    }),
                    false,
                )
            })),
        ),
        0,
        executor::run_job_at,
        |_, _| {},
    );
    assert_eq!(result.finished[0].filed.spans(), &[(edge, edge + 100)]);
}

/// A dead core must cost one ask per pass, and its outage must preserve a venue's permanent refusal.
#[test]
fn core_outage_stops_repeated_asks_and_preserves_permanent_refusal() {
    let _lock = SWITCH_LOCK.lock().unwrap();
    let mut row = job(201, Brand::Gate, MarketKind::Spot);
    row.tail_start_ms = NOW - 100_000;
    row.missing = Coverage::one((NOW - 90_000, NOW - 60_000));
    row.trade.core = Some(test_archive("CORE_A"));
    let calls = std::sync::Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let mut second = row.clone();
    second.trade.id.rec_id += 1;
    let result = executor::run_pass_with_core(
        vec![row, second],
        || NOW,
        &gate::ReplayGate::new(),
        (
            no_rest,
            no_archive,
            Some(std::sync::Arc::new(move |_| {
                counted.fetch_add(1, Ordering::Relaxed);
                (None, false)
            })),
        ),
        0,
        |_, _, _, _, _| {
            let mut outcome = executor::JobOutcome::default();
            outcome.failure = Some(executor::Failure::Permanent);
            outcome.fault = Some(executor::Fault {
                reason: crate::station_api::CatchupFailReason::Http,
                detail: "synthetic venue refusal".into(),
            });
            outcome
        },
        |_, _| {},
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    for finished in result.finished {
        assert_eq!(finished.failure, Some(executor::Failure::Permanent));
        assert_eq!(finished.fault.unwrap().detail, "synthetic venue refusal");
    }
}

/// Answering cores must still obey the pass cap so disjoint spans cannot monopolize backfill.
#[test]
fn core_archive_asks_are_capped_per_pass() {
    let _lock = SWITCH_LOCK.lock().unwrap();
    let mut row = job(202, Brand::Bybit, MarketKind::Futures);
    row.source = Source::Core;
    row.tail_start_ms = NOW - 100_000;
    row.missing = Coverage::one((NOW - 90_000, NOW - 60_000));
    row.trade.core = Some(test_archive("CORE_A"));
    let calls = std::sync::Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let jobs = (0..41)
        .map(|index| {
            let mut next = row.clone();
            next.trade.id.rec_id += index;
            next
        })
        .collect();
    let result = executor::run_pass_with_core(
        jobs,
        || NOW,
        &gate::ReplayGate::new(),
        (
            no_rest,
            no_archive,
            Some(std::sync::Arc::new(move |ask| {
                counted.fetch_add(1, Ordering::Relaxed);
                (
                    Some(crate::market::source::CoreReplayTicks {
                        ticks: vec![],
                        covered: (ask.span.from_ms, ask.span.to_ms),
                        archive_answered: true,
                    }),
                    false,
                )
            })),
        ),
        0,
        executor::run_job_at,
        |_, _| {},
    );
    assert_eq!(calls.load(Ordering::Relaxed), 40);
    assert!(result.finished[..40].iter().all(|f| f.failure.is_none()));
    assert_eq!(result.finished[40].failure, Some(executor::Failure::Retry));
    assert!(!result.finished[40].attempted);
    assert_eq!(
        result.finished[40].fault.as_ref().unwrap().reason,
        crate::station_api::CatchupFailReason::Other
    );
    assert_eq!(
        result.finished[40].fault.as_ref().unwrap().detail,
        "core asks budget spent this pass"
    );
}

/// A core-only short tail must use the core only inside retention and preserve failed reads.
#[test]
fn core_archive_tail_respects_retention_coverage_and_venue_priority() {
    use crate::market::source::CoreReplayTicks;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let _lock = SWITCH_LOCK.lock().unwrap();
    let shape = Shape {
        margin_ms: 30_000,
        long_ms: DAY,
        tail_ms: 60_000,
    };
    let mut row = trade(99, Brand::Bybit, MarketKind::Futures, DAY);
    row.venue = None;
    row.core = Some(test_archive(&row.exchange));
    let held = Coverage::one((row.open_ms - 30_000, row.close_ms + 30_000));
    let planned = plan(
        &[row.clone()],
        |_| held.clone(),
        &HashMap::new(),
        NOW,
        &shape,
    );
    assert_eq!(planned.jobs.len(), 1);
    assert!(planned.permanent_ids.is_empty());
    assert_eq!(planned.no_route, 0);
    assert!(planned.tail_final_ids.is_empty());
    let gap = plan(
        &[row.clone()],
        |_| Coverage::none(),
        &HashMap::new(),
        NOW,
        &shape,
    );
    assert_eq!(gap.jobs.len(), 1);
    assert!(matches!(gap.jobs[0].source, Source::Core));
    assert_eq!(gap.no_route, 0);
    assert!(gap.permanent_ids.is_empty());
    assert!(gap.tail_final_ids.is_empty());
    let mut without_core = row.clone();
    without_core.core = None;
    let no_source = plan(
        &[without_core],
        |_| held.clone(),
        &HashMap::new(),
        NOW,
        &shape,
    );
    assert_eq!(no_source.permanent_ids, vec![row.id]);
    assert_eq!(no_source.tail_final_ids, vec![row.id]);
    let job = planned.jobs[0].clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let core: executor::CoreSpanFetch = Arc::new(move |ask| {
        counted.fetch_add(1, Ordering::Relaxed);
        (
            Some(CoreReplayTicks {
                ticks: vec![],
                covered: (ask.span.from_ms, ask.span.to_ms),
                archive_answered: true,
            }),
            false,
        )
    });
    let mut filed = Coverage::none();
    let result = executor::run_pass_with_core(
        vec![job.clone()],
        || NOW,
        &gate::ReplayGate::new(),
        (good_rest, no_archive, Some(core.clone())),
        0,
        executor::run_job_at,
        |_, answer| {
            for &span in answer.file.spans() {
                filed.add(span);
            }
        },
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert!(
        filed.covers(&job.missing),
        "quiet exhaustive core tape must be filed"
    );
    assert_eq!(result.finished[0].failure, None);
    let failed = executor::run_pass_with_core(
        vec![job.clone()],
        || NOW,
        &gate::ReplayGate::new(),
        (good_rest, no_archive, Some(Arc::new(|_| (None, false)))),
        0,
        executor::run_job_at,
        |_, _| {},
    );
    assert_eq!(failed.finished[0].failure, Some(executor::Failure::Retry));
    assert!(failed.finished[0].fault.is_some());

    // A tail ending one millisecond outside the core's reach must finalise without a read.
    let mut old = row.clone();
    old.close_ms = NOW - crate::market::source::CORE_ARCHIVE_RETENTION_MS - 60_001;
    old.open_ms = old.close_ms - 60_000;
    let old_held = Coverage::one((old.open_ms - 30_000, old.close_ms + 30_000));
    let expired = plan(
        &[old.clone()],
        |_| old_held.clone(),
        &HashMap::new(),
        NOW,
        &shape,
    );
    assert!(expired.jobs.is_empty());
    assert_eq!(expired.tail_final_ids, vec![old.id]);
    let mut expired_job = job.clone();
    let edge = NOW - crate::market::source::CORE_ARCHIVE_RETENTION_MS;
    expired_job.tail_start_ms = edge - 60_000;
    expired_job.missing = Coverage::one((edge - 60_000, edge - 1));
    executor::run_pass_with_core(
        vec![expired_job],
        || NOW,
        &gate::ReplayGate::new(),
        (good_rest, no_archive, Some(core.clone())),
        0,
        executor::run_job_at,
        |_, _| {},
    );
    assert_eq!(
        calls.load(Ordering::Relaxed),
        1,
        "expired jobs make zero core asks"
    );
    let mut crossing_job = job.clone();
    let edge = NOW - crate::market::source::CORE_ARCHIVE_RETENTION_MS;
    crossing_job.tail_start_ms = edge - 2;
    crossing_job.missing = Coverage::one((edge - 1, edge + 30_000));
    executor::run_pass_with_core(
        vec![crossing_job],
        || NOW,
        &gate::ReplayGate::new(),
        (good_rest, no_archive, Some(core.clone())),
        0,
        executor::run_job_at,
        |_, _| {},
    );
    assert_eq!(
        calls.load(Ordering::Relaxed),
        2,
        "the retained suffix is still asked"
    );
    old.close_ms += 1;
    old.open_ms += 1;
    let edge_held = Coverage::one((old.open_ms - 30_000, old.close_ms + 30_000));
    assert_eq!(
        plan(&[old], |_| edge_held.clone(), &HashMap::new(), NOW, &shape)
            .jobs
            .len(),
        1
    );

    let mut venue_job = job.clone();
    venue_job.source = Source::Rest(
        venue_caps::trade_route(crate::venue::Venue {
            brand: Brand::Gate,
            kind: MarketKind::Spot,
        })
        .unwrap(),
    );
    executor::run_pass_with_core(
        vec![venue_job],
        || NOW,
        &gate::ReplayGate::new(),
        (good_rest, no_archive, Some(core)),
        0,
        executor::run_job_at,
        |_, _| {},
    );
    assert_eq!(calls.load(Ordering::Relaxed), 2, "venue coverage must win");
}

/// Filing a core's print hull as exhaustive would hide the still-uncovered quiet tail edge.
#[test]
fn core_archive_tail_files_only_reported_coverage() {
    let _lock = SWITCH_LOCK.lock().unwrap();
    let mut job = job(100, Brand::Bybit, MarketKind::Futures);
    job.source = Source::Core;
    job.tail_start_ms = NOW - 100_000;
    job.missing = Coverage::one((NOW - 90_000, NOW - 60_000));
    job.trade.core = Some(test_archive("synthetic"));
    let result = executor::run_pass_with_core(
        vec![job],
        || NOW,
        &gate::ReplayGate::new(),
        (
            good_rest,
            no_archive,
            Some(std::sync::Arc::new(|_| {
                (
                    Some(crate::market::source::CoreReplayTicks {
                        ticks: vec![tick(NOW - 80_000)],
                        covered: (NOW - 85_000, NOW - 70_000),
                        archive_answered: true,
                    }),
                    false,
                )
            })),
        ),
        0,
        executor::run_job_at,
        |_, _| {},
    );
    assert_eq!(
        result.finished[0].filed.spans(),
        &[(NOW - 85_000, NOW - 70_000)]
    );
}

/// A retained margin-only deal must backfill the extra floor from daily archives beyond REST.
#[test]
fn short_retained_tail_is_backfilled_and_fresh_tail_waits() {
    let _lock = SWITCH_LOCK.lock().unwrap();
    let shape = Shape {
        margin_ms: 30_000,
        long_ms: DAY,
        tail_ms: 60_000,
    };
    let row = trade(91, Brand::Bybit, MarketKind::Futures, 40 * DAY);
    let held = Coverage::one((row.open_ms - 30_000, row.close_ms + 30_000));
    let batch = plan(
        std::slice::from_ref(&row),
        |_| held.clone(),
        &HashMap::new(),
        NOW,
        &shape,
    );
    assert_eq!(batch.jobs.len(), 1);
    assert_eq!(
        batch.jobs[0].missing.spans(),
        &[(row.close_ms + 30_001, row.close_ms + 60_000)]
    );
    assert!(executor::needs_archive(&batch.jobs[0], NOW));
    let deadline = row.close_ms + 60_000 + crate::market::tape_recorder::plan::GIVE_UP_MS;
    assert_eq!(
        plan(
            std::slice::from_ref(&row),
            |_| held.clone(),
            &HashMap::new(),
            deadline - 1,
            &shape
        )
        .too_fresh,
        1
    );
    assert_eq!(
        plan(&[row], |_| held.clone(), &HashMap::new(), deadline, &shape)
            .jobs
            .len(),
        1
    );
}

/// Enlarging the tail must not bypass the emulator or tuner eligibility switches.
#[test]
fn short_tails_still_obey_recording_filters() {
    let _lock = SWITCH_LOCK.lock().unwrap();
    let _restore = RestoreKeep::new();
    set_keep(0, false);
    set_tuner_only(true);
    let mut emulated = trade(92, Brand::Bybit, MarketKind::Futures, DAY);
    emulated.emulator = true;
    let mut untunable = trade(93, Brand::Bybit, MarketKind::Futures, DAY);
    untunable.tunable = false;
    let batch = plan(
        &[emulated, untunable],
        |_| panic!("skipped trade read tape"),
        &HashMap::new(),
        NOW,
        &Shape {
            margin_ms: 30_000,
            long_ms: DAY,
            tail_ms: 60_000,
        },
    );
    assert!(batch.jobs.is_empty());
    assert!(batch.permanent_ids.is_empty());
}

/// Applying an absent retention setting on upgrade must not schedule a destructive purge.
#[test]
fn upgrade_with_absent_key_never_flags_a_purge() {
    let _lock = SWITCH_LOCK.lock().unwrap();
    let _restore = RestoreKeep::new();
    assert_eq!(
        max_age_days(),
        1825,
        "the untouched process default must match an absent setting"
    );
    assert!(!take_purge_wanted());
    let absent: Option<u16> = serde_json::from_value(
        serde_json::json!({})
            .get("max_age_days")
            .cloned()
            .unwrap_or_default(),
    )
    .unwrap();
    set_keep(
        absent.unwrap_or(crate::station_api::DEFAULT_MAX_AGE_DAYS),
        true,
    );
    assert_eq!(max_age_days(), 1825);
    assert!(!take_purge_wanted());
}

/// Serialize recorder tests because switch generations and progress are process-wide.
pub(crate) static SWITCH_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Restore retention settings and the outstanding request when a global-state test exits.
pub(crate) struct RestoreKeep(u16, bool, bool, bool);
impl RestoreKeep {
    /// Capture settings after the caller takes the shared test lock.
    pub(crate) fn new() -> Self {
        Self(
            max_age_days(),
            record_emulator(),
            control().purge_wanted_for_test(),
            tuner_only(),
        )
    }
}
impl Drop for RestoreKeep {
    /// Leave subsequent planner tests on their original horizon even after an assertion fails.
    fn drop(&mut self) {
        set_keep(self.0, self.1);
        set_tuner_only(self.3);
        control().restore_purge_wanted_for_test(self.2);
    }
}

/// Widening retention must not purge data, while either narrowing choice requests a relist.
#[test]
fn set_keep_flags_a_purge_only_when_narrowing() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let _restore = RestoreKeep::new();
    set_keep(0, true);
    take_purge_wanted();
    let generation = relist_gen();
    let switch_generation = control().generation_for_test();
    set_keep(90, true);
    assert!(take_purge_wanted());
    assert!(!take_purge_wanted());
    assert_eq!(relist_gen(), generation + 1);
    assert_eq!(control().generation_for_test(), switch_generation + 1);
    assert_eq!(status().max_age_days, Some(90));
    set_keep(180, true);
    assert!(!take_purge_wanted());
    assert_eq!(relist_gen(), generation + 2);
    set_keep(180, false);
    assert!(take_purge_wanted());
    assert_eq!(relist_gen(), generation + 3);
    assert_eq!(status().record_emulator, Some(false));
    let switch_generation = control().generation_for_test();
    set_keep(180, false);
    assert!(!take_purge_wanted());
    assert_eq!(control().generation_for_test(), switch_generation);
    set_keep(0, true);
    assert!(!take_purge_wanted());
}

/// Catch-up must honor the whole configured retention, including unlimited history.
#[test]
fn edge_ms_follows_the_whole_retention() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let _restore = RestoreKeep::new();
    set_keep(30, true);
    assert_eq!(edge_ms(NOW), NOW - 30 * DAY);
    set_keep(4000, true);
    assert_eq!(max_age_days(), 3650);
    assert_eq!(edge_ms(NOW), NOW - 3650 * DAY);
    set_keep(0, true);
    assert_eq!(edge_ms(NOW), i64::MIN);
    set_keep(0, true);
    take_purge_wanted();
}

/// Switching to forever must never request age deletion, including from a finite limit.
#[test]
fn forever_never_flags_a_purge() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let _restore = RestoreKeep::new();
    set_keep(30, true);
    take_purge_wanted();
    set_keep(0, true);
    assert!(!take_purge_wanted());
    assert_eq!(retention_edge_ms(NOW), None);
    set_keep(0, true);
    assert!(!take_purge_wanted());
    set_keep(0, false);
    assert!(
        take_purge_wanted(),
        "emulator deletion is independent of age"
    );
    set_keep(0, true);
}

/// Five-year retention must admit a two-year-old trade to its daily archive.
#[test]
fn five_years_catches_up_over_the_whole_retention() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let _restore = RestoreKeep::new();
    set_keep(1825, true);
    assert_eq!(retention_edge_ms(NOW), Some(NOW - 1825 * DAY));
    assert!(retention_edge_ms(NOW).unwrap() < NOW - 730 * DAY);
    assert_eq!(edge_ms(NOW), NOW - 1825 * DAY);
    let result = plan(
        &[trade(1, Brand::Bybit, MarketKind::Futures, 730 * DAY)],
        |_| Coverage::none(),
        &HashMap::new(),
        NOW,
        &super::Shape {
            margin_ms: 0,
            long_ms: DAY,
            tail_ms: 0,
        },
    );
    assert_eq!(result.out_of_reach, 0);
    assert_eq!(result.jobs.len(), 1);
    set_keep(0, true);
    take_purge_wanted();
}

/// Purged prefixes must stay outside every future catch-up request, including straddlers.
#[test]
fn catchup_plan_never_reaches_past_max_age() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let _restore = RestoreKeep::new();
    set_keep(30, true);
    let mut straddler = trade(3, Brand::Bybit, MarketKind::Futures, 29 * DAY);
    straddler.open_ms = NOW - 31 * DAY;
    let rows = vec![
        trade(1, Brand::Bybit, MarketKind::Futures, 31 * DAY),
        trade(2, Brand::Bybit, MarketKind::Futures, DAY),
        straddler,
    ];
    let result = plan(
        &rows,
        |_| Coverage::none(),
        &HashMap::new(),
        NOW,
        &super::Shape {
            margin_ms: 0,
            long_ms: 40 * DAY,
            tail_ms: 0,
        },
    );
    assert_eq!(result.out_of_reach, 1);
    assert_eq!(result.jobs.len(), 2);
    let job = result
        .jobs
        .iter()
        .find(|job| job.trade.id.rec_id == 3)
        .unwrap();
    assert_eq!(job.missing.hull(), Some((NOW - 30 * DAY, NOW - 29 * DAY)));
    assert!(result.jobs.iter().all(|job| {
        job.missing
            .spans()
            .iter()
            .all(|span| span.0 >= NOW - 30 * DAY)
    }));
    set_keep(0, true);
    take_purge_wanted();
}

/// Disabled emulator trades must stay known without entering the pending fetch queue.
#[test]
fn catchup_skips_emulator_trades_when_off() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let _restore = RestoreKeep::new();
    let mut emulated = trade(1, Brand::Bybit, MarketKind::Futures, DAY);
    emulated.emulator = true;
    set_keep(0, false);
    let result = plan(
        std::slice::from_ref(&emulated),
        |_| panic!("disabled emulator read tape"),
        &HashMap::new(),
        NOW,
        &super::Shape {
            margin_ms: 0,
            long_ms: DAY,
            tail_ms: 0,
        },
    );
    assert!(result.jobs.is_empty());
    let mut state = new_recorder_catchup();
    state.submit(vec![emulated]);
    assert_eq!(state.sizes().0, 1);
    assert_eq!(status().pending, 0);
    assert!(
        state
            .prepare(
                |_| Coverage::none(),
                NOW,
                &super::Shape {
                    margin_ms: 0,
                    long_ms: DAY,
                    tail_ms: 0
                },
                true
            )
            .jobs
            .is_empty()
    );
    set_keep(0, true);
    state.submit(Vec::new());
    assert_eq!(
        state
            .prepare(
                |_| Coverage::none(),
                NOW,
                &super::Shape {
                    margin_ms: 0,
                    long_ms: DAY,
                    tail_ms: 0
                },
                true
            )
            .jobs
            .len(),
        1
    );
    take_purge_wanted();
}

/// With "only trades the tuner can use" off, a trade without millisecond stamps is planned
/// exactly like any other; switched on, it stays known but never queues, while a stamped trade
/// still does. A planner that ignored the switch would keep fetching ~100k useless trades a year;
/// one that applied it while off would silently stop recording old trades for every station.
#[test]
fn catchup_skips_untunable_trades_only_when_tuner_only_is_on() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let _restore = RestoreKeep::new();
    set_keep(0, true);
    set_tuner_only(false);
    let stamped = trade(1, Brand::Bybit, MarketKind::Futures, DAY);
    let mut unstamped = trade(2, Brand::Bybit, MarketKind::Futures, DAY);
    unstamped.tunable = false;
    let both = [stamped.clone(), unstamped.clone()];
    let queued = |plan: &CatchupPlan| {
        let mut ids: Vec<_> = plan.jobs.iter().map(|job| job.trade.id.rec_id).collect();
        ids.sort_unstable();
        ids
    };
    let off = plan(
        &both,
        |_| Coverage::none(),
        &HashMap::new(),
        NOW,
        &super::Shape {
            margin_ms: 0,
            long_ms: DAY,
            tail_ms: 0,
        },
    );
    assert_eq!(
        queued(&off),
        vec![1, 2],
        "off: every trade is fetched as before"
    );

    set_tuner_only(true);
    assert!(
        take_purge_wanted(),
        "switching on requests the retention purge"
    );
    let on = plan(
        &both,
        |_| Coverage::none(),
        &HashMap::new(),
        NOW,
        &super::Shape {
            margin_ms: 0,
            long_ms: DAY,
            tail_ms: 0,
        },
    );
    assert_eq!(
        queued(&on),
        vec![1],
        "on: only the stamped trade is fetched"
    );

    let mut state = new_recorder_catchup();
    state.submit(both.to_vec());
    assert!(
        state.knows(unstamped.id),
        "a skipped trade still protects its tape"
    );
    assert_eq!(status().pending, 1);
    assert_eq!(
        queued(&state.prepare(
            |_| Coverage::none(),
            NOW,
            &super::Shape {
                margin_ms: 0,
                long_ms: DAY,
                tail_ms: 0
            },
            true
        )),
        vec![1]
    );

    set_tuner_only(false);
    assert!(!take_purge_wanted(), "switching off deletes nothing");
    state.submit(Vec::new());
    assert_eq!(
        queued(&state.prepare(
            |_| Coverage::none(),
            NOW,
            &super::Shape {
                margin_ms: 0,
                long_ms: DAY,
                tail_ms: 0
            },
            true
        )),
        vec![1, 2],
        "off again: the skipped trade returns to the queue"
    );
    assert_eq!(status().tuner_only, Some(false));
}

/// A completed old listing must not satisfy either reload that overtook it.
#[test]
fn two_reloads_during_one_listing_count_only_the_last() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let _restore = RestoreKeep::new();
    let core = 9_000_001;
    set_keep(0, true);
    let old = relist_gen();
    listing_started(core, old);
    set_keep(90, true);
    let middle = relist_gen();
    set_keep(30, true);
    let current = relist_gen();
    listing_applied(core, old);
    listing_applied(core, middle);
    assert!(!all_listed(&[core], current));
    assert_ne!(listing_generation(core), Some(current));
    listing_started(core, current);
    listing_applied(core, current);
    assert!(all_listed(&[core], current));
    assert!(!all_listed(&[core], middle));
    assert!(!all_listed(&[core, core + 1], current));
    set_keep(0, true);
    take_purge_wanted();
}

/// A successfully enumerated empty report must close the barrier like a nonempty report.
#[test]
fn an_empty_listing_settles_the_barrier_at_once() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let core = 9_000_011;
    let generation = relist_gen();
    assert!(!all_listed(&[core], generation));
    listing_started(core, generation);
    listing_applied(core, generation);
    assert!(all_listed(&[core], generation));
    assert_eq!(listing_generation(core), Some(generation));
}

/// Synthetic closed positions share no production core or market identity.
fn trade(id: i64, brand: Brand, kind: MarketKind, age_ms: i64) -> CatchupTrade {
    let close_ms = NOW - age_ms;
    CatchupTrade {
        id: TradeId {
            core: 7,
            rec_id: id,
        },
        exchange: "synthetic".into(),
        market: "SYNUSDT".into(),
        venue: Some(Venue { brand, kind }),
        open_ms: close_ms - 60_000,
        core: None,
        close_ms,
        emulator: false,
        tunable: true,
    }
}

/// Prioritizing recent tape would lose the REST-only window nearest its retention deadline.
#[test]
fn expiring_rest_is_first_and_archive_backed_last() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let trades = vec![
        trade(1, Brand::Bybit, MarketKind::Futures, 5 * DAY),
        trade(2, Brand::Gate, MarketKind::Spot, DAY),
        trade(3, Brand::Gate, MarketKind::Spot, 28 * DAY),
    ];
    let planned = plan(
        &trades,
        |_| Coverage::none(),
        &HashMap::new(),
        NOW,
        &super::Shape {
            margin_ms: 0,
            long_ms: DAY,
            tail_ms: 0,
        },
    );
    assert_eq!(
        planned
            .jobs
            .iter()
            .map(|job| job.trade.id.rec_id)
            .collect::<Vec<_>>(),
        vec![3, 2, 1]
    );
    assert_eq!(planned.jobs[0].expires_at_ms, trades[2].open_ms + 29 * DAY);
}

/// Coverage must subtract held islands rather than refetching the trade's entire hull.
#[test]
fn held_complete_and_holed_windows_are_distinguished() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let row = trade(1, Brand::Gate, MarketKind::Spot, DAY);
    let whole = needed(
        &row,
        &super::Shape {
            margin_ms: 1000,
            long_ms: DAY,
            tail_ms: 1000,
        },
    );
    let planned = plan(
        std::slice::from_ref(&row),
        |_| whole.clone(),
        &HashMap::new(),
        NOW,
        &super::Shape {
            margin_ms: 1000,
            long_ms: DAY,
            tail_ms: 1000,
        },
    );
    assert_eq!(planned.complete, 1);
    assert!(planned.jobs.is_empty());
    let held = Coverage::from_spans([
        (row.open_ms - 1000, row.open_ms + 9999),
        (row.open_ms + 20000, row.close_ms + 1000),
    ]);
    let planned = plan(
        std::slice::from_ref(&row),
        |_| held.clone(),
        &HashMap::new(),
        NOW,
        &super::Shape {
            margin_ms: 1000,
            long_ms: DAY,
            tail_ms: 1000,
        },
    );
    assert_eq!(
        planned.jobs[0].missing,
        Coverage::one((row.open_ms + 10000, row.open_ms + 19999))
    );
}

/// A permanent refusal or an unexpired retry must never become another venue request.
#[test]
fn permanent_and_retry_latches_omit_requests_until_due() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let row = trade(1, Brand::Gate, MarketKind::Spot, DAY);
    for latch in [Latch::Permanent, Latch::RetryAfter(NOW + 1)] {
        let latched = HashMap::from([(row.id, latch)]);
        assert!(
            plan(
                std::slice::from_ref(&row),
                |_| Coverage::none(),
                &latched,
                NOW,
                &super::Shape {
                    margin_ms: 0,
                    long_ms: DAY,
                    tail_ms: 0
                }
            )
            .jobs
            .is_empty()
        );
    }
    let latched = HashMap::from([(row.id, Latch::RetryAfter(NOW))]);
    assert_eq!(
        plan(
            &[row],
            |_| Coverage::none(),
            &latched,
            NOW,
            &super::Shape {
                margin_ms: 0,
                long_ms: DAY,
                tail_ms: 0
            }
        )
        .jobs
        .len(),
        1
    );
}

/// Catch-up must wait until live recording has had its full margin and give-up interval.
#[test]
fn live_tail_waits_without_a_permanent_refusal() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let row = trade(1, Brand::Bybit, MarketKind::Futures, 120_999);
    let planned = plan(
        std::slice::from_ref(&row),
        |_| Coverage::none(),
        &HashMap::new(),
        NOW,
        &super::Shape {
            margin_ms: 1000,
            long_ms: DAY,
            tail_ms: 1000,
        },
    );
    assert_eq!(planned.too_fresh, 1);
    assert_eq!(planned.no_route + planned.out_of_reach, 0);
    assert!(planned.jobs.is_empty());
    assert_eq!(
        plan(
            &[row],
            |_| Coverage::none(),
            &HashMap::new(),
            NOW + 1,
            &super::Shape {
                margin_ms: 1000,
                long_ms: DAY,
                tail_ms: 1000
            }
        )
        .jobs
        .len(),
        1
    );
}

/// The retention bound must admit 400-day archive rows and exclude older expired rows.
#[test]
fn retention_excludes_expired_rows_but_keeps_400_day_archives() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let _restore = RestoreKeep::new();
    set_keep(1825, true);
    let rows = [
        trade(1, Brand::Bybit, MarketKind::Futures, 1826 * DAY),
        trade(2, Brand::Bybit, MarketKind::Futures, 400 * DAY),
    ];
    let planned = plan(
        &rows,
        |_| Coverage::none(),
        &HashMap::new(),
        NOW,
        &super::Shape {
            margin_ms: 0,
            long_ms: DAY,
            tail_ms: 0,
        },
    );
    assert_eq!(planned.out_of_reach, 1);
    assert_eq!(planned.jobs.len(), 1);
    assert_eq!(planned.jobs[0].trade.id, rows[1].id);
}

/// A REST-only trade crossing retention may still recover its reachable exit without old slices.
#[test]
fn rest_retention_crossing_keeps_only_reachable_missing_tape() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let mut row = trade(1, Brand::Gate, MarketKind::Spot, 28 * DAY);
    row.open_ms = NOW - 31 * DAY;
    let planned = plan(
        &[row],
        |_| Coverage::none(),
        &HashMap::new(),
        NOW,
        &super::Shape {
            margin_ms: 0,
            long_ms: 40 * DAY,
            tail_ms: 0,
        },
    );
    assert_eq!(
        planned.jobs[0].missing,
        Coverage::one((
            NOW - 29 * DAY + venue_caps::RETENTION_SAFETY_MS,
            NOW - 28 * DAY
        ))
    );
}

/// A source-less row must be permanently omitted after its first recorder planning pass.
#[test]
fn no_route_is_latched_by_recorder_and_absent_on_resubmit() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let row = trade(1, Brand::Htx, MarketKind::Spot, DAY);
    let mut state = new_recorder_catchup();
    state.submit(vec![row.clone()]);
    let first = state.prepare(
        |_| Coverage::none(),
        NOW,
        &super::Shape {
            margin_ms: 0,
            long_ms: DAY,
            tail_ms: 0,
        },
        true,
    );
    assert_eq!(first.no_route, 1);
    assert!(first.jobs.is_empty());
    state.submit(vec![row]);
    let second = state.prepare(
        |_| panic!("latched row must not ask disk"),
        NOW + DAY,
        &super::Shape {
            margin_ms: 0,
            long_ms: DAY,
            tail_ms: 0,
        },
        true,
    );
    assert_eq!(second.no_route, 0);
    assert!(second.jobs.is_empty());
}

/// Held reachable tape must not make an unfillable old hole count as a completed trade.
#[test]
fn clipped_away_missing_window_is_out_of_reach_and_latched() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let mut row = trade(1, Brand::Gate, MarketKind::Spot, 28 * DAY);
    row.open_ms = NOW - 31 * DAY;
    let earliest = NOW - 29 * DAY + venue_caps::RETENTION_SAFETY_MS;
    let mut state = new_recorder_catchup();
    state.submit(vec![row.clone()]);
    let result = state.prepare(
        |_| Coverage::one((earliest, NOW)),
        NOW,
        &super::Shape {
            margin_ms: 0,
            long_ms: 40 * DAY,
            tail_ms: 0,
        },
        true,
    );
    assert_eq!(result.out_of_reach, 1);
    assert_eq!(result.complete, 0);
    assert!(result.jobs.is_empty());
    state.submit(vec![row]);
    assert!(
        state
            .prepare(
                |_| panic!("permanent window asked disk again"),
                NOW + DAY,
                &super::Shape {
                    margin_ms: 0,
                    long_ms: 40 * DAY,
                    tail_ms: 0
                },
                true
            )
            .jobs
            .is_empty()
    );
}

/// Complete and permanently refused IDs must stop repeated disk reads until retention expires.
#[test]
fn complete_ids_skip_resubmission_and_old_settlements_are_pruned() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let _restore = RestoreKeep::new();
    set_keep(365, true);
    let row = trade(1, Brand::Gate, MarketKind::Spot, DAY);
    let mut state = new_recorder_catchup();
    state.submit(vec![row.clone()]);
    assert_eq!(
        state
            .prepare(
                |trade| needed(
                    trade,
                    &super::Shape {
                        margin_ms: 0,
                        long_ms: DAY,
                        tail_ms: 0
                    }
                ),
                NOW,
                &super::Shape {
                    margin_ms: 0,
                    long_ms: DAY,
                    tail_ms: 0
                },
                true
            )
            .complete,
        1
    );
    state.submit(vec![row.clone()]);
    assert!(
        state
            .prepare(
                |_| panic!("completed ID was re-planned"),
                NOW + DAY,
                &super::Shape {
                    margin_ms: 0,
                    long_ms: DAY,
                    tail_ms: 0
                },
                true
            )
            .jobs
            .is_empty()
    );
    state.prepare(
        |_| panic!("nothing pending"),
        NOW + 366 * DAY,
        &super::Shape {
            margin_ms: 0,
            long_ms: DAY,
            tail_ms: 0,
        },
        true,
    );
    state.submit(vec![row]);
    assert_eq!(
        state
            .prepare(
                |_| panic!("old row asked disk"),
                NOW + 366 * DAY,
                &super::Shape {
                    margin_ms: 0,
                    long_ms: DAY,
                    tail_ms: 0
                },
                true
            )
            .out_of_reach,
        1
    );

    let refused = trade(2, Brand::Htx, MarketKind::Spot, DAY);
    let mut state = new_recorder_catchup();
    state.submit(vec![refused.clone()]);
    assert_eq!(
        state
            .prepare(
                |_| Coverage::none(),
                NOW,
                &super::Shape {
                    margin_ms: 0,
                    long_ms: DAY,
                    tail_ms: 0
                },
                true
            )
            .no_route,
        1
    );
    state.prepare(
        |_| panic!("nothing pending"),
        NOW + 366 * DAY,
        &super::Shape {
            margin_ms: 0,
            long_ms: DAY,
            tail_ms: 0,
        },
        true,
    );
    state.submit(vec![refused]);
    assert_eq!(
        state
            .prepare(
                |_| panic!("old row asked disk"),
                NOW + 366 * DAY,
                &super::Shape {
                    margin_ms: 0,
                    long_ms: DAY,
                    tail_ms: 0
                },
                true
            )
            .out_of_reach,
        1
    );
}

use crate::feed::{Side, Tick};
use crate::market::trade_replay::{archive, gate, rest};
use executor::Failure;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

/// Derive a test job from the real planner so each transport receives its real missing focus.
fn job(id: i64, brand: Brand, kind: MarketKind) -> CatchupJob {
    plan(
        &[trade(id, brand, kind, DAY)],
        |_| Coverage::none(),
        &HashMap::new(),
        NOW,
        &super::Shape {
            margin_ms: 0,
            long_ms: DAY,
            tail_ms: 0,
        },
    )
    .jobs
    .remove(0)
}

/// A synthetic print whose timestamp is independent of coverage calculations.
fn tick(at: i64) -> Tick {
    Tick {
        time_ms: at as f64,
        price: 10.0,
        qty: 2.0,
        side: Side::Buy,
    }
}

/// A complete REST page returns its inclusive endpoints, without network or credentials.
fn good_rest(
    _: TradeRoute,
    _: &str,
    from: i64,
    to: i64,
    _: Option<rest::TradeCursor>,
) -> Result<rest::TradePage, rest::FetchError> {
    rest::publish_exchange_notice(rest::ExchangeNotice::default());
    Ok(rest::TradePage {
        ticks: vec![tick(from), tick(to)],
        next: None,
    })
}

/// Reject one synthetic symbol as malformed while a different job on the same host succeeds.
fn request_fault_rest(
    route: TradeRoute,
    market: &str,
    from: i64,
    to: i64,
    cursor: Option<rest::TradeCursor>,
) -> Result<rest::TradePage, rest::FetchError> {
    if market == "BADUSDT" {
        rest::publish_exchange_notice(rest::ExchangeNotice {
            status: 400,
            ..Default::default()
        });
        Err(rest::FetchError::RequestFault(
            "bitget HTTP 400 40017: invalid bounds".into(),
        ))
    } else {
        good_rest(route, market, from, to, cursor)
    }
}

/// A deterministic rejection must settle one job permanently and let the next same-host job
/// run through the real paginator rather than inherit the refusal curve.
#[test]
fn request_fault_settles_only_its_job_and_next_same_host_proceeds() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let mut bad = job(1, Brand::BitGet, MarketKind::Spot);
    bad.trade.market = "BADUSDT".into();
    let good = job(2, Brand::BitGet, MarketKind::Spot);
    let gate = gate::ReplayGate::new();
    let mut filed = Vec::new();
    let result = executor::run_pass_with(
        vec![bad, good],
        || NOW,
        &gate,
        (request_fault_rest, no_archive),
        0,
        executor::run_job_at,
        |job, outcome| {
            if !outcome.file.is_empty() {
                filed.push(job.trade.id.rec_id);
            }
        },
    );
    assert_eq!(result.finished[0].failure, Some(Failure::Permanent));
    assert_eq!(
        result.finished[0].fault.as_ref().unwrap().reason,
        crate::station_api::CatchupFailReason::RequestFault
    );
    assert!(result.finished[0].attempted);
    assert!(
        result.finished[0]
            .fault
            .as_ref()
            .unwrap()
            .detail
            .contains("request fault: bitget HTTP 400")
    );
    assert!(result.finished[1].attempted);
    assert_eq!(result.finished[1].failure, None);
    assert_eq!(filed, vec![2]);
    assert!(
        gate.claim(
            TradeRoute::BitgetSpotFills.host(),
            std::time::Instant::now()
        )
        .is_ok()
    );
}

/// Unexpected REST work on an archive-only fixture is a regression, not an empty answer.
fn no_rest(
    _: TradeRoute,
    _: &str,
    _: i64,
    _: i64,
    _: Option<rest::TradeCursor>,
) -> Result<rest::TradePage, rest::FetchError> {
    panic!("unexpected REST request")
}

/// Unexpected archive work on a REST-only fixture must fail before any I/O could happen.
fn no_archive(
    _: ArchiveRoute,
    _: &str,
    _: &Coverage,
    _: u64,
) -> (Result<archive::ArchiveFill, archive::ArchiveError>, u64) {
    panic!("unexpected archive request")
}

/// Fixture refusal publishes the same 418/Retry-After notice consumed by production paging.
fn throttled_rest(
    _: TradeRoute,
    _: &str,
    _: i64,
    _: i64,
    _: Option<rest::TradeCursor>,
) -> Result<rest::TradePage, rest::FetchError> {
    rest::publish_exchange_notice(rest::ExchangeNotice {
        status: 418,
        retry_after_s: Some(60),
        used_weight_1m: None,
    });
    Err(rest::FetchError::Throttled {
        retry_after_s: Some(60),
        diagnostic: "synthetic HTTP 418".into(),
    })
}

/// Unknown symbols are a stable market refusal; no backoff should turn them into hourly retries.
fn unknown_rest(
    _: TradeRoute,
    _: &str,
    _: i64,
    _: i64,
    _: Option<rest::TradeCursor>,
) -> Result<rest::TradePage, rest::FetchError> {
    rest::publish_exchange_notice(rest::ExchangeNotice::default());
    Err(rest::FetchError::UnknownSymbol)
}

/// A corrupt published day stays uncovered without refusing other daily files for the trade.
fn corrupt_archive(
    _: ArchiveRoute,
    _: &str,
    _: &Coverage,
    _: u64,
) -> (Result<archive::ArchiveFill, archive::ArchiveError>, u64) {
    (
        Err(archive::ArchiveError::Corrupt(
            "synthetic malformed row".into(),
        )),
        0,
    )
}

/// A synthetic archive intentionally overshoots the asked span to exercise the filing boundary.
fn overshoot_archive(
    _: ArchiveRoute,
    _: &str,
    spans: &Coverage,
    _: u64,
) -> (Result<archive::ArchiveFill, archive::ArchiveError>, u64) {
    let (from, to) = spans.hull().unwrap();
    (
        Ok(archive::ArchiveFill {
            covered: Coverage::one((from - 1000, to + 1000)),
            ticks: vec![tick(from - 1), tick(from), tick(to), tick(to + 1)],
            deferred: None,
        }),
        0,
    )
}

/// Simulate a completed archive stretch followed by a host throttle on the next day.
fn partial_archive(
    _: ArchiveRoute,
    _: &str,
    spans: &Coverage,
    _: u64,
) -> (Result<archive::ArchiveFill, archive::ArchiveError>, u64) {
    let (from, _) = spans.hull().unwrap();
    (
        Ok(archive::ArchiveFill {
            covered: Coverage::one((from, from + 1000)),
            ticks: vec![tick(from)],
            deferred: Some(archive::ArchiveError::Throttled {
                retry_after_s: Some(60),
            }),
        }),
        0,
    )
}

/// Catch-up must keep completed coverage even when the same archive fill throttles its host.
#[test]
fn deferred_archive_throttle_keeps_completed_coverage() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let job = job(1, Brand::Bybit, MarketKind::Futures);
    let (from, _) = job.missing.hull().unwrap();
    let outcome = executor::run_job_at(
        &job,
        NOW,
        &gate::ReplayGate::new(),
        no_rest,
        partial_archive,
    );
    assert_eq!(outcome.file, Coverage::one((from, from + 1000)));
    assert_eq!(outcome.ticks.len(), 1);
    assert_eq!(outcome.failure, Some(Failure::Throttled));
}

/// A throttled host must leave later same-host jobs pending without new transport attempts.
#[test]
fn throttled_host_defers_later_same_host_jobs() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let jobs = vec![
        job(1, Brand::Gate, MarketKind::Spot),
        job(2, Brand::Gate, MarketKind::Spot),
    ];
    let result = executor::run_pass_with(
        jobs,
        || NOW,
        &gate::ReplayGate::new(),
        (throttled_rest, no_archive),
        0,
        executor::run_job_at,
        |_, outcome| assert!(outcome.file.is_empty()),
    );
    assert_eq!(result.finished[0].failure, Some(Failure::Throttled));
    assert!(result.finished[0].attempted);
    assert!(!result.finished[1].attempted);
    assert_eq!(result.finished[1].failure, Some(Failure::Retry));
}

/// Refuse Gate's host while allowing another host through the same real paginator.
fn one_host_throttled_rest(
    route: TradeRoute,
    market: &str,
    from: i64,
    to: i64,
    cursor: Option<rest::TradeCursor>,
) -> Result<rest::TradePage, rest::FetchError> {
    if route == TradeRoute::GateSpotTrades {
        throttled_rest(route, market, from, to, cursor)
    } else {
        good_rest(route, market, from, to, cursor)
    }
}

/// A throttle must defer its host's next job without blocking another venue's recovery.
#[test]
fn throttled_host_does_not_stop_another_host() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let jobs = vec![
        job(1, Brand::Gate, MarketKind::Spot),
        job(2, Brand::Gate, MarketKind::Spot),
        job(3, Brand::Binance, MarketKind::Spot),
    ];
    let mut filed = Vec::new();
    let result = executor::run_pass_with(
        jobs,
        || NOW,
        &gate::ReplayGate::new(),
        (one_host_throttled_rest, no_archive),
        0,
        executor::run_job_at,
        |job, outcome| {
            if !outcome.file.is_empty() {
                filed.push(job.trade.id.rec_id);
            }
        },
    );
    assert_eq!(result.finished[0].failure, Some(Failure::Throttled));
    assert!(!result.finished[1].attempted);
    assert_eq!(result.finished[1].failure, Some(Failure::Retry));
    assert!(result.finished[2].attempted);
    assert_eq!(result.finished[2].failure, None);
    assert_eq!(filed, vec![3]);
}

/// Catch-up must publish a 418 into the same gate a different caller subsequently claims.
#[test]
fn catchup_418_blocks_other_shared_gate_callers() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let mut job = job(1, Brand::Gate, MarketKind::Spot);
    let now = crate::util::now_unix_ms_i64();
    job.missing = Coverage::one((now - 1000, now - 1));
    let outcome = run_job(&job, throttled_rest, no_archive);
    assert_eq!(outcome.failure, Some(Failure::Throttled));
    assert!(
        gate::shared()
            .claim(TradeRoute::GateSpotTrades.host(), std::time::Instant::now())
            .is_err()
    );
}

/// Unknown REST symbols are permanent; a damaged archive day must leave its trade retryable.
#[test]
fn unknown_rest_is_permanent_but_corrupt_archive_is_retryable() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let rest_job = job(1, Brand::Gate, MarketKind::Spot);
    assert_eq!(
        executor::run_job_at(
            &rest_job,
            NOW,
            &gate::ReplayGate::new(),
            unknown_rest,
            no_archive
        )
        .failure,
        Some(Failure::Permanent)
    );
    let archive_job = job(2, Brand::Bybit, MarketKind::Futures);
    assert_eq!(
        executor::run_job_at(
            &archive_job,
            NOW,
            &gate::ReplayGate::new(),
            no_rest,
            corrupt_archive
        )
        .failure,
        Some(Failure::Retry)
    );
}

/// Filing a returned hull would falsely mark unrequested ground held and retain overshooting ticks.
#[test]
fn filed_harvest_is_clipped_exactly_to_missing_spans() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let mut job = job(1, Brand::Bybit, MarketKind::Futures);
    let from = job.trade.open_ms;
    job.missing = Coverage::from_spans([(from, from + 10), (from + 100, from + 110)]);
    let outcome = executor::run_job_at(
        &job,
        NOW,
        &gate::ReplayGate::new(),
        no_rest,
        overshoot_archive,
    );
    assert_eq!(outcome.file, job.missing);
    assert_eq!(
        outcome
            .ticks
            .iter()
            .map(|tick| tick.time_ms as i64)
            .collect::<Vec<_>>(),
        vec![from, from + 110]
    );
}

static HOLE_REQUESTS: Mutex<Vec<(i64, i64)>> = Mutex::new(Vec::new());
/// Record every real paginator slice to compare it with an independently specified held island.
fn hole_rest(
    route: TradeRoute,
    market: &str,
    from: i64,
    to: i64,
    cursor: Option<rest::TradeCursor>,
) -> Result<rest::TradePage, rest::FetchError> {
    HOLE_REQUESTS.lock().unwrap().push((from, to));
    good_rest(route, market, from, to, cursor)
}

/// Intersection must happen before paging, so a held interior never becomes a venue request.
#[test]
fn holed_trade_sends_no_request_for_held_slices() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    HOLE_REQUESTS.lock().unwrap().clear();
    let mut job = job(1, Brand::Gate, MarketKind::Spot);
    let from = job.trade.open_ms;
    job.missing = Coverage::from_spans([(from, from + 999), (from + 2000, from + 2999)]);
    let outcome = executor::run_job_at(&job, NOW, &gate::ReplayGate::new(), hole_rest, no_archive);
    assert_eq!(outcome.file, job.missing);
    assert_eq!(
        *HOLE_REQUESTS.lock().unwrap(),
        vec![(from, from + 999), (from + 2000, from + 2999)]
    );
}

static BUDGET_CALLS: AtomicUsize = AtomicUsize::new(0);
/// Simulate a full-size permitted day without allocating its compressed bytes.
fn budget_archive(
    _: ArchiveRoute,
    _: &str,
    spans: &Coverage,
    budget: u64,
) -> (Result<archive::ArchiveFill, archive::ArchiveError>, u64) {
    assert_eq!(budget, u64::MAX, "station passes impose no byte budget");
    BUDGET_CALLS.fetch_add(1, Ordering::Relaxed);
    (
        Ok(archive::ArchiveFill {
            covered: spans.clone(),
            ticks: vec![tick(spans.hull().unwrap().0)],
            deferred: None,
        }),
        256 * 1024 * 1024,
    )
}

/// Reintroducing a 2 GiB pass cap would strand the ninth permitted archive day.
#[test]
fn archives_over_two_gib_continue_with_rest() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    BUDGET_CALLS.store(0, Ordering::Relaxed);
    let mut jobs: Vec<_> = (1..=9)
        .map(|id| {
            let mut job = job(id, Brand::Bybit, MarketKind::Futures);
            job.trade.market = format!("SYNTH{id}USDT");
            job.missing = Coverage::one((NOW - 3 * DAY + 1000, NOW - 3 * DAY + 1999));
            job
        })
        .collect();
    jobs.push(job(10, Brand::Gate, MarketKind::Spot));
    let mut filed = Vec::new();
    let result = executor::run_pass_with(
        jobs,
        || NOW,
        &gate::ReplayGate::new(),
        (good_rest, budget_archive),
        0,
        executor::run_job_at,
        |job, outcome| {
            if !outcome.file.is_empty() {
                filed.push(job.trade.id.rec_id);
            }
        },
    );
    assert_eq!(BUDGET_CALLS.load(Ordering::Relaxed), 9);
    assert_eq!(result.archive_bytes, 9 * 256 * 1024 * 1024);
    assert!(result.finished.iter().all(|job| job.failure.is_none()));
    assert_eq!(filed, vec![10, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
}

static DEFERRED_CALLS: AtomicUsize = AtomicUsize::new(0);
/// Simulate a transport budget refusal without imposing a station-wide byte gate.
fn deferring_archive(
    _: ArchiveRoute,
    _: &str,
    _: &Coverage,
    _: u64,
) -> (Result<archive::ArchiveFill, archive::ArchiveError>, u64) {
    DEFERRED_CALLS.fetch_add(1, Ordering::Relaxed);
    (Err(archive::ArchiveError::BudgetDeferred), 0)
}

/// Transport admission refusal stays retryable without fabricating downloaded bytes or a cap.
#[test]
fn deferred_day_does_not_spend_an_hourly_budget() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    DEFERRED_CALLS.store(0, Ordering::Relaxed);
    let first = job(1, Brand::Bybit, MarketKind::Futures);
    let mut second = job(2, Brand::Bybit, MarketKind::Futures);
    second.trade.market = "SECONDUSDT".into();
    let rest = job(3, Brand::Gate, MarketKind::Spot);
    let result = executor::run_pass_with(
        vec![first.clone(), second, rest.clone()],
        || NOW,
        &gate::ReplayGate::new(),
        (good_rest, deferring_archive),
        0,
        executor::run_job_at,
        |_, _| {},
    );
    // Each market's inclusive range crosses midnight and therefore needs two daily files.
    assert_eq!(DEFERRED_CALLS.load(Ordering::Relaxed), 4);
    assert_eq!(result.archive_bytes, 0);
    assert!(!result.finished[0].attempted);
    assert!(!result.finished[1].attempted);
    assert_eq!(result.finished[1].failure, Some(Failure::Retry));
    assert_eq!(result.finished[2].failure, None);
    let jobs = vec![first, rest];
    let next = tape::catchup::state::admissible(jobs);
    assert_eq!(
        next.iter()
            .map(|job| job.trade.id.rec_id)
            .collect::<Vec<_>>(),
        vec![1, 3]
    );
}

static FAILED_ARCHIVE_CALLS: AtomicUsize = AtomicUsize::new(0);

/// Model the archive transport's disk reserve refusal even when byte admission is unlimited.
fn no_room_archive(
    _: ArchiveRoute,
    _: &str,
    _: &Coverage,
    budget: u64,
) -> (Result<archive::ArchiveFill, archive::ArchiveError>, u64) {
    assert_eq!(budget, u64::MAX);
    (Err(archive::ArchiveError::NoRoom), 0)
}

/// Removing hourly bytes must not turn the disk guard's refusal into filed tape.
#[test]
fn disk_reserve_still_refuses_archives_after_two_gib() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let result = executor::run_pass_with(
        vec![job(1, Brand::Bybit, MarketKind::Futures)],
        || NOW,
        &gate::ReplayGate::new(),
        (no_rest, no_room_archive),
        3 * 1024 * 1024 * 1024,
        executor::run_job_at,
        |_, outcome| assert!(outcome.file.is_empty()),
    );
    assert_eq!(result.archive_bytes, 3 * 1024 * 1024 * 1024);
    assert_eq!(result.finished[0].failure, Some(Failure::Retry));
    assert_eq!(
        result.finished[0].fault.as_ref().unwrap().reason,
        crate::station_api::CatchupFailReason::NoRoom
    );
}

/// Report compressed bytes received before a synthetic transport disconnect.
fn failed_archive(
    _: ArchiveRoute,
    _: &str,
    _: &Coverage,
    budget: u64,
) -> (Result<archive::ArchiveFill, archive::ArchiveError>, u64) {
    if budget < 128 {
        return (Err(archive::ArchiveError::BudgetDeferred), 0);
    }
    FAILED_ARCHIVE_CALLS.fetch_add(1, Ordering::Relaxed);
    (
        Err(archive::ArchiveError::Transient(
            "synthetic disconnect after body bytes".into(),
        )),
        128,
    )
}

/// Failed bodies remain byte telemetry and must not block another day's transport attempt.
#[test]
fn failed_archive_bytes_do_not_cap_following_downloads() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    FAILED_ARCHIVE_CALLS.store(0, Ordering::Relaxed);
    let first = job(1, Brand::Bybit, MarketKind::Futures);
    let mut second = job(2, Brand::Bybit, MarketKind::Futures);
    second.trade.market = "SECONDUSDT".into();
    let result = executor::run_pass_with(
        vec![first, second],
        || NOW,
        &gate::ReplayGate::new(),
        (no_rest, failed_archive),
        2 * 1024 * 1024 * 1024 - 128,
        executor::run_job_at,
        |_, outcome| assert!(outcome.file.is_empty()),
    );
    // Two markets spanning midnight each attempt two independent daily files.
    assert_eq!(FAILED_ARCHIVE_CALLS.load(Ordering::Relaxed), 4);
    assert_eq!(result.archive_bytes, 2 * 1024 * 1024 * 1024 + 384);
    assert!(result.finished[0].attempted);
    assert!(result.finished[1].attempted);
    assert_eq!(result.finished[1].failure, Some(Failure::Retry));
}

/// Successful REST tape survives a later archive admission refusal without counting as failed.
#[test]
fn mixed_job_budget_deferral_does_not_count_successful_rest_as_failed() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let mut job = job(1, Brand::Binance, MarketKind::Futures);
    job.missing = Coverage::from_spans([
        (NOW - 3 * DAY, NOW - 3 * DAY + 1000),
        (NOW - DAY, NOW - DAY + 1000),
    ]);
    let result = executor::run_pass_with(
        vec![job],
        || NOW,
        &gate::ReplayGate::new(),
        (good_rest, deferring_archive),
        2 * 1024 * 1024 * 1024,
        executor::run_job_at,
        |_, outcome| assert_eq!(outcome.file, Coverage::one((NOW - DAY, NOW - DAY + 1000))),
    );
    assert!(!result.finished[0].attempted);
    assert_eq!(result.finished[0].failure, Some(Failure::Retry));
}

static GROUP_CALLS: AtomicUsize = AtomicUsize::new(0);

static B6_ARCHIVE_POINTER: AtomicUsize = AtomicUsize::new(0);

/// Preserve the allocation identity so a full decoded-vector clone is observable at filing.
fn b6_owned_archive(
    _: ArchiveRoute,
    _: &str,
    spans: &Coverage,
    _: u64,
) -> (Result<archive::ArchiveFill, archive::ArchiveError>, u64) {
    let ticks = vec![tick(spans.hull().unwrap().0)];
    B6_ARCHIVE_POINTER.store(ticks.as_ptr() as usize, Ordering::Relaxed);
    (
        Ok(archive::ArchiveFill {
            covered: spans.clone(),
            ticks,
            deferred: None,
        }),
        0,
    )
}

/// A group's last consumer must take its decoded allocation instead of cloning the entire day.
#[test]
fn barrier_b6_last_archive_consumer_takes_the_decoded_allocation() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let mut one = job(1, Brand::Bybit, MarketKind::Futures);
    one.missing = Coverage::one((1000, 2000));
    one.source = Source::Archive(ArchiveRoute::BybitTradingDaily);
    let mut filed = 0;
    executor::run_pass_with_core(
        vec![one],
        || NOW,
        &gate::ReplayGate::new(),
        (no_rest, b6_owned_archive, None),
        0,
        executor::run_job_at,
        |_, result| {
            assert_eq!(
                result.ticks.as_ptr() as usize,
                B6_ARCHIVE_POINTER.load(Ordering::Relaxed)
            );
            filed += 1;
        },
    );
    assert_eq!(filed, 1);
}
/// One synthetic day returns every requested trade's endpoints from the union passed to it.
fn grouped_archive(
    _: ArchiveRoute,
    _: &str,
    spans: &Coverage,
    _: u64,
) -> (Result<archive::ArchiveFill, archive::ArchiveError>, u64) {
    GROUP_CALLS.fetch_add(1, Ordering::Relaxed);
    assert_eq!(spans.spans().len(), 2);
    (
        Ok(archive::ArchiveFill {
            covered: spans.clone(),
            ticks: spans
                .spans()
                .iter()
                .flat_map(|&(from, to)| [tick(from), tick(to)])
                .collect(),
            deferred: None,
        }),
        1234,
    )
}

/// Same-file trades must share one fill while each receives only its own exhaustive spans.
#[test]
fn same_route_market_day_trades_share_one_archive_fill() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    GROUP_CALLS.store(0, Ordering::Relaxed);
    let first = job(1, Brand::Bybit, MarketKind::Futures);
    let mut second = job(2, Brand::Bybit, MarketKind::Futures);
    let start = first.trade.close_ms.div_euclid(DAY) * DAY - DAY;
    let mut first = first;
    first.missing = Coverage::one((start + 1000, start + 1999));
    second.missing = Coverage::one((start + 3000, start + 3999));
    let mut filed = Vec::new();
    let result = executor::run_pass_with(
        vec![first, second],
        || NOW,
        &gate::ReplayGate::new(),
        (no_rest, grouped_archive),
        0,
        executor::run_job_at,
        |job, outcome| {
            assert_eq!(outcome.file, job.missing);
            assert_eq!(outcome.ticks.len(), 2);
            filed.push(job.trade.id.rec_id);
        },
    );
    assert_eq!(GROUP_CALLS.load(Ordering::Relaxed), 1);
    assert_eq!(
        result.archive_bytes, 1234,
        "shared day bytes are charged once, not per trade"
    );
    assert_eq!(filed, vec![1, 2]);
    assert!(result.finished.iter().all(|job| job.failure.is_none()));
}

/// Clearing settled IDs on eviction must allow an hourly resubmit to find missing tape again.
#[test]
fn eviction_rechecks_previously_complete_trade() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let row = trade(1, Brand::Gate, MarketKind::Spot, DAY);
    let mut state = new_recorder_catchup();
    state.submit(vec![row.clone()]);
    assert_eq!(
        state
            .prepare(
                |trade| needed(
                    trade,
                    &super::Shape {
                        margin_ms: 0,
                        long_ms: DAY,
                        tail_ms: 0
                    }
                ),
                NOW,
                &super::Shape {
                    margin_ms: 0,
                    long_ms: DAY,
                    tail_ms: 0
                },
                true
            )
            .complete,
        1
    );
    state.evicted();
    state.submit(vec![row]);
    let plan = state.prepare(
        |_| Coverage::none(),
        NOW,
        &super::Shape {
            margin_ms: 0,
            long_ms: DAY,
            tail_ms: 0,
        },
        true,
    );
    assert_eq!(plan.jobs.len(), 1);
    assert_eq!(plan.complete, 0);
}

/// An authoritative empty page is safe away from the edge, but must not cover edge uncertainty.
fn empty_rest(
    _: TradeRoute,
    _: &str,
    _: i64,
    _: i64,
    _: Option<rest::TradeCursor>,
) -> Result<rest::TradePage, rest::FetchError> {
    rest::publish_exchange_notice(rest::ExchangeNotice::default());
    Ok(rest::TradePage {
        ticks: Vec::new(),
        next: None,
    })
}

/// Filing edge-empty slices would permanently hide tape just beyond a rolling venue boundary.
#[test]
fn empty_rest_near_retention_edge_retries_without_coverage() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let mut row = job(1, Brand::Gate, MarketKind::Spot);
    row.missing = Coverage::one((NOW - 29 * DAY + 3_600_000, NOW - 29 * DAY + 3_601_000));
    let answer = executor::run_job_at(&row, NOW, &gate::ReplayGate::new(), empty_rest, no_archive);
    assert!(answer.file.is_empty());
    assert_eq!(answer.failure, Some(Failure::Retry));
    row.missing = Coverage::one((NOW - 28 * DAY + 1, NOW - 28 * DAY + 1000));
    let answer = executor::run_job_at(&row, NOW, &gate::ReplayGate::new(), empty_rest, no_archive);
    assert_eq!(answer.file, row.missing);
    assert_eq!(answer.failure, None);
}

/// Return an empty old edge slice and prints for the still-reachable exit neighborhood.
fn mixed_edge_rest(
    route: TradeRoute,
    market: &str,
    from: i64,
    to: i64,
    cursor: Option<rest::TradeCursor>,
) -> Result<rest::TradePage, rest::FetchError> {
    if from < NOW - 28 * DAY {
        empty_rest(route, market, from, to, cursor)
    } else {
        good_rest(route, market, from, to, cursor)
    }
}

/// Prints in another slice must not make an empty retention-edge neighborhood authoritative.
#[test]
fn ready_rest_harvest_keeps_empty_edge_slice_uncovered() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let mut row = job(1, Brand::Gate, MarketKind::Spot);
    let edge = (NOW - 29 * DAY + 3_600_000, NOW - 29 * DAY + 3_601_000);
    let fresh = (NOW - DAY, NOW - DAY + 1000);
    row.missing = Coverage::from_spans([edge, fresh]);
    let answer = executor::run_job_at(
        &row,
        NOW,
        &gate::ReplayGate::new(),
        mixed_edge_rest,
        no_archive,
    );
    assert_eq!(answer.file, Coverage::one(fresh));
    assert_eq!(answer.failure, Some(Failure::Retry));
}

/// Both-source trades must use their reachable REST expiry instead of archive-last priority.
#[test]
fn both_source_jobs_sort_by_rest_expiry() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let rows = [
        trade(1, Brand::Binance, MarketKind::Futures, DAY),
        trade(2, Brand::Binance, MarketKind::Futures, DAY + 3_600_000),
    ];
    let plan = plan(
        &rows,
        |_| Coverage::none(),
        &HashMap::new(),
        NOW,
        &super::Shape {
            margin_ms: 0,
            long_ms: DAY,
            tail_ms: 0,
        },
    );
    assert_eq!(
        plan.jobs
            .iter()
            .map(|job| job.trade.id.rec_id)
            .collect::<Vec<_>>(),
        vec![2, 1]
    );
    assert!(plan.jobs.iter().all(|job| job.expires_at_ms < i64::MAX));
}

static SOURCE_ORDER: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
/// Record real REST transport calls independently of the pass's job order.
fn ordered_rest(
    route: TradeRoute,
    market: &str,
    from: i64,
    to: i64,
    cursor: Option<rest::TradeCursor>,
) -> Result<rest::TradePage, rest::FetchError> {
    SOURCE_ORDER.lock().unwrap().push("rest");
    good_rest(route, market, from, to, cursor)
}
/// Record real archive transport calls independently of the pass's job order.
fn ordered_archive(
    _: ArchiveRoute,
    _: &str,
    spans: &Coverage,
    _: u64,
) -> (Result<archive::ArchiveFill, archive::ArchiveError>, u64) {
    SOURCE_ORDER.lock().unwrap().push("archive");
    (
        Ok(archive::ArchiveFill {
            covered: spans.clone(),
            ticks: vec![tick(spans.hull().unwrap().0)],
            deferred: None,
        }),
        1,
    )
}

/// Interleaving per-job downloads would let slow archives postpone another trade's expiring REST.
#[test]
fn every_rest_portion_precedes_any_archive_download() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    SOURCE_ORDER.lock().unwrap().clear();
    let mut mixed = job(1, Brand::Binance, MarketKind::Futures);
    mixed.missing = Coverage::from_spans([
        (NOW - 3 * DAY, NOW - 3 * DAY + 1000),
        (NOW - DAY, NOW - DAY + 1000),
    ]);
    executor::run_pass_with(
        vec![mixed, job(2, Brand::Gate, MarketKind::Spot)],
        || NOW,
        &gate::ReplayGate::new(),
        (ordered_rest, ordered_archive),
        0,
        executor::run_job_at,
        |_, _| {},
    );
    assert_eq!(
        *SOURCE_ORDER.lock().unwrap(),
        vec!["rest", "rest", "archive"]
    );
}

/// A day seam reports unknown only when its entire file is missing.
fn unknown_archive(
    _: ArchiveRoute,
    _: &str,
    _: &Coverage,
    _: u64,
) -> (Result<archive::ArchiveFill, archive::ArchiveError>, u64) {
    (Err(archive::ArchiveError::UnknownSymbol), 0)
}
/// The first missing file must leave the later available day reachable.
fn one_missing_archive(
    route: ArchiveRoute,
    market: &str,
    spans: &Coverage,
    budget: u64,
) -> (Result<archive::ArchiveFill, archive::ArchiveError>, u64) {
    if spans.hull().unwrap().0 < NOW - 4 * DAY {
        unknown_archive(route, market, spans, budget)
    } else {
        (
            Ok(archive::ArchiveFill {
                covered: spans.clone(),
                ticks: Vec::new(),
                deferred: None,
            }),
            0,
        )
    }
}

/// Per-day unknown results become permanent only if every requested daily file is unknown.
#[test]
fn archive_trade_latches_only_when_every_day_is_unknown() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let mut row = job(1, Brand::Bybit, MarketKind::Futures);
    row.missing = Coverage::one((NOW - 5 * DAY, NOW - 3 * DAY - 1));
    let trade = row.trade.clone();
    let cache = crate::market::trade_replay::trade_cache::TradeCache::open_evictable(
        std::path::PathBuf::from(":memory:"),
    )
    .unwrap();
    assert!(cache.sync(std::time::Duration::from_secs(2)));
    let partial = executor::run_pass_with(
        vec![row.clone()],
        || NOW,
        &gate::ReplayGate::new(),
        (no_rest, one_missing_archive),
        0,
        executor::run_job_at,
        |_, _| {},
    );
    assert_eq!(partial.finished[0].failure, Some(Failure::Retry));
    let mut partial_state = new_recorder_catchup();
    partial_state.submit(vec![trade.clone()]);
    partial_state.finish(&cache, partial, NOW);
    partial_state.submit(vec![trade.clone()]);
    assert_eq!(
        partial_state
            .prepare(
                |_| Coverage::none(),
                NOW + DAY,
                &super::Shape {
                    margin_ms: 0,
                    long_ms: DAY,
                    tail_ms: 0
                },
                true
            )
            .jobs
            .len(),
        1
    );
    let all = executor::run_pass_with(
        vec![row],
        || NOW,
        &gate::ReplayGate::new(),
        (no_rest, unknown_archive),
        0,
        executor::run_job_at,
        |_, _| {},
    );
    assert_eq!(all.finished[0].failure, Some(Failure::Permanent));
    let mut all_state = new_recorder_catchup();
    all_state.submit(vec![trade.clone()]);
    all_state.finish(&cache, all, NOW);
    all_state.submit(vec![trade]);
    assert!(
        all_state
            .prepare(
                |_| panic!("permanently refused trade read disk"),
                NOW + DAY,
                &super::Shape {
                    margin_ms: 0,
                    long_ms: DAY,
                    tail_ms: 0
                },
                true
            )
            .jobs
            .is_empty()
    );
}

/// An unpublished day returns no completed work and no download failure.
fn unpublished_archive(
    _: ArchiveRoute,
    _: &str,
    _: &Coverage,
    _: u64,
) -> (Result<archive::ArchiveFill, archive::ArchiveError>, u64) {
    (
        Ok(archive::ArchiveFill {
            covered: Coverage::none(),
            ticks: Vec::new(),
            deferred: None,
        }),
        0,
    )
}

/// A pass with no publishable archive date is waiting, not a failed attempt in station status.
#[test]
fn unpublished_archive_wait_does_not_count_as_failed() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let result = executor::run_pass_with(
        vec![job(1, Brand::Bybit, MarketKind::Futures)],
        || NOW,
        &gate::ReplayGate::new(),
        (no_rest, unpublished_archive),
        0,
        executor::run_job_at,
        |_, _| {},
    );
    assert!(!result.finished[0].attempted);
    assert_ne!(result.finished[0].failure, Some(Failure::Permanent));
}

/// A slow preceding job must not leave the next REST boundary frozen at the pass's start.
#[test]
fn pass_refreshes_clock_for_each_rest_job() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    let clock = std::cell::Cell::new(NOW);
    let seen = std::cell::RefCell::new(Vec::new());
    executor::run_pass_with(
        vec![
            job(1, Brand::Gate, MarketKind::Spot),
            job(2, Brand::Gate, MarketKind::Futures),
        ],
        || {
            let now = clock.get();
            clock.set(now + 1000);
            now
        },
        &gate::ReplayGate::new(),
        (no_rest, no_archive),
        0,
        |job, now, _, _, _| {
            seen.borrow_mut().push(now);
            let mut answer = executor::JobOutcome::default();
            answer.file = job.missing.clone();
            answer
        },
        |_, _| {},
    );
    assert_eq!(*seen.borrow(), vec![NOW, NOW + 1000]);
}

static EXPIRED_ARCHIVE_SPANS: Mutex<Vec<Coverage>> = Mutex::new(Vec::new());
/// Expired REST ranges are a time refusal, not a host refusal.
fn expired_rest(
    _: TradeRoute,
    _: &str,
    _: i64,
    _: i64,
    _: Option<rest::TradeCursor>,
) -> Result<rest::TradePage, rest::FetchError> {
    rest::publish_exchange_notice(rest::ExchangeNotice::default());
    Err(rest::FetchError::OutOfRetention)
}
/// Record the archive fallback's received portions after the REST classifier expires a slice.
fn expired_fallback_archive(
    _: ArchiveRoute,
    _: &str,
    spans: &Coverage,
    _: u64,
) -> (Result<archive::ArchiveFill, archive::ArchiveError>, u64) {
    EXPIRED_ARCHIVE_SPANS.lock().unwrap().push(spans.clone());
    (
        Ok(archive::ArchiveFill {
            covered: spans.clone(),
            ticks: Vec::new(),
            deferred: None,
        }),
        0,
    )
}

/// A Binance -4166 slice must move into archive work while leaving the REST host open.
#[test]
fn expired_rest_portion_moves_to_archive() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    EXPIRED_ARCHIVE_SPANS.lock().unwrap().clear();
    let mut row = job(1, Brand::Binance, MarketKind::Futures);
    row.missing = Coverage::from_spans([
        (NOW - 3 * DAY, NOW - 3 * DAY + 1000),
        (NOW - DAY, NOW - DAY + 1000),
    ]);
    let gate = gate::ReplayGate::new();
    let missing = row.missing.clone();
    executor::run_pass_with(
        vec![row],
        || NOW,
        &gate,
        (expired_rest, expired_fallback_archive),
        0,
        executor::run_job_at,
        |_, _| {},
    );
    assert_eq!(
        Coverage::from_spans(
            EXPIRED_ARCHIVE_SPANS
                .lock()
                .unwrap()
                .iter()
                .flat_map(|coverage| coverage.spans().iter().copied())
        ),
        missing
    );
    assert!(
        gate.claim(
            TradeRoute::BinanceUsdMAggTrades.host(),
            std::time::Instant::now()
        )
        .is_ok()
    );
}

/// A REST page refused for a transport reason, with the HTTP status the response published.
fn refused_rest(status: u16) -> executor::FetchRest {
    fn with(status: u16) -> Result<rest::TradePage, rest::FetchError> {
        rest::publish_exchange_notice(rest::ExchangeNotice {
            status,
            ..rest::ExchangeNotice::default()
        });
        Err(rest::FetchError::Transient(format!(
            "synthetic status {status}"
        )))
    }
    match status {
        0 => |_, _, _, _, _| with(0),
        200 => |_, _, _, _, _| with(200),
        _ => |_, _, _, _, _| with(503),
    }
}

/// Each refusal the REST and archive paths already return must name its reason; a wrong
/// mapping tells the user the venue failed when the network did, or the other way round.
#[test]
fn failure_reasons_follow_the_errors_already_returned() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    use crate::station_api::CatchupFailReason as R;
    use executor::{archive_fault, rest_fault};
    let transient = rest::FetchError::Transient("x".into());
    assert_eq!(rest_fault(&transient, 0).reason, R::Network);
    assert_eq!(rest_fault(&transient, 503).reason, R::Http);
    assert_eq!(rest_fault(&transient, 200).reason, R::Corrupt);
    let throttled = rest::FetchError::Throttled {
        retry_after_s: None,
        diagnostic: "binance HTTP 429".into(),
    };
    assert_eq!(rest_fault(&throttled, 429).reason, R::Throttled);
    assert_eq!(rest_fault(&throttled, 429).detail, "binance HTTP 429");
    use archive::ArchiveError as E;
    for (error, reason) in [
        (E::Http(500), R::Http),
        (E::Transient("timed out".into()), R::Network),
        (
            E::Throttled {
                retry_after_s: None,
            },
            R::Throttled,
        ),
        (E::Corrupt("bad gzip".into()), R::Corrupt),
        (E::UnknownSymbol, R::ArchiveMissing),
        (E::NoRoom, R::NoRoom),
    ] {
        assert_eq!(archive_fault(&error).reason, reason, "{error:?}");
    }
    assert_eq!(archive_fault(&E::Http(500)).detail, "archive HTTP 500");
}

/// A failed job carries its reason out of the executor, through the real paginator and archive.
#[test]
fn failed_jobs_carry_their_reason_out_of_the_executor() {
    let _guard = SWITCH_LOCK.lock().unwrap();
    use crate::station_api::CatchupFailReason as R;
    let rest_job = job(1, Brand::Gate, MarketKind::Spot);
    let reason = |fetch: executor::FetchRest| {
        executor::run_job_at(&rest_job, NOW, &gate::ReplayGate::new(), fetch, no_archive)
            .fault
            .map(|fault| fault.reason)
    };
    assert_eq!(reason(refused_rest(503)), Some(R::Http));
    assert_eq!(reason(refused_rest(0)), Some(R::Network));
    assert_eq!(reason(throttled_rest), Some(R::Throttled));
    assert_eq!(reason(good_rest), None);
    let archive_job = job(2, Brand::Bybit, MarketKind::Futures);
    let outcome = executor::run_job_at(
        &archive_job,
        NOW,
        &gate::ReplayGate::new(),
        no_rest,
        corrupt_archive,
    );
    let fault = outcome.fault.expect("corrupt archive names a fault");
    assert_eq!(fault.reason, R::Corrupt);
    assert_eq!(fault.detail, "synthetic malformed row");
}
/// The real host setter updates both recorder reads and invalidates catch-up exactly once.
#[test]
fn live_margin_edit_reaches_catchup_and_price_without_restart() {
    use crate::market::{price_recorder::live_price_window, trade_replay};

    const FIXTURE_ROOT: &str = "MOON_LIVE_WINDOW_TEST_ROOT";
    if let Some(root) = std::env::var_os(FIXTURE_ROOT) {
        assert!(crate::config::paths::set_data_dir_override(root.into()));
        let generation = control().generation_for_test();
        let shared = trade_replay::live_window().clone();
        let before = current_shape();
        assert_eq!(live_price_window().margin_ms, before.margin_ms);
        assert_ne!(before.margin_ms, 180_000);
        assert_eq!(control().generation_for_test(), generation);

        trade_replay::set_margin_s(180);
        let shape = current_shape();
        let price = live_price_window();
        assert_eq!(shared.margin_ms(), 180_000);
        assert_eq!((shape.margin_ms, shape.tail_ms), (180_000, 180_000));
        assert_eq!((price.margin_ms, price.tail_ms), (180_000, 180_000));
        assert_eq!(control().generation_for_test(), generation + 1);

        trade_replay::set_margin_s(181);
        assert_eq!(current_shape().margin_ms, shape.margin_ms);
        assert_eq!(control().generation_for_test(), generation + 1);

        trade_replay::set_long_position_min(120);
        let clamped_generation = control().generation_for_test();
        let threshold = current_shape().long_ms;
        trade_replay::set_long_position_min(999);
        assert_eq!(current_shape().long_ms, threshold);
        assert_eq!(control().generation_for_test(), clamped_generation);
        return;
    }

    // The configuration initializer and catch-up generation are process-wide.
    let temp = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "market::tape_recorder::catchup::tests::live_margin_edit_reaches_catchup_and_price_without_restart",
        ])
        .env(FIXTURE_ROOT, temp.path())
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Create a core address for a pass whose synthetic transport supplies its answer.
fn test_archive(exchange_key: &str) -> tape::catchup::executor::CoreArchive {
    tape::catchup::executor::CoreArchive {
        key: moon_market_record::ids::ArchiveKey {
            venue: None,
            exchange_key: exchange_key.into(),
        },
        read: std::sync::Arc::new(|_, _| (None, false)),
    }
}
/// The public wrapper describes its effect and the shared control describes its scope.
#[test]
fn catchup_switch_docs_state_tuner_effect_and_process_scope() {
    let host = include_str!("../catchup.rs");
    let shared = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../moon-market-record/src/tape/catchup/control.rs"
    ));
    let wrapper_docs = host.split("pub fn set_tuner_only").next().unwrap();
    assert!(
        wrapper_docs
            .trim_end()
            .ends_with("Keep and recover tape only for trades the tuner can replay when enabled.")
    );
    let docs = shared.split("pub fn set_switches").next().unwrap();
    assert!(docs.contains("These switches have process-wide scope with one recorder per process"));
    assert!(
        docs.trim_end()
            .ends_with("headless facade guard and the application's singleton recorder.")
    );
}
