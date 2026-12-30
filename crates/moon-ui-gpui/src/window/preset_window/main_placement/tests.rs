//! A move delivers its native callback synchronously and needs a free application borrow.

/// Keep the test context outside its own app to avoid a reference cycle.
pub(crate) struct Platform(pub std::rc::Weak<gpui::TestAppContext>);

impl gpui::Global for Platform {}

use super::*;
use crate::shell::presets::tests::windows::{run, save, secondary, separate};
use gpui::{Pixels, Size, point, px, size};
use moon_core::config::presets::{DockId, PresetMode};
use std::time::Duration;

/// Substitute the GPUI scale factor, including any content zoom, on the fixed 2x test display.
pub(crate) struct Rounding(pub f32);

impl gpui::Global for Rounding {}

impl Rounding {
    /// Simulate whole physical pixels for the unzoomed window fixtures.
    pub(crate) fn report(&self, requested: Size<Pixels>) -> Size<Pixels> {
        requested.map(|d| px((f32::from(d) * self.0).round() / self.0))
    }
}

/// A rounded reply must clear both resize states and make a repeated map edit inert.
#[test]
fn fractional_placements_confirm_native_sizes_and_ignore_repeated_requests() {
    run(
        concat!(
            module_path!(),
            "::fractional_placements_confirm_native_sizes_and_ignore_repeated_requests"
        ),
        |t| {
            t.window
                .update(&mut t.cx, |_, w, c| {
                    let display = w.display(c).unwrap();
                    let id = w.window_handle().window_id();
                    for factor in [1.25, 1.5, 1.75] {
                        c.set_global(Rounding(factor));
                        for (width, height) in [(801, 509), (802, 510), (804, 512)] {
                            let mut rect = crate::window::windowing::window_geom_rect(w, c);
                            rect.w = width;
                            rect.h = height;
                            rect.display_uuid = display.uuid().ok();
                            let place = Placement {
                                rect,
                                target: DockId::Main,
                                minimum: [1, 1],
                            };
                            let rounded = Rounding(factor).report(place.bounds().size);
                            w.resize(rounded);
                            apply(place, w, c);
                            assert!(
                                !c.default_global::<Moves>().0.contains_key(&id),
                                "repeated move at {factor}x {width}"
                            );
                            for step in [Step::Moved, Step::Resizing] {
                                let mut motion = Motion {
                                    place,
                                    display: display.id(),
                                    step,
                                    queued: false,
                                    _watch: gpui::Task::ready(()),
                                };
                                assert!(
                                    matches!(motion.advance(w, c), Next::Done),
                                    "unconfirmed size at {factor}x {width}"
                                );
                                assert_eq!(w.bounds().size, rounded);
                                w.resize(size(rounded.width + px(1. / factor), rounded.height));
                                motion.step = Step::Resizing;
                                assert!(
                                    matches!(motion.advance(w, c), Next::Wait),
                                    "ignored a physical pixel"
                                );
                                w.resize(rounded);
                            }
                        }
                    }
                })
                .unwrap();
        },
    );
}

/// At 200% content zoom a 125% display reports a 2.5x scale, but retains its 1.25x grid.
#[test]
fn content_zoom_never_changes_the_native_pixel_grid() {
    run(
        concat!(
            module_path!(),
            "::content_zoom_never_changes_the_native_pixel_grid"
        ),
        |t| {
            t.window
                .update(&mut t.cx, |_, w, c| {
                    w.set_content_zoom(2., c);
                    assert_eq!(w.content_zoom(), 2.);
                    c.set_global(Rounding(2.5));
                    let mut rect = windowing::window_geom_rect(w, c);
                    rect.display_uuid = w.display(c).unwrap().uuid().ok();
                    rect.w = 801;
                    rect.h = 512;
                    let place = Placement {
                        rect,
                        target: DockId::Main,
                        minimum: [1, 1],
                    };
                    // 801 logical pixels occupy 1001 device pixels. One physical
                    // pixel more must still be distinguishable after zooming.
                    let id = w.window_handle().window_id();
                    w.resize(size(px(800.8), px(512.)));
                    apply(place, w, c);
                    assert!(!c.default_global::<Moves>().0.contains_key(&id));
                    w.resize(size(px(801.6), px(512.)));
                    apply(place, w, c);
                    assert!(c.global::<Moves>().0.contains_key(&id));
                })
                .unwrap();
        },
    );
}

