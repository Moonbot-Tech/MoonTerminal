//! Window lifecycle and placement checks for short and offset displays.
use super::{Draft, Origin, Press, Slot, front, place, restart};
use crate::diagnostics::watchdog::ReportAction;
use crate::problem_report::model::{self, Preview, Update, Work};
use gpui::{Bounds, TestAppContext, point, px, size};
use std::sync::mpsc;

/// A missing token simulates a restart before the real footer click on the private station.
#[cfg(windows)]
pub(in crate::problem_report) fn pending_press(
    token: Option<u32>,
    ready: bool,
    unblock: Option<&dyn Fn()>,
) -> bool {
    use gpui::{AppContext as _, Modifiers, VisualTestContext};
    use std::{cell::RefCell, rc::Rc};
    let mut app = crate::test_support::fixtures::visual_app();
    app.update(moon_ui::init);
    let (commands, requests) = mpsc::channel();
    let (_worker, updates) = model::updates();
    let mut draft = Draft::new(1, None, false, Work { commands, updates });
    if ready {
        draft.update(Update::Offers(0, vec![], vec![]));
        draft.update(Update::Preview(
            0,
            Preview {
                file_name: "Report.txt".into(),
                text: "ready".into(),
                sections: vec![].into(),
                cores_total: 0,
                cores_done: 0,
                pending: vec![],
                incomplete: vec![],
            },
        ));
        assert!(draft.ready());
    }
    let session = Rc::new(RefCell::new(super::State::new(draft)));
    app.update(|cx| {
        let mut slot = Slot {
            session: Some(session.clone()),
            ..Default::default()
        };
        if let Some(token) = token {
            assert!(slot.accept(1, i64::from(token), 7));
        }
        cx.set_global(slot);
    });
    let window = app.open_window(size(px(620.), px(600.)), |w, cx| {
        let report = cx.new(|cx| super::Report::new(session.clone(), w, cx));
        crate::window::windowing::frame(moon_ui::Root::new(report, w, cx))
    });
    let mut visual = VisualTestContext::from_window(window.into(), &app);
    visual.simulate_frame();
    let button = visual.debug_bounds("report-action").expect("copy action");
    visual.simulate_click(button.center(), Modifiers::none());
    app.run_until_parked();
    assert_eq!(
        session.borrow().draft.stage,
        crate::problem_report::state::Stage::Wait
    );
    if ready {
        session.borrow_mut().draft.update(Update::SaveFailed(
            0,
            moon_core::problem_report::store::SaveError::Full,
        ));
        assert_eq!(
            session.borrow().draft.outcome,
            crate::problem_report::state::Outcome::Full
        );
    }
    if let Some(unblock) = unblock {
        app.update(|cx| {
            let slot = cx.global::<Slot>();
            assert!(slot.retiring);
            assert_eq!(slot.receipt.is_some(), token.is_some());
        });
        unblock();
        app.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        app.run_until_parked();
    }
    let released = app.update(|cx| {
        let slot = cx.global::<Slot>();
        !slot.retiring && slot.receipt.is_none()
    }) && (token.is_none()
        || requests
            .try_iter()
            .any(|cmd| matches!(cmd, model::Command::Pinned(None))));
    visual.update(|w, _| w.remove_window());
    app.quit();
    released
}

/// Waiting for the last offer would delay the editor when later windows stall.
#[test]
fn first_capture_releases_the_editor_before_the_full_inventory() {
    let (worker, updates) = model::updates();
    let mut draft = Draft::new(
        0,
        None,
        false,
        Work {
            commands: mpsc::channel().0,
            updates,
        },
    );
    assert!(!super::ready_to_open(&mut draft));
    worker.send(Update::Captured).unwrap();
    assert!(super::ready_to_open(&mut draft));
    assert!(!draft.offered);
    worker.send(Update::Offers(0, vec![], vec![])).unwrap();
    assert!(super::ready_to_open(&mut draft));
    assert!(draft.offered);
}

/// Use the actual report and its focus path. The headless platform has no native DWM handle.
fn show_report(automatic: bool, window: &mut gpui::Window, cx: &mut gpui::App) {
    use gpui::AppContext as _;
    super::show(
        automatic,
        None,
        window,
        cx,
        |_| {},
        |session, bounds, owner, display, cx| {
            let mut options = crate::window::windowing::tool_window_options(
                rust_i18n::t!("problem_report.title").to_string(),
                gpui::WindowBounds::Windowed(bounds),
                None,
                Some(owner),
            );
            options.display_id = display;
            cx.open_window(options, move |w, cx| {
                let report = cx.new(|cx| super::Report::new(session, w, cx));
                cx.new(|cx| crate::window::windowing::frame(moon_ui::Root::new(report, w, cx)))
            })
            .ok()
            .map(Into::into)
        },
    );
}

