//! A four-display desktop cannot be supplied by the single GPUI fixture display.

use super::*;
use crate::shell::editor::tests::TestMonitors;
use moon_core::config::presets::sections::windows::placement::Monitor;

/// The primary is neither leftmost nor topmost. Two displays share one column.
fn monitors() -> Vec<Monitor> {
    [
        (0, 0, 1920, 1080),
        (-1600, 0, 1600, 900),
        (0, -1200, 1920, 1200),
        (1920, 90, 1280, 720),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, work)| Monitor {
        id: Uuid::from_u128(800 + i as u128),
        primary: i == 0,
        work,
    })
    .collect()
}

/// Preserve both the physical arrangement and the relative offset when crossing zero.
#[test]
fn stacked_displays_accept_grabs_at_the_actual_monitor_relative_offset() {
    run(
        concat!(
            module_path!(),
            "::stacked_displays_accept_grabs_at_the_actual_monitor_relative_offset"
        ),
        |t| {
            let displays = monitors();
            t.cx.set_global(TestMonitors(displays.clone()));
            let ed = desk(t, child());
            let mut v = view(t);
            click(&mut v, "moon-tab:1");
            let map = rect(&mut v, "editor-monitor-map");
            separate(
                &mut v,
                map,
                &[
                    "editor-monitor-1",
                    "editor-monitor-2",
                    "editor-monitor-3",
                    "editor-monitor-4",
                ],
            );
            let primary = rect(&mut v, "editor-monitor-1");
            let left = rect(&mut v, "editor-monitor-2");
            let up = rect(&mut v, "editor-monitor-3");
            let right = rect(&mut v, "editor-monitor-4");
            assert!(left.right() < primary.left() && right.left() > primary.right());
            assert!(up.bottom() < primary.top() && (up.left() - primary.left()).abs() < px(1.));
            assert!(right.top() > primary.top());
            let initial = set(t, &ed);
            click(&mut v, "editor-win-row-1");
            for (index, tile) in [(1, left), (2, up), (3, right)] {
                let from = rect(&mut v, "editor-win-map-1").center();
                drag(&mut v, from, tile.center());
                inside(tile, rect(&mut v, "editor-win-map-1"));
                v.simulate_mouse_up(tile.center(), LEFT, Modifiers::none());
                t.settle();
                let placed = set(t, &ed).windows[0].rect;
                let m = displays[index];
                assert_eq!(placed.display_uuid, Some(m.id));
                let (x, y) = (((m.work.2 - 710) / 2) as i32, ((m.work.3 - 490) / 2) as i32);
                assert!(
                    (placed.x - x).abs() <= 25 && (placed.y - y).abs() <= 25,
                    "{placed:?} expected {x},{y}"
                );
                assert_eq!(contents(&mut v, "editor-win-x"), placed.x.to_string());
                assert_eq!(contents(&mut v, "editor-win-y"), placed.y.to_string());
            }
            for _ in 0..3 {
                click(&mut v, "editor-undo");
            }
            assert_eq!(set(t, &ed), initial);
        },
    );
}

/// GPUI records static selector names, even for the tenth row.
macro_rules! row_ids {
    ($i:literal) => {
        [
            concat!("editor-win-map-", $i),
            concat!("editor-win-row-", $i),
            concat!("editor-win-toggle-", $i),
            concat!("editor-win-open-", $i),
            concat!("editor-win-delete-", $i),
        ]
    };
}

