//! The queues hold ids, not clones: what they plan with and where they route must stay what the
//! per-entry clones and the per-tick routing walk gave.

use super::*;

/// A live close's `protect` overwrites the protection set, never the version already queued.
#[test]
fn protect_after_listing_keeps_the_queued_version() {
    let _lock = SWITCH_LOCK.lock().unwrap();
    let _restore = Restore::new();
    let _settings = RetentionSettings::new();
    catchup::set_keep(1825, true);
    let shape = catchup::Shape {
        margin_ms: 0,
        long_ms: DAY,
        tail_ms: 0,
    };
    let listed = row();
    let mut live = row();
    live.open_ms -= 30_000;
    let mut state = fixture_state();
    state.submit(vec![listed.clone()]);
    state.protect(vec![live.clone()]);
    assert_eq!(
        state.known_trade(&listed.id).map(|t| t.open_ms),
        Some(live.open_ms),
        "retention protects the version written last"
    );
    let batch = state.prepare(|_| Coverage::none(), NOW, &shape, true);
    assert_eq!(batch.jobs.len(), 1);
    assert_eq!(batch.jobs[0].trade.open_ms, listed.open_ms);
    // A later listing makes the entry read the protection set again.
    state.submit(vec![listed.clone()]);
    assert!(matches!(state.pending.get(&listed.id), Some(None)));
}

/// A skip rule that moves without a settings generation still routes the queues on the next
/// call, as the walk on every call did.
#[test]
fn a_rule_change_routes_without_a_generation_bump() {
    use std::sync::atomic::Ordering;
    let _lock = SWITCH_LOCK.lock().unwrap();
    let _restore = Restore::new();
    let _settings = RetentionSettings::new();
    catchup::set_keep(1825, true);
    let mut emulated = row();
    emulated.emulator = true;
    let mut state = fixture_state();
    state.submit(vec![emulated.clone()]);
    assert!(state.pending.contains_key(&emulated.id));
    CONTROL.record_emu.store(false, Ordering::Relaxed);
    state.sync_switches();
    assert!(!state.pending.contains_key(&emulated.id));
    assert!(state.skipped.contains_key(&emulated.id));
    CONTROL.record_emu.store(true, Ordering::Relaxed);
    state.sync_switches();
    assert!(state.pending.contains_key(&emulated.id));
    assert!(!state.skipped.contains_key(&emulated.id));
}

/// A settings change refills the queue from the protection set and routes the skipped rows
/// out again, so an emulator row does not linger in the fetch queue.
#[test]
fn a_refill_routes_skipped_rows_again() {
    let _lock = SWITCH_LOCK.lock().unwrap();
    let _restore = Restore::new();
    let _settings = RetentionSettings::new();
    catchup::set_keep(1825, false);
    let mut emulated = row();
    emulated.emulator = true;
    let mut state = fixture_state();
    state.submit(vec![emulated.clone()]);
    assert!(state.skipped.contains_key(&emulated.id));
    catchup::window_changed();
    state.sync_switches();
    assert!(!state.pending.contains_key(&emulated.id));
    assert!(state.skipped.contains_key(&emulated.id));
}

/// A skipped row overwritten in the protection set keeps the version it was listed with, so the
/// rule admitting it again queues that version, as the skipped clone did.
#[test]
fn protect_keeps_the_version_a_skipped_row_was_listed_with() {
    use std::sync::atomic::Ordering;
    let _lock = SWITCH_LOCK.lock().unwrap();
    let _restore = Restore::new();
    let _settings = RetentionSettings::new();
    catchup::set_keep(1825, false);
    let shape = catchup::Shape {
        margin_ms: 0,
        long_ms: DAY,
        tail_ms: 0,
    };
    let mut listed = row();
    listed.emulator = true;
    let mut live = listed.clone();
    live.emulator = false;
    live.open_ms -= 30_000;
    let mut state = fixture_state();
    state.submit(vec![listed.clone()]);
    assert!(state.skipped.contains_key(&listed.id));
    state.protect(vec![live.clone()]);
    CONTROL.record_emu.store(true, Ordering::Relaxed);
    let batch = state.prepare(|_| Coverage::none(), NOW, &shape, true);
    assert_eq!(batch.jobs.len(), 1);
    assert_eq!(batch.jobs[0].trade.open_ms, listed.open_ms);
    assert!(batch.jobs[0].trade.emulator);
}

/// Switches `tuner_only` back off however the test ends.
struct TunerOnlyOff;

