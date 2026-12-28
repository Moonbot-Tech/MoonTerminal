//! Shared conversion of a dated file's wall clock. Live rings have already been corrected.

use crate::applog::{self, LogLine};
use crate::db::{OffsetSegment, ReportAxis};
use crate::feed::CoreTimeOffsetStatus;

/// A live observation augments any historical segments the Log panel already loaded.
pub(crate) fn observe(axis: &mut ReportAxis, uid: u64, clock: CoreTimeOffsetStatus) {
    if let Some(offset_secs) = clock.offset_secs {
        axis.observe(
            uid,
            OffsetSegment {
                from_utc: clock.observed_at_utc.div_euclid(1000),
                offset_secs,
            },
        );
    }
}

/// Decode the full dated timestamp used in the panel and in live snapshots.
pub(crate) fn parse(text: &str) -> Option<i64> {
    jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M:%S%.f", text)
        .ok()
        .and_then(crate::util::display_time::wall_millis)
}

/// Reproduce the exact fields used by the dated writer for an in-memory line.
pub(crate) fn fields(line: &LogLine) -> String {
    format!(
        "{}\t{}\t{}",
        super::level_code(line.level),
        line.target,
        super::one_line(super::redact::addresses(&line.msg))
    )
}

/// A raw feed row has only literal addresses masked. Match the dated writer before joining.
pub(crate) fn core_fields(message: &str) -> String {
    format!(
        "INFO\t\t{}",
        super::one_line(super::redact::addresses(message))
    )
}

/// Correct named-file rows only, preserving the original text of any unreadable timestamp.
pub fn correct_disk_lines(
    axis: &mut ReportAxis,
    uid: u64,
    clock: Option<CoreTimeOffsetStatus>,
    lines: &mut [LogLine],
) {
    if let Some(clock) = clock {
        observe(axis, uid, clock);
    }
    for line in lines {
        if let Some(stamp) = parse(&line.ts) {
            line.ts = applog::ts_from_unix_ms(axis.to_utc_ms(stamp, uid));
        }
    }
}
