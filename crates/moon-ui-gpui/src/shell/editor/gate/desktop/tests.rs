//! Desktop facts for the same decision used by the terminal interceptor.

use gpui::{point, px, size};

use super::{Location, Surface, covered};

/// Two overlapping windows. A negative origin also models a second monitor.
fn surface(left: f32, edited: bool, hovered: bool) -> Surface {
    Surface {
        bounds: Some(gpui::Bounds::new(
            point(px(left), px(-200.)),
            size(px(800.), px(600.)),
        )),
        edited,
        hovered,
    }
}

/// A compositor hit decides even where both windows' rectangles contain the cursor.
#[test]
fn desktop_owner_wins_on_windows_x11_and_wayland() {
    for (desktop, owner, expected) in [
        ("Windows", Some(0), true),
        ("Windows", Some(1), false),
        ("X11", Some(1), false),
        ("X11", Some(0), true),
        ("Wayland enter", Some(0), true),
        ("Wayland transfer", Some(1), false),
        ("Wayland exit", None, false),
    ] {
        let stack = [
            surface(0., true, owner == Some(0)),
            surface(0., false, owner == Some(1)),
        ];
        assert_eq!(
            covered(Location::Native, &stack),
            expected,
            "{desktop} {owner:?}"
        );
    }
}

/// A key window can receive a move with a negative local X over an edited neighbour.
/// Ordering, not the last event's receiver, then disambiguates an overlap.
#[test]
fn mac_window_order_and_missing_screen_origins() {
    let a = surface(-640., true, false);
    let b = surface(0., false, true);
    for (x, inside_key, stack, expected) in [
        (Some(-200.), false, [b, a], true),
        (Some(50.), true, [b, a], false),
        (Some(50.), true, [a, b], true),
        (Some(300.), true, [a, b], false),
        (Some(900.), false, [a, b], false),
        (None, false, [b, a], true),
        (None, true, [b, a], false),
        (None, false, [b, b], false),
    ] {
        let at = Location::Screen {
            point: x.map(|x| point(px(x), px(-100.))),
            inside_key,
        };
        assert_eq!(covered(at, &stack), expected, "{x:?} {inside_key}");
    }
}
