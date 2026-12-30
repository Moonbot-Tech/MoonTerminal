//! Sharing, time boundaries and independent writer clocks on a deterministic GPUI executor.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use moon_core::config::presets::library::TilePeriod;
use moon_core::db::{self, ReadFail, ReportFilter, RowScope};

use super::super::report::{Generations, Point, ReportKey, Series};
use super::ReportRead;
use crate::load_state::LoadState;
use crate::test_support::fixtures;

mod scheduling;
mod updates;

/// Keep the month unchanged over midnight, so only the end of the line changes.
fn key(now: i64) -> ReportKey {
    let filter = ReportFilter {
        core_uids: vec![1],
        axis: moon_core::db::ReportAxis::from_measured(Default::default(), jiff::tz::TimeZone::UTC),
        rows: RowScope::ClosedAndOpenIfCurrent,
        ..Default::default()
    };
    ReportKey::at(filter, TilePeriod::CurMonth, now, Generations::default()).unwrap()
}

/// Two subscribers share both the pending job and its result, never a result for another filter.
#[test]
fn one_background_read_per_live_key() {
    let app = fixtures::visual_app();
    let calls = Arc::new(AtomicUsize::new(0));
    let now = 1_735_776_000;
    let first = key(now - 1);
    let next = key(now);
    assert_eq!(first.selection.filter, next.selection.filter);
    assert_ne!(first, next);
    let request = |key: &ReportKey| {
        let calls = calls.clone();
        app.update(|cx| {
            ReportRead::request_with(key, cx, move |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Err(ReadFail::NotReady)
            })
        })
    };
    let a = request(&first);
    let b = request(&first);
    let c = request(&next);
    assert_eq!(a.entity_id(), b.entity_id());
    assert_ne!(a.entity_id(), c.entity_id());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    app.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    app.update(|cx| {
        assert!(matches!(
            a.read(cx).result(&first).unwrap().data,
            LoadState::NotReady
        ));
        assert!(a.read(cx).result(&next).is_none());
    });
    let d = request(&first);
    assert_eq!(a.entity_id(), d.entity_id());
    let old = a.downgrade();
    drop((a, b, d));
    app.run_until_parked();
    assert!(old.upgrade().is_none());
    app.quit();
}

/// A burst may advance while a query is in flight or waiting for the Report's rate limit.
#[test]
fn refresh_keeps_the_last_value_and_coalesces_all_writers_until_due() {
    let app = fixtures::visual_app();
    let executor = app.update(|cx| cx.background_executor().clone());
    let calls = Arc::new(AtomicUsize::new(0));
    let mut key = key(1_735_776_000);
    let request = |key: &ReportKey| {
        let calls = calls.clone();
        app.update(|cx| {
            ReportRead::request_with(key, cx, move |_| {
                let token = db::current_read_cancellation().expect("SQLite cancellation scope");
                assert!(!token.is_cancelled());
                let mut totals = db::ReportTotals::default();
                totals.quotes.orders = calls.fetch_add(1, Ordering::SeqCst) as i64 + 1;
                Ok(Series {
                    total: Point {
                        totals,
                        outcomes: Default::default(),
                    },
                    days: Vec::new(),
                })
            })
        })
    };
    let entry = request(&key);
    app.run_until_parked();
    let shown = |key: &ReportKey| {
        app.update(|cx| {
            entry
                .read(cx)
                .result(key)
                .and_then(|result| result.data.data())
                .map(|series| series.total.totals.quotes.orders)
        })
    };
    let earlier = key.clone();
    let cancel = app.update(|cx| entry.read(cx).cancellation.clone());
    assert_eq!(shown(&key), Some(1));
    for n in 1..=12 {
        key.generations.reports = n;
        key.generations.valuation = n * 2;
        let copy = request(&key);
        assert_eq!(entry.entity_id(), copy.entity_id());
        assert_eq!(shown(&key), Some(1));
        app.run_until_parked();
    }
    assert!(app.update(|cx| entry.read(cx).refreshing()));
    executor.advance_clock(Duration::from_millis(4999));
    app.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    executor.advance_clock(Duration::from_millis(1));
    app.run_until_parked();
    assert_eq!(shown(&key), Some(2));
    assert!(!app.update(|cx| entry.read(cx).refreshing()));
    // A window that has not rendered for a while cannot rewind the shared demand.
    drop(request(&earlier));
    assert!(!app.update(|cx| entry.read(cx).refreshing()));
    assert_eq!(
        app.update(|cx| entry.read(cx).wanted.clone()),
        key.generations
    );
    let mut changed = key.clone();
    changed.selection.filter.core_uids = vec![2];
    let other = request(&changed);
    assert_ne!(other.entity_id(), entry.entity_id());
    assert_eq!(shown(&changed), None);
    app.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    key.generations.reports += 1;
    drop(request(&key));
    // GPUI releases dropped entities at the end of an application update.
    app.update(|_| drop(entry));
    app.run_until_parked();
    assert!(cancel.is_cancelled());
    executor.advance_clock(Duration::from_secs(10));
    app.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    app.quit();
}

