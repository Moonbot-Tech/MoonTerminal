//! The resize region must not grow with the size of the title bar.

use super::resizing;
use gpui::{Edges, point, px, size};

/// Source contract for the gate and the two appearance files only. GPUI boxes each
/// registration on every paint, so the hold must reuse the gate's existing listeners.
#[test]
fn workspace_appearance_listener_source_contract() {
    let gate = include_str!("../pointer.rs");
    for source in [
        include_str!("../../../../design/window_look.rs"),
        include_str!("../../../../design/window_look/press.rs"),
    ] {
        assert!(!source.contains("on_mouse_event") && !source.contains("window_mouse_hook"));
    }
    assert_eq!(
        gate.matches(".on_mouse_event::<").count(),
        4,
        "generic hook plus down, move and exit"
    );
    assert_eq!(
        gate.matches("listen::<").count(),
        5,
        "the five shielded events"
    );
    assert_eq!(
        gate.matches("window_mouse_hook(").count(),
        1,
        "one mouse-up"
    );
}

/// Test corners, edges, the first client pixel and a tiled side independently.
#[test]
fn edges_free_inside_the_actual_frame_only() {
    let area = size(px(800.), px(480.));
    let mut inset = Edges::all(px(4.));
    for (x, y) in [
        (0., 0.),
        (0., 480.),
        (800., 480.),
        (800., 0.),
        (3., 220.),
        (798., 100.),
        (220., 478.),
        (300., 2.),
        (-1., 40.),
        (840., 480.),
    ] {
        assert!(resizing(point(px(x), px(y)), area, inset));
    }
    let maximized = Edges::all(px(0.));
    assert!(!resizing(point(px(0.), px(130.)), area, maximized));
    assert!(!resizing(point(px(75.), px(0.)), area, maximized));
    inset.right = px(0.);
    for (x, y) in [(798., 300.), (40., 5.), (640., 475.), (5., 40.)] {
        assert!(!resizing(point(px(x), px(y)), area, inset));
    }
}
