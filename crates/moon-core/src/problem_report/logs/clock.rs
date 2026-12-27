//! Shared conversion of a dated file's wall clock. Live rings have already been corrected.

use crate::applog::{self, LogLine};
use crate::db::{OffsetSegment, ReportAxis};
use crate::feed::CoreTimeOffsetStatus;

/// A live observation augments any historical segments the Log panel already loaded.
pub(super) fn observe(axis: &mut ReportAxis, uid: u64, clock: CoreTimeOffsetStatus) {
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
pub(super) fn parse(text: &str) -> Option<i64> {
    jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M:%S%.f", text)
        .ok()
        .and_then(crate::util::display_time::wall_millis)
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
