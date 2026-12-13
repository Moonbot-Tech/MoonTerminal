//! Selected-zone chart-axis helpers shared by every chart text path.

use std::sync::{LazyLock, RwLock};

use jiff::tz::{AmbiguousOffset, TimeZone};
use moon_core::util::display_time::{wall_from_millis, wall_millis};

/// Process-wide display zone mirrored from the single persisted header-clock selection.
static DISPLAY_ZONE: LazyLock<RwLock<TimeZone>> = LazyLock::new(|| RwLock::new(TimeZone::UTC));

/// Publish a selected display zone to retained chart renderers.
///
/// Args:
///     zone: IANA zone selected by the shared header clock.
///
/// Returns:
///     Nothing; subsequent chart text preparation reads the published zone.
pub fn set_display_zone(zone: &TimeZone) {
    if let Ok(mut current) = DISPLAY_ZONE.write() {
        *current = zone.clone();
    }
}

/// Return the currently selected display zone.
///
/// Returns:
///     Published IANA zone, or UTC after lock poisoning.
pub fn display_zone() -> TimeZone {
    DISPLAY_ZONE
        .read()
        .map(|zone| zone.clone())
        .unwrap_or(TimeZone::UTC)
}

/// Return selected-zone civil boundaries that fall inside one chart window.
///
/// Args:
///     left_ms: Inclusive UTC window start in Unix milliseconds.
///     right_ms: Inclusive UTC window end in Unix milliseconds.
///     step_ms: Civil spacing between round labels in milliseconds; a month step from
///         `moon_chart::axes::time_step` means first-of-month midnights, and a week step
///         starts on Mondays.
///
/// Returns:
///     UTC instants whose selected-zone wall clocks land on the requested round boundaries.
pub fn aligned_ticks_ms(left_ms: f64, right_ms: f64, step_ms: f64) -> Vec<f64> {
    aligned_ticks_ms_in_zone(left_ms, right_ms, step_ms, &display_zone())
}

/// Calculate chart ticks against an explicit zone so DST behavior is deterministic in tests.
///
/// Args:
///     left_ms: Inclusive UTC window start in Unix milliseconds.
///     right_ms: Inclusive UTC window end in Unix milliseconds.
///     step_ms: Civil spacing between round labels in milliseconds.
///     zone: IANA zone used to resolve each boundary independently.
///
/// Returns:
///     Deduplicated UTC instants for valid civil boundaries inside the window.
fn aligned_ticks_ms_in_zone(
    left_ms: f64,
    right_ms: f64,
    step_ms: f64,
    zone: &TimeZone,
) -> Vec<f64> {
    let left = left_ms as i64;
    let right = right_ms as i64;
    let step = step_ms.round() as i64;
    if step <= 0 || right < left {
        return Vec::new();
    }
    let Some(local_left) = moon_core::util::display_time::at_millis(left, zone) else {
        return Vec::new();
    };
    // Wall-clock milliseconds: the local reading of the left edge, counted as if it were UTC.
    let Some(local_axis) = wall_millis(local_left) else {
        return Vec::new();
    };
    match moon_chart::axes::calendar_months(step_ms / 1000.0) {
        Some(months) => resolve_boundaries(
            month_boundaries(local_axis, months),
            left,
            right,
            zone,
            true,
        ),
        None => {
            // Anchored on a Monday so week steps start the week; every clock and day step up to
            // two days divides the four-day offset, so their lattice is the epoch one unchanged.
            let mut boundary =
                (local_axis - WEEK_ANCHOR_MS).div_euclid(step) * step + WEEK_ANCHOR_MS;
            if boundary < local_axis {
                boundary = boundary.saturating_add(step);
            }
            let boundaries = std::iter::successors(Some(boundary), move |b| b.checked_add(step));
            resolve_boundaries(boundaries, left, right, zone, step >= DAY_MS)
        }
    }
}

/// One civil day in milliseconds.
const DAY_MS: i64 = 86_400_000;

