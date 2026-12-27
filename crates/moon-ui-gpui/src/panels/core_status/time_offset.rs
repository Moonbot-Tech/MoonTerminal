//! Core-clock-offset presentation for both Core Status modes.
//!
//! The cell and hover read the same adopted offset. A missing measurement is distinct from UTC.

use moon_core::feed::CoreTimeOffsetStatus;
use moon_core::session::core_time_offset::OffsetSource;
use rust_i18n::t;

#[cfg(test)]
mod tests;

/// Render the tz-offset cell as text.
///
/// A measured value renders as `UTC+02:00` / `UTC+00:00` / `UTC-04:00`: ASCII sign, two-digit
/// hours, two-digit minutes, always both, so a quarter-hour zone renders correctly rather than
/// losing its minutes. The live source is the core's timezone, a quarter-hour value, but a
/// segment the seconds-precise estimator stored before 2026-10 can still be in force and adds its
/// seconds: `UTC+03:00:40` — the correction the report rows actually get, not a rounder one.
///
/// Args:
///     cell: Measured seconds east of UTC, if known.
///
/// Returns:
///     Localized cell text, or the never-measured marker.
pub(super) fn tz_offset_cell_text(cell: Option<i32>) -> String {
    match cell {
        Some(offset_secs) => {
            let sign = if offset_secs < 0 { '-' } else { '+' };
            let abs = offset_secs.unsigned_abs();
            let hours = abs / 3_600;
            let minutes = abs / 60 % 60;
            match abs % 60 {
                0 => format!("UTC{sign}{hours:02}:{minutes:02}"),
                seconds => format!("UTC{sign}{hours:02}:{minutes:02}:{seconds:02}"),
            }
        }
        None => t!("core_status.tz_off.unknown").to_string(),
    }
}

/// Localized name of one offset source.
fn source_label(source: OffsetSource) -> String {
    match source {
        OffsetSource::Ping => t!("core_status.tz_off.source.ping"),
        OffsetSource::Log => t!("core_status.tz_off.source.log"),
        OffsetSource::Replica => t!("core_status.tz_off.source.replica"),
        OffsetSource::Skew => t!("core_status.tz_off.source.skew"),
        OffsetSource::None => t!("core_status.tz_off.source.none"),
    }
    .to_string()
}

/// Show the latest observation in UTC, regardless of the panel's display zone.
pub(super) fn tz_offset_tooltip(f: &CoreTimeOffsetStatus) -> String {
    let Some(offset_secs) = f.offset_secs else {
        return t!("core_status.tz_off.f.unmeasured").to_string();
    };
    [
        format!(
            "{}: {}",
            t!("core_status.tz_off.f.offset"),
            tz_offset_cell_text(Some(offset_secs))
        ),
        format!(
            "{}: {}",
            t!("core_status.tz_off.f.observed"),
            moon_core::util::display_time::format_minute(
                f.observed_at_utc / 1000,
                &jiff::tz::TimeZone::UTC
            )
        ),
        format!(
            "{}: {}",
            t!("core_status.tz_off.f.source"),
            source_label(f.source)
        ),
    ]
    .join("\n")
}

/// Sort rank; measured values order by offset, unknown trails every measured one.
pub(super) fn tz_offset_rank(cell: Option<i32>) -> (u8, i32) {
    match cell {
        Some(offset_secs) => (0, offset_secs),
        None => (1, 0),
    }
}
