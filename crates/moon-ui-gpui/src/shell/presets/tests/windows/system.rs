//! Native move completion, debounce and lightweight dispatch over multiple windows.
use super::*;
use crate::window::preset_window::{
    geometry::Placement,
    main_placement::{apply, tests::Platform},
};
use std::time::Duration;

/// A request for exactly the current rectangle is inert, including in an expanded window.
#[test]
fn matching_geometry_does_not_send_a_native_move_or_toggle_the_state() {
    use gpui::{point, px};
    use moon_core::config::presets::DockId;
    use std::{cell::Cell, rc::Rc};
    run(
        concat!(
            module_path!(),
            "::matching_geometry_does_not_send_a_native_move_or_toggle_the_state"
        ),
        |t| {
            let platform = Rc::new(t.cx.clone());
            t.cx.update(|app| app.set_global(Platform(Rc::downgrade(&platform))));
            let events = Rc::new(Cell::new(0));
            let changed = events.clone();
            let _watch = t.with_shell(|_, w, c| {
                c.observe_window_bounds(w, move |_, _, _| changed.set(changed.get() + 1))
            });
            for state in 0..3 {
                t.with_shell(|_, w, c| {
                    if state == 1 {
                        w.zoom_window();
                    }
                    if state == 2 {
                        w.zoom_window();
                        w.toggle_fullscreen();
                    }
                    let mut rect = crate::window::windowing::window_geom_rect(w, c);
                    rect.display_uuid = w.display(c).map(|d| d.uuid().unwrap());
                    rect.maximized = w.is_maximized();
                    rect.fullscreen = w.is_fullscreen();
                    events.set(0);
                    apply(
                        Placement {
                            rect,
                            target: DockId::Main,
                            minimum: [1, 1],
                        },
                        w,
                        c,
                    );
                    assert_eq!(
                        (w.is_maximized(), w.is_fullscreen()),
                        (state == 1, state == 2)
                    );
                });
                t.settle();
                assert_eq!(events.get(), 0);
                t.with_shell(|_, w, _| {
                    assert_eq!(
                        (w.is_maximized(), w.is_fullscreen()),
                        (state == 1, state == 2)
                    )
                });
            }
            t.with_shell(|_, w, c| {
                let mut rect = crate::window::windowing::window_geom_rect(w, c);
                rect.display_uuid = w.display(c).map(|d| d.uuid().unwrap());
                rect.fullscreen = true;
                rect.x = 55;
                rect.y = 61;
                rect.w = 1180;
                apply(
                    Placement {
                        rect,
                        target: DockId::Main,
                        minimum: [1, 1],
                    },
                    w,
                    c,
                );
            });
            t.settle();
            t.with_shell(|_, w, _| {
                assert_eq!(w.bounds().origin, point(px(55.), px(61.)));
                assert_eq!(w.bounds().size.width, px(1180.));
                assert!(w.is_fullscreen());
            });
        },
    );
}

/// An ordinary active primary never needs a reverse scan of every other group.
#[test]
fn inactive_toast_drains_do_no_group_scan() {
    use crate::backend::PRIMARY_SCANS;
    run(
        concat!(module_path!(), "::inactive_toast_drains_do_no_group_scan"),
        |t| {
            t.open_peer(PEER, [1280., 720.]);
            let peer = t.peer.as_ref().unwrap().1;
            peer.update(&mut t.cx, |_, w, _| w.activate_window())
                .unwrap();
            t.settle();
            t.with_shell(|s, _, c| {
                assert_eq!(c.active_window(), Some(peer.into()));
                PRIMARY_SCANS.set(0);
                s.drain_engine_action_toasts(c);
                s.drain_restart_offers(c);
                s.drain_strategy_edit_toasts(c);
                s.drain_missing_sound_toasts(c);
                assert_eq!(PRIMARY_SCANS.get(), 0);
            });
        },
    );
}

