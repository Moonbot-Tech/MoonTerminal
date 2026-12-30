//! User-selected civil-time conversion over UTC Unix timestamps.
//!
//! Persistence, protocols, logs, and market-data minutes keep UTC instants. This module is the
//! shared seam for UI dates and analytical grouping that must follow one selected IANA zone,
//! including historical daylight-saving transitions.

use jiff::civil::{Date, DateTime, Time};
use jiff::tz::{AmbiguousOffset, Offset, TimeZone, TimeZoneDatabase};
use jiff::{SignedDuration, Span, Timestamp};

/// How a local picker value resolves when the wall clock repeats during a fall-back transition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalBoundary {
    /// The first occurrence, used by inclusive lower bounds.
    Lower,
    /// The last occurrence, used by inclusive or exclusive upper bounds.
    Upper,
}

/// Resolve an IANA zone id through jiff's database, the one lookup every zone name goes through.
///
/// jiff reads the system's zoneinfo first (Linux, macOS), so a tzdata update refreshes the rules
/// without a release; Windows and a host with no zoneinfo at all get the compiled-in copy. A host
/// whose zoneinfo exists but lacks the requested zone (a trimmed container) would otherwise fail
/// the lookup outright, so the compiled-in copy is asked second rather than letting a valid id
/// turn into UTC on that machine alone.
///
/// Args:
///     id: IANA zone id such as `Europe/Warsaw`.
///
/// Returns:
///     The zone, or `None` when neither database knows the id.
pub fn zone_by_name(id: &str) -> Option<TimeZone> {
    jiff::tz::db()
        .get(id)
        .or_else(|_| TimeZoneDatabase::bundled().get(id))
        .ok()
}

/// Resolve a persisted IANA zone id into the display zone, UTC when it is absent or unknown.
///
/// Any valid IANA id is kept exactly, including zones outside the header clock's curated city
/// list: a first-run system zone must not turn into UTC after a restart. Every surface that states
/// civil time from a saved zone id resolves it here, so the desktop and the Telegram reports agree.
///
/// Args:
///     zone_id: Persisted IANA zone id, if one was selected.
///
/// Returns:
///     The exact zone, or UTC.
pub fn zone_or_utc(zone_id: Option<&str>) -> TimeZone {
    zone_id.and_then(zone_by_name).unwrap_or(TimeZone::UTC)
}

/// Convert UTC Unix seconds into the selected IANA zone.
///
/// Args:
///     secs: UTC Unix timestamp in seconds.
///     zone: Selected display zone.
///
/// Returns:
///     The zone's civil date and time, or `None` outside jiff's representable range.
pub fn at(secs: i64, zone: &TimeZone) -> Option<DateTime> {
    Timestamp::from_second(secs)
        .ok()
        .map(|value| zone.to_datetime(value))
}

/// Convert UTC Unix milliseconds into the selected IANA zone.
///
/// Args:
///     millis: UTC Unix timestamp in milliseconds.
///     zone: Selected display zone.
///
/// Returns:
///     The zone's civil date and time, or `None` outside jiff's representable range.
pub fn at_millis(millis: i64, zone: &TimeZone) -> Option<DateTime> {
    Timestamp::from_millisecond(millis)
        .ok()
        .map(|value| zone.to_datetime(value))
}

/// Read a civil date-time as if it were UTC, in Unix milliseconds: the "wall-clock axis" on which
/// civil grids (buckets, chart ticks) are laid out before each boundary is resolved in a zone.
///
/// Args:
///     local: Civil date and time.
///
/// Returns:
///     Wall-clock milliseconds, or `None` outside jiff's representable range.
pub fn wall_millis(local: DateTime) -> Option<i64> {
    Offset::UTC
        .to_timestamp(local)
        .ok()
        .map(Timestamp::as_millisecond)
}

/// Inverse of [`wall_millis`]: the civil date-time a wall-clock millisecond value stands for.
///
/// Args:
///     millis: Wall-clock milliseconds.
///
/// Returns:
///     Civil date and time, or `None` outside jiff's representable range.
pub fn wall_from_millis(millis: i64) -> Option<DateTime> {
    Timestamp::from_millisecond(millis)
        .ok()
        .map(|value| Offset::UTC.to_datetime(value))
}

