//! What a period is put together from: month files where the whole month is wanted, day files for
//! the rest, the exchange's own requests for the hours no file has yet, and a name for what is not
//! to be had.

use std::sync::atomic::AtomicBool;

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::Offset;
use moon_tape_model::coverage::Coverage;

use super::index::Index;
use super::web::{Halt, Line};
use super::{BulkError, Cause, File, Piece, Plan, Source};
use crate::fetch::archive::utc_midnight_ms;
use crate::fetch::venue_caps::{
    BulkRoute, RETENTION_SAFETY_MS, TradeRoute, bulk_kind, bulk_route, trade_route,
};
use crate::venue::Venue;

const DAY_MS: i64 = 86_400_000;

/// How far behind now the newest trades asked for are: an exchange's list of them is filled in with
/// a delay, and what is said to be whole must be.
pub const SETTLE_MS: i64 = 10_000;

/// How far back an exchange's past trades can be had, whatever the market.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reach {
    /// The earliest moment there is anything for, Unix ms. A coin listed later begins later.
    pub from_ms: i64,
    /// Up to when files are out as a rule; from there to `to_ms` it takes many small requests,
    /// which are slow. A file may be late (Gate's futures for November 2026 were still not out on
    /// 25 December): a plan looks. Equal to `from_ms` where there are no files at all.
    pub files_to_ms: i64,
    /// Up to when the trades can be had now.
    pub to_ms: i64,
}

/// Why an exchange's past trades cannot be had.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoReach {
    /// It gives no past trades at all: Hyperliquid and HTX.
    NoSource,
    /// It gives them, but how it counts them for this market has not been checked.
    Unchecked,
}

/// How far back the trades of an exchange can be had.
///
/// Args:
///     venue: The exchange and its kind of market.
///     market: One market of it, or `None` to ask about the exchange.
///     now_ms: Now, by the clock the caller trusts.
pub fn reach(venue: Venue, market: Option<&str>, now_ms: i64) -> Result<Reach, NoReach> {
    let files = market.map_or(bulk_kind(venue), |market| bulk_route(venue, market));
    let pages = trade_route(venue).map(|route| pages_from(route, now_ms));
    if files.is_none() && pages.is_none() {
        return Err(match bulk_kind(venue) {
            Some(_) => NoReach::Unchecked,
            None => NoReach::NoSource,
        });
    }
    // The files of an exchange begin years before its requests do.
    let from_ms = match files {
        Some(route) => starts(route, route.first_day()),
        None => pages.unwrap_or(now_ms),
    };
    let files_to_ms = files.map_or(from_ms, |route| {
        // What has had a day and a half to come out: as a rule, more than enough.
        file_starts(route, now_ms - 36 * 3_600_000)
    });
    Ok(Reach {
        from_ms,
        files_to_ms,
        to_ms: match pages {
            Some(_) => now_ms - SETTLE_MS,
            None => files_to_ms,
        },
    })
}

/// Since when an exchange's requests answer. Near their edge an answer of no trades may only mean
/// that they are gone, so a day of it is given up; Binance's futures refuse outright instead.
fn pages_from(route: TradeRoute, now_ms: i64) -> i64 {
    match route.retention_ms() {
        None => i64::MIN,
        Some(kept) if kept <= 2 * DAY_MS => now_ms - kept + RETENTION_SAFETY_MS,
        Some(kept) => now_ms - kept + DAY_MS,
    }
}

/// The archive's day a moment falls on.
fn day_of(route: BulkRoute, ms: i64) -> Date {
    let local = Timestamp::from_millisecond(ms.saturating_add(route.east_ms()));
    Offset::UTC
        .to_datetime(local.unwrap_or(Timestamp::UNIX_EPOCH))
        .date()
}

/// When an archive's day begins, Unix ms.
fn starts(route: BulkRoute, day: Date) -> i64 {
    utc_midnight_ms(day) - route.east_ms()
}

/// The day after.
fn next(day: Date) -> Date {
    day.tomorrow().unwrap_or(day)
}