/// The editor and the picker must see the final drag sample even on an immediate switch.
#[test]
fn one_drag_publishes_once_and_the_next_move_survives_retirement() {
    use gpui::{point, px};
    run(
        concat!(
            module_path!(),
            "::one_drag_publishes_once_and_the_next_move_survives_retirement"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let old = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, mode));
            let mut item = separate(81, &["News"]);
            item.rect.display_uuid =
                Some(t.cx.update(|app| app.primary_display().unwrap().uuid().unwrap()));
            let start = item.rect.x;
            let id = save(t, mode, &["Orders"], Default::default(), Some(vec![item]));
            t.choose(&id);
            let host = secondary(t)[0];
            let saved = |t: &Terminal| {
                t.backend.read_with(&t.cx, |b, _| {
                    let set =
                        crate::shell::presets::windows::effective(&b.presets, GROUP, mode).unwrap();
                    (set.windows[0].rect.x, b.presets.revision)
                })
            };
            let before = saved(t);
            assert_eq!(before.0, start);
            for x in 44..60 {
                t.cx.simulate_window_move(host, point(px(x as f32), px(55.)));
                t.cx.executor().advance_clock(Duration::from_millis(25));
            }
            t.cx.executor().advance_clock(Duration::from_millis(240));
            t.settle();
            assert_eq!(saved(t), before);
            t.cx.executor().advance_clock(Duration::from_millis(75));
            t.settle();
            let after = saved(t);
            assert_eq!(after.0, 59);
            assert!(after.1 > before.1);
            t.cx.executor().advance_clock(Duration::from_millis(500));
            t.settle();
            assert_eq!(saved(t), after);
            t.cx.simulate_window_move(host, point(px(119.), px(52.)));
            t.choose(&old);
            t.choose(&id);
            assert_eq!(saved(t).0, 119);
            let replacement = secondary(t)[0];
            t.cx.simulate_window_move(replacement, point(px(135.), px(61.)));
            t.backend.update(&mut t.cx, |b, c| {
                b.close_group_window(t.window.window_id(), c).unwrap();
            });
            assert_eq!(saved(t).0, 135);
        },
    );
}

/// A drag in an unrelated group can outlive Done. Restore each borrowed chart after release.
#[test]
fn detached_charts_resume_after_a_peer_finishes_dragging() {
    use gpui::{Modifiers, MouseButton, point, px};
    use moon_core::config::ChartBucket;
    use moon_core::feed::{FeedMsg, RuntimeState};
    run(
        concat!(
            module_path!(),
            "::detached_charts_resume_after_a_peer_finishes_dragging"
        ),
        |t| {
            let home = save(t, PresetMode::Manual, &[FIRST], Default::default(), None);
            t.choose(&home);
            t.open_peer(PEER, [1480., 830.]);
            let peer = t.peer.as_ref().unwrap().1;
            t.backend.update(&mut t.cx, |b, c| {
                b.layout.workspace_rail_core_status = Some(true);
                b.layout.workspace_rail_trading_buttons = Some(true);
                b.layout.workspace_rail_auto_buttons = Some(true);
                b.set_auto_workspace_rail_width(300., c);
                b.session
                    .store_mut()
                    .core_mut(11)
                    .unwrap()
                    .apply(FeedMsg::RuntimeState(RuntimeState {
                        is_started: false,
                        auto_detect_active: true,
                        prepared_release_version: None,
                    }));
                b.set_workspace_mode(PEER, WorkspaceMode::AutoTrading, c);
                b.select_auto_workspace_core(PEER, Some(11), c);
                c.notify();
            });
            t.settle();
            let mut v = VisualTestContext::from_window(peer.into(), &t.cx);
            v.update(|w, _| w.refresh());
            v.simulate_frame();
            let rail = v.debug_bounds("workspace-rail").expect("peer rail");
            let start = point(rail.right(), rail.center().y);
            let end = point(start.x + px(18.), start.y);
            v.simulate_mouse_move(start, None, Modifiers::none());
            v.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
            v.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::none());
            v.simulate_frame();
            t.backend.update(&mut t.cx, |b, c| {
                assert!(c.has_active_drag());
                crate::persistence::chart_persist::upsert(
                    &mut b.chart_specs,
                    GROUP,
                    FIRST,
                    71,
                    &ChartBucket::Shared,
                    |s| {
                        s.detached = Some(separate(83, &[]).rect);
                    },
                );
            });
            t.cx.update(|app| crate::chart_tabs::desktop::resume(&t.backend, GROUP, app));
            t.cx.executor().advance_clock(Duration::from_millis(120));
            assert!(secondary(t).is_empty());
            v.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
            v.simulate_frame();
            t.cx.executor().advance_clock(Duration::from_millis(175));
            t.settle();
            assert_eq!(secondary(t).len(), 1);
            t.backend
                .read_with(&t.cx, |b, _| assert_eq!(b.detached_chart_windows.len(), 1));
        },
    );
}