/// Resolve a whole-minute civil picker value into a UTC Unix instant.
///
/// Ambiguous fall-back minutes use the occurrence selected by `boundary`. A spring-forward gap
/// clamps to the first valid local minute after the gap, so a picker never invents an instant by
/// reinterpreting nonexistent wall time as UTC.
///
/// Args:
///     local: Civil date and whole-minute clock value shown by the picker.
///     zone: Selected display zone.
///     boundary: Lower or upper range edge, which selects an ambiguous occurrence.
///
/// Returns:
///     UTC Unix seconds, or `None` when no valid local instant exists within the following 48 hours.
pub fn unix_from_local(local: DateTime, zone: &TimeZone, boundary: LocalBoundary) -> Option<i64> {
    let unix = |offset: Offset, candidate: DateTime| {
        offset
            .to_timestamp(candidate)
            .ok()
            .map(Timestamp::as_second)
    };
    for minute in 0..=48 * 60 {
        let candidate = local.checked_add(SignedDuration::from_mins(minute)).ok()?;
        match zone.to_ambiguous_timestamp(candidate).offset() {
            AmbiguousOffset::Unambiguous { offset } => return unix(offset, candidate),
            AmbiguousOffset::Fold { before, after } => {
                let (first, second) = (unix(before, candidate)?, unix(after, candidate)?);
                return Some(match boundary {
                    LocalBoundary::Lower => first.min(second),
                    LocalBoundary::Upper => first.max(second),
                });
            }
            AmbiguousOffset::Gap { .. } => {}
        }
    }
    None
}

/// Resolve the first real instant of a civil date in the selected zone.
///
/// Historical zones occasionally jump at midnight or skip a complete date. Resolution therefore
/// shares the picker gap policy instead of assuming every date owns a `00:00` instant.
///
/// Args:
///     date: Civil date whose beginning is required.
///     zone: Selected display zone.
///
/// Returns:
///     UTC Unix seconds of the first valid minute on or after the date, or `None` at jiff's limits.
pub fn day_start(date: Date, zone: &TimeZone) -> Option<i64> {
    unix_from_local(
        date.to_datetime(Time::midnight()),
        zone,
        LocalBoundary::Lower,
    )
}

/// Resolve a civil date only when that date exists in the selected zone.
///
/// A midnight gap may resolve later on the same date, while a complete date skip must remain
/// distinguishable from the following date.
///
/// Args:
///     date: Civil date whose first real instant is required.
///     zone: Selected display zone.
///
/// Returns:
///     First real instant belonging to `date`, or `None` when the date is fully skipped.
pub fn exact_day_start(date: Date, zone: &TimeZone) -> Option<i64> {
    let start = day_start(date, zone)?;
    (self::date(start, zone) == Some(date)).then_some(start)
}

/// Resolve the nearest existing civil date in one requested direction.
///
/// Args:
///     date: First civil date to try.
///     zone: Selected display zone.
///     direction: Negative to search earlier dates, non-negative to search later dates.
///
/// Returns:
///     First existing civil-day start in the requested direction, or `None` at jiff's limits.
pub fn resolve_day_start(date: Date, zone: &TimeZone, direction: i64) -> Option<i64> {
    let step = if direction < 0 { -1 } else { 1 };
    let mut candidate = date;
    for _ in 0..=366 {
        if let Some(start) = exact_day_start(candidate, zone) {
            return Some(start);
        }
        let next = shift_date(candidate, step);
        if next == candidate {
            break;
        }
        candidate = next;
    }
    None
}

/// Shift from one existing civil day by a count of other existing civil days.
///
/// Fully skipped historical dates do not consume a step. This keeps presets and fixed-row calendar
/// windows at their promised number of real days across dateline changes.
///
/// Args:
///     start: UTC instant belonging to the starting civil date.
///     days: Signed number of existing civil days to move.
///     zone: Selected display zone.
///
/// Returns:
///     Target existing civil-day start, or `None` at jiff's limits.
pub fn shift_day_start(start: i64, days: i64, zone: &TimeZone) -> Option<i64> {
    let direction = if days < 0 { -1 } else { 1 };
    let mut current = exact_day_start(self::date(start, zone)?, zone)?;
    for _ in 0..days.unsigned_abs() {
        let current_date = self::date(current, zone)?;
        let candidate = shift_date(current_date, direction);
        if candidate == current_date {
            return None;
        }
        current = resolve_day_start(candidate, zone, direction)?;
    }
    Some(current)
}

/// Shift a civil date without assuming a fixed number of UTC seconds per day.
///
/// Args:
///     date: Civil date to move.
///     days: Signed number of calendar dates.
///
/// Returns:
///     Shifted date, or the input date at jiff's representable boundary.
pub fn shift_date(date: Date, days: i64) -> Date {
    Span::new()
        .try_days(days)
        .and_then(|span| date.checked_add(span))
        .unwrap_or(date)
}

