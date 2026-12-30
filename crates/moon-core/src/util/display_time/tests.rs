//! Regression tests for selected-zone civil boundaries and historical offsets.

use jiff::civil::date as ymd;

use super::*;

/// A zone the tests name, resolved through the production lookup.
fn zone(id: &str) -> TimeZone {
    zone_by_name(id).expect("zone in the tz database")
}

/// UTC Unix seconds of a UTC civil time.
fn utc(year: i16, month: i8, day: i8, hour: i8, minute: i8, second: i8) -> i64 {
    Offset::UTC
        .to_timestamp(ymd(year, month, day).at(hour, minute, second, 0))
        .expect("valid UTC instant")
        .as_second()
}

/// Build a valid whole-minute picker value.
///
/// Args:
///     year: Civil year.
///     month: Civil month.
///     day: Civil day.
///     hour: Civil hour.
///     minute: Civil minute.
///
/// Returns:
///     A valid naive date and time.
fn local(year: i16, month: i8, day: i8, hour: i8, minute: i8) -> DateTime {
    DateTime::new(year, month, day, hour, minute, 0, 0).expect("valid test civil time")
}

/// Regression target: `display_time::unix_from_local` choosing the same fall-back occurrence for
/// both bounds. That edit makes a Report range ending at Warsaw 02:30 omit the repeated hour.
#[test]
fn ambiguous_picker_bounds_cover_both_fall_back_occurrences() {
    let value = local(2026, 10, 25, 2, 30);
    let lower = unix_from_local(value, &zone("Europe/Warsaw"), LocalBoundary::Lower)
        .expect("lower occurrence");
    let upper = unix_from_local(value, &zone("Europe/Warsaw"), LocalBoundary::Upper)
        .expect("upper occurrence");

    assert_eq!(upper - lower, 3_600);
    assert_eq!(at(lower, &zone("Europe/Warsaw")), Some(value));
    assert_eq!(at(upper, &zone("Europe/Warsaw")), Some(value));
}

/// Regression target: `display_time::unix_from_local` reinterpreting a nonexistent picker minute
/// as UTC. That edit makes a Warsaw 02:30 spring-gap filter point at 04:30 local instead of 03:00.
#[test]
fn nonexistent_picker_minute_clamps_to_the_first_real_minute() {
    let resolved = unix_from_local(
        local(2026, 3, 29, 2, 30),
        &zone("Europe/Warsaw"),
        LocalBoundary::Lower,
    )
    .expect("post-gap minute");

    assert_eq!(
        at(resolved, &zone("Europe/Warsaw")),
        Some(local(2026, 3, 29, 3, 0))
    );
}

/// Regression target: `display_time::next_bucket` adding 86,400 UTC seconds. That edit makes the
/// Calendar skip Warsaw's 23-hour DST day or place the next cell at 01:00 local.
#[test]
fn civil_day_steps_across_spring_dst_without_fixed_seconds() {
    let first_date = ymd(2026, 3, 29);
    let first = day_start(first_date, &zone("Europe/Warsaw")).expect("first day start");
    let next = next_bucket(first, 86_400, &zone("Europe/Warsaw")).expect("next civil day");

    assert_eq!(next - first, 82_800);
    assert_eq!(
        date(next, &zone("Europe/Warsaw")),
        Some(shift_date(first_date, 1))
    );
}

/// Regression target: `display_time::bucket_start` returning a fixed UTC-day floor. That edit puts
/// a trade closed at Warsaw 00:30 into the previous Calendar date.
#[test]
fn daily_bucket_starts_at_selected_zone_midnight() {
    let instant = utc(2026, 3, 28, 23, 30, 0);
    let bucket = bucket_start(instant, 86_400, &zone("Europe/Warsaw")).expect("local day bucket");

    assert_eq!(
        at(bucket, &zone("Europe/Warsaw")),
        Some(local(2026, 3, 29, 0, 0))
    );
}