/// A report is an independent tool. The edit lock stays on its owner, including the status
/// button, and a crash at startup does not consume an unfinished preset.
#[test]
fn report_accepts_input_beside_an_active_or_kept_preset() {
    use crate::{
        shell::{
            Shell,
            editor::{gate, session},
        },
        test_support::fixtures,
    };
    use gpui::{AppContext, Modifiers, VisualTestContext};
    use moon_core::{config::WorkspaceMode, session::take_sent_core_commands};
    use std::{cell::RefCell, rc::Rc};

    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::report_accepts_input_beside_an_active_or_kept_preset"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _en = crate::test_locale::force("en");
                let group = "UNIT_01";
                for automatic in [false, true] {
                    let mut app = fixtures::visual_app();
                    app.update(moon_ui::init);
                    let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
                    app.update(|cx| crate::startup::boot::install_key_interceptor(&backend, cx));
                    backend.update(&mut app, |b, _| {
                        b.layout
                            .workspace_mode_by_group
                            .insert(group.into(), WorkspaceMode::Classic);
                        b.presets.group_mut(group);
                        b.presets
                            .drafts
                            .put(crate::problem_report::work::tests::pending_preset(
                                group,
                                Default::default(),
                            ));
                        b.presets_writable = true;
                    });
                    let mut shell = None;
                    let owner = app.open_window(size(px(1500.), px(900.)), |window, cx| {
                        let view = cx.new(|cx| {
                            Shell::new(
                                backend.clone(),
                                group.into(),
                                None,
                                0.,
                                Default::default(),
                                window,
                                cx,
                            )
                        });
                        shell = Some(view.clone());
                        crate::window::windowing::frame(moon_ui::Root::new(view, window, cx))
                    });
                    backend.update(&mut app, |b, _| {
                        b.group_windows.insert(group.into(), owner);
                    });
                    let (commands, _requests) = mpsc::channel();
                    let (_worker, updates) = model::updates();
                    let draft = Draft::new(1, None, automatic, Work { commands, updates });
                    let state = Rc::new(RefCell::new(super::State::new(draft)));
                    app.update(|cx| {
                        cx.set_global(Slot {
                            session: Some(state.clone()),
                            ..Default::default()
                        })
                    });
                    take_sent_core_commands();
                    if automatic {
                        app.update(|cx| {
                            crate::problem_report::startup::tests::ready_crash(
                                cx,
                                owner.into(),
                                |press, w, cx| {
                                    assert!(matches!(press.origin, Origin::Crash { at: 5 }));
                                    show_report(true, w, cx);
                                },
                            )
                        });
                    } else {
                        let mut group_view = VisualTestContext::from_window(owner.into(), &app);
                        group_view.update(|w, cx| {
                            backend.update(cx, |b, _| b.persist_allowed = true);
                            shell.unwrap().update(cx, |s, cx| {
                                session::open(s, session::Entry::Resume, w, cx)
                            });
                            backend.update(cx, |b, _| b.persist_allowed = false);
                            assert!(gate::is_edited(backend.read(cx), owner.into()));
                        });
                        group_view.simulate_frame();
                        let button = group_view
                            .debug_bounds("status-report")
                            .expect("status button");
                        group_view.simulate_click(button.center(), Modifiers::none());
                        group_view.simulate_keystrokes("ctrl-shift-f9");
                        assert!(!app.update(|cx| front::is_open(cx)));
                        group_view.update(|w, cx| show_report(false, w, cx));
                    }
                    app.run_until_parked();
                    let handle = app.update(|cx| {
                        let slot = cx.global::<Slot>();
                        assert_eq!(slot.owner, Some(owner.into()));
                        slot.handle.expect("opened report")
                    });
                    let mut report = VisualTestContext::from_window(handle, &app);
                    report.simulate_frame();
                    report.simulate_frame();
                    assert!(report.debug_bounds("report-header").is_some());
                    report.simulate_input("sample");
                    assert_eq!(state.borrow().words, "sample");
                    backend.read_with(&app, |b, _| {
                        assert_eq!(gate::is_edited(b, owner.into()), !automatic);
                        assert!(!gate::is_edited(b, handle));
                        assert_eq!(b.presets.drafts.iter().next().unwrap().name, "DRAFT_A");
                    });
                    assert!(take_sent_core_commands().is_empty());
                    report.update(|w, _| w.remove_window());
                    app.quit();
                }
            });
        },
    );
}

