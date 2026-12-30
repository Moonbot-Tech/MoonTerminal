//! Monitor identity, work areas, native restore flags and coincident layouts.

use super::*;
use crate::config::presets::{PresetWindow, WindowsSection};

mod review;

const PRIMARY: Monitor = Monitor {
    id: Uuid::from_u128(77),
    work: (0, 40, 1600, 860),
    primary: true,
};

const EXTERNAL: Monitor = Monitor {
    id: Uuid::from_u128(826),
    work: (-1600, -120, 1600, 960),
    primary: false,
};

/// Relative offsets deliberately do not identify their destination on the desktop.
fn rect() -> GeomRect {
    GeomRect {
        x: 120,
        y: 80,
        w: 1080,
        h: 720,
        maximized: true,
        fullscreen: true,
        display_uuid: Some(EXTERNAL.id),
    }
}

/// A changed enumeration order, scale or origin must not move a window to the owner's display.
#[test]
fn restores_by_system_identity_then_primary_with_a_hard_work_area_limit() {
    let owner = Monitor {
        id: Uuid::from_u128(12),
        work: (1800, 0, 1600, 900),
        ..EXTERNAL
    };
    // The same 2400x1440 physical display reported at 200% instead of 150%.
    let scaled = Monitor {
        work: (-1200, -90, 1200, 720),
        ..EXTERNAL
    };
    let moved = Monitor {
        work: (1600, 80, 1600, 960),
        ..EXTERNAL
    };
    let tiny = Monitor {
        work: (0, 10, 180, 90),
        ..PRIMARY
    };
    let set = WindowsSection {
        main: Some(rect()),
        windows: vec![],
    };
    for (monitors, id, expected) in [
        (
            vec![PRIMARY, EXTERNAL],
            EXTERNAL.id,
            (-1480, -40, 1080, 720),
        ),
        (
            vec![EXTERNAL, PRIMARY],
            EXTERNAL.id,
            (-1480, -40, 1080, 720),
        ),
        (vec![PRIMARY, moved], moved.id, (1720, 160, 1080, 720)),
        (vec![PRIMARY, scaled], scaled.id, (-1080, -90, 1080, 720)),
        (vec![owner, PRIMARY], PRIMARY.id, (120, 120, 1080, 720)),
        (vec![PRIMARY], PRIMARY.id, (120, 120, 1080, 720)),
        (vec![tiny], PRIMARY.id, (0, 10, 180, 90)),
    ] {
        let placed = place_windows(&set, &monitors, |_| [320, 200]).unwrap();
        assert_eq!(placed.len(), 1);
        let got = placed[0].rect;
        assert_eq!((got.x, got.y, got.w, got.h), expected, "{monitors:?}");
        assert_eq!(got.display_uuid, Some(id));
        assert!(got.maximized && got.fullscreen);
    }
    assert_eq!(
        place_windows(&set, &[], |_| [0; 2]),
        Err(PlacementError::NoMonitor)
    );
    assert_eq!(set.main.unwrap().display_uuid, Some(EXTERNAL.id));
}

/// Old global coordinates can overlap a different monitor after a drag. A real release is authoritative.
#[test]
fn moving_captures_position_and_display_together_even_if_the_old_uuid_is_present() {
    let moved = capture_move(
        GeomRect {
            x: 70,
            y: 120,
            ..rect()
        },
        None,
        &[EXTERNAL, PRIMARY],
    )
    .unwrap();
    assert_eq!(
        (moved.x, moved.y, moved.display_uuid),
        (70, 80, Some(PRIMARY.id))
    );
    let back = EXTERNAL
        .capture(GeomRect {
            x: -1460,
            y: -70,
            ..moved
        })
        .unwrap();
    assert_eq!(
        (back.x, back.y, back.display_uuid),
        (140, 50, Some(EXTERNAL.id))
    );
    let placed = place_windows(
        &WindowsSection {
            main: Some(back),
            windows: Vec::new(),
        },
        &[PRIMARY, EXTERNAL],
        |_| [0; 2],
    )
    .unwrap();
    assert_eq!(
        placed[0].rect,
        GeomRect {
            x: -1460,
            y: -70,
            ..rect()
        }
    );
}

/// Stacked windows can arrive from several missing displays, all larger than the one remaining.
#[test]
fn coincident_restores_are_distinct_inside_the_work_area_and_skip_disabled_windows() {
    let set = WindowsSection {
        main: Some(GeomRect {
            w: 1800,
            h: 900,
            ..rect()
        }),
        windows: (1..=6)
            .map(|id| PresetWindow {
                id: Uuid::from_u128(id),
                name: Some(id.to_string()),
                enabled: id != 3,
                rect: GeomRect {
                    x: i32::MAX,
                    y: i32::MIN,
                    w: u32::MAX,
                    h: u32::MAX,
                    ..rect()
                },
                dock: Default::default(),
            })
            .collect(),
    };
    let placed = place_windows(&set, &[PRIMARY], |_| [320, 200]).unwrap();
    assert_eq!(placed.len(), 6);
    let mut distinct = std::collections::BTreeSet::new();
    for placement in placed {
        assert_ne!(placement.target, DockId::Window(Uuid::from_u128(3)));
        let r = placement.rect;
        assert_eq!(r.display_uuid, Some(PRIMARY.id));
        assert!(r.x >= 0 && r.y >= 40 && r.w >= 320 && r.h >= 200);
        assert!(r.x as u32 + r.w <= 1600 && r.y as u32 + r.h <= 900);
        assert!(distinct.insert((r.x, r.y)));
        assert!(
            distinct
                .iter()
                .all(|&(x, y)| (x, y) == (r.x, r.y) || x.abs_diff(r.x).max(y.abs_diff(r.y)) >= 24)
        );
    }
}

/// A tiny saved window must grow before positioning, even with a bad work area sample.
#[test]
fn uses_each_minimum_and_skips_an_invalid_work_area() {
    let set = WindowsSection {
        main: Some(GeomRect {
            x: 1300,
            y: 810,
            w: 80,
            h: 20,
            ..rect()
        }),
        windows: vec![],
    };
    let monitors = [
        Monitor {
            work: (0, 0, 0, 900),
            ..EXTERNAL
        },
        PRIMARY,
    ];
    let placed = place_windows(&set, &monitors, |_| [480, 260]).unwrap();
    let r = placed[0].rect;
    assert_eq!((r.x, r.y, r.w, r.h), (1120, 640, 480, 260));
    assert_eq!(r.display_uuid, Some(PRIMARY.id));
}

/// A lost monitor can force both windows below their minimum, but neither may be stranded.
#[test]
fn two_compressed_windows_share_one_small_display() {
    let set = WindowsSection {
        main: Some(rect()),
        windows: vec![PresetWindow {
            id: Uuid::from_u128(4),
            name: Some("Small".into()),
            enabled: true,
            rect: rect(),
            dock: Default::default(),
        }],
    };
    let monitor = Monitor {
        work: (0, 0, 200, 120),
        ..PRIMARY
    };
    let placed = place_windows(&set, &[monitor], |_| [320, 200]).unwrap();
    assert_eq!(placed.len(), 2);
    let a = placed[0].rect;
    let b = placed[1].rect;
    assert!(a.x.abs_diff(b.x).max(a.y.abs_diff(b.y)) >= 24);
    let monitor = Monitor {
        work: (0, 0, 1, 1),
        ..PRIMARY
    };
    assert_eq!(
        place_windows(&set, &[monitor], |_| [320, 200]),
        Err(PlacementError::NoDistinctRect(DockId::Window(
            Uuid::from_u128(4)
        )))
    );
}