/// Regression target: `display_time::day_start` assuming midnight always exists. That edit cannot
/// represent Apia's dateline skip and makes a selected calendar date panic or loop forever.
#[test]
fn skipped_civil_date_resolves_to_the_next_real_date() {
    let skipped = ymd(2011, 12, 30);
    let resolved =
        day_start(skipped, &zone("Pacific/Apia")).expect("first instant after skipped date");

    assert_eq!(
        date(resolved, &zone("Pacific/Apia")),
        Some(shift_date(skipped, 1))
    );
}

/// Replacing `shift_day_start` with `day_start(shift_date(...))` makes a backward step from Apia
/// December 31 clamp through the skipped December 30 back onto December 31 instead of December 29.
#[test]
fn existing_day_steps_skip_a_missing_calendar_date_in_both_directions() {
    let december_29 =
        exact_day_start(ymd(2011, 12, 29), &zone("Pacific/Apia")).expect("December 29 exists");
    let december_31 =
        exact_day_start(ymd(2011, 12, 31), &zone("Pacific/Apia")).expect("December 31 exists");

    assert_eq!(
        shift_day_start(december_31, -1, &zone("Pacific/Apia")),
        Some(december_29)
    );
    assert_eq!(
        shift_day_start(december_29, 1, &zone("Pacific/Apia")),
        Some(december_31)
    );
}

/// Advancing from the resolved 01:00 value instead of the conceptual midnight boundary would
/// keep every day after Sao Paulo's 2018 midnight gap anchored at 01:00 and lose normal buckets.
#[test]
fn daily_step_realigns_after_a_midnight_gap() {
    let gap_date = ymd(2018, 11, 4);
    let start = day_start(gap_date, &zone("America/Sao_Paulo")).expect("gap day resolves");
    assert_eq!(
        at(start, &zone("America/Sao_Paulo")),
        Some(local(2018, 11, 4, 1, 0))
    );

    let next = next_bucket(start, 86_400, &zone("America/Sao_Paulo")).expect("next day resolves");
    assert_eq!(
        at(next, &zone("America/Sao_Paulo")),
        Some(local(2018, 11, 5, 0, 0))
    );
}

/// Replacing `format_utc_millis_clock` with the stored suffix makes visible Log rows remain UTC
/// after the application-wide display zone changes.
#[test]
fn stored_utc_log_clocks_follow_the_selected_zone() {
    assert_eq!(
        format_utc_millis_clock("2026-07-25 08:26:50.123", &zone("Europe/Warsaw")),
        "10:26:50.123"
    );
    assert_eq!(
        format_utc_millis_clock("malformed 12:34", &zone("Europe/Warsaw")),
        "12:34"
    );
}

/// `display_time::prev_month_start` must decrement the year while rolling January back to
/// December; keeping January's year makes every Last month preset query the wrong data at New
/// Year across Analytics, Report, and Profit Monitor.
#[test]
fn previous_month_start_rolls_january_into_the_prior_year() {
    assert_eq!(prev_month_start(ymd(2024, 1, 15)), ymd(2023, 12, 1),);
}

/// `display_time::prev_month_start` must preserve the year outside January; decrementing it for
/// an ordinary mid-year date makes Last month presets jump back a full year.
#[test]
fn previous_month_start_keeps_the_year_for_a_mid_year_date() {
    assert_eq!(prev_month_start(ymd(2024, 6, 15)), ymd(2024, 5, 1),);
}

/// Same-day closes show only the clock; earlier days carry the day and month.
#[test]
fn short_minute_drops_the_date_only_for_today_in_the_zone() {
    // 2026-03-10 22:30 UTC is already 2026-03-10 23:30 in Warsaw (UTC+1).
    let close = utc(2026, 3, 10, 22, 30, 0);
    let same_day = utc(2026, 3, 10, 22, 45, 0);
    assert_eq!(
        format_short_minute(close, &zone("Europe/Warsaw"), same_day),
        "23:30"
    );
    // 23:05 UTC is 00:05 on the 11th in Warsaw, so the close is no longer today there.
    let next_day = utc(2026, 3, 10, 23, 5, 0);
    assert_eq!(
        format_short_minute(close, &zone("Europe/Warsaw"), next_day),
        "10.03 23:30"
    );
    assert_eq!(format_short_minute(0, &zone("Europe/Warsaw"), next_day), "");
}

