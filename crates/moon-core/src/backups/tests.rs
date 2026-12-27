//! Daily schedule regression tests.

use super::*;

/// Removing a daily launcher or bypassing the shared wake must not silently disable maintenance.
#[test]
fn daily_wake_launches_compaction_and_all_backup_domains() {
    let mut calls = Vec::new();
    launch_due_jobs_with(|domain| calls.push(domain));
    assert_eq!(
        calls,
        [
            DailyDomain::Settings,
            DailyDomain::OrderTraces,
            DailyDomain::ExitFills,
            DailyDomain::BacktestSets,
            DailyDomain::Strategy,
            DailyDomain::Compaction,
        ]
    );
}

/// Removing the exact-noon `>=` boundary would leave the new day's slots pending until tomorrow.
#[test]
fn exact_noon_belongs_to_the_new_daily_slot() {
    let noon = 20_000 * DAY_MS + NOON_MS;

    assert_eq!(due_slot_ms(noon - 1), noon - DAY_MS);
    assert_eq!(due_slot_ms(noon), noon);
}

/// Using a fixed 24-hour sleep after work would move every later run by the backup duration.
#[test]
fn next_noon_delay_uses_the_completion_clock() {
    let noon = 20_000 * DAY_MS + NOON_MS;
    let completed = noon + 5 * 60 * 1_000;

    assert_eq!(
        delay_to_next_noon(completed),
        Duration::from_millis((DAY_MS - 5 * 60 * 1_000) as u64)
    );
}

/// Omitting the completion wake would lose noon when an already-running job crosses the boundary.
#[test]
fn a_job_crossing_noon_requests_the_new_daily_slot() {
    let noon = 20_000 * DAY_MS + NOON_MS;

    assert!(daily_slot_advanced(noon - 1, noon));
    assert!(!daily_slot_advanced(noon, noon + 60_000));
}