/// Keep the same rows and controls reachable at the supported minimum, including
/// the last row and its complete geometry form.
#[test]
fn ten_windows_fit_the_minimum_in_every_language_at_two_hundred_percent() {
    run(
        concat!(
            module_path!(),
            "::ten_windows_fit_the_minimum_in_every_language_at_two_hundred_percent"
        ),
        |t| {
            t.backend
                .update(&mut t.cx, |b, _| b.layout.editor_pane_width = Some(260.));
            let mut v = view(t);
            v.simulate_resize(size(px(1094.), px(606.)));
            v.update(|w, app| {
                moon_ui::MoonTheme::install_config(
                    crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 2.),
                    app,
                );
                w.set_content_zoom(2., app);
            });
            t.settle();
            let displays = monitors();
            t.cx.set_global(TestMonitors(displays[..1].to_vec()));
            let windows = (0..10)
                .map(|i| PresetWindow {
                    id: Uuid::from_u128(i + 1),
                    name: Some(format!("{} {i}", "W".repeat(61))),
                    rect: GeomRect {
                        x: 65 * i as i32,
                        y: 43 * i as i32,
                        w: 640,
                        h: 410,
                        display_uuid: Some(displays[0].id),
                        ..child().rect
                    },
                    dock: copies::row(&[]),
                    ..child()
                })
                .collect();
            let set = WindowsSection {
                windows,
                main: Some(GeomRect {
                    x: 0,
                    y: 0,
                    ..child().rect
                }),
            };
            let ed = with_entries(
                t,
                PresetMode::Manual,
                copies::row(&["Orders"]),
                Sections::from([("windows".into(), json!(set))]),
            );
            let viewport = v.update(|w, _| Bounds::new(Point::default(), w.viewport_size()));
            assert_eq!(viewport.size, size(px(547.), px(303.)));
            for amount in [1, 4] {
                t.cx.set_global(TestMonitors(displays[..amount].to_vec()));
                for lang in Language::ALL {
                    rust_i18n::set_locale(lang.code());
                    // Finish translating before measuring a tab at its new position.
                    t.settle();
                    inside(rect(&mut v, "editor-pages"), rect(&mut v, "moon-tab:1"));
                    click(&mut v, "moon-tab:1");
                    t.settle();
                    let pane = rect(&mut v, "editor-pane");
                    assert_eq!(pane.size.width, px(260.));
                    inside(viewport, pane);
                    let page = rect(&mut v, "editor-page");
                    inside(pane, rect(&mut v, "editor-pages"));
                    inside(pane, page);
                    assert!(
                        v.debug_bounds("editor-monitor-map").is_some(),
                        "layout missing in {lang:?}, displays {amount}, switch {:?}, library {:?}",
                        v.debug_bounds("editor-win-switch"),
                        v.debug_bounds("editor-search")
                    );
                    let map = rect(&mut v, "editor-monitor-map");
                    assert!(map.left() >= page.left() && map.right() <= page.right());
                    assert_eq!(v.debug_bounds("editor-monitor-2").is_some(), amount == 4);
                    for [tile, caption, toggle, open, delete] in [
                        row_ids!(1),
                        row_ids!(2),
                        row_ids!(3),
                        row_ids!(4),
                        row_ids!(5),
                        row_ids!(6),
                        row_ids!(7),
                        row_ids!(8),
                        row_ids!(9),
                        row_ids!(10),
                    ] {
                        let mini = rect(&mut v, tile);
                        inside(map, mini);
                        let row = rect(&mut v, caption);
                        assert!(row.size.width >= px(96.) && row.left() >= page.left());
                        let mut edge = row.right();
                        for suffix in [toggle, open, delete] {
                            let b = rect(&mut v, suffix);
                            assert!(
                                b.left() >= edge - px(1.) && b.right() <= page.right(),
                                "{lang:?} {suffix} {b:?} after {edge:?} in {page:?}"
                            );
                            edge = b.right();
                        }
                    }
                    matrix::reach(&mut v, page, "editor-win-row-10");
                    click(&mut v, "editor-win-row-10");
                    for id in [
                        "editor-win-add",
                        "editor-win-monitor",
                        "editor-win-name",
                        "editor-win-x",
                        "editor-win-height",
                    ] {
                        matrix::reach(&mut v, page, id);
                    }
                    rect(&mut v, "editor-win-resize-10");
                    matrix::reach(&mut v, page, "editor-win-switch");
                    click(&mut v, "moon-tab:0");
                    t.settle();
                }
            }
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
        },
    );
}

/// Windows reports origins divided by the destination DPI. The logical rectangles can overlap.
#[test]
fn mixed_dpi_displays_keep_physical_neighbors_and_drop_in_logical_pixels() {
    use crate::shell::editor::tests::TestPhysical;
    run(
        concat!(
            module_path!(),
            "::mixed_dpi_displays_keep_physical_neighbors_and_drop_in_logical_pixels"
        ),
        |t| {
            let ed = desk(t, child());
            let mut v = view(t);
            for dpi in [1.5_f32, 2.] {
                let secondary = (1920. * dpi) as u32;
                let high = (1080. * dpi) as u32;
                let physical: Vec<_> = [
                    (0, 0, 1920, 1080),
                    (-(secondary as i32), 0, secondary, high),
                    (0, -(high as i32), secondary, high),
                    (1920, 0, secondary, high),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, work)| Monitor {
                    work,
                    primary: i == 0,
                    id: Uuid::from_u128(300 + i as u128),
                })
                .collect();
                let mut logical = physical.clone();
                for screen in &mut logical[1..] {
                    let (x, y, _, _) = screen.work;
                    screen.work = ((x as f32 / dpi) as i32, (y as f32 / dpi) as i32, 1920, 1080);
                }
                t.cx.set_global(TestMonitors(logical.clone()));
                t.cx.set_global(TestPhysical(physical));
                click(&mut v, "moon-tab:1");
                click(&mut v, "editor-win-row-1");
                let main = rect(&mut v, "editor-monitor-1");
                let left = rect(&mut v, "editor-monitor-2");
                let above = rect(&mut v, "editor-monitor-3");
                let right = rect(&mut v, "editor-monitor-4");
                assert!(
                    left.right() <= main.left() && right.left() >= main.right(),
                    "{dpi}: {left:?}, {main:?}, {right:?}"
                );
                assert!(above.bottom() < main.top());
                for (index, target) in [(1, left), (2, above), (3, right), (0, main)] {
                    let factor = if index == 0 { 1. } else { dpi };
                    assert!((target.size.width - main.size.width * factor).abs() < px(2.));
                    let from = rect(&mut v, "editor-win-map-1").center();
                    let to = target.center();
                    drag(&mut v, from, to);
                    v.simulate_mouse_up(to, LEFT, Modifiers::none());
                    t.settle();
                    let r = set(t, &ed).windows[0].rect;
                    assert_eq!(r.display_uuid, Some(logical[index].id));
                    assert!(
                        (r.x - 605).abs() < 42 && (r.y - 295).abs() < 42,
                        "{dpi} {index} {r:?}"
                    );
                }
                click(&mut v, "moon-tab:0");
            }
        },
    );
}