/// Inject a typed read failure without opening a replica or monopolizing reader permits.
fn failure(kind: db::FailKind) -> ReadFail {
    ReadFail::failed(kind, "unavailable", "replica", "read", db::FailCode::None)
}

/// A changed generation may encounter a full reader budget. Publish the last good figure
/// with its error until the scheduled reread succeeds without another commit.
#[test]
fn retry_keeps_the_previous_value_and_clears_its_mark_on_success() {
    let app = fixtures::visual_app();
    let executor = app.update(|cx| cx.background_executor().clone());
    let calls = Arc::new(AtomicUsize::new(0));
    let mut key = key(1_735_776_000);
    let request = |key: &ReportKey| {
        let calls = calls.clone();
        app.update(|cx| {
            ReportRead::request_with(key, cx, move |_| {
                let n = calls.fetch_add(1, Ordering::SeqCst);
                if n == 1 {
                    return Err(failure(db::FailKind::Exhausted));
                }
                let mut totals = db::ReportTotals::default();
                totals.quotes.orders = n as i64 + 1;
                Ok(Series {
                    total: Point {
                        totals,
                        outcomes: Default::default(),
                    },
                    days: Vec::new(),
                })
            })
        })
    };
    let entry = request(&key);
    app.run_until_parked();
    key.generations.valuation += 1;
    drop(request(&key));
    app.run_until_parked();
    for (count, error) in [(1, Some(db::FailKind::Exhausted)), (3, None)] {
        executor.advance_clock(Duration::from_secs(5));
        app.run_until_parked();
        app.update(|cx| {
            let state = entry.read(cx);
            let result = state.result(&key).unwrap();
            assert_eq!(
                result.data.data().unwrap().total.totals.quotes.orders,
                count
            );
            assert_eq!(
                result.refresh_error.as_ref().and_then(ReadFail::kind),
                error
            );
            assert_eq!(state.refreshing(), error.is_some());
        });
    }
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    app.quit();
}

/// The first three retries are quick. Thereafter even a quiet market must recover on its
/// own, but a durable failure must never start an automatic retry.
#[test]
fn contention_keeps_slow_retries_until_success_but_corruption_stops() {
    for (kind, attempts) in [(db::FailKind::Busy, 4), (db::FailKind::Corrupt, 1)] {
        let app = fixtures::visual_app();
        let executor = app.update(|cx| cx.background_executor().clone());
        let calls = Arc::new(AtomicUsize::new(0));
        let key = key(1_735_776_000);
        let worker = calls.clone();
        let entry = app.update(|cx| {
            ReportRead::request_with(&key, cx, move |_| {
                if worker.fetch_add(1, Ordering::SeqCst) < 5 {
                    return Err(failure(kind));
                }
                Ok(Series {
                    total: Point {
                        totals: Default::default(),
                        outcomes: Default::default(),
                    },
                    days: Vec::new(),
                })
            })
        });
        app.run_until_parked();
        for _ in 0..5 {
            executor.advance_clock(Duration::from_secs(5));
            app.run_until_parked();
        }
        assert_eq!(calls.load(Ordering::SeqCst), attempts);
        app.update(|cx| {
            let state = entry.read(cx);
            assert!(matches!(
                state.result(&key).unwrap().data,
                LoadState::Failed(_)
            ));
        });
        let busy = kind == db::FailKind::Busy;
        assert_eq!(app.update(|cx| entry.read(cx).refreshing()), busy);
        for (elapsed, expected) in [(19, 4), (1, 5), (30, 6), (60, 6)] {
            executor.advance_clock(Duration::from_secs(elapsed));
            app.run_until_parked();
            assert_eq!(
                calls.load(Ordering::SeqCst),
                if busy { expected } else { 1 }
            );
        }
        app.update(|cx| {
            let state = entry.read(cx);
            assert!(!state.refreshing());
            assert_eq!(state.result(&key).unwrap().data.data().is_some(), busy);
        });
        app.quit();
    }
}