/// 1970-01-05 00:00, the first Monday after the Unix epoch, in milliseconds.
const WEEK_ANCHOR_MS: i64 = 4 * DAY_MS;

/// How far past a midnight skipped by a DST gap a date boundary looks for the first real instant.
const MIDNIGHT_GAP_SEARCH_MS: i64 = 3 * 3_600_000;

/// Granularity of that search; every real offset change lands on a quarter hour.
const MIDNIGHT_GAP_PROBE_MS: i64 = 15 * 60_000;

/// Wall-clock midnights on the first of every `months`-th month, from the first at or after
/// `local_axis`.
///
/// Months are counted from year zero, so three months fall on quarters, six on half-years and
/// twelve on 1 January.
///
/// Args:
///     local_axis: Wall-clock milliseconds of the window's left edge.
///     months: Month count per step, at least one.
///
/// Returns:
///     Wall-clock milliseconds of each boundary, ascending.
fn month_boundaries(local_axis: i64, months: u32) -> impl Iterator<Item = i64> {
    let step = i64::from(months.max(1));
    let first_of = |index: i64| {
        let year = i16::try_from(index.div_euclid(12)).ok()?;
        let month = i8::try_from(index.rem_euclid(12)).ok()? + 1;
        jiff::civil::Date::new(year, month, 1)
            .ok()
            .and_then(|date| wall_millis(date.to_datetime(jiff::civil::Time::midnight())))
    };
    let start = wall_from_millis(local_axis).map(|value| {
        let index = i64::from(value.year()) * 12 + i64::from(value.month() - 1);
        let index = index.div_euclid(step) * step;
        if first_of(index).is_some_and(|ms| ms < local_axis) {
            index + step
        } else {
            index
        }
    });
    std::iter::successors(start, move |index| index.checked_add(step)).map_while(first_of)
}

/// Resolve ascending wall-clock boundaries in a zone and keep the instants inside the window.
///
/// Clock boundaries: an ambiguous fall-back boundary yields both instants, one skipped by a
/// spring-forward gap yields none. Date boundaries (`whole_days`) stand for the day itself, so
/// they yield one instant each: the earlier of an ambiguous pair, and for a midnight a DST gap
/// skips (zones that change at 00:00, such as Africa/Cairo) the first real instant after it —
/// dropping it would lose that day's or month's only caption.
///
/// Args:
///     boundaries: Ascending wall-clock milliseconds.
///     left: Inclusive UTC window start in Unix milliseconds.
///     right: Inclusive UTC window end in Unix milliseconds.
///     zone: IANA zone the wall clock is read in.
///     whole_days: Whether every boundary is a local midnight standing for a date.
///
/// Returns:
///     Sorted, deduplicated UTC instants inside the window.
fn resolve_boundaries(
    boundaries: impl Iterator<Item = i64>,
    left: i64,
    right: i64,
    zone: &TimeZone,
    whole_days: bool,
) -> Vec<f64> {
    // The UTC instant(s) of one wall-clock millisecond value: one, two across a fall-back fold,
    // none inside a spring-forward gap.
    let resolve = |boundary: i64| {
        let local = wall_from_millis(boundary)?;
        let unix = |offset: jiff::tz::Offset| {
            offset
                .to_timestamp(local)
                .ok()
                .map(jiff::Timestamp::as_millisecond)
        };
        Some(match zone.to_ambiguous_timestamp(local).offset() {
            AmbiguousOffset::Unambiguous { offset } => [unix(offset), None],
            AmbiguousOffset::Fold { before, after } => [unix(before), unix(after)],
            AmbiguousOffset::Gap { .. } => [None, None],
        })
    };
    let mut ticks = Vec::new();
    for boundary in boundaries.take(4096) {
        let Some(mut resolved) = resolve(boundary) else {
            break;
        };
        if whole_days && resolved[0].is_none() {
            let mut probe = MIDNIGHT_GAP_PROBE_MS;
            while resolved[0].is_none() && probe <= MIDNIGHT_GAP_SEARCH_MS {
                resolved = resolve(boundary + probe).unwrap_or([None, None]);
                probe += MIDNIGHT_GAP_PROBE_MS;
            }
        }
        let candidates = match resolved {
            [Some(first), Some(second)] => {
                let later = (!whole_days).then_some(first.max(second));
                [Some(first.min(second)), later]
            }
            single => single,
        };
        if candidates[0].is_some_and(|unix| unix > right) {
            break;
        }
        for unix in candidates.into_iter().flatten() {
            if unix >= left && unix <= right {
                ticks.push(unix as f64);
            }
        }
    }
    ticks.sort_by(f64::total_cmp);
    ticks.dedup();
    ticks
}

