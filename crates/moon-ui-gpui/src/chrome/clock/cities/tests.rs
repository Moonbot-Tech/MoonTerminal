//! Unit tests for the city table and its time math.
//!
//! Explicit imports, never `use super::*`: the ancestors re-export `gpui::*`, whose own `test`
//! shadows the built-in attribute and makes `#[test]` expand recursively.

use super::{
    CITIES, by_zone_id, current_offset_min, local_hms, migrate_offset_min, offset_label,
    reconcile_target,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use moon_core::util::display_time::zone_by_name;

/// Parse an RFC 3339 instant for a test oracle.
fn at(rfc3339: &str) -> Timestamp {
    rfc3339.parse().expect("test instant parses")
}

/// The zone's STANDARD offset in minutes, summer time excluded — the key the city table is ordered
/// by. Lives here because only the ordering test needs it; production reads current offsets.
///
/// Deliberately not "the offset in January": south of the equator January IS the daylight-saving
/// side, so a January reading calls Sydney +11 when its standard offset is +10.
fn base_offset_min(zone: &TimeZone, now_utc: Timestamp) -> i32 {
    // The tz database states whether a period is summer time, not by how much; the standard
    // offset is therefore the offset of the latest period at or before `now_utc` that is not.
    let info = zone.to_offset_info(now_utc);
    if !info.dst().is_dst() {
        return info.offset().seconds() / 60;
    }
    zone.preceding(now_utc)
        .find(|transition| !transition.dst().is_dst())
        .map_or(info.offset(), |transition| transition.offset())
        .seconds()
        / 60
}

/// Summer time must come from the tz database, in both hemispheres.
///
/// The oracle is hand-known wall-clock fact, not arithmetic borrowed from the code under test: at
/// noon UTC on 1 July 2026 Warsaw reads 14:00 (CEST, +2 standard plus an hour) and New York 08:00
/// (EDT); on 1 January 2026 the same instant reads 13:00 in Warsaw and 07:00 in New York. Sydney
/// is the sign flip — 22:00 in July (standard +10) against 23:00 in January (+11, its summer) —
/// and Tokyo, which observes no summer time at all, reads 21:00 in both. Mutation this catches:
/// caching a fixed offset in place of the zone lookup, which would leave seasonal clocks stale.
#[test]
fn a_citys_clock_follows_its_summer_time_rules() {
    let july = at("2026-07-01T12:00:00Z");
    let january = at("2026-01-01T12:00:00Z");

    assert_eq!(
        local_hms(&TimeZone::get("Europe/Warsaw").unwrap(), july),
        "14:00:00"
    );
    assert_eq!(
        local_hms(&TimeZone::get("Europe/Warsaw").unwrap(), january),
        "13:00:00"
    );
    assert_eq!(
        local_hms(&TimeZone::get("America/New_York").unwrap(), july),
        "08:00:00"
    );
    assert_eq!(
        local_hms(&TimeZone::get("America/New_York").unwrap(), january),
        "07:00:00"
    );

    // Southern hemisphere: January is the daylight-saving side, so the offset moves the other way.
    assert_eq!(
        local_hms(&TimeZone::get("Australia/Sydney").unwrap(), july),
        "22:00:00"
    );
    assert_eq!(
        local_hms(&TimeZone::get("Australia/Sydney").unwrap(), january),
        "23:00:00"
    );

    // Control: a zone with no summer time must not move.
    assert_eq!(
        local_hms(&TimeZone::get("Asia/Tokyo").unwrap(), july),
        "21:00:00"
    );
    assert_eq!(
        local_hms(&TimeZone::get("Asia/Tokyo").unwrap(), january),
        "21:00:00"
    );
}

/// Picker labels must show the relative direction and the exact minute difference between cities.
///
/// Regression target: changing `cities.rs:offset_label` to always select `'+'` makes New York
/// appear east of Warsaw instead of west. Users would read an incorrect direction in the city
/// picker and could select a city under a false time-zone comparison.
#[test]
fn relative_offset_labels_preserve_sign_zero_and_half_hours() {
    // At noon UTC on 1 January 2026, New York is 07:00, Warsaw is 13:00, Tokyo is 21:00, and
    // Kolkata is 17:30. Those independently known wall-clock readings yield the labels below.
    let now = at("2026-01-01T12:00:00Z");

    assert_eq!(
        offset_label(
            &TimeZone::get("America/New_York").unwrap(),
            &TimeZone::get("Europe/Warsaw").unwrap(),
            now
        ),
        "-6",
        "New York is six hours west of Warsaw"
    );
    assert_eq!(
        offset_label(
            &TimeZone::get("Asia/Tokyo").unwrap(),
            &TimeZone::get("Europe/Warsaw").unwrap(),
            now
        ),
        "+8",
        "Tokyo is eight hours east of Warsaw"
    );
    assert_eq!(
        offset_label(
            &TimeZone::get("Europe/Warsaw").unwrap(),
            &TimeZone::get("Europe/Warsaw").unwrap(),
            now
        ),
        "0",
        "the reference city needs an explicit neutral label"
    );
    assert_eq!(
        offset_label(&TimeZone::get("Asia/Kolkata").unwrap(), &TimeZone::UTC, now),
        "+5:30",
        "Kolkata's half-hour offset must not be rounded"
    );
}

/// The picker's UTC row must remain the neutral `0` reference for every operator.
///
/// Regression target: changing `clock.rs:picker_right_label` to pass Warsaw or a machine-derived
/// zone instead of `TimeZone::UTC` makes the UTC row show a nonzero offset. Users would again read city
/// offsets relative to the viewing machine rather than to the universally understood UTC baseline.
///
/// The oracle is UTC's fixed zero offset by definition, independent of the formatter's offset
/// arithmetic; the picker-label assertion proves that the production row uses that same reference.
#[test]
fn utc_picker_row_is_neutral_against_utc_reference() {
    let now = at("2026-01-01T12:00:00Z");

    assert_eq!(offset_label(&TimeZone::UTC, &TimeZone::UTC, now), "0");
    assert_eq!(
        super::super::picker_right_label(&TimeZone::UTC, now)
            .split_whitespace()
            .last(),
        Some("0"),
        "the UTC picker row must be measured against UTC rather than a machine zone"
    );
}

/// Codes are the header label and the localization key, so a duplicate would make one city
/// unlabelable and silently steal the other's translated name.
#[test]
fn every_code_is_a_unique_three_letter_token() {
    let mut codes: Vec<&str> = CITIES.iter().map(|c| c.code).collect();
    let total = codes.len();
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), total, "duplicate city code in CITIES");

    for c in CITIES.iter() {
        assert!(
            c.code.len() == 3 && c.code.chars().all(|ch| ch.is_ascii_uppercase()),
            "{} is not a three-letter uppercase code",
            c.code
        );
    }
}