/// Only the native window factory and the two ends of the worker are synthetic.
/// Warm the dictionary before the real opening layout measures translated text.
fn automatic_window(
    cx: &mut TestAppContext,
    fail: bool,
    reuse: bool,
) -> (
    gpui::VisualTestContext,
    model::Publisher,
    mpsc::Receiver<ReportAction>,
) {
    crate::test_locale::warm();
    let host = cx.add_window(|_, _| gpui::Empty);
    let editor = cx.add_window(|_, _| gpui::Empty);
    let (send, messages) = mpsc::channel();
    let (worker, updates) = model::updates();
    let draft = Draft::new(
        1,
        None,
        true,
        Work {
            commands: mpsc::channel().0,
            updates,
        },
    );
    let mut caller = gpui::VisualTestContext::from_window(host.into(), cx);
    caller.update(|window, app| {
        app.set_global(Slot {
            session: Some(std::rc::Rc::new(std::cell::RefCell::new(
                super::State::new(draft),
            ))),
            handle: reuse.then_some(editor.into()),
            ..Default::default()
        });
        super::show(
            true,
            None,
            window,
            app,
            move |action| send.send(action).unwrap(),
            move |_, _, _, _, _| {
                assert!(!reuse);
                (!fail).then_some(editor.into())
            },
        );
    });
    caller.run_until_parked();
    (
        gpui::VisualTestContext::from_window(editor.into(), cx),
        worker,
        messages,
    )
}

/// A manual replacement before opening or before presentation must not mark a crash seen.
#[gpui::test]
fn replacement_releases_an_unseen_automatic_offer(cx: &mut TestAppContext) {
    for opening in [true, false] {
        let host = cx.add_window(|_, _| gpui::Empty);
        let editor = cx.add_window(|_, _| gpui::Empty);
        let (send, messages) = mpsc::channel();
        let mut caller = gpui::VisualTestContext::from_window(host.into(), cx);
        caller.update(|window, app| {
            app.set_global(Slot {
                opening,
                handle: (!opening).then_some(editor.into()),
                ..Default::default()
            });
            super::show(
                true,
                None,
                window,
                app,
                move |a| send.send(a).unwrap(),
                |_, _, _, _, _| unreachable!(),
            );
            super::show(
                false,
                None,
                window,
                app,
                |_| unreachable!(),
                |_, _, _, _, _| unreachable!(),
            );
            assert!(app.global::<Slot>().guard.is_none());
        });
        let mut view = gpui::VisualTestContext::from_window(editor.into(), cx);
        view.simulate_frame();
        view.simulate_frame();
        assert_eq!(
            messages.try_iter().collect::<Vec<_>>(),
            [ReportAction::Release]
        );
    }
}

/// A failed native open must retire its offer even though no view exists to close.
#[gpui::test]
fn failed_open_releases_without_paint(cx: &mut TestAppContext) {
    let (_, _worker, messages) = automatic_window(cx, true, false);
    assert_eq!(
        messages.try_iter().collect::<Vec<_>>(),
        [ReportAction::Release]
    );
}

/// Closing between frames cancels a queued acknowledgement even after a timeout.
#[gpui::test]
fn slot_close_cancels_the_second_frame(cx: &mut TestAppContext) {
    for late in [false, true] {
        let (mut editor, _worker, messages) = automatic_window(cx, false, false);
        editor.simulate_frame();
        if late {
            editor
                .executor()
                .advance_clock(std::time::Duration::from_secs(30));
            editor.run_until_parked();
            assert_eq!(messages.try_recv().unwrap(), ReportAction::Timeout);
        }
        assert!(messages.try_recv().is_err());
        cx.update(|app| app.global_mut::<Slot>().closed());
        editor.simulate_frame();
        assert_eq!(
            messages.try_iter().collect::<Vec<_>>(),
            [ReportAction::Release]
        );
    }
}