/// A native size correction before the first event is not an edit of AUTO's shared desktop.
#[test]
fn opening_a_rounded_child_does_not_create_a_local_override() {
    run(
        concat!(
            module_path!(),
            "::opening_a_rounded_child_does_not_create_a_local_override"
        ),
        |t| {
            let group = "UNIT_01";
            t.backend.update(&mut t.cx, |b, c| {
                b.set_workspace_mode(group, moon_core::config::WorkspaceMode::AutoTrading, c);
            });
            t.settle();
            let mut item = separate(101, &["News"]);
            item.rect.w = 801;
            item.rect.display_uuid = t.cx.update(|c| {
                c.set_global(Rounding(1.25));
                c.primary_display().unwrap().uuid().ok()
            });
            let id = save(
                t,
                PresetMode::Auto,
                &["Orders"],
                Default::default(),
                Some(vec![item]),
            );
            t.choose(&id);
            let host = secondary(t)[0];
            let before = t.backend.read_with(&t.cx, |b, _| b.presets.revision);
            let bounds = host.update(&mut t.cx, |_, w, _| w.bounds()).unwrap();
            assert_eq!(bounds.size.width, px(800.8));
            t.cx.simulate_window_move(host, bounds.origin);
            t.settle();
            t.backend.read_with(&t.cx, |b, _| {
                assert!(b.preset_windows.pending_bounds.is_empty())
            });
            t.cx.executor().advance_clock(Duration::from_millis(330));
            t.settle();
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(b.presets.revision, before);
                assert_eq!(
                    b.preset_windows.live[&host.window_id()].item.window.rect.w,
                    801
                );
            });
        },
    );
}

/// A last drag delivered during a map move must survive both completion paths.
#[test]
fn completion_and_timeout_remember_the_drag_while_placement_was_pending() {
    run(
        concat!(
            module_path!(),
            "::completion_and_timeout_remember_the_drag_while_placement_was_pending"
        ),
        |t| {
            let mut item = separate(102, &["News"]);
            item.rect.display_uuid =
                t.cx.update(|app| app.primary_display().unwrap().uuid().ok());
            let target = DockId::Window(item.id);
            let id = save(
                t,
                PresetMode::Manual,
                &["Orders"],
                Default::default(),
                Some(vec![item]),
            );
            t.choose(&id);
            let host = secondary(t)[0];
            for (x, stall) in [(123, false), (217, true)] {
                host.update(&mut t.cx, |_, w, c| {
                    let mut rect = crate::window::windowing::window_geom_rect(w, c);
                    rect.display_uuid = w.display(c).unwrap().uuid().ok();
                    rect.x = 95;
                    if stall {
                        rect.w += 37;
                    }
                    apply(
                        Placement {
                            rect,
                            target,
                            minimum: [1, 1],
                        },
                        w,
                        c,
                    );
                    if stall {
                        c.global_mut::<Moves>()
                            .0
                            .get_mut(&host.window_id())
                            .unwrap()
                            .step = Step::Resizing;
                    }
                })
                .unwrap();
                t.cx.simulate_window_move(host, point(px(x as f32), px(52.)));
                t.settle();
                if stall {
                    for _ in 0..50 {
                        t.cx.executor().advance_clock(Duration::from_millis(101));
                        t.cx.run_until_parked();
                    }
                }
                t.backend.read_with(&t.cx, |b, c| {
                    assert!(!c.global::<Moves>().0.contains_key(&host.window_id()));
                    assert!(
                        b.preset_windows
                            .pending_bounds
                            .contains_key(&host.window_id()),
                        "lost move, timeout={stall}"
                    );
                });
                t.cx.executor().advance_clock(Duration::from_millis(320));
                t.settle();
                t.backend.read_with(&t.cx, |b, _| {
                    let saved = b.preset_windows.live[&host.window_id()].item.window.rect;
                    assert_eq!((saved.x, saved.y), (x, 52));
                });
            }
        },
    );
}

/// An off-center client frame must invert the saved logical origin, including negative screens.
#[cfg(target_os = "windows")]
#[test]
fn placement_subtracts_the_measured_frame_before_moving_the_outer_window() {
    use windows::Win32::{
        Foundation::RECT,
        Graphics::Gdi::MONITORINFO,
        UI::WindowsAndMessaging::{WINDOWINFO, WS_EX_TOOLWINDOW},
    };
    let mut info = WINDOWINFO {
        rcWindow: RECT {
            left: 120,
            top: 150,
            right: 1137,
            bottom: 759,
        },
        rcClient: RECT {
            left: 128,
            top: 150,
            right: 1128,
            bottom: 750,
        },
        ..Default::default()
    };
    let mut monitor = MONITORINFO::default();
    monitor.rcMonitor.left = -1920;
    monitor.rcWork.left = -1920;
    monitor.rcWork.top = 36;
    assert_eq!(outer_corner(-801, 51, 1.5, &info, &monitor), (-1210, 109));
    info.dwExStyle = WS_EX_TOOLWINDOW;
    assert_eq!(outer_corner(-801, 51, 1.5, &info, &monitor), (-1210, 73));
    info.rcWindow = info.rcClient;
    assert_eq!(outer_corner(37, 92, 1.25, &info, &monitor), (46, 115));
}