/// The persisted key is the zone id, so two rows sharing a zone would make the saved selection
/// ambiguous — `by_zone_id` could only ever return one of them.
#[test]
fn every_zone_is_unique_and_resolvable_by_its_id() {
    let mut ids: Vec<&str> = CITIES.iter().map(|c| c.zone_id).collect();
    let total = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), total, "duplicate zone in CITIES");

    for c in CITIES.iter() {
        // The table names zones by id now, so a misspelt id is no compile error: it would
        // silently become UTC. Every id must be one the tz database knows.
        assert!(
            zone_by_name(c.zone_id).is_some(),
            "{} names no zone",
            c.zone_id
        );
        let found = by_zone_id(c.zone_id).expect("every table zone resolves");
        assert_eq!(found.code, c.code);
    }
    assert!(by_zone_id("Europe/Atlantis").is_none());
}

/// Moving UTC away from the first picker row hides the neutral manual choice in a long city list.
#[test]
fn utc_is_the_first_row() {
    assert_eq!(CITIES[0].code, "UTC");
    assert_eq!(CITIES[0].zone_id, "UTC");
}

/// The menu reads west to east; a row inserted in the wrong place is invisible in review and
/// obvious to a user scanning the list.
#[test]
fn the_table_runs_west_to_east_after_utc() {
    let now = at("2026-07-01T12:00:00Z");
    let mut prev = i32::MIN;
    for c in &CITIES[1..] {
        let off = base_offset_min(&c.zone, now);
        assert!(
            off >= prev,
            "{} at {off} min breaks the west-to-east order",
            c.code
        );
        prev = off;
    }
}