/// A portrait display spans the split between two stacked landscape monitors.
#[test]
fn a_spanning_neighbor_cannot_cover_the_upper_display_number() {
    run(
        concat!(
            module_path!(),
            "::a_spanning_neighbor_cannot_cover_the_upper_display_number"
        ),
        |t| {
            let mut screens = monitors();
            screens.truncate(3);
            screens[1].work = (0, 1080, 1920, 1080);
            screens[2].work = (1920, 0, 1080, 2160);
            t.cx.set_global(TestMonitors(screens));
            let _ed = desk(t, child());
            let mut v = view(t);
            click(&mut v, "moon-tab:1");
            let top = rect(&mut v, "editor-monitor-1");
            let bottom = rect(&mut v, "editor-monitor-2");
            assert!(bottom.top() - top.bottom() >= px(16.));
            let caption = rect(&mut v, "editor-monitor-caption-1");
            assert!(caption.top() >= top.bottom() - px(1.) && caption.bottom() <= bottom.top());
        },
    );
}

/// The corner must not steal the entire move target on a large desktop.
#[test]
fn a_tiny_window_keeps_a_thirteen_pixel_grip_and_a_separate_drag_target() {
    run(
        concat!(
            module_path!(),
            "::a_tiny_window_keeps_a_thirteen_pixel_grip_and_a_separate_drag_target"
        ),
        |t| {
            t.backend
                .update(&mut t.cx, |b, _| b.layout.editor_pane_width = Some(260.));
            let mut screens = monitors();
            for (i, s) in screens.iter_mut().enumerate() {
                s.work = (3840 * i as i32, 0, 3840, 2160);
            }
            t.cx.set_global(TestMonitors(screens));
            let mut win = child();
            win.rect.w = 320;
            win.rect.h = 200;
            win.dock = copies::row(&[]);
            let ed = desk(t, win);
            let mut v = view(t);
            click(&mut v, "moon-tab:1");
            click(&mut v, "editor-win-row-1");
            let tile = rect(&mut v, "editor-win-map-1");
            let handle = rect(&mut v, "editor-win-resize-1");
            inside(tile, handle);
            assert!(handle.size.width >= px(13.) && handle.size.height >= px(13.));
            assert!(!handle.contains(&tile.center()));
            let dest = rect(&mut v, "editor-monitor-3").center();
            drag(&mut v, tile.center(), dest);
            v.simulate_mouse_up(dest, LEFT, Modifiers::none());
            t.settle();
            let r = set(t, &ed).windows[0].rect;
            assert_eq!(r.display_uuid, Some(Uuid::from_u128(802)));
        },
    );
}

/// Missing screen numbers agree with the selector, and only enabled windows claim tiles.
#[test]
fn missing_displays_remain_distinct_and_leave_the_map_when_unused() {
    run(
        concat!(
            module_path!(),
            "::missing_displays_remain_distinct_and_leave_the_map_when_unused"
        ),
        |t| {
            let mut first = child();
            let mut second = child();
            first.rect.display_uuid = Some(Uuid::from_u128(800));
            second.id = Uuid::from_u128(72);
            second.name = Some("Desk B".into());
            second.rect.display_uuid = Some(Uuid::from_u128(801));
            second.dock = copies::row(&["Assets"]);
            let windows = WindowsSection {
                main: None,
                windows: vec![first, second],
            };
            let _ed = with_entries(
                t,
                PresetMode::Manual,
                copies::row(&["Orders"]),
                Sections::from([("windows".into(), json!(windows))]),
            );
            let mut v = view(t);
            click(&mut v, "moon-tab:1");
            let _ = rect(&mut v, "editor-monitor-3");
            click(&mut v, "editor-win-row-2");
            let _ = rect(&mut v, "editor-win-offline-3");
            click(&mut v, "editor-win-row-1");
            let _ = rect(&mut v, "editor-win-offline-2");
            click(&mut v, "editor-win-toggle-2");
            assert!(v.debug_bounds("editor-monitor-3").is_none());
            click(&mut v, "editor-win-toggle-1");
            assert!(v.debug_bounds("editor-monitor-2").is_none());
            assert!(v.debug_bounds("editor-monitor-1").is_some());
        },
    );
}