/// Format a chart instant in the selected zone, adding a date outside selected-zone today.
///
/// Args:
///     unix_ms: Event timestamp in UTC Unix milliseconds.
///     with_seconds: Whether to include seconds.
///     now_ms: Current UTC Unix milliseconds used for the civil-day comparison.
///
/// Returns:
///     Selected-zone clock label, optionally prefixed by `DD.MM`.
pub fn format_clock_dated(unix_ms: f64, with_seconds: bool, now_ms: f64) -> String {
    moon_core::util::display_time::format_chart_clock(
        unix_ms as i64,
        &display_zone(),
        with_seconds,
        now_ms as i64,
    )
}

/// Format a day- or month-step axis caption in the selected zone: `DD.MM`, or the year on
/// 1 January.
///
/// Args:
///     unix_ms: Caption instant in UTC Unix milliseconds.
///
/// Returns:
///     The date caption.
pub fn format_date_caption(unix_ms: f64) -> String {
    moon_core::util::display_time::format_chart_date(unix_ms as i64, &display_zone())
}

/// Format a chart instant in the selected zone WITH milliseconds, adding a date outside
/// selected-zone today.
///
/// The millisecond sibling of [`format_clock_dated`]. Separate rather than a flag, so a
/// second-resolution value has no code path that could print a fraction the core never gave.
///
/// Args:
///     unix_ms: Event timestamp in UTC Unix milliseconds.
///     now_ms: Current UTC Unix milliseconds used for the civil-day comparison.
///
/// Returns:
///     Selected-zone `HH:MM:SS.mmm` label, optionally prefixed by `DD.MM`.
pub fn format_clock_dated_ms(unix_ms: i64, now_ms: i64) -> String {
    moon_core::util::display_time::format_chart_clock_ms(unix_ms, &display_zone(), now_ms)
}

/// Format the short caption of a millisecond-step mark between two whole seconds: `.250`.
///
/// The millisecond field is the same in every display zone, since zone offsets are whole
/// seconds, so it needs no zone lookup.
///
/// Args:
///     unix_ms: Caption instant in UTC Unix milliseconds.
///
/// Returns:
///     A dot and the three-digit millisecond field.
pub fn format_millis_caption(unix_ms: f64) -> String {
    format!(".{:03}", (unix_ms.round() as i64).rem_euclid(1000))
}

/// Format the crosshair's time readout: with milliseconds while the time axis steps in
/// milliseconds, so the readout never stays on whole seconds beside a `.250` scale (#1345).
///
/// The text pass and the backdrop pass both call this with the same pane flag, so the plate is
/// sized for the text it holds.
///
/// Args:
///     unix_ms: Instant under the crosshair in UTC Unix milliseconds.
///     millis: Whether the pane's time axis is on a sub-second step.
///     now_ms: Current UTC Unix milliseconds used for the civil-day comparison.
///
/// Returns:
///     `HH:MM:SS.mmm` or `HH:MM:SS`, optionally prefixed by `DD.MM`.
pub fn format_cursor_clock(unix_ms: f64, millis: bool, now_ms: f64) -> String {
    if millis {
        format_clock_dated_ms(unix_ms.floor() as i64, now_ms as i64)
    } else {
        format_clock_dated(unix_ms, true, now_ms)
    }
}

#[cfg(test)]
mod tests;
