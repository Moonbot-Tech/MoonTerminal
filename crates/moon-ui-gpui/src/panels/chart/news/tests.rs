//! Content-space placement above the chart's device-density marks.

use super::mark_card_bottom;

/// The hovered gem is 23 chart pixels high with a 16-pixel axis where enabled.
/// The UI gap keeps its own 8 content pixels at every monitor density and zoom.
#[test]
fn workspace_look_card_gap_clears_the_painted_marker_at_common_and_own_zoom() {
    for dpi in [1., 1.5, 2.] {
        for zoom in [0.75, 1., 2.] {
            for (axis, height) in [(true, 39.), (false, 23.)] {
                let sf = dpi * zoom;
                let bottom = mark_card_bottom(axis, dpi, sf, 8.);
                assert!(((bottom - 8.) * sf - height * dpi).abs() < 0.001);
            }
        }
    }
}