/// Removing either attachment or the completion hook strands a real automatic draft.
#[gpui::test]
fn automatic_window_waits_for_a_complete_draft(cx: &mut TestAppContext) {
    for reuse in [false, true] {
        let (mut editor, worker, messages) = automatic_window(cx, false, reuse);
        editor.simulate_frame();
        assert!(messages.try_recv().is_err());
        editor.simulate_frame();
        assert_eq!(messages.try_recv().unwrap(), ReportAction::Painted);
        let poll = || {
            cx.update(|app| {
                let slot = app.global::<Slot>();
                super::poll_draft(
                    slot.session.as_ref().unwrap(),
                    slot.guard.clone(),
                    |_, _| {},
                );
            })
        };
        worker.send(Update::Offers(0, vec![], vec![])).unwrap();
        poll();
        assert!(messages.try_recv().is_err());
        worker
            .send(Update::Preview(
                0,
                Preview {
                    file_name: "report.txt".into(),
                    cores_total: 0,
                    cores_done: 0,
                    text: "complete".into(),
                    sections: std::sync::Arc::from([]),
                    pending: vec![],
                    incomplete: vec![],
                },
            ))
            .unwrap();
        poll();
        assert_eq!(messages.try_recv().unwrap(), ReportAction::Release);
        cx.update(|app| app.global_mut::<Slot>().closed());
        assert!(messages.try_recv().is_err());
    }
}

/// A report is an application tool. Only the space left for its launch button follows
/// the preset, otherwise a small workspace zoom clips the full-size report controls.
#[test]
fn report_size_follows_the_application_and_clears_the_owner() {
    use crate::{startup::moon_theme_config_for_presentation as theme, test_support::fixtures};
    use gpui::VisualTestContext;
    use moon_core::config::UiThemeMode;
    use moon_ui::{MoonPalette, MoonTheme};
    use std::{cell::RefCell, rc::Rc};

    fixtures::on_visual_stack(|| {
        let _en = crate::test_locale::force("en");
        for zoom in [0.5, 2.] {
            let mut app = fixtures::visual_app();
            app.update(moon_ui::init);
            app.update(|cx| MoonTheme::install_config(theme(UiThemeMode::Light, 1.), cx));
            let owner = app.open_window(size(px(1200.), px(720.)), |w, cx| {
                MoonTheme::set_window_config(w, Some(theme(UiThemeMode::Obsidian, zoom)), cx);
                gpui::Empty
            });
            let mut view = VisualTestContext::from_window(owner.into(), &app);
            let (commands, _requests) = mpsc::channel();
            let (_worker, updates) = model::updates();
            let draft = Draft::new(1, None, false, Work { commands, updates });
            let bottom = view.update(|w, cx| {
                assert_eq!(w.content_zoom(), zoom);
                assert_eq!(MoonPalette::active(cx), MoonPalette::OBSIDIAN);
                cx.set_global(Slot {
                    session: Some(Rc::new(RefCell::new(super::State::new(draft)))),
                    ..Default::default()
                });
                show_report(false, w, cx);
                w.bounds().bottom()
            });
            app.run_until_parked();
            let handle = app.update(|cx| cx.global::<Slot>().handle.expect("report window"));
            let mut report = VisualTestContext::from_window(handle, &app);
            report.simulate_frame();
            report.update(|w, cx| {
                assert_eq!(MoonPalette::active(cx), MoonPalette::LIGHT);
                assert_eq!(w.content_zoom(), 1.);
                assert_eq!(w.viewport_size().width, px(620.));
                assert_eq!(w.bounds().bottom(), bottom - px(24. * zoom + 8.));
                w.remove_window();
            });
            app.quit();
        }
    });
}

/// A high zoom must not put the bottom action below the status bar on a secondary display.
#[test]
fn placement_reserves_the_entry() {
    for zoom in [1., 2.] {
        let work = Bounds {
            origin: point(px(-1094.), px(10.)),
            size: size(px(1094.), px(606.)),
        };
        let rect = place(work, work, false, zoom, zoom, 700.);
        let short = place(work, work, false, zoom, zoom, 350.);
        assert_eq!(rect.bottom(), short.bottom());
        assert!(short.size.height <= px(350. * zoom));
        assert!(rect.left() >= work.left() && rect.top() >= work.top() + px(6.));
        assert!(
            rect.right() <= work.right() && rect.bottom() <= work.bottom() - px(24. * zoom + 8.)
        );
        assert_eq!(
            place(work, work, true, zoom, zoom, 700.).center(),
            work.center()
        );
    }
}

/// A floating editor must not swallow a small client's entire visible area.
#[test]
fn opening_leaves_an_exposed_edge_for_small_clients() {
    let area = Bounds {
        origin: point(px(0.), px(0.)),
        size: size(px(1280.), px(800.)),
    };
    let preferred = place(area, area, false, 1., 1., 600.);
    let client = Bounds {
        origin: point(px(780.), px(300.)),
        size: size(px(300.), px(250.)),
    };
    assert_eq!(preferred.intersect(&client), client);
    let safe = super::avoid_occlusion(area, preferred, &[client]);
    assert!(!safe.intersects(&client));
    assert_eq!(safe.bottom(), preferred.bottom());
    assert_eq!(super::avoid_occlusion(area, preferred, &[area]), preferred);
}