/// Model the transparent frame on each screen independently of the placement calculation.
#[cfg(target_os = "windows")]
fn frame_at(
    (left, top): (i32, i32),
    border: i32,
) -> windows::Win32::UI::WindowsAndMessaging::WINDOWINFO {
    use windows::Win32::{Foundation::RECT, UI::WindowsAndMessaging::WINDOWINFO};
    WINDOWINFO {
        rcWindow: RECT {
            left,
            top,
            right: left + 1200 + border * 2,
            bottom: top + 600 + border,
        },
        rcClient: RECT {
            left: left + border,
            top,
            right: left + border + 1200,
            bottom: top + 600,
        },
        ..Default::default()
    }
}

/// A 100% frame becomes wider on a 150% display. Neither intermediate corner is a drag.
#[cfg(target_os = "windows")]
#[test]
fn the_arrival_frame_preserves_the_shared_auto_position() {
    use std::cell::Cell;
    run(
        concat!(
            module_path!(),
            "::the_arrival_frame_preserves_the_shared_auto_position"
        ),
        |t| {
            let group = "UNIT_01";
            t.backend.update(&mut t.cx, |b, c| {
                b.set_workspace_mode(group, moon_core::config::WorkspaceMode::AutoTrading, c);
            });
            t.settle();
            let mut item = separate(103, &["News"]);
            item.rect.display_uuid = t.cx.update(|c| c.primary_display().unwrap().uuid().ok());
            let target = DockId::Window(item.id);
            let id = save(
                t,
                PresetMode::Auto,
                &["Orders"],
                Default::default(),
                Some(vec![item]),
            );
            t.choose(&id);
            let host = secondary(t)[0];
            let before = t.backend.read_with(&t.cx, |b, _| b.presets.revision);
            host.update(&mut t.cx, |_, w, c| {
                let mut rect = windowing::window_geom_rect(w, c);
                rect.display_uuid = w.display(c).unwrap().uuid().ok();
                rect.x = 100;
                rect.y = 80;
                c.set_global(Rounding(1.5));
                apply(
                    Placement {
                        rect,
                        target,
                        minimum: [1, 1],
                    },
                    w,
                    c,
                );
                assert!(c.global::<Moves>().0.contains_key(&host.window_id()));
            })
            .unwrap();

            // Deliver the native callbacks while the host is reserved for the map move.
            let outer = Cell::new(None);
            let mut moves = Vec::new();
            place_on_monitor(
                (100, 80),
                1.5,
                &Default::default(),
                || {
                    Some(match outer.get() {
                        None => frame_at((24, 60), 8),
                        Some(corner) => frame_at(corner, 12),
                    })
                },
                |left, top| {
                    outer.set(Some((left, top)));
                    moves.push((left, top));
                    let origin = point(px((left + 12) as f32 / 1.5), px((top + 6) as f32 / 1.5));
                    t.cx.simulate_window_move(host, origin);
                    true
                },
            );
            t.settle();
            t.cx.executor().advance_clock(Duration::from_millis(330));
            t.settle();
            t.backend.read_with(&t.cx, |b, c| {
                assert!(!c.global::<Moves>().0.contains_key(&host.window_id()));
                let fields = b.presets.resolved(group, &id, |_| Default::default());
                assert!(
                    !fields.contains_key("windows"),
                    "{:?}",
                    fields.get("windows")
                );
                assert_eq!(b.presets.revision, before);
            });
            assert_eq!(moves, [(142, 116), (138, 114)]);
            let actual = host.update(&mut t.cx, |_, w, _| w.bounds().origin).unwrap();
            assert_eq!(actual, point(px(100.), px(80.)));
        },
    );
}

/// The window manager may already have applied the new frame or refused the move.
#[cfg(target_os = "windows")]
#[test]
fn placement_does_not_repeat_a_correct_or_rejected_move() {
    for (arrived, border, accepted) in [
        ((142, 116), 8, true),
        ((138, 114), 12, true),
        ((24, 60), 8, false),
    ] {
        let mut frames = [frame_at((24, 60), 8), frame_at(arrived, border)].into_iter();
        let mut moves = Vec::new();
        place_on_monitor(
            (100, 80),
            1.5,
            &Default::default(),
            || frames.next(),
            |x, y| {
                moves.push((x, y));
                accepted
            },
        );
        assert_eq!(moves, [(142, 116)]);
        assert_eq!(frames.len(), usize::from(!accepted));
    }
}