/// A replica restored without a writer generation must stop showing "waiting for data".
#[test]
fn a_missing_replica_can_reappear_without_a_writer_commit() {
    let app = fixtures::visual_app();
    let calls = Arc::new(AtomicUsize::new(0));
    let worker = calls.clone();
    let key = key(1_735_776_000);
    let entry = app.update(|cx| {
        ReportRead::request_with(&key, cx, move |_| {
            if worker.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(ReadFail::NotReady);
            }
            Ok(Series {
                total: Point {
                    totals: Default::default(),
                    outcomes: Default::default(),
                },
                days: Vec::new(),
            })
        })
    });
    app.run_until_parked();
    app.executor().advance_clock(Duration::from_secs(30));
    app.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(app.update(|cx| entry.read(cx).result(&key).unwrap().data.data().is_some()));
    app.quit();
}

/// Two seconds of query work means a twenty second pause from completion, even if a
/// writer advances immediately. Count it on the deterministic background clock.
#[test]
fn expensive_refresh_waits_ten_read_durations_after_completion() {
    let app = fixtures::visual_app();
    let executor = app.update(|cx| cx.background_executor().clone());
    let calls = Arc::new(AtomicUsize::new(0));
    let worker = calls.clone();
    let mut key = key(1_735_776_000);
    let time = executor.clone();
    let entry = app.update(|cx| {
        ReportRead::request_with(&key, cx, move |_| {
            worker.fetch_add(1, Ordering::SeqCst);
            time.advance_clock(Duration::from_secs(2));
            Ok(Series {
                total: Point {
                    totals: Default::default(),
                    outcomes: Default::default(),
                },
                days: Vec::new(),
            })
        })
    });
    app.run_until_parked();
    key.generations.reports += 1;
    let worker = calls.clone();
    app.update(|cx| {
        drop(ReportRead::request_with(&key, cx, move |_| {
            worker.fetch_add(1, Ordering::SeqCst);
            Err(failure(db::FailKind::Corrupt))
        }))
    });
    app.run_until_parked();
    executor.advance_clock(Duration::from_secs(19));
    app.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    executor.advance_clock(Duration::from_secs(1));
    app.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    drop(entry);
    app.quit();
}

/// A number and a line join the same live read. Dropping the last line must turn off
/// calendar work on the next generation even if the number never unmounts.
#[test]
fn calendar_work_tracks_only_mounted_lines_of_the_shared_selection() {
    let app = fixtures::visual_app();
    let mut key = key(1_735_776_000);
    let calendar = Arc::new(std::sync::Mutex::new(Vec::new()));
    let make = |key: &ReportKey| {
        let calendar = calendar.clone();
        app.update(|cx| {
            ReportRead::request_with(key, cx, move |selection| {
                calendar.lock().unwrap().push(selection.daily);
                let point = || Point {
                    totals: Default::default(),
                    outcomes: Default::default(),
                };
                Ok(Series {
                    total: point(),
                    days: selection.daily.then(point).into_iter().collect(),
                })
            })
        })
    };
    let entry = make(&key);
    app.run_until_parked();
    let first = app.update(|cx| entry.update(cx, |state, cx| state.watch(None, true, cx)));
    let other = make(&key);
    assert_eq!(other.entity_id(), entry.entity_id());
    let second = app.update(|cx| other.update(cx, |state, cx| state.watch(None, true, cx)));
    drop(first);
    app.run_until_parked();
    app.executor().advance_clock(Duration::from_secs(5));
    app.run_until_parked();
    drop(second);
    key.generations.reports += 1;
    drop(make(&key));
    app.run_until_parked();
    app.executor().advance_clock(Duration::from_secs(5));
    app.run_until_parked();
    assert_eq!(*calendar.lock().unwrap(), [false, true, false]);
    app.quit();
}