/// Migrating a compatibility offset must preserve its wall clock at the migration instant.
///
/// The oracle is the wall clock itself, not the mapping: for representative valid seeds, the
/// migrated city's time must equal the time computed independently from the offset. Mutation this
/// catches: matching STANDARD offsets, which can hand a saved `+2` to Athens while it reads `+3`.
#[test]
fn migrating_a_legacy_offset_keeps_the_clock_where_it_was() {
    // Deliberately a summer instant in the northern hemisphere: that is when standard and current
    // offsets disagree across most of the table, so the wrong rule cannot pass here.
    let now = at("2026-07-01T12:00:00Z");

    for off in [-300, -180, 60, 120, 180, 330, 480, 540, 600] {
        let city = migrate_offset_min(off, now)
            .unwrap_or_else(|| panic!("no curated city reachable from offset {off}"));
        let shifted = now
            .checked_add(jiff::SignedDuration::from_mins(off.into()))
            .expect("shifted instant");
        let expected = local_hms(&TimeZone::UTC, shifted);
        assert_eq!(
            local_hms(&city.zone, now),
            expected,
            "offset {off} migrated to {}, which reads a different time",
            city.code
        );
    }
}

/// A default or out-of-schema offset must not silently invent a legacy selected city.
///
/// Zero is the untouched default of every config that never opened the picker and belongs to the
/// system detector. A value outside the compatibility range is not a saved legacy choice.
#[test]
fn a_legacy_offset_migrates_only_when_it_was_actually_chosen() {
    let now = at("2026-07-01T12:00:00Z");

    assert!(
        migrate_offset_min(0, now).is_none(),
        "an untouched default must reach system detection, not legacy city migration"
    );
    for off in [999, -13 * 60, 15 * 60] {
        assert!(
            migrate_offset_min(off, now).is_none(),
            "{off} is outside the old picker's range and cannot be a saved choice"
        );
    }
}

/// Reconciling an already-saved zone must still refresh its compatibility offset mirror across a
/// summer-time transition.
///
/// Regression target: replacing `reconcile_target`'s
/// `offset_min: current_offset_min(zone, now_utc)` with the incoming `legacy_offset_min` pins the
/// compatibility mirror to its previously saved value. The oracle compares the same saved Warsaw
/// zone on either side of its known CEST/CET transition.
#[test]
fn reconciling_an_already_saved_zone_still_refreshes_its_legacy_offset() {
    let winter = at("2026-01-01T12:00:00Z");
    let summer = at("2026-07-01T12:00:00Z");
    let zone_id = "Europe/Warsaw";

    let winter_target = reconcile_target(Some(zone_id), 60, winter, || {
        panic!("saved zone must not call the system detector")
    })
    .expect("an already-saved zone must resolve");
    let summer_target = reconcile_target(Some(zone_id), 60, summer, || {
        panic!("saved zone must not call the system detector")
    })
    .expect("an already-saved zone must resolve");

    assert_eq!(
        zone_by_name(&winter_target.zone_id),
        Some(TimeZone::get("Europe/Warsaw").unwrap())
    );
    assert_eq!(
        zone_by_name(&summer_target.zone_id),
        Some(TimeZone::get("Europe/Warsaw").unwrap())
    );
    assert_ne!(
        winter_target.offset_min, summer_target.offset_min,
        "the legacy offset mirror for an already-saved zone must track its own DST transitions, \
         not stay pinned to whatever it was when the zone was first chosen"
    );
}