/// Waiting for a usable display must not give an obsolete surface command authority again.
#[test]
fn a_sleeping_display_never_rearms_a_pending_removal() {
    use crate::window::preset_window::geometry::tests::NoDisplays;
    run(
        concat!(
            module_path!(),
            "::a_sleeping_display_never_rearms_a_pending_removal"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let id = save(
                t,
                mode,
                &["Orders"],
                Default::default(),
                Some(vec![separate(518, &["News"])]),
            );
            t.choose(&id);
            let child = secondary(t)[0];
            t.cx.update(|app| app.set_global(NoDisplays));
            t.act(|s, w, c| {
                let mut state = s.backend.read(c).presets.clone();
                state.remember(
                    GROUP,
                    &id,
                    Sections::from([("windows".into(), json!(WindowsSection::default()))]),
                );
                s.lease(mode, w, c).publish(state);
            });
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(b.presets.active(GROUP, mode), id);
                assert!(
                    b.presets.groups[GROUP]
                        .live_manual
                        .window_session
                        .as_ref()
                        .unwrap()
                        .open
                        .is_empty()
                );
                assert!(b.terminal_group(child.window_id()).is_none());
            });
            t.cx.update(|app| app.remove_global::<NoDisplays>());
            t.cx.simulate_window_move(t.window.into(), gpui::point(gpui::px(4.), gpui::px(7.)));
            t.settle();
            assert!(secondary(t).is_empty());
        },
    );
}

/// A sleeping display postpones an already accepted switch until the next display event.
#[test]
fn the_next_bounds_event_retries_an_accepted_desktop_without_a_display() {
    use crate::window::preset_window::geometry::tests::NoDisplays;
    run(
        concat!(
            module_path!(),
            "::the_next_bounds_event_retries_an_accepted_desktop_without_a_display"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let id = save(
                t,
                mode,
                &["Orders"],
                Default::default(),
                Some(vec![separate(82, &["News"])]),
            );
            t.cx.update(|app| app.set_global(NoDisplays));
            t.choose(&id);
            assert!(secondary(t).is_empty());
            t.cx.update(|app| app.remove_global::<NoDisplays>());
            t.cx.simulate_window_move(t.window.into(), gpui::point(gpui::px(10.), gpui::px(12.)));
            t.settle();
            assert_eq!(secondary(t).len(), 1);
        },
    );
}

/// A remote display may wake without changing focus or delivering any bounds event.
#[test]
fn the_slow_tick_resumes_a_sleeping_desktop_without_input() {
    use crate::shell::presets::windows::display_tick;
    use crate::window::preset_window::geometry::tests::NoDisplays;
    run(
        concat!(
            module_path!(),
            "::the_slow_tick_resumes_a_sleeping_desktop_without_input"
        ),
        |t| {
            let id = save(
                t,
                PresetMode::Manual,
                &["Orders"],
                Default::default(),
                Some(vec![separate(112, &["News"])]),
            );
            t.cx.update(|c| c.set_global(NoDisplays));
            t.choose(&id);
            t.backend.update(&mut t.cx, display_tick);
            t.settle();
            assert!(secondary(t).is_empty());
            t.cx.update(|c| c.remove_global::<NoDisplays>());
            t.backend.update(&mut t.cx, display_tick);
            t.settle();
            let hosts = secondary(t);
            assert_eq!(hosts.len(), 1);
            t.backend.update(&mut t.cx, |b, c| {
                assert!(!b.preset_windows.waiting_for_display);
                b.preset_windows.screens = None;
                display_tick(b, c);
                assert!(!b.preset_windows.scheduled);
            });
            t.settle();
            assert_eq!(secondary(t), hosts);
            t.backend
                .read_with(&t.cx, |b, _| assert!(b.preset_windows.screens.is_none()));
        },
    );
}

