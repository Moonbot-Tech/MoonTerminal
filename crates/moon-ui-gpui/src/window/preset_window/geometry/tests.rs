//! Recovery of display identity and normal bounds through the host adapter.

use super::*;
use moon_core::config::presets::{DockEngine, PresetTopology, PresetWindow};

/// Simulate a remote desktop temporarily offering no usable displays.
pub(crate) struct NoDisplays;
impl gpui::Global for NoDisplays {}

/// Legacy cascade points are already distances from the owner's work area.
#[test]
fn first_detachment_is_relative_on_offset_displays() {
    for (x, y) in [(-1920, 40), (1920, -900)] {
        let owner = Monitor {
            id: Uuid::from_u128(2),
            work: (x, y, 1920, 1080),
            primary: false,
        };
        let raw = GeomRect {
            x: 200,
            y: 160,
            w: 600,
            h: 400,
            maximized: false,
            fullscreen: false,
            display_uuid: None,
        };
        let saved = detached(raw, true, Some(owner.id), &[owner]).unwrap();
        assert_eq!(
            (saved.x, saved.y, saved.display_uuid),
            (200, 160, Some(owner.id))
        );
        let prior = GeomRect {
            x: x + 250,
            y: y + 90,
            display_uuid: Some(owner.id),
            ..raw
        };
        let moved = detached(prior, false, None, &[owner]).unwrap();
        assert_eq!((moved.x, moved.y), (250, 90));
    }
}

/// A vanished display must select the primary, even when the owner stands on a different one.
#[test]
fn disconnected_display_and_fullscreen_keep_the_normal_rectangle() {
    let secondary = Monitor {
        id: Uuid::from_u128(2),
        work: (0, 0, 1920, 1080),
        primary: false,
    };
    let primary = Monitor {
        id: Uuid::from_u128(1),
        work: (-1600, 48, 1600, 852),
        primary: true,
    };
    let monitors = [secondary, primary];
    for (maximized, fullscreen) in [(true, false), (false, true), (true, true)] {
        let rect = GeomRect {
            x: 90,
            y: 170,
            w: 940,
            h: 500,
            maximized,
            fullscreen,
            display_uuid: Some(Uuid::from_u128(3)),
        };
        let windows = WindowsSection {
            main: Some(GeomRect {
                display_uuid: Some(secondary.id),
                ..rect
            }),
            windows: vec![PresetWindow {
                id: Uuid::from_u128(7),
                name: None,
                enabled: true,
                rect,
                dock: PresetTopology {
                    engine: Some(DockEngine::Editor),
                    ..Default::default()
                },
            }],
        };
        let placement = arrange(&windows, &monitors, 1., 6.).unwrap();
        assert_eq!(placement.len(), 2);
        let host = placement[1];
        assert_eq!(host.target, DockId::Window(Uuid::from_u128(7)));
        assert_eq!((host.rect.x, host.rect.y), (-1510, 218));
        assert_eq!(host.rect.display_uuid, Some(primary.id));
        assert_eq!(
            relative(host.rect, Some(primary.id), &monitors).unwrap(),
            GeomRect {
                display_uuid: Some(primary.id),
                ..rect
            }
        );
        assert_eq!(
            relative(
                GeomRect {
                    x: 40,
                    y: 60,
                    ..host.rect
                },
                Some(secondary.id),
                &monitors
            )
            .unwrap(),
            GeomRect {
                x: 40,
                y: 60,
                display_uuid: Some(secondary.id),
                ..rect
            }
        );
    }
}