/// Run every other runnable future while the simulated database is occupied. A second
/// drain would now overlap the first even on a single-threaded test executor.
#[test]
fn a_backlog_waits_in_one_queue_and_a_retired_tile_does_not_read() {
    let app = fixtures::visual_app();
    let calls = Arc::new(AtomicUsize::new(0));
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    app.update(|cx| cx.default_global::<super::Reads>().running = true);
    let mut readers = Vec::new();
    for core in 1..=10 {
        let mut key = key(1_735_776_000);
        key.selection.filter.core_uids = vec![core];
        let worker = calls.clone();
        let busy = active.clone();
        let maximum = peak.clone();
        let executor = app.update(|cx| cx.background_executor().clone());
        readers.push(app.update(|cx| {
            ReportRead::request_with(&key, cx, move |_| {
                let count = busy.fetch_add(1, Ordering::SeqCst) + 1;
                maximum.fetch_max(count, Ordering::SeqCst);
                executor.run_until_parked();
                worker.fetch_add(1, Ordering::SeqCst);
                busy.fetch_sub(1, Ordering::SeqCst);
                Err(failure(db::FailKind::Corrupt))
            })
        }));
    }
    app.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    app.update(|cx| {
        assert_eq!(cx.default_global::<super::Reads>().pending.len(), 10);
        readers.truncate(3);
    });
    app.update(|cx| {
        cx.default_global::<super::Reads>().running = false;
        super::Reads::start(cx);
        super::Reads::start(cx);
    });
    app.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(peak.load(Ordering::SeqCst), 1, "concurrent tile queries");
    assert_eq!(active.load(Ordering::SeqCst), 0);
    app.update(|cx| assert!(!cx.default_global::<super::Reads>().running));
    app.quit();
}

/// Equal sums of writer counters are different snapshots. A change to any row rule splits a read.
#[test]
fn filter_and_generation_identity_are_lossless() {
    let base = key(1_735_776_000);
    let mut previous = Vec::new();
    for edit in [
        |key: &mut ReportKey| key.generations.reports = 1,
        |key: &mut ReportKey| key.generations.valuation = 1,
        |key: &mut ReportKey| key.generations.attachment = Some(2),
        |key: &mut ReportKey| key.generations.rejections.push((1, 1)),
        |key: &mut ReportKey| key.generations.recovery = Some(1),
        |key: &mut ReportKey| key.selection.filter.core_uids = vec![2],
        |key: &mut ReportKey| key.selection.filter.rows = RowScope::Closed,
        |key: &mut ReportKey| {
            key.selection.filter.valuation = db::valuation::ValuationMode::Current
        },
        |key: &mut ReportKey| key.selection.filter.emulator = Some(true),
        |key: &mut ReportKey| key.selection.filter.enabled_strategies_only = true,
        |key: &mut ReportKey| key.selection.filter.coin = "XALPHA".to_owned(),
        |key: &mut ReportKey| {
            key.selection.filter.axis.observe(
                1,
                moon_core::db::OffsetSegment {
                    from_utc: 0,
                    offset_secs: 3600,
                },
            );
        },
    ] {
        let mut changed = base.clone();
        edit(&mut changed);
        assert_ne!(base, changed);
        assert!(!previous.contains(&changed));
        previous.push(changed);
    }
}
