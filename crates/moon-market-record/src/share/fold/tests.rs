use super::super::tests::{HOUR, MINUTE, NOON, market};
use super::*;

const MIDNIGHT: i64 = NOON - 12 * HOUR;
const GATE: &str = "9:00000000";

/// Ten prints half an hour past midnight, after the last one of the day before.
fn sparse() -> Vec<Tick> {
    let mut prints = market(MIDNIGHT - 2 * HOUR, MIDNIGHT - 2 * HOUR, 100.0);
    prints.extend(
        market(MIDNIGHT + 30 * MINUTE, MIDNIGHT + HOUR - 1, 100.0)
            .into_iter()
            .step_by(720),
    );
    prints
}

/// Told by the middle of its time and not of its prints, a day of a coin hardly traded would be the
/// day before.
#[test]
fn the_day_is_the_one_most_prints_are_of() {
    assert_eq!(
        day_of(GATE, &sparse()),
        Some((MIDNIGHT, MIDNIGHT + DAY_MS - 1))
    );
    let okx = day_of("15:00000000", &sparse()).unwrap();
    assert_eq!(okx.0, MIDNIGHT - 8 * HOUR);
}

/// The day before closes a Gate file's beginning, and its price is the quiet morning's.
#[test]
fn a_print_before_the_day_tells_its_first_price() {
    let prints = sparse();
    let day = Coverage::one(day_of(GATE, &prints).unwrap());
    let rows = fives(&prints, &day, |_| None);
    assert_eq!(rows.len(), 288);
    assert_eq!(
        (rows[0].t_open_ms, rows[0].close),
        (MIDNIGHT as f64, prints[0].price)
    );
    assert_eq!(rows[0].volume, 0.0);
}

/// Where prints were left out a silence may be theirs, and a chart's silence may be the bot's.
#[test]
fn only_who_vouches_for_a_silence_brings_it() {
    let prints = sparse();
    let covered = Coverage::from_spans([
        (MIDNIGHT - 2 * HOUR, MIDNIGHT - 2 * HOUR),
        (MIDNIGHT + 30 * MINUTE, MIDNIGHT + 50 * MINUTE),
    ]);
    let of = |origin, lost| whole(origin, lost, GATE, &covered, &prints);
    let day = Coverage::one((MIDNIGHT, MIDNIGHT + DAY_MS - 1));
    assert_eq!(of(Origin::Archive, false), day);
    let later = Coverage::one((MIDNIGHT + 30 * MINUTE, MIDNIGHT + 50 * MINUTE));
    assert_eq!(of(Origin::Archive, true), later);
    assert_eq!(of(Origin::Terminal, false), covered);
    assert!(of(Origin::CutPiece, false).is_empty() && of(Origin::SavedChart, false).is_empty());
}
