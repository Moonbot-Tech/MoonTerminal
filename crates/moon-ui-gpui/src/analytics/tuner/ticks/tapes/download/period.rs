//! The days a download is of. They are the days of UTC: the exchanges cut their files by it, so a
//! month that is a month there is one file and not thirty.

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};
use moon_core::market::tape_download::Reach;

const DAY_MS: i64 = 86_400_000;

/// The first and the last day, both included.
pub(super) type Days = (Date, Date);

fn day_of(ms: i64) -> Date {
    let at = Timestamp::from_millisecond(ms).unwrap_or(Timestamp::UNIX_EPOCH);
    at.to_zoned(TimeZone::UTC).date()
}

fn starts(day: Date) -> i64 {
    let at = day.to_zoned(TimeZone::UTC);
    at.map_or(0, |at| at.timestamp().as_millisecond())
}

/// The days an exchange gives anything of.
pub(super) fn within(reach: &Reach) -> Days {
    (day_of(reach.from_ms), day_of(reach.to_ms - 1))
}

/// The last day that lies in a file as a rule; `None` where there are no files.
pub(super) fn last_filed(reach: &Reach) -> Option<Date> {
    (reach.files_to_ms > reach.from_ms).then(|| day_of(reach.files_to_ms - 1))
}

pub(super) fn is_within(days: Days, all: Days) -> bool {
    all.0 <= days.0 && days.1 <= all.1
}

/// The moments of the days, both included, Unix ms: as much of the first and the last one as the
/// exchange gives.
pub(super) fn span(days: Days, reach: &Reach) -> (i64, i64) {
    let to = starts(days.1).saturating_add(DAY_MS - 1);
    (starts(days.0).max(reach.from_ms), to.min(reach.to_ms - 1))
}

/// The month before the one a day is in.
pub(super) fn month_before(day: Date) -> Days {
    let last = day.first_of_month().yesterday().unwrap_or(day);
    (last.first_of_month(), last)
}

/// So many days that end with one.
pub(super) fn days_to(last: Date, count: i32) -> Days {
    let first = last.checked_sub((count - 1).days()).unwrap_or(last);
    (first, last)
}

/// As much of the days as the exchange gives.
pub(super) fn cut(days: Days, all: Days) -> Option<Days> {
    let cut = (days.0.max(all.0), days.1.min(all.1));
    (cut.0 <= cut.1).then_some(cut)
}

/// The days in words: a whole month as one, and nothing said twice.
pub(super) fn text((from, to): Days) -> String {
    let full = "%d.%m.%Y";
    if from == to {
        return from.strftime(full).to_string();
    }
    let is_month = from == from.first_of_month() && to == from.last_of_month();
    if is_month {
        return from.strftime("%m.%Y").to_string();
    }
    let short = if from.year() == to.year() {
        "%d.%m"
    } else {
        full
    };
    format!("{}–{}", from.strftime(short), to.strftime(full))
}

#[cfg(test)]
mod tests;