/// Calling the detector before checking persisted fields would let an OS-zone change overwrite a
/// manual city or migrated old offset on reboot; failing to call it for `None + 0` leaves every
/// new and untouched old profile on UTC.
#[test]
fn system_zone_is_detected_only_for_an_untouched_profile() {
    use std::cell::Cell;

    let now = at("2026-07-01T12:00:00Z");
    let calls = Cell::new(0);
    let detected = reconcile_target(None, 0, now, || {
        calls.set(calls.get() + 1);
        Some("Europe/Prague".to_string())
    })
    .expect("untouched profile detects a zone");
    assert_eq!(calls.get(), 1);
    assert_eq!(detected.zone_id, "Europe/Prague");
    assert_eq!(
        zone_by_name(&detected.zone_id),
        Some(TimeZone::get("Europe/Prague").unwrap())
    );

    for saved in ["Europe/Warsaw", "Europe/Prague"] {
        let target = reconcile_target(Some(saved), 0, now, || {
            panic!("a saved curated or uncurated zone must win on reboot")
        })
        .expect("saved zone resolves");
        assert_eq!(target.zone_id, saved);
    }

    let migrated = reconcile_target(None, 120, now, || {
        panic!("a legacy manual offset must win over system detection")
    })
    .expect("legacy offset migrates");
    assert_ne!(zone_by_name(&migrated.zone_id), Some(TimeZone::UTC));

    let rebooted = reconcile_target(Some(&detected.zone_id), 120, now, || {
        panic!("a detected-and-saved zone must not be detected again")
    })
    .expect("detected zone survives reboot");
    assert_eq!(rebooted.zone_id, detected.zone_id);
}

/// Treating a malformed saved id as missing would invoke the OS detector and silently overwrite a
/// hand-edited profile instead of preserving the existing fail-safe UTC behavior.
#[test]
fn invalid_saved_zone_does_not_trigger_first_run_detection() {
    for invalid in ["Europe/Atlantis", ""] {
        let target = reconcile_target(Some(invalid), 0, at("2026-07-01T12:00:00Z"), || {
            panic!("a present invalid id is not an untouched profile")
        });
        assert!(target.is_none());
    }
    assert!(zone_by_name("Europe/Atlantis").is_none());
}

/// Persisting UTC after a transient detector failure would make that fallback permanent and stop
/// every later reboot from retrying the real operating-system zone.
#[test]
fn a_failed_or_unknown_system_detection_remains_retryable() {
    let now = at("2026-07-01T12:00:00Z");
    assert!(reconcile_target(None, 0, now, || None).is_none());
    assert!(reconcile_target(None, 0, now, || Some("Europe/Atlantis".to_string())).is_none());

    let retried = reconcile_target(None, 0, now, || Some("Europe/Prague".to_string()))
        .expect("a later successful detection must still be eligible");
    assert_eq!(retried.zone_id, "Europe/Prague");
}

/// A valid compatibility offset that no curated city currently observes still lands nearby.
///
/// The schema permits `+14`, which no curated city currently observes. Falling back to UTC would
/// move the clock by fourteen hours, so the nearest-city rule bounds the visible drift.
#[test]
fn an_offset_no_city_stands_at_lands_on_the_nearest_one() {
    let now = at("2026-07-01T12:00:00Z");
    let city = migrate_offset_min(14 * 60, now).expect("the far edge still resolves");
    let drift = (current_offset_min(&city.zone, now) - 14 * 60).abs();
    assert!(
        drift <= 120,
        "{} is {drift} min from the saved offset — too far to call nearest",
        city.code
    );
}
