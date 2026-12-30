//! Work areas come from logical display bounds. The native display identity wins a tie.

use super::*;

/// A one-pixel difference in width must not hide a second window behind the first one.
#[test]
fn one_origin_cannot_hold_two_different_sizes() {
    let mut set = WindowsSection {
        main: Some(rect()),
        windows: vec![PresetWindow {
            id: Uuid::from_u128(1),
            name: Some("Log".into()),
            enabled: true,
            rect: GeomRect { w: 1079, ..rect() },
            dock: Default::default(),
        }],
    };
    for full in [false, true] {
        if full {
            set.main = Some(GeomRect {
                w: 2200,
                h: 1400,
                ..rect()
            });
            set.windows[0].rect = set.main.unwrap();
        }
        let placed = place_windows(&set, &[PRIMARY], |_| [320, 200]).unwrap();
        let a = placed[0].rect;
        let b = placed[1].rect;
        assert!(a.x.abs_diff(b.x).max(a.y.abs_diff(b.y)) >= 24);
    }
}

/// Real display identity beats an overlap tie on mixed-DPI desktops.
#[test]
fn capture_prefers_the_actual_display_when_both_cover_the_whole_rectangle() {
    let main = Monitor {
        work: (0, 0, 1920, 1080),
        ..PRIMARY
    };
    let next = Monitor {
        work: (960, 0, 1920, 1080),
        ..EXTERNAL
    };
    let saved = capture_move(
        GeomRect {
            x: 1000,
            y: 30,
            w: 800,
            ..rect()
        },
        Some(next.id),
        &[main, next],
    )
    .unwrap();
    assert_eq!((saved.display_uuid, saved.x), (Some(next.id), 40));
}

/// A transient missing primary flag cannot strand the entire list.
#[test]
fn several_unnamed_primaries_still_give_a_deterministic_fallback() {
    let m = Monitor {
        primary: false,
        ..PRIMARY
    };
    let set = WindowsSection {
        main: Some(GeomRect {
            display_uuid: None,
            ..rect()
        }),
        windows: Vec::new(),
    };
    for displays in [[m, EXTERNAL], [EXTERNAL, m]] {
        let result = place_windows(&set, &displays, |_| [0; 2]).unwrap();
        assert_eq!(result[0].rect.display_uuid, Some(PRIMARY.id));
    }
}

/// A hot-unplug between release and capture can leave an id the host no longer enumerates.
#[test]
fn delta_unknown_release_display_falls_through_to_desktop_overlap() {
    let desktop = GeomRect {
        x: -1450,
        y: -70,
        ..rect()
    };
    let saved = capture_move(desktop, Some(Uuid::from_u128(333)), &[PRIMARY, EXTERNAL]).unwrap();
    assert_eq!(
        (saved.display_uuid, saved.x, saved.y),
        (Some(EXTERNAL.id), 150, 50)
    );
}
