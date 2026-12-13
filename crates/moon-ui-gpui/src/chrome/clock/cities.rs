//! The curated city table behind the header clock, and the pure time math over it.
//!
//! GPUI-free on purpose: the table, the lookups and the formatting are plain data and plain
//! functions, so they are exercised by the sibling unit tests without a window.
//!
//! Each entry names its IANA zone id, resolved once through jiff's database when the table is
//! first read. A mistyped id would silently fall back to UTC, so the sibling tests resolve every
//! entry against the database. Summer time needs no rules of our own — the tz database answers
//! every conversion, including the transition dates.
//!
//! The persisted selection is the zone's canonical IANA id (`Europe/Warsaw`); the three-letter
//! code is presentation derived from this table, so renaming a code never orphans a saved config.

use std::sync::LazyLock;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use moon_core::util::display_time::zone_by_name;

/// One selectable city, pairing the stable presentation key with the zone that answers its time.
/// `code` also keys localization (`city.WAW`), so uniqueness keeps the header and picker aligned.
pub(crate) struct City {
    /// Three-letter uppercase code kept untranslated so it behaves like a stable market ticker.
    pub code: &'static str,
    /// IANA id, the value persisted in `layout.toml`.
    pub zone_id: &'static str,
    /// The zone `zone_id` resolves to, resolved once when the table is built: every picker row
    /// reads it while the menu is open, and a database lookup per row per frame is avoidable.
    pub zone: TimeZone,
}

impl City {
    /// Resolve the picker label through `locales/<lang>/city.<lang>.yml`, while the header keeps the stable code.
    pub fn name(&self) -> String {
        rust_i18n::t!(format!("city.{}", self.code)).to_string()
    }
}

/// The selectable cities, ordered by standard UTC offset west to east, with plain UTC pinned first
/// as the neutral default. Standard offset keeps the order stable across summer-time transitions;
/// Dublin therefore belongs among the `+1` cities despite sharing London's wall clock year-round.
///
/// Curated rather than the whole tz database: nearly 600 IANA zones, most of them aliases, are
/// not a menu. One entry per zone the desk actually watches, which keeps the codes meaningful and
/// the list scrollable.
///
/// Built once, on first use, so each id is looked up in the database exactly once per process.
pub(crate) static CITIES: LazyLock<Vec<City>> = LazyLock::new(|| {
    CITY_ZONES
        .iter()
        .map(|&(code, zone_id)| City {
            code,
            zone_id,
            zone: zone_by_name(zone_id).unwrap_or(TimeZone::UTC),
        })
        .collect()
});

/// The `(code, IANA id)` pairs [`CITIES`] is built from, in picker order.
#[rustfmt::skip]
const CITY_ZONES: &[(&str, &str)] = &[
    ("UTC", "UTC"),
    // --- Americas ---
    ("HNL", "Pacific/Honolulu"),
    ("ANC", "America/Anchorage"),
    ("LAX", "America/Los_Angeles"),
    ("DEN", "America/Denver"),
    ("MEX", "America/Mexico_City"),
    ("CHI", "America/Chicago"),
    ("BOG", "America/Bogota"),
    ("NYC", "America/New_York"),
    ("TOR", "America/Toronto"),
    ("SCL", "America/Santiago"),
    ("BUE", "America/Argentina/Buenos_Aires"),
    ("SAO", "America/Sao_Paulo"),
    // --- Europe and Africa ---
    ("LIS", "Europe/Lisbon"),
    ("LON", "Europe/London"),
    // Ireland uses standard +1 with negative winter time, so Dublin sorts here even though its
    // wall clock always matches London's.
    ("DUB", "Europe/Dublin"),
    ("AMS", "Europe/Amsterdam"),
    ("BER", "Europe/Berlin"),
    ("MAD", "Europe/Madrid"),
    ("PAR", "Europe/Paris"),
    ("ROM", "Europe/Rome"),
    // Warsaw's STANDARD offset is +1 (CET); the +2 it shows for half the year is summer time.
    ("WAW", "Europe/Warsaw"),
    ("ZRH", "Europe/Zurich"),
    ("ATH", "Europe/Athens"),
    ("HEL", "Europe/Helsinki"),
    ("KIE", "Europe/Kyiv"),
    ("CAI", "Africa/Cairo"),
    ("JNB", "Africa/Johannesburg"),
    ("IST", "Europe/Istanbul"),
    ("MOW", "Europe/Moscow"),
    ("RUH", "Asia/Riyadh"),
    // --- Asia and Oceania ---
    ("DXB", "Asia/Dubai"),
    ("KHI", "Asia/Karachi"),
    // Almaty's civic time rules come from the tz database, the authority for transitions.
    ("ALA", "Asia/Almaty"),
    ("BOM", "Asia/Kolkata"),
    ("BKK", "Asia/Bangkok"),
    ("JKT", "Asia/Jakarta"),
    ("PER", "Australia/Perth"),
    ("SIN", "Asia/Singapore"),
    ("HKG", "Asia/Hong_Kong"),
    ("SHA", "Asia/Shanghai"),
    ("TPE", "Asia/Taipei"),
    ("SEL", "Asia/Seoul"),
    ("TYO", "Asia/Tokyo"),
    ("BNE", "Australia/Brisbane"),
    ("SYD", "Australia/Sydney"),
    ("AKL", "Pacific/Auckland"),
];

/// Look a city up by the IANA zone id persisted in `layout.toml`.
///
/// An id that names no curated city returns `None`; exact uncurated IANA zones are resolved by
/// [`zone_by_name`] and shown as a dedicated system-zone row rather than assigned a false city code.
///
/// Args:
///     id: IANA id to search in the curated picker table.
///
/// Returns:
///     Matching curated city, or `None` for an uncurated or invalid id.
pub(crate) fn by_zone_id(id: &str) -> Option<&'static City> {
    CITIES.iter().find(|c| c.zone_id == id)
}

