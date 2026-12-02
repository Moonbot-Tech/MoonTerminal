use super::*;
use crate::feed::types::Side;

/// A step boundary of the track.
const STEP: i64 = 1_800_000_000_000;

fn tick(t_ms: i64, price: f32) -> Tick {
    Tick {
        time_ms: t_ms as f64,
        price,
        qty: 1.0,
        side: Side::Buy,
    }
}

/// A flat minute at 100, then a print at 110 at the fill, 200 ms past a step's boundary.
fn spike() -> (Vec<Tick>, i64) {
    let fill = STEP + 200;
    let mut ticks: Vec<Tick> = (0..60)
        .map(|s| tick(STEP - 60_000 + s * 1_000, 100.0))
        .collect();
    ticks.push(tick(fill, 110.0));
    ticks.push(tick(STEP + 4_000, 105.0));
    (ticks, fill)
}

#[test]
fn rises_only_by_prints_the_core_has_seen_since_the_step() {
    let (ticks, fill) = spike();
    let rise = SeenRise::build(&ticks, fill).expect("the spike widens the minute");
    // Placed with the spike younger than the core's lag: the step's value still stands.
    let (d1m, _) = rise.at(fill + CORE_SEEN_LAG_MS - 100);
    assert_eq!(d1m, 0.0);
    // Once the core has seen it, the minute's range is 10 % above the step's flat one.
    let (d1m, d5m) = rise.at(fill + CORE_SEEN_LAG_MS + 100);
    assert!((d1m - 10.0).abs() < 1e-3, "d1m rise {d1m}");
    assert!((d5m - 10.0).abs() < 1e-3, "d5m rise {d5m}");
    // The next step's value has seen the spike itself: nothing is left to add.
    assert_eq!(rise.at(STEP + STEP_MS + CORE_SEEN_LAG_MS - 100).0, 0.0);
}

#[test]
fn a_flat_tape_keeps_no_rise() {
    let ticks: Vec<Tick> = (0..120)
        .map(|s| tick(STEP - 60_000 + s * 1_000, 100.0))
        .collect();
    assert_eq!(SeenRise::build(&ticks, STEP + 200), None);
}
