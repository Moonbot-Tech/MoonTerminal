//! Drive a single detached panel through real row, shell and backend notifications.

use super::*;
use crate::panels::buttons_panel::{ButtonsPanel, tests::PAINTER};
use std::{cell::Cell, rc::Rc, time::Instant};

/// Populate the row before its window opens so its first paint sees the intended control.
fn row(source: Source) -> (bars::BarsSection, PlaceId) {
    let mut rows = bars::derive(&|k| k == "header.clock", 1, 0);
    let change = edit_rows::apply(
        &mut rows,
        &BarOp::CreatePanel {
            name: "Buttons".into(),
            source: Some(source),
        },
        1,
    )
    .unwrap();
    (rows, change.place.unwrap())
}

/// The real shell owns the target even when GPUI draws the control in its own window.
fn open_panel(t: &mut Terminal, rows: bars::BarsSection) -> VisualTestContext {
    t.backend.update(&mut t.cx, |b, c| {
        b.install_bars(GROUP, PresetMode::Manual, Some(rows), c);
    });
    let mut spec = detached::DetachedSpec::new(GROUP.into(), "Buttons".into());
    let handle =
        t.cx.update(|c| detached::spawn(c, &t.backend, &mut spec, None, None).unwrap());
    let mut view = VisualTestContext::from_window(handle.into(), &t.cx);
    view.simulate_frame();
    assert!(view.debug_bounds("button-panel-slot").is_some());
    view
}

/// The first GPUI draw occurs during open_window, before the detached owner is registered.
/// A quiet group must show the control on its first frame without waiting for a resize.
#[test]
fn a_new_detached_panel_paints_without_input() {
    run(
        concat!(
            module_path!(),
            "::a_new_detached_panel_paints_without_input"
        ),
        |t| {
            let (rows, _) = row(Source::Move(PlaceId("header.clock".into())));
            let mut view = open_panel(t, rows);
            assert!(view.debug_bounds("button-panel-Buttons-0").is_some());
        },
    );
}

/// Exercise later state changes independently of initial paint and platform geometry.
fn resized(t: &mut Terminal, rows: bars::BarsSection) -> VisualTestContext {
    let mut view = open_panel(t, rows);
    view.simulate_resize(size(px(560.), px(380.)));
    view.simulate_frame();
    assert!(view.debug_bounds("button-panel-slot").is_some());
    view
}

/// The clock is an available painter before the other rows arrive.
fn clock(t: &mut Terminal) -> VisualTestContext {
    let (rows, _) = row(Source::Move(PlaceId("header.clock".into())));
    let mut view = resized(t, rows);
    assert!(view.debug_bounds("button-panel-Buttons-0").is_some());
    view
}

/// A visiting painter may address the owning group but must not mount its inline input.
#[test]
fn detached_painter_keeps_its_target_without_the_shell() {
    run(
        concat!(
            module_path!(),
            "::detached_painter_keeps_its_target_without_the_shell"
        ),
        |t| {
            PAINTER.with(|last| last.set(None));
            let _view = clock(t);
            assert_eq!(PAINTER.with(Cell::get), Some((t.window.window_id(), false)));
        },
    );
}

/// Count the panel's own invalidations, independent of shell and window redraws.
#[test]
fn only_changed_clock_inputs_wake_the_panel() {
    run(
        concat!(module_path!(), "::only_changed_clock_inputs_wake_the_panel"),
        |t| {
            let count = Rc::new(Cell::new(0_u64));
            let seen = count.clone();
            let _observer = t.cx.update(|app| {
                app.observe_new::<ButtonsPanel>(move |_, _, cx| {
                    let seen = seen.clone();
                    cx.observe_self(move |_, _| seen.set(seen.get() + 1))
                        .detach();
                })
            });
            t.backend.update(&mut t.cx, |b, _| {
                b.layout.header_clock_zone = Some("UTC".into())
            });
            let second = || moon_core::util::time::now_unix_ms_i64().div_euclid(1000);
            let start = second();
            let _view = clock(t);
            count.set(0);
            for _ in 0..16 {
                t.backend.update(&mut t.cx, |_, cx| cx.notify());
                t.shell.update(&mut t.cx, |_, cx| cx.notify());
            }
            assert!(
                count.get() <= start.abs_diff(second()),
                "{} unchanged wakes",
                count.get()
            );
            // Drain the pending comparison, then leave its quiet period before a fresh burst.
            for _ in 0..2 {
                t.cx.executor()
                    .advance_clock(std::time::Duration::from_millis(260));
                t.cx.run_until_parked();
            }
            let before = count.get();
            let burst = Instant::now();
            for zone in ["Australia/Eucla", "UTC"].into_iter().cycle().take(16) {
                t.backend.update(&mut t.cx, |b, cx| {
                    b.layout.header_clock_zone = Some(zone.into());
                    cx.notify();
                });
            }
            let limit = 1 + burst.elapsed().as_millis() / 250;
            assert!(count.get() > before, "the zone change must be visible");
            assert!(
                u128::from(count.get() - before) <= limit,
                "{} busy wakes",
                count.get()
            );
        },
    );
}

/// A zero-length sell strip is still a member. Only deleting the strip makes the row empty.
#[test]
fn a_hidden_control_is_not_an_empty_row() {
    run(
        concat!(module_path!(), "::a_hidden_control_is_not_an_empty_row"),
        |t| {
            let (mut rows, place) = row(Source::Add(bars::controls::SELLS));
            edit_rows::apply(
                &mut rows,
                &BarOp::SetCount {
                    place: place.clone(),
                    count: 0,
                },
                2,
            )
            .unwrap();
            assert!(!rows.find(&place).unwrap().1.shown());
            let mut view = resized(t, rows.clone());
            assert!(view.debug_bounds("button-panel-empty").is_none());
            edit_rows::apply(&mut rows, &BarOp::Remove(place), 3).unwrap();
            t.backend.update(&mut t.cx, |b, c| {
                b.install_bars(GROUP, PresetMode::Manual, Some(rows), c);
            });
            view.simulate_frame();
            assert!(view.debug_bounds("button-panel-empty").is_some());
        },
    );
}

/// Follow renames and clearing the override without a language change or a window reopen.
#[test]
fn native_title_follows_the_live_label() {
    run(
        concat!(module_path!(), "::native_title_follows_the_live_label"),
        |t| {
            let mut view = clock(t);
            let original = view.window_title();
            for (label, expected) in [
                (Some(" Desk "), "Desk — MoonTerminal"),
                (None, "Button panel — MoonTerminal"),
            ] {
                t.backend.update(&mut t.cx, |b, cx| {
                    b.edit_block(
                        GROUP,
                        "Buttons",
                        |entry| entry.label = label.map(str::to_owned),
                        cx,
                    );
                });
                view.simulate_frame();
                if cfg!(target_os = "macos") {
                    // Owned windows stay out of AppKit's Window menu.
                    assert_eq!(view.window_title(), original);
                } else {
                    assert_eq!(view.window_title().as_deref(), Some(expected));
                }
            }
        },
    );
}
