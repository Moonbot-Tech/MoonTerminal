//! Boundaries of a fit measured in whole native pixels.

use super::*;

/// A long header shortens when the viewport is narrow. Neither the old long face nor
/// the brief compact face at the next tick is the width of the final candidate.
#[test]
fn each_candidate_prices_a_header_at_its_own_content_width() {
    let room = ScaleRoom {
        available: [550., 500.],
        fixed: [300., 150.],
    };
    let mut widths = Vec::new();
    let tick = room.largest_with_header(|width| {
        widths.push(width);
        if width < 360. { 320. } else { 500. }
    });
    assert_eq!(tick, Some(170));
    assert_eq!(widths.len(), 3);
    assert!((widths[0] - 550. / 1.8_f32).abs() < 0.001);
    assert!((widths[2] - 550. / 1.7_f32).abs() < 0.001);
    assert_eq!(room.largest_with_header(|_| f32::NAN), None);
}

/// A single hidden pixel must back off a full tick, independently on each axis.
#[test]
fn preset_scale_stops_before_a_partial_control() {
    let room = |width, height| ScaleRoom {
        available: [width, height],
        fixed: [641., 157.],
    };
    assert_eq!(room(1282., 314.).largest(), Some(200));
    assert_eq!(room(1281., 314.).largest(), Some(195));
    assert_eq!(room(2000., 313.).largest(), Some(195));
    assert_eq!(room(704.99, 900.).largest(), Some(105));
    assert_eq!(room(706., 900.).largest(), Some(110));
    assert_eq!(room(321., 79.).largest(), Some(50));
    assert_eq!(room(320., 1200.).largest(), None);
    assert_eq!(room(800., f32::NAN).largest(), None);
    assert_eq!(snap(102.6), 105);
    assert_eq!(snap(49.), 50);
    assert_eq!(snap(297.), 200);
}