/// See [`super::Bulk::plan`].
pub(super) fn plan(
    line: &Line,
    venue: Venue,
    market: &str,
    (from_ms, to_ms): (i64, i64),
    now_ms: i64,
    stop: &AtomicBool,
) -> Result<Plan, BulkError> {
    let wanted = Coverage::one((from_ms, to_ms));
    let route = bulk_route(venue, market);
    let (mut pieces, mut refused) = (Vec::new(), None);
    if let Some(route) = route {
        match files(line, route, market, &wanted, now_ms, stop) {
            Ok(files) => pieces = files,
            Err(Halt::End(error)) => return Err(error),
            Err(Halt::Refused(why) | Halt::Damaged(why)) => refused = Some(why),
        }
    }
    let held = Coverage::from_spans(pieces.iter().map(|piece| (piece.from_ms, piece.to_ms)));
    for &span in wanted.minus(&held).spans() {
        without_files(venue, route, span, now_ms, refused.as_deref(), &mut pieces);
    }
    pieces.sort_by_key(|piece| piece.from_ms);
    Ok(Plan {
        venue,
        market: market.to_owned(),
        pieces,
    })
}

/// The files that hold a part of `wanted`, clipped to it.
fn files(
    line: &Line,
    route: BulkRoute,
    market: &str,
    wanted: &Coverage,
    now_ms: i64,
    stop: &AtomicBool,
) -> Result<Vec<Piece>, Halt> {
    let mut index = Index::new(line, route, market, stop);
    let name = index.market().to_owned();
    // Every day the archive may have by now, whole or not in what is wanted, month by month.
    let mut months: Vec<Vec<Date>> = Vec::new();
    for &(from, to) in wanted.spans() {
        let mut day = day_of(route, from).max(route.first_day());
        while starts(route, day) <= to && starts(route, next(day)) <= now_ms {
            match months.last_mut() {
                Some(month) if month[0].first_of_month() == day.first_of_month() => month.push(day),
                _ => months.push(vec![day]),
            }
            day = next(day);
        }
    }
    let over = |month: &[Date]| starts(route, next(month[0].last_of_month())) <= now_ms;
    let whole = |month: &[Date]| month.len() == month[0].days_in_month() as usize;
    let month_url = |month: &[Date]| route.month_url(&name, month[0]).filter(|_| over(month));

    // First the months that are wanted whole, or that there are no days for.
    let has_days = |month: &[Date]| route.day_url(&name, month[0]).is_some();
    let (mut found, mut left) = (Vec::new(), Vec::new());
    let look = |index: &mut Index, months: Vec<Vec<Date>>| {
        let (asked, urls): (Vec<_>, Vec<_>) = (months.into_iter())
            .map(|month| (month_url(&month), month))
            .map(|(url, month)| (month, url))
            .unzip();
        let known: Vec<String> = urls.iter().flatten().cloned().collect();
        let mut held = index.find(&known)?.into_iter();
        let mut out = Vec::new();
        for (month, url) in asked.into_iter().zip(urls) {
            let file = url.and_then(|url| Some((url, held.next()??)));
            out.push((month, file));
        }
        Ok::<_, Halt>(out)
    };
    let (by_month, by_day): (Vec<_>, Vec<_>) =
        (months.into_iter()).partition(|month| whole(month) || !has_days(month));
    for (month, file) in look(&mut index, by_month)? {
        match file {
            Some((url, held)) => found.push(File {
                url,
                from_ms: starts(route, month[0].first_of_month()),
                to_ms: starts(route, next(month[0].last_of_month())) - 1,
                bytes: held.bytes,
            }),
            None if has_days(&month) => left.push(month),
            None => {}
        }
    }
    // Then the days of the others.
    left.extend(by_day);
    left.sort();
    let days: Vec<Date> = left.iter().flatten().copied().collect();
    let urls: Vec<String> = (days.iter())
        .filter_map(|day| route.day_url(&name, *day))
        .collect();
    let held = index.find(&urls)?;
    let mut held = days.iter().zip(urls).zip(held);
    let mut short = Vec::new();
    for month in left {
        let days: Vec<_> = held.by_ref().take(month.len()).collect();
        // Only a month begun or ended in the middle can be made up for by its own file.
        let all = days.iter().all(|(_, held)| held.is_some());
        let files = days.into_iter().filter_map(|((day, url), held)| {
            Some(File {
                url,
                from_ms: starts(route, *day),
                to_ms: starts(route, next(*day)) - 1,
                bytes: held?.bytes,
            })
        });
        let files: Vec<File> = files.collect();
        match all || whole(&month) {
            true => found.extend(files),
            false => short.push((month, files)),
        }
    }
    let (months, days): (Vec<_>, Vec<_>) = short.into_iter().unzip();
    for ((month, file), days) in look(&mut index, months)?.into_iter().zip(days) {
        match file {
            Some((url, held)) => found.push(File {
                url,
                from_ms: starts(route, month[0].first_of_month()),
                to_ms: starts(route, next(month[0].last_of_month())) - 1,
                bytes: held.bytes,
            }),
            None => found.extend::<Vec<File>>(days),
        }
    }
    index.weigh(&mut found.iter_mut().collect::<Vec<_>>())?;

    let mut pieces = Vec::new();
    for file in found {
        let part = wanted.clip(&Coverage::one((file.from_ms, file.to_ms)));
        pieces.extend(part.spans().iter().map(|&(from_ms, to_ms)| Piece {
            from_ms,
            to_ms,
            source: Source::File(file.clone()),
        }));
    }
    Ok(pieces)
}

