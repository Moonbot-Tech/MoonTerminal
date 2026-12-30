//! Timing and admission are observed at the worker boundary, on the shared virtual clock.

use std::sync::Mutex;

use super::super::Reads;
use super::*;

/// A nonempty, successful period result. A measured zero and a missing result are different.
fn series(orders: i64) -> Series {
    let mut totals = db::ReportTotals::default();
    totals.quotes.orders = orders;
    Series {
        total: Point {
            totals,
            outcomes: Default::default(),
        },
        days: Vec::new(),
    }
}

/// A suspended machine can make a short read appear to have taken several minutes.
#[test]
fn a_long_read_cannot_postpone_a_new_commit_beyond_two_minutes() {
    let app = fixtures::visual_app();
    let mut key = key(1_735_776_000);
    let time = app.update(|cx| cx.background_executor().clone());
    let entry = app.update(|cx| {
        ReportRead::request_with(&key, cx, move |_| {
            time.advance_clock(Duration::from_secs(600));
            Ok(series(10))
        })
    });
    app.run_until_parked();
    key.generations.reports += 1;
    app.update(|cx| drop(ReportRead::request_with(&key, cx, |_| Ok(series(11)))));
    app.run_until_parked();
    for (seconds, expected) in [(119, 10), (1, 11)] {
        app.executor().advance_clock(Duration::from_secs(seconds));
        app.run_until_parked();
        app.update(|cx| {
            let state = entry.read(cx);
            let result = state.result(&key).unwrap();
            assert_eq!(
                result.data.data().unwrap().total.totals.quotes.orders,
                expected
            );
        });
    }
    app.quit();
}

/// Over an existing backlog a new year beats a refresh, but a new day beats both.
#[test]
fn missing_figures_go_first_then_shorter_periods_with_fifo_ties() {
    backlog(false, &[1, 2, 5, 4, 6, 3, 1, 2]);
}

/// The year refresh reaches its limit while another read owns the only slot.
/// No later arrival should be required to promote it ahead of a new daily value.
#[test]
fn an_overdue_year_refresh_precedes_new_short_requests() {
    backlog(true, &[1, 2, 2, 5, 4, 6, 3, 1]);
}

/// The same requests differ only in time already spent in the queue.
fn backlog(held: bool, expected: &[u64]) {
    let app = fixtures::visual_app();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let request = |core, period, generation| {
        let now = 1_735_776_000;
        let mut filter = key(now).selection.filter;
        filter.core_uids = vec![core];
        let mut key = ReportKey::at(filter, period, now, Generations::default()).unwrap();
        key.generations.reports = generation;
        let calls = calls.clone();
        let entry = app.update(|cx| {
            ReportRead::request_with(&key, cx, move |s| {
                calls.lock().unwrap().push(s.filter.core_uids[0]);
                Ok(series(1))
            })
        });
        app.run_until_parked();
        entry
    };
    let daily = request(1, TilePeriod::Today, 0);
    let annual = request(2, TilePeriod::Days365, 0);
    assert_eq!(*calls.lock().unwrap(), [1, 2]);
    app.executor().advance_clock(Duration::from_secs(5));
    app.update(|cx| cx.default_global::<Reads>().running = true);
    assert_eq!(annual, request(2, TilePeriod::Days365, 1));
    if held {
        app.executor().advance_clock(Duration::from_secs(2));
    }
    assert_eq!(daily, request(1, TilePeriod::Today, 1));
    let pending = [
        request(3, TilePeriod::Days365, 0),
        request(4, TilePeriod::Days7, 0),
        request(5, TilePeriod::Today, 0),
        request(6, TilePeriod::Days7, 0),
    ];
    if held {
        app.executor().advance_clock(Duration::from_secs(119));
    }
    app.update(|cx| {
        cx.default_global::<Reads>().running = false;
        Reads::start(cx);
    });
    app.run_until_parked();
    assert_eq!(calls.lock().unwrap().as_slice(), expected);
    drop((pending, daily, annual));
    app.quit();
}

/// Reopening the exact same selection reuses its last scalar and its remaining pause,
/// without keeping the original reader, query or background task alive.
#[test]
fn returning_keeps_the_figure_and_cooldown_but_never_another_scope() {
    let app = fixtures::visual_app();
    let now = 1_735_776_000;
    let first = key(now);
    let clock = app.update(|cx| cx.background_executor().clone());
    let old = app.update(|cx| {
        ReportRead::request_with(&first, cx, move |_| {
            clock.advance_clock(Duration::from_secs(3));
            Ok(series(7))
        })
    });
    app.run_until_parked();
    let weak = old.downgrade();
    let cancel = app.update(|cx| old.read(cx).cancellation.clone());
    app.update(|_| drop(old));
    app.run_until_parked();
    assert!(weak.upgrade().is_none() && cancel.is_cancelled());
    app.executor().advance_clock(Duration::from_secs(11));
    let mut other = first.clone();
    other.selection.filter.core_uids = vec![2];
    for unrelated in [other, key(now - 1)] {
        app.update(|cx| {
            let different =
                ReportRead::request_with(&unrelated, cx, |_| panic!("retired selection"));
            assert!(
                different
                    .read(cx)
                    .result(&unrelated)
                    .unwrap()
                    .data
                    .data()
                    .is_none()
            );
        });
    }
    let entry = app.update(|cx| ReportRead::request_with(&first, cx, |_| Ok(series(8))));
    let check = |amount, pending| {
        app.update(|cx| {
            let state = entry.read(cx);
            let value = state
                .result(&first)
                .unwrap()
                .data
                .data()
                .map(|s| s.total.totals.quotes.orders);
            assert_eq!(value, Some(amount));
            assert_eq!(state.refreshing(), pending);
        })
    };
    check(7, true);
    app.run_until_parked();
    app.executor().advance_clock(Duration::from_secs(18));
    app.run_until_parked();
    check(7, true);
    app.executor().advance_clock(Duration::from_secs(1));
    app.run_until_parked();
    check(8, false);
    app.quit();
}