/// First civil day of the calendar month preceding `date`'s month.
///
/// A month never wraps within one year alone — January's preceding month is December of the PRIOR
/// year — so this is the one place that year rollback lives, shared by every "previous calendar
/// month" preset instead of each caller re-deriving the carry. Month LENGTH (28/29/30/31) never
/// enters this function: callers resolve a preset's upper bound from the following month's own
/// start rather than counting days, so a 31-to-30-day boundary needs no special case here either.
///
/// Args:
///     date: Civil date whose preceding month is required.
///
/// Returns:
///     First day of the preceding calendar month, or `date` itself at jiff's representable
///     boundary.
pub fn prev_month_start(date: Date) -> Date {
    let (year, month) = if date.month() == 1 {
        (date.year() - 1, 12)
    } else {
        (date.year(), date.month() - 1)
    };
    Date::new(year, month, 1).unwrap_or(date)
}

/// Both civil-month starts a "previous calendar month" preset needs, from today's civil date.
///
/// Every such preset (Analytics, Report, the Profit Monitor) agrees on exactly these two dates
/// before diverging into its own inclusive/exclusive upper-bound convention — this factors out
/// only that shared pair, never the bound conventions themselves, which stay in each caller.
///
/// Args:
///     today: Civil date to derive the current calendar month's start from.
///
/// Returns:
///     `(previous month's first day, current month's first day)`.
pub fn prev_and_cur_month_start(today: Date) -> (Date, Date) {
    let cur_month_start = today.first_of_month();
    (prev_month_start(cur_month_start), cur_month_start)
}

/// Return the selected zone's civil date at one UTC instant.
///
/// Args:
///     secs: UTC Unix timestamp in seconds.
///     zone: Selected display zone.
///
/// Returns:
///     Local civil date, or `None` outside jiff's representable range.
pub fn date(secs: i64, zone: &TimeZone) -> Option<Date> {
    at(secs, zone).map(|value| value.date())
}

/// Format UTC Unix seconds as `YYYY-MM-DD HH:MM` in the selected zone.
///
/// Args:
///     secs: UTC Unix timestamp in seconds; non-positive values mean unknown.
///     zone: Selected display zone.
///
/// Returns:
///     Formatted civil time or an empty string for an unknown/out-of-range value.
pub fn format_minute(secs: i64, zone: &TimeZone) -> String {
    if secs <= 0 {
        return String::new();
    }
    at(secs, zone)
        .map(|value| value.strftime(MINUTE_FORMAT).to_string())
        .unwrap_or_default()
}

/// The `LastEditDate` text of a strategy edited or created right now on a core.
///
/// The core stores the text it is sent, so whoever edits a strategy writes the current minute
/// itself (#1256, #1934), on the core's own wall clock — the clock that core writes every other
/// date of its strategies on, so the «Изменена» column compares like with like. With no measured
/// offset for the core yet, this PC's zone is the remaining guess.
///
/// Args:
///     now_ms: Current UTC Unix time in milliseconds.
///     core_offset_secs: The core's measured offset east of UTC, if one was ever adopted.
///
/// Returns:
///     The minute as `yyyy-mm-dd hh:nn`, the form MoonBot stores; empty for an unrepresentable time.
pub fn edit_date_now(now_ms: i64, core_offset_secs: Option<i32>) -> String {
    let offset_ms =
        core_offset_secs.map_or_else(super::time::local_utc_offset_ms, |s| i64::from(s) * 1000);
    let wall_secs = now_ms.saturating_add(offset_ms).div_euclid(1000);
    format_minute(wall_secs, &TimeZone::UTC)
}

/// The one date-and-minute pattern [`format_minute`] prints.
const MINUTE_FORMAT: &str = "%Y-%m-%d %H:%M";

/// Format UTC Unix seconds as a compact selected-zone time for narrow rows.
///
/// Args:
///     secs: UTC Unix timestamp in seconds; non-positive values mean unknown.
///     zone: Selected display zone.
///     now_secs: Current UTC Unix seconds, which decide what "today" is in `zone`.
///
/// Returns:
///     `HH:MM` when `secs` falls on today's civil date in `zone`, otherwise `DD.MM HH:MM`;
///     empty for an unknown or unrepresentable time.
pub fn format_short_minute(secs: i64, zone: &TimeZone, now_secs: i64) -> String {
    if secs <= 0 {
        return String::new();
    }
    let Some(value) = at(secs, zone) else {
        return String::new();
    };
    let pattern = if date(now_secs, zone) == Some(value.date()) {
        "%H:%M"
    } else {
        "%d.%m %H:%M"
    };
    value.strftime(pattern).to_string()
}