/// A single delayed allocation must not replan every 2 seconds or invalidate an idle backend.
#[test]
fn a_refused_native_window_backs_off_without_waking_unchanged_views() {
    use crate::window::preset_window::tests::FailNextOpen;
    use std::{cell::Cell, rc::Rc};
    run(
        concat!(
            module_path!(),
            "::a_refused_native_window_backs_off_without_waking_unchanged_views"
        ),
        |t| {
            let id = save(
                t,
                PresetMode::Manual,
                &["Orders"],
                Default::default(),
                Some(vec![separate(113, &["News"])]),
            );
            t.cx.update(|c| c.set_global(FailNextOpen));
            t.choose(&id);
            assert!(secondary(t).is_empty());
            let notices = Rc::new(Cell::new(0));
            let count = notices.clone();
            let _watch =
                t.cx.update(|c| c.observe(&t.backend, move |_, _| count.set(count.get() + 1)));
            let advance = |t: &mut Terminal, millis| {
                t.cx.executor().advance_clock(Duration::from_millis(millis));
                t.cx.run_until_parked();
            };
            for wait in [100, 2_000, 4_000, 8_000, 16_000, 32_000, 60_000, 60_000] {
                t.cx.update(|c| c.set_global(FailNextOpen));
                advance(t, wait - 45);
                assert!(
                    t.cx.update(|c| c.has_global::<FailNextOpen>()),
                    "retried before {wait} ms"
                );
                notices.set(0);
                // The test clock fires timers at their deadlines even on a large advance.
                // Do not accumulate an extra ten milliseconds on each round.
                advance(t, 45);
                assert!(
                    !t.cx.update(|c| c.has_global::<FailNextOpen>()),
                    "missed {wait} ms retry"
                );
                assert!(secondary(t).is_empty());
                assert_eq!(notices.get(), 0, "unchanged allocation at {wait} ms");
            }
            advance(t, 60_020);
            t.settle();
            assert_eq!(secondary(t).len(), 1);
            t.backend.read_with(&t.cx, |b, _| {
                assert!(b.preset_windows.retry.is_none());
                assert!(b.preset_windows.failed_opens.is_empty());
            });
        },
    );
}

/// A staged removal remains authoritative if re-reading another native source fails.
#[test]
fn a_failed_recapture_keeps_the_pending_host_inert_until_retry() {
    use crate::shell::editor::gate::is_edited;
    use crate::window::preset_window::tests::FailCapture;
    run(
        concat!(
            module_path!(),
            "::a_failed_recapture_keeps_the_pending_host_inert_until_retry"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let id = save(
                t,
                mode,
                &["Orders"],
                Default::default(),
                Some(vec![separate(114, &["News"])]),
            );
            t.choose(&id);
            let host = secondary(t)[0];
            let guard = t
                .backend
                .update(&mut t.cx, |b, _| b.preset_guards.hold(Some(GROUP.into())));
            t.act(|s, w, c| {
                let mut state = s.backend.read(c).presets.clone();
                state.remember(
                    GROUP,
                    &id,
                    Sections::from([("windows".into(), json!(WindowsSection::default()))]),
                );
                s.lease(mode, w, c).publish(state);
            });
            t.backend.update(&mut t.cx, |b, c| {
                assert!(is_edited(b, host));
                let session = b
                    .presets
                    .group_mut(GROUP)
                    .live_manual
                    .window_session
                    .as_mut()
                    .unwrap();
                assert!(session.open.is_empty());
                // A late legacy detachment now needs capture during reconciliation.
                session.kept_windows = None;
                c.set_global(FailCapture);
            });
            drop(guard);
            t.cx.executor().advance_clock(Duration::from_millis(110));
            t.settle();
            assert_eq!(secondary(t), [host]);
            t.backend.read_with(&t.cx, |b, _| {
                assert!(!b.preset_windows.waiting_for_display);
                assert!(b.preset_windows.scheduled);
                assert!(is_edited(b, host));
                assert!(b.terminal_group(host.window_id()).is_none());
            });
            assert!(!VisualTestContext::from_window(host, &t.cx).simulate_close());
            t.cx.update(|c| c.remove_global::<FailCapture>());
            t.cx.executor().advance_clock(Duration::from_millis(130));
            t.settle();
            assert!(secondary(t).is_empty());
            t.backend
                .read_with(&t.cx, |b, _| assert!(!b.preset_windows.scheduled));
        },
    );
}