impl Drop for TunerOnlyOff {
    /// Leave the process default for the fixtures that follow.
    fn drop(&mut self) {
        CONTROL
            .tuner_only
            .store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The `tuner_only` half of the skip rule routes the queues like the emulator half.
#[test]
fn a_tuner_only_change_routes_without_a_generation_bump() {
    use std::sync::atomic::Ordering;
    let _lock = SWITCH_LOCK.lock().unwrap();
    let _restore = Restore::new();
    let _settings = RetentionSettings::new();
    let _off = TunerOnlyOff;
    catchup::set_keep(1825, true);
    let mut untunable = row();
    untunable.tunable = false;
    let mut state = fixture_state();
    state.submit(vec![untunable.clone()]);
    assert!(state.pending.contains_key(&untunable.id));
    CONTROL.tuner_only.store(true, Ordering::Relaxed);
    state.sync_switches();
    assert!(!state.pending.contains_key(&untunable.id));
    assert!(state.skipped.contains_key(&untunable.id));
    CONTROL.tuner_only.store(false, Ordering::Relaxed);
    state.sync_switches();
    assert!(state.pending.contains_key(&untunable.id));
}

/// A row the protection set drops at the retention edge is handed over once, so the deal-chart
/// map can serve the rest of its hour; a row the queue still holds stays known.
#[test]
fn prune_hands_over_the_rows_it_drops() {
    let _lock = SWITCH_LOCK.lock().unwrap();
    let _restore = Restore::new();
    let _settings = RetentionSettings::new();
    catchup::set_keep(1825, false);
    let mut skipped = row();
    skipped.emulator = true;
    let mut queued = row();
    queued.id.rec_id += 1;
    let mut state = fixture_state();
    state.submit(vec![skipped.clone(), queued.clone()]);
    let past_edge = skipped.close_ms + 1825 * DAY + 1;
    state.prune(past_edge);
    let dropped: Vec<_> = state.take_expired().into_iter().map(|t| t.id).collect();
    assert_eq!(dropped, vec![skipped.id]);
    assert!(state.take_expired().is_empty());
    assert!(state.known_trade(&queued.id).is_some());
}

/// Only the settled rows have a coverage answer. The live row joins at its deadline.
#[test]
fn borrowed_prepare_waits_for_recording_before_reading_coverage() {
    let _lock = SWITCH_LOCK.lock().unwrap();
    let _restore = Restore::new();
    let shape = catchup::Shape {
        margin_ms: 30_000,
        long_ms: DAY,
        tail_ms: 60_000,
    };
    let mut fresh = row();
    fresh.id.rec_id -= 1;
    fresh.close_ms = NOW - 1_000;
    fresh.open_ms = fresh.close_ms - 60_000;
    let ready = row();
    let mut complete = row();
    complete.id.rec_id += 1;
    let rows = vec![fresh.clone(), ready.clone(), complete.clone()];
    let held = |trade: &CatchupTrade| {
        assert_ne!(trade.id, fresh.id);
        if trade.id == complete.id {
            catchup::needed(trade, &shape)
        } else {
            Coverage::none()
        }
    };
    let mut state = fixture_state();
    state.submit(rows);
    let actual = state.prepare(held, NOW, &shape, true);
    // Independent expected values, not another call into the planner being checked.
    assert_eq!(actual.jobs.len(), 1);
    let job = &actual.jobs[0];
    assert_eq!(job.trade.id, ready.id);
    assert_eq!(job.missing, catchup::needed(&ready, &shape));
    assert_eq!(job.expires_at_ms, i64::MAX);
    assert_eq!(format!("{:?}", job.source), "Archive(BybitTradingDaily)");
    assert_eq!(actual.complete_ids, vec![complete.id]);
    assert!(state.pending.contains_key(&fresh.id));

    let mut fresh_only = fixture_state();
    fresh_only.submit(vec![fresh.clone()]);
    let retry_at = fresh.close_ms + 60_000 + 120_000;
    fresh_only.prepare(
        |_| panic!("fresh row reread before its fetch deadline"),
        retry_at - 1,
        &shape,
        true,
    );
    assert_eq!(
        fresh_only
            .prepare(|_| Coverage::none(), retry_at, &shape, true)
            .jobs
            .len(),
        1
    );
}

/// A timeout cannot justify a second download or a permanent refusal.
#[test]
fn unavailable_coverage_stays_pending_until_the_store_answers() {
    let _lock = SWITCH_LOCK.lock().unwrap();
    let _restore = Restore::new();
    let shape = catchup::Shape {
        margin_ms: 0,
        long_ms: DAY,
        tail_ms: 0,
    };
    let known = row();
    let mut offline = row();
    offline.id.rec_id += 1;
    offline.market = "OTHER".into();
    offline.venue = None;
    let mut state = fixture_state();
    state.submit(vec![known.clone(), offline.clone()]);
    let waiting = state.prepare_with(|_| None::<Coverage>, NOW, &shape, true);
    assert!(waiting.jobs.is_empty() && waiting.permanent_ids.is_empty());
    assert_eq!(state.pending.len(), 2);
    let next = state.prepare_with(
        |trade| (trade.id == known.id).then(|| catchup::needed(trade, &shape)),
        NOW,
        &shape,
        true,
    );
    assert_eq!(next.complete_ids, [known.id]);
    assert!(next.jobs.is_empty() && next.permanent_ids.is_empty());
    assert!(state.pending.contains_key(&offline.id));
    let empty = state.prepare(|_| Coverage::none(), NOW, &shape, true);
    assert_eq!(empty.permanent_ids, [offline.id]);
}

/// A revised listing can exclude an in-flight row without a global rule change.
#[test]
fn a_failed_pass_keeps_a_superseding_skipped_listing() {
    let _lock = SWITCH_LOCK.lock().unwrap();
    let _restore = Restore::new();
    let _settings = RetentionSettings::new();
    catchup::set_keep(1825, false);
    let cache = TradeCache::open_evictable(":memory:".into()).unwrap();
    let mut state = fixture_state();
    let mut trade = row();
    state.submit(vec![trade.clone()]);
    let shape = Shape {
        margin_ms: 0,
        long_ms: DAY,
        tail_ms: 0,
    };
    let job = state
        .prepare(|_| Coverage::none(), NOW, &shape, true)
        .jobs
        .remove(0);
    state.active = true;
    trade.emulator = true;
    state.submit(vec![trade.clone()]);
    state.finish(
        &cache,
        PassResult {
            finished: vec![executor::FinishedJob {
                job,
                failure: Some(Failure::Retry),
                fault: None,
                attempted: true,
                filed: Coverage::none(),
            }],
            archive_bytes: 0,
        },
        NOW,
    );
    assert!(state.skipped.contains_key(&trade.id));
    assert!(!state.pending.contains_key(&trade.id));
}