/// Format UTC Unix seconds as `YYYY-MM-DD` in the selected zone.
///
/// Args:
///     secs: UTC Unix timestamp in seconds; non-positive values mean unknown.
///     zone: Selected display zone.
///
/// Returns:
///     Formatted civil date or an empty string for an unknown/out-of-range value.
pub fn format_date(secs: i64, zone: &TimeZone) -> String {
    if secs <= 0 {
        return String::new();
    }
    at(secs, zone)
        .map(|value| value.strftime("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

/// Format UTC Unix seconds as `YYYY-MM-DD HH:MM:SS` in the selected zone.
///
/// Shares [`format_minute`]'s unknown rule on purpose: the Report prints one stamp in either form
/// depending on the column's width, and a zero that is blank at minute precision must not turn
/// into `1970-01-01 00:00:00` the moment the column is wide enough for seconds.
///
/// Args:
///     secs: UTC Unix timestamp in seconds; non-positive values mean unknown.
///     zone: Selected display zone.
///
/// Returns:
///     Formatted civil time or an empty string for an unknown/out-of-range value.
pub fn format_second(secs: i64, zone: &TimeZone) -> String {
    if secs <= 0 {
        return String::new();
    }
    at(secs, zone)
        .map(|value| value.strftime("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

/// Format a stored UTC log timestamp as a selected-zone clock with milliseconds.
///
/// Args:
///     text: Stored `YYYY-MM-DD HH:MM:SS.mmm` UTC timestamp.
///     zone: Selected application-wide IANA display zone.
///
/// Returns:
///     Selected-zone `HH:MM:SS.mmm`, or the original clock suffix when parsing fails.
pub fn format_utc_millis_clock(text: &str, zone: &TimeZone) -> String {
    DateTime::strptime("%Y-%m-%d %H:%M:%S%.f", text)
        .and_then(|value| Offset::UTC.to_timestamp(value))
        .map(|value| zone.to_datetime(value).strftime("%H:%M:%S%.3f").to_string())
        .unwrap_or_else(|_| text.rsplit(' ').next().unwrap_or(text).to_string())
}

/// Shared body of the chart clock formatters: apply `pattern` in `zone`, prefixing `DD.MM`
/// when the instant is not on the same local date as `now_ms`.
///
/// Args:
///     unix_ms: Event timestamp in UTC Unix milliseconds.
///     zone: Selected display zone.
///     pattern: strftime clock pattern, including any fraction.
///     now_ms: Current UTC Unix milliseconds used for the local-day comparison.
///
/// Returns:
///     The formatted clock, or `DD.MM` plus that clock for another local date, or empty when
///     the instant is unrepresentable.
fn chart_clock(unix_ms: i64, zone: &TimeZone, pattern: &str, now_ms: i64) -> String {
    let Some(value) = at_millis(unix_ms, zone) else {
        return String::new();
    };
    let clock = value.strftime(pattern).to_string();
    if at_millis(now_ms, zone).is_some_and(|now| now.date() == value.date()) {
        clock
    } else {
        format!("{} {clock}", value.strftime("%d.%m"))
    }
}

/// Format a chart instant as local clock time, adding `DD.MM` when it is not today locally.
///
/// Args:
///     unix_ms: Event timestamp in UTC Unix milliseconds.
///     zone: Selected display zone.
///     with_seconds: Whether the clock includes seconds.
///     now_ms: Current UTC Unix milliseconds used for the local-day comparison.
///
/// Returns:
///     `HH:MM[:SS]`, or `DD.MM HH:MM[:SS]` for another local date.
pub fn format_chart_clock(
    unix_ms: i64,
    zone: &TimeZone,
    with_seconds: bool,
    now_ms: i64,
) -> String {
    chart_clock(
        unix_ms,
        zone,
        if with_seconds { "%H:%M:%S" } else { "%H:%M" },
        now_ms,
    )
}

/// Format a chart date caption: `DD.MM` in the selected zone, or the year on 1 January.
///
/// Used once the axis steps by whole days or months: every caption then sits on a local
/// midnight, so a clock would only repeat `00:00`, and the year marks where the dates roll over.
///
/// Args:
///     unix_ms: Event timestamp in UTC Unix milliseconds.
///     zone: Selected display zone.
///
/// Returns:
///     `DD.MM`, or `YYYY` on 1 January, or empty when the instant is unrepresentable.
pub fn format_chart_date(unix_ms: i64, zone: &TimeZone) -> String {
    let Some(value) = at_millis(unix_ms, zone) else {
        return String::new();
    };
    if value.month() == 1 && value.day() == 1 {
        value.strftime("%Y").to_string()
    } else {
        value.strftime("%d.%m").to_string()
    }
}

/// Same as [`format_chart_clock`] with seconds, plus the millisecond fraction.
///
/// A SEPARATE entry point rather than a flag on [`format_chart_clock`]: the caller decides by
/// matching on the report stamp's own variant, so a second-resolution value has no code path
/// that could reach a `.mmm` and print a fraction the core never supplied.
///
/// Args:
///     unix_ms: True-UTC instant, in milliseconds.
///     zone: Selected display zone.
///     now_ms: Current UTC Unix milliseconds used for the local-day comparison.
///
/// Returns:
///     `HH:MM:SS.mmm`, or `DD.MM HH:MM:SS.mmm` for another local date.
pub fn format_chart_clock_ms(unix_ms: i64, zone: &TimeZone, now_ms: i64) -> String {
    chart_clock(unix_ms, zone, "%H:%M:%S%.3f", now_ms)
}

/// Return the start of the civil bucket containing one UTC instant.
///
/// The supported analytical grids are whole local hours, days, or epoch-aligned seven-day spans.
/// Repeated fall-back hours intentionally share one displayed bucket; a skipped spring hour has no
/// bucket. The returned value is the UTC instant of the bucket's first occurrence.
///
/// Args:
///     secs: UTC Unix timestamp in seconds.
///     bucket_secs: Civil bucket width in seconds.
///     zone: Selected display zone.
///
/// Returns:
///     UTC Unix seconds of the bucket start, or `None` for an invalid timestamp or bucket width.
pub fn bucket_start(secs: i64, bucket_secs: i64, zone: &TimeZone) -> Option<i64> {
    if bucket_secs <= 0 {
        return None;
    }
    let local_axis = wall_secs(at(secs, zone)?)?;
    let bucket_axis = local_axis.div_euclid(bucket_secs) * bucket_secs;
    let bucket_local = wall_from_secs(bucket_axis)?;
    unix_from_local(bucket_local, zone, LocalBoundary::Lower)
}

/// Advance one civil analytical bucket without assuming its UTC duration.
///
/// Args:
///     start: UTC instant returned by [`bucket_start`] or this function.
///     bucket_secs: Civil bucket width in seconds.
///     zone: Selected display zone.
///
/// Returns:
///     UTC instant of the next civil bucket, or `None` at jiff's limits.
pub fn next_bucket(start: i64, bucket_secs: i64, zone: &TimeZone) -> Option<i64> {
    if bucket_secs <= 0 {
        return None;
    }
    let local_axis = wall_secs(at(start, zone)?)?;
    let boundary_axis = local_axis.div_euclid(bucket_secs) * bucket_secs;
    let next_axis = boundary_axis.checked_add(bucket_secs)?;
    let next_local = wall_from_secs(next_axis)?;
    unix_from_local(next_local, zone, LocalBoundary::Lower)
}

/// [`wall_millis`] in whole seconds, for the second-based analytical buckets.
fn wall_secs(local: DateTime) -> Option<i64> {
    Offset::UTC
        .to_timestamp(local)
        .ok()
        .map(Timestamp::as_second)
}

/// [`wall_from_millis`] from whole seconds.
fn wall_from_secs(secs: i64) -> Option<DateTime> {
    Timestamp::from_second(secs)
        .ok()
        .map(|value| Offset::UTC.to_datetime(value))
}

/// Return local minute-of-day for a historical UTC instant.
///
/// Args:
///     secs: UTC Unix timestamp in seconds.
///     zone: Selected display zone.
///
/// Returns:
///     `0..=1439`, or `None` outside jiff's representable range.
pub fn minute_of_day(secs: i64, zone: &TimeZone) -> Option<i64> {
    at(secs, zone).map(|value| i64::from(value.hour()) * 60 + i64::from(value.minute()))
}

/// Return local minute-of-week for a historical UTC instant, Monday as day zero.
///
/// Args:
///     secs: UTC Unix timestamp in seconds.
///     zone: Selected display zone.
///
/// Returns:
///     `0..=10079`, or `None` outside jiff's representable range.
pub fn minute_of_week(secs: i64, zone: &TimeZone) -> Option<i64> {
    at(secs, zone).map(|value| {
        i64::from(value.weekday().to_monday_zero_offset()) * 1_440
            + i64::from(value.hour()) * 60
            + i64::from(value.minute())
    })
}

#[cfg(test)]
mod tests;