/// What a stretch with no file is to be had from, or why it is not.
fn without_files(
    venue: Venue,
    route: Option<BulkRoute>,
    (from_ms, to_ms): (i64, i64),
    now_ms: i64,
    refused: Option<&str>,
    pieces: &mut Vec<Piece>,
) {
    let pages = trade_route(venue);
    // Before this a file that is not there is not late but missing, and its trades with it: asking
    // page by page for years before a coin was listed would bring nothing.
    let late_ms = route.map_or(i64::MIN, |route| {
        file_starts(route, now_ms - route.publish_lag_ms())
    });
    let absent = match (refused, route, pages) {
        (Some(why), ..) => Cause::Refused(why.to_owned()),
        (_, Some(_), _) => Cause::NoFile,
        (_, None, Some(_)) => Cause::OutOfRetention,
        (_, None, None) => Cause::NoSource,
    };
    let waiting = match (route, pages) {
        (Some(_), _) => Cause::NotPublished,
        (None, Some(_)) => Cause::OutOfRetention,
        (None, None) => Cause::NoSource,
    };
    let mut add = |from: i64, to: i64, source: Source| {
        let (from_ms, to_ms) = (from.max(from_ms), to.min(to_ms));
        if from_ms <= to_ms {
            pieces.push(Piece {
                from_ms,
                to_ms,
                source,
            });
        }
    };
    add(i64::MIN, late_ms.saturating_sub(1), Source::None(absent));
    let Some(route) = pages else {
        return add(late_ms, i64::MAX, Source::None(waiting));
    };
    // The trades of this very moment are for later.
    let settled_ms = now_ms - SETTLE_MS;
    let first_ms = (late_ms.max(pages_from(route, now_ms))).min(settled_ms + 1);
    add(late_ms, first_ms - 1, Source::None(waiting));
    add(first_ms, settled_ms, Source::Pages(route));
    let later = Source::None(Cause::NotPublished);
    add(first_ms.max(settled_ms + 1), i64::MAX, later);
}

/// The beginning of the file, a day's or else a month's, that a moment falls into.
fn file_starts(route: BulkRoute, ms: i64) -> i64 {
    let day = day_of(route, ms);
    match route.day_url("", day) {
        Some(_) => starts(route, day),
        None => starts(route, day.first_of_month()),
    }
}

#[cfg(test)]
mod tests;