/// Retry keeps the attached object and the earlier incident even after a worker failure.
#[test]
fn retry_preserves_deal_and_crash() {
    use moon_core::problem_report::input::{Order, Trade};
    let work = || super::super::model::Work {
        commands: std::sync::mpsc::channel().0,
        updates: crate::problem_report::model::updates().1,
    };
    for automatic in [false, true] {
        let origin = if automatic {
            Origin::Crash { at: 123 }
        } else {
            Origin::Deal {
                trade: Trade {
                    order: Order {
                        uid: 7,
                        task: Some(12),
                        ..Default::default()
                    },
                    newrecid: Some(91),
                    report_uid: None,
                    opened: Some(43),
                    closed: Some(86),
                    offset_secs: None,
                },
                display: Default::default(),
            }
        };
        let mut old = Draft::new(
            456,
            Some(front::LocalFault {
                name: "UNIT_01".into(),
                elapsed_ms: None,
                retrying: false,
            }),
            automatic,
            work(),
        );
        old.source = Some(Press {
            at: 456,
            pressed: std::time::Instant::now(),
            origin,
            core: Some(7),
            coin: Some("XALPHA".into()),
            from: None,
        });
        old.fail();
        let new = restart(&old, true, None, |press| {
            assert_eq!(press.core, Some(7));
            assert_eq!(press.coin.as_deref(), Some("XALPHA"));
            match press.origin {
                Origin::Crash { at } if automatic => assert_eq!(at, 123),
                Origin::Deal { trade, .. } if !automatic => assert_eq!(trade.newrecid, Some(91)),
                _ => panic!("missing original subject"),
            }
            work()
        });
        assert_eq!(new.local_fault, old.local_fault);
        assert_eq!(new.automatic, automatic);
        assert!(!new.failed);
        let blank = restart(&old, false, None, |press| {
            assert!(matches!(press.origin, Origin::StatusBar));
            work()
        });
        assert!(!blank.automatic && blank.local_fault.is_none());
    }
}

/// A delayed notification must protect a closed draft, but never override a later receipt.
#[test]
fn reversed_receipts_and_delayed_probes_keep_the_latest_folder() {
    let mut slot = Slot::default();
    slot.closed();
    assert!(slot.accept(1, 21, 7));
    slot.probing = Some(1);
    assert!(slot.accept(3, 23, 9));
    assert!(!slot.checked(1, false));
    assert!(!slot.release(1));
    assert!(!slot.accept(2, 22, 8));
    assert_eq!(slot.receipt, Some((23, 9)));
    slot.probing = Some(3);
    assert!(slot.checked(3, false));
    assert!(!slot.accept(1, 21, 7));
    assert_eq!(slot.receipt, None);
}

/// A short detached window cannot force the prompt and action off screen.
#[test]
fn short_callers_use_free_monitor_height() {
    let work = Bounds {
        origin: point(px(-1094.), px(-600.)),
        size: size(px(1094.), px(606.)),
    };
    let caller = Bounds {
        origin: point(px(-980.), px(-710.)),
        size: size(px(320.), px(220.)),
    };
    for zoom in [1., 2.] {
        let placed = place(work, caller, false, zoom, zoom, 700.);
        assert!(placed.size.height >= px(220. * zoom));
        assert!(placed.top() >= work.top() && placed.bottom() <= work.bottom());
    }
}

/// Rebuilding the SVG on every idle render or retaining the old palette breaks this check.
#[test]
fn status_reuses_the_icon_until_its_tint_changes() {
    let first = front::icon(1);
    assert!(std::sync::Arc::ptr_eq(&first, &front::icon(1)));
    assert!(!std::sync::Arc::ptr_eq(&first, &front::icon(2)));
}

/// The highlight starts before capture finishes and ends on native close.
#[gpui::test]
fn entry_follows_open_and_close(cx: &mut TestAppContext) {
    cx.update(|app| {
        assert!(!front::is_open(app));
        app.set_global(Slot {
            opening: true,
            ..Default::default()
        });
        assert!(front::is_open(app));
        app.global_mut::<Slot>().closed();
        assert!(!front::is_open(app));
    });
}