/// The city's wall clock at `now_utc`, as `HH:MM:SS`.
///
/// The single place a zone is resolved: the header and every menu row go through it, so they
/// cannot disagree about a transition. Formatted by hand rather than through `%H:%M:%S`, because
/// strftime re-lexes its format string on every call and this runs once per menu row per frame.
pub(crate) fn local_hms(zone: &TimeZone, now_utc: Timestamp) -> String {
    let t = zone.to_datetime(now_utc);
    format!("{:02}:{:02}:{:02}", t.hour(), t.minute(), t.second())
}

/// Resolve the zone's current UTC offset in minutes, including summer time, so migration preserves
/// the displayed wall clock and the compatibility mirror matches what the city currently reads.
pub(crate) fn current_offset_min(zone: &TimeZone, now_utc: Timestamp) -> i32 {
    zone.to_offset(now_utc).seconds() / 60
}

/// Signed hour offset of `zone` relative to `reference`, e.g. `+6`, `-3:30`, `0`.
///
/// Pure zone-to-label math, shared by the picker rows and their unit tests. Minutes are dropped
/// from the label only when they are zero, so a half- or quarter-hour difference (India, Nepal,
/// Chatham) still renders exactly rather than rounding to a lying whole hour. Zero renders `"0"`
/// rather than an empty string so the reference row still reads as a deliberate answer, not a
/// missing one.
///
/// Args:
///     zone: City zone whose offset is being labelled.
///     reference: Zone the label is measured against — UTC for the picker's production caller.
///     now_utc: Instant both offsets are resolved at, so a DST boundary cannot split them.
///
/// Returns:
///     Signed label with no leading zero on the hour, or `"0"` when the two zones currently agree.
pub(crate) fn offset_label(zone: &TimeZone, reference: &TimeZone, now_utc: Timestamp) -> String {
    let diff_min = current_offset_min(zone, now_utc) - current_offset_min(reference, now_utc);
    if diff_min == 0 {
        return "0".to_string();
    }
    let sign = if diff_min < 0 { '-' } else { '+' };
    let abs = diff_min.abs();
    let (h, m) = (abs / 60, abs % 60);
    if m == 0 {
        format!("{sign}{h}")
    } else {
        format!("{sign}{h}:{m:02}")
    }
}

/// Valid range of a compatibility seed; the fixed-offset schema rejects values outside it.
const LEGACY_OFFSETS: std::ops::RangeInclusive<i32> = (-12 * 60)..=(14 * 60);

/// Map a fixed `header_clock_offset_min` compatibility seed onto a curated city.
///
/// Zero returns `None` on purpose: it is the untouched default of every config that never opened
/// the picker, so it belongs to first-run system-zone detection rather than legacy migration. A
/// value outside [`LEGACY_OFFSETS`] is not a valid saved choice and gets the same answer.
///
/// The match uses the CURRENT offset, not the standard one, because migration must preserve the
/// wall clock at the migration instant. Matching standard offsets can map a saved `+2` to Athens
/// while Athens currently reads `+3`. Nearest wins when nothing matches exactly, so a valid edge
/// such as `+14` shifts by as little as possible instead of collapsing fourteen hours to UTC.
///
/// It stays lossy in one direction and cannot be otherwise: the saved integer never named a place,
/// so a `+2` reads as any city currently at `+2`. Its clock is right; its name is a guess, and one
/// click settles it.
///
/// Args:
///     off_min: Legacy fixed offset in minutes east of UTC.
///     now_utc: Migration instant used to compare each city's current offset.
///
/// Returns:
///     Closest curated city for a valid nonzero legacy offset, otherwise `None`.
pub(crate) fn migrate_offset_min(off_min: i32, now_utc: Timestamp) -> Option<&'static City> {
    if off_min == 0 || !LEGACY_OFFSETS.contains(&off_min) {
        return None;
    }
    CITIES
        .iter()
        .min_by_key(|c| (current_offset_min(&c.zone, now_utc) - off_min).abs())
}

/// Zone fields that startup must persist through `Backend::set_header_clock_zone`.
pub(crate) struct ReconciledZone {
    /// Exact saved, migrated, or detected IANA id.
    pub zone_id: String,
    /// Current fixed-offset mirror for legacy readers.
    pub offset_min: i32,
}

/// Resolve one startup clock selection without consulting the OS after a prior choice.
///
/// Args:
///     zone_id: Existing persisted IANA id, including an uncurated but valid system zone.
///     legacy_offset_min: Old fixed-offset choice; nonzero values predate the IANA field.
///     now_utc: Instant used to refresh the compatibility offset mirror.
///     detect_system: Lazy detector called only when both persisted fields are untouched.
///
/// Returns:
///     Exact zone fields to persist. `None` preserves an invalid saved id or leaves failed system
///     detection unsaved so a later reboot can retry it.
pub(crate) fn reconcile_target(
    zone_id: Option<&str>,
    legacy_offset_min: i32,
    now_utc: Timestamp,
    detect_system: impl FnOnce() -> Option<String>,
) -> Option<ReconciledZone> {
    let (zone_id, zone) = match zone_id {
        Some(id) => (id.to_string(), zone_by_name(id)?),
        None if legacy_offset_min != 0 => {
            let city = migrate_offset_min(legacy_offset_min, now_utc)?;
            (city.zone_id.to_string(), city.zone.clone())
        }
        None => {
            let id = detect_system()?;
            let zone = zone_by_name(&id)?;
            (id, zone)
        }
    };
    Some(ReconciledZone {
        zone_id,
        offset_min: current_offset_min(&zone, now_utc),
    })
}

#[cfg(test)]
mod tests;