/// Restricting resolution to the header clock's curated city list turns a valid first-run system
/// zone outside the picker into UTC, so every panel disagrees with the operating system after
/// restart.
#[test]
fn uncurated_persisted_iana_zone_remains_exact() {
    assert_eq!(
        zone_or_utc(Some("Europe/Prague")),
        jiff::tz::TimeZone::get("Europe/Prague").unwrap()
    );
    assert_eq!(
        zone_or_utc(Some("Europe/Atlantis")),
        jiff::tz::TimeZone::UTC
    );
    assert_eq!(zone_or_utc(None), jiff::tz::TimeZone::UTC);
}

/// A date caption reads in the selected zone, and 1 January names the year instead: the same
/// instant is 31 December in São Paulo and New Year's Day in Warsaw.
#[test]
fn chart_date_caption_names_the_year_on_new_years_day() {
    let new_year_warsaw = utc(2026, 12, 31, 23, 30, 0) * 1_000;
    assert_eq!(
        format_chart_date(new_year_warsaw, &zone("Europe/Warsaw")),
        "2027"
    );
    assert_eq!(
        format_chart_date(new_year_warsaw, &zone("America/Sao_Paulo")),
        "31.12"
    );
    let spring = utc(2026, 3, 5, 12, 0, 0) * 1_000;
    assert_eq!(format_chart_date(spring, &zone("Europe/Warsaw")), "05.03");
}

/// Regression target: dropping `format_second`'s non-positive guard, or formatting it in UTC.
/// The Report prints one stamp through `format_minute` or `format_second` depending on the
/// column's width, so an unknown time that is blank at minute precision would otherwise turn into
/// `1970-01-01 01:00:00` the moment the column is wide enough for seconds.
#[test]
fn second_form_is_blank_for_an_unknown_time_and_follows_the_zone() {
    assert_eq!(format_second(0, &zone("Europe/Warsaw")), "");
    assert_eq!(format_second(-1, &zone("Europe/Warsaw")), "");
    assert_eq!(format_minute(0, &zone("Europe/Warsaw")), "");

    // Warsaw is UTC+1 in November, so 11:50:33 UTC reads 12:50:33 there.
    let instant = utc(2026, 11, 18, 11, 50, 33);
    assert_eq!(
        format_second(instant, &zone("Europe/Warsaw")),
        "2026-11-18 12:50:33"
    );
    assert_eq!(
        format_minute(instant, &zone("Europe/Warsaw")),
        "2026-11-18 12:50"
    );
}

/// The station and the terminal compare zone ids as strings, and both write back the id a resolved
/// zone reports: a lookup that renamed a still-valid link (`Europe/Kiev`) to its target would
/// make every comparison differ and the zone push repeat forever.
#[test]
fn a_resolved_zone_reports_the_id_it_was_found_by() {
    for id in ["Europe/Warsaw", "Europe/Kiev", "Europe/Kyiv", "UTC"] {
        assert_eq!(zone(id).iana_name(), Some(id));
    }
}

/// #1256: a copy is dated on the target core's own wall clock, to the minute, in MoonBot's
/// `yyyy-mm-dd hh:nn` form. Catches dropping the offset (UTC on a +03:00 core), applying it with
/// the wrong sign, rounding the seconds up, and an offset that carries the date across midnight.
#[test]
fn a_new_strategy_is_dated_on_the_cores_wall_clock() {
    // 2026-11-05 13:34:59 UTC.
    let now_ms = 1_793_885_699_000;
    assert_eq!(edit_date_now(now_ms, Some(3 * 3600)), "2026-11-05 16:34");
    assert_eq!(edit_date_now(now_ms, Some(0)), "2026-11-05 13:34");
    assert_eq!(edit_date_now(now_ms, Some(-8 * 3600)), "2026-11-05 05:34");
    // 2026-11-05 22:10:00 UTC on a +05:00 core is already the next day there.
    assert_eq!(
        edit_date_now(1_793_916_600_000, Some(5 * 3600)),
        "2026-11-06 03:10"
    );
}
