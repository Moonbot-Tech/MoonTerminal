//! Shared Unix-time helpers: whole seconds for network deadlines, `f64` milliseconds for the chart
//! tick timeline, and `i64` milliseconds for logs and the database.
//!
//! This module also owns the crate's UTC Gregorian calendar implementation (`civil_from_days`),
//! consumed by `db` report timestamps and config/strategy backup snapshot directory names.
//! User-selected civil display belongs to `display_time` instead.

#[cfg(all(test, not(feature = "test-support")))]
pub(crate) use moon_market_record::clock::freeze_clock;
/// Kept at its old address for the capture overlay (`private/uidoc`), which pins a run's clock to
/// the date of its recorded trades and is built inside `moon-ui-gpui`: that crate does not depend
/// on `moon-market-record`, so this re-export is the only path to the function from there.
pub use moon_market_record::clock::pin_clock;
/// UI render probes hold one wall-clock reading across a sequence of frames.
#[cfg(feature = "test-support")]
pub use moon_market_record::clock::{FrozenClock, freeze_clock};
pub use moon_market_record::clock::{
    now, now_unix_ms, now_unix_ms_i64, now_unix_secs, unix_ms_i64_of,
};

/// Format minutes as zero-padded `HH:MM` without wrapping at midnight.
/// Callers that display a time of day apply their own day modulo before calling.
pub fn format_hhmm(minutes: u16) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// Format a week-minute bound as `day.HH:MM`, shortening a full-day boundary to its day.
/// A bare end day means the next midnight. Otherwise encode the first excluded minute.
pub fn format_week_endpoint(week_minute: u16, is_end: bool) -> String {
    let (day, tod) = ((week_minute / 1440) % 7 + 1, week_minute % 1440);
    if (!is_end && tod == 0) || (is_end && tod == 1439) {
        day.to_string()
    } else {
        format!("{day}.{}", format_hhmm(tod + u16::from(is_end)))
    }
}

/// How long an answer from [`local_utc_offset_ms`] is reused.
///
/// The read costs a zone lookup and a transition search, and it sits on the chart's market-revision
/// path — several panes, several times a second. A minute of staleness is invisible: the value
/// changes twice a year, and a daylight-saving jump is picked up within that minute.
const LOCAL_OFFSET_TTL_MS: i64 = 60_000;

/// This machine's offset from UTC right now, in milliseconds; `+2h` reads as `7_200_000`.
///
/// Exists for values that arrive already expressed in the CLIENT's local wall clock rather than in
/// UTC — the protocol's funding time is one (`apply_delphi_local_funding_shift` adds this very
/// offset while reading the wire). Subtracting it puts such a value back on the one scale
/// everything else here uses, so a countdown against [`now_unix_ms_i64`] is not off by a zone.
///
/// The OS zone id comes from `iana-time-zone` and is resolved through the same jiff database as a
/// persisted display zone ([`super::display_time::zone_by_name`]), so the machine's own offset and
/// the display clock follow one set of transition rules. Every step returns a value instead of
/// panicking: this is read from the chart's update path, where a panic takes the whole application
/// down (the reason the obvious `chrono::Local` was never used here).
///
/// Returns:
///     Offset in milliseconds, or `0` when the platform states no usable zone — a terminal that
///     cannot learn its own zone reads the wire value as UTC, which is what it did before.
pub fn local_utc_offset_ms() -> i64 {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<(i64, i64)>>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(None));
    let now = now_unix_ms_i64();
    if let Some((at, offset)) = *cache.lock().unwrap_or_else(|e| e.into_inner()) {
        if now.saturating_sub(at) < LOCAL_OFFSET_TTL_MS {
            return offset;
        }
    }
    let offset = local_utc_offset_ms_at(now);
    *cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((now, offset));
    offset
}

/// [`local_utc_offset_ms`] at another moment: what a clock of this computer's zone was ahead of UTC
/// by then, summer time told. Not cached.
pub fn local_utc_offset_ms_at(now_ms: i64) -> i64 {
    let Ok(now) = jiff::Timestamp::from_millisecond(now_ms) else {
        return 0;
    };
    iana_time_zone::get_timezone()
        .ok()
        .and_then(|id| super::display_time::zone_by_name(&id))
        .map(|zone| i64::from(zone.to_offset(now).seconds()) * 1000)
        .unwrap_or(0)
}

/// Convert days since the Unix epoch to `(year, month, day)` in the proleptic Gregorian calendar.
///
/// This is the crate's single copy of Howard Hinnant's civil-from-days algorithm.
/// `db::fmt_unix_secs` and `config::backup` use it so UTC report contracts and snapshot directory names
/// cannot drift apart. User-facing strategy-version labels use `display_time` instead.
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Lower `utc_stamp_compact` bound for times before year 0.
const STAMP_MIN: &str = "00000101-000000";
/// Upper `utc_stamp_compact` bound for times after year 9999.
const STAMP_MAX: &str = "99991231-235959";

/// Convert Unix milliseconds to a filename-safe UTC timestamp, `YYYYMMDD-HHMMSS`.
///
/// Two properties are required by the config and strategy backup domains:
/// - **Windows compatibility**, because `:` is forbidden and rules out `HH:MM:SS`.
/// - **Lexicographic order equals chronological order**, provided by fixed width, leading zeroes,
///   and most-significant components first. Snapshot pruning therefore sorts by NAME instead of
///   mtime, which file copying and cloud synchronization can change.
///
/// UTC is used instead of local time because the clock moves backward during a daylight-saving
/// transition and would violate ordering.
///
/// Years 0000-9999 are supported. `{y:04}` specifies a minimum rather than a fixed width, so a year
/// outside the range would change the string LENGTH and violate both properties. Such times clamp
/// to a boundary timestamp instead of producing an invalid name.
pub fn utc_stamp_compact(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let (y, mo, d) = civil_from_days(days);
    if y < 0 {
        return STAMP_MIN.to_string();
    }
    if y > 9999 {
        return STAMP_MAX.to_string();
    }
    format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}")
}

#[cfg(test)]
mod tests;
