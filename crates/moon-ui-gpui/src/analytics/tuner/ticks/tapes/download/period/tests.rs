use jiff::civil::date;
use moon_core::market::tape_download::Reach;

use super::{cut, days_to, is_within, last_filed, month_before, span, text, within};

const DAY_MS: i64 = 86_400_000;

/// 2026-12-26 00:00 UTC.
const TODAY: i64 = 1_798_243_200_000;

fn reach(from_ms: i64, files_to_ms: i64, to_ms: i64) -> Reach {
    Reach {
        from_ms,
        files_to_ms,
        to_ms,
    }
}

/// A day the exchange has only a part of is asked for by that part: today up to now, and the first one
/// from where the exchange begins.
///
/// Mutation: ask for whole days, and an order that ends today is told that a part cannot be had.
#[test]
fn the_ends_are_as_far_as_the_exchange_gives() {
    let now = TODAY + 5 * 3_600_000;
    let of = reach(TODAY - 60 * DAY_MS + 3_600_000, TODAY - DAY_MS, now);
    let all = within(&of);
    assert_eq!(all, (date(2026, 10, 27), date(2026, 12, 26)));
    assert_eq!(span(all, &of), (of.from_ms, now - 1));
    let inner = (date(2026, 11, 1), date(2026, 11, 30));
    let (from, to) = span(inner, &of);
    assert_eq!((to - from + 1) / DAY_MS, 30);
    assert_eq!(from.rem_euclid(DAY_MS), 0);
}

/// Where only files are given, the day the next file is still to come for is not offered.
///
/// Mutation: take `to_ms` for a moment that can be had, and the calendar offers a day with no file.
#[test]
fn a_day_without_its_file_is_not_offered() {
    let of = reach(TODAY - 60 * DAY_MS, TODAY - DAY_MS, TODAY - DAY_MS);
    assert_eq!(within(&of).1, date(2026, 12, 24));
    assert_eq!(last_filed(&of), Some(date(2026, 12, 24)));
    let pages = reach(TODAY - 60 * DAY_MS, TODAY - 60 * DAY_MS, TODAY);
    assert_eq!(last_filed(&pages), None);
}

#[test]
fn days_are_told_as_short_as_they_can_be() {
    let of = |from, to| text((from, to));
    assert_eq!(of(date(2026, 11, 1), date(2026, 11, 30)), "11.2026");
    assert_eq!(
        of(date(2026, 11, 1), date(2026, 11, 29)),
        "01.11–29.11.2026"
    );
    assert_eq!(of(date(2026, 11, 5), date(2026, 11, 5)), "05.11.2026");
    assert_eq!(
        of(date(2025, 12, 31), date(2026, 1, 1)),
        "31.12.2025–01.01.2026"
    );
}

/// The ready periods stay inside what the exchange gives, and are not offered outside of it.
#[test]
fn ready_periods_are_cut_to_the_exchange() {
    let all = (date(2026, 11, 20), date(2026, 12, 24));
    let month = month_before(date(2026, 12, 26));
    assert_eq!(month, (date(2026, 11, 1), date(2026, 11, 30)));
    assert_eq!(month_before(date(2026, 1, 31)).0, date(2025, 12, 1));
    let cut_month = cut(month, all);
    assert_eq!(cut_month, Some((date(2026, 11, 20), date(2026, 11, 30))));
    assert!(is_within(cut_month.unwrap_or(month), all) && !is_within(month, all));
    assert_eq!(cut(month_before(date(2026, 11, 20)), all), None);
    let week = days_to(all.1, 7);
    assert_eq!(week, (date(2026, 12, 18), date(2026, 12, 24)));
}
