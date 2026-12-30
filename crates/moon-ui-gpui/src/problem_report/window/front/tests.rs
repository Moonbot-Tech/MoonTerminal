//! The click activates the caller before its handler runs.
use super::{ReportWindow, choose, panel_key};
use gpui::Keystroke;
use std::time::Duration;

/// Let shortcut sweeps focus an existing report. They have no worker or native window service.
pub(crate) fn keep_report_open(cx: &mut gpui::TestAppContext) {
    let report = cx.add_window(|_, _| gpui::Empty);
    cx.update(|app| {
        app.set_global(super::Slot {
            handle: Some(report.into()),
            ..Default::default()
        });
    });
}

/// A floating panel must not inherit any live trading action, even on a collision.
#[test]
fn detached_panel_only_handles_the_report() {
    let mut keys = moon_core::config::HotkeysConfig::default();
    let stroke = Keystroke::parse("ctrl-shift-f9").unwrap();
    assert!(panel_key(ReportWindow::Panel, &stroke, &keys, false));
    assert!(!panel_key(ReportWindow::Never, &stroke, &keys, false));
    keys.cancel_buy = "shift-ctrl-f9".into();
    assert!(!panel_key(ReportWindow::Panel, &stroke, &keys, false));
    keys.report_problem = "z".into();
    let mut z = Keystroke::parse("z").unwrap();
    z.key_char = Some("z".into());
    assert!(panel_key(ReportWindow::Panel, &z, &keys, false));
    assert!(!panel_key(ReportWindow::Panel, &z, &keys, true));
}

/// GPUI runs every interceptor even after an earlier one spends the key. A locked
/// detached panel must not open a report until the panel accepts input again.
#[test]
fn report_shortcut_respects_the_detached_editor_lock() {
    use crate::{shell::editor::gate, test_support::fixtures};
    use gpui::{AppContext as _, VisualTestContext, px, size};
    use moon_core::session::take_sent_core_commands;
    use std::{cell::Cell, rc::Rc};

    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::report_shortcut_respects_the_detached_editor_lock"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
                let calls = Rc::new(Cell::new(0));
                app.update(|cx| {
                    crate::startup::boot::install_key_interceptor(&backend, cx);
                    let count = calls.clone();
                    super::intercept(
                        &backend,
                        move |_, _, _| {
                            count.set(count.get() + 1);
                            true
                        },
                        cx,
                    );
                });
                let panel = app.open_window(size(px(800.), px(480.)), |window, cx| {
                    let content = cx.new(|_| gpui::Empty);
                    moon_ui::Root::new(content, window, cx)
                });
                backend.update(&mut app, |b, _| {
                    b.detached_panel_windows
                        .insert(("UNIT_01".into(), "Orders".into()), panel);
                });
                let mut view = VisualTestContext::from_window(panel.into(), &app);
                take_sent_core_commands();
                view.update(|w, cx| gate::begin(&backend, w, cx, None));
                view.simulate_keystrokes("ctrl-shift-f9");
                assert_eq!(calls.get(), 0, "locked panel accepted the report key");
                view.update(|w, cx| gate::end(&backend, w, cx));
                view.executor().advance_clock(Duration::from_millis(50));
                view.simulate_keystrokes("ctrl-shift-f9");
                assert_eq!(calls.get(), 1);
                assert!(take_sent_core_commands().is_empty());
            })
        },
    );
}

/// A stale activation must not attach an unrelated trade.
#[test]
fn status_click_does_not_replace_the_front_window() {
    for age in [0, 499, 500] {
        assert_eq!(choose(1, Some(1), Some(2), Duration::from_millis(age)), 2);
    }
    assert_eq!(choose(1, Some(1), Some(2), Duration::from_millis(501)), 1);
    assert_eq!(choose(1, Some(2), Some(1), Duration::MAX), 2);
    assert_eq!(choose(1, None, None, Duration::ZERO), 1);
}

/// An interceptor runs before MoonUI can consume its own editing actions.
#[test]
fn focused_input_keeps_editing_chords_but_not_function_keys() {
    let mut keys = moon_core::config::HotkeysConfig::default();
    for chord in [
        "ctrl-v",
        "ctrl-c",
        "ctrl-x",
        "ctrl-a",
        "ctrl-z",
        "ctrl-y",
        "cmd-v",
        "cmd-shift-z",
        "alt-left",
        "ctrl-right",
        "shift-insert",
    ] {
        keys.report_problem = chord.into();
        let stroke = Keystroke::parse(chord).expect("editing key");
        assert!(
            !panel_key(ReportWindow::Panel, &stroke, &keys, true),
            "{chord}"
        );
    }
    keys.report_problem = "ctrl-shift-f9".into();
    assert!(panel_key(
        ReportWindow::Panel,
        &Keystroke::parse("ctrl-shift-f9").expect("key"),
        &keys,
        true
    ));
}

/// Exercise the real input action bindings after report interception on the test pasteboard.
#[gpui::test]
fn report_remaps_do_not_steal_copy_cut_or_paste(cx: &mut gpui::TestAppContext) {
    use gpui::{
        AppContext as _, ClipboardItem, Context, Entity, IntoElement, Render, VisualTestContext,
        Window, px, size,
    };
    use moon_ui::{MoonTextArea, MoonTextAreaState};
    use std::{cell::Cell, rc::Rc};

    /// A focused editor with the same actions as an order field.
    struct Field(Entity<MoonTextAreaState>);
    impl Render for Field {
        /// Keep the same input state across cut and paste.
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            MoonTextArea::new("edit").state(&self.0)
        }
    }

    let _locale = crate::test_locale::force("en");
    cx.update(moon_ui::init);
    let reports = Rc::new(Cell::new(0));
    let seen = reports.clone();
    cx.update(|app| {
        app.intercept_keystrokes(move |ev, w, app| {
            let keys = moon_core::config::HotkeysConfig {
                // Display capitalizes letters and uses platform glyphs. Bind the
                // configured spelling so the typing guard really has a match to reject.
                report_problem: ev.keystroke.unparse(),
                ..Default::default()
            };
            if ev.keystroke.key == "v" {
                assert!(panel_key(ReportWindow::Panel, &ev.keystroke, &keys, false));
                assert!(w.is_text_input_active());
            }
            if panel_key(
                ReportWindow::Panel,
                &ev.keystroke,
                &keys,
                w.is_text_input_active(),
            ) {
                seen.set(seen.get() + 1);
                app.stop_propagation();
            }
        })
        .detach();
    });
    let handle = cx.open_window(size(px(400.), px(100.)), |w, cx| {
        let field = cx.new(|cx| MoonTextAreaState::new(w, cx).default_value("UNIT_01"));
        field.update(cx, |input, cx| input.focus(w, cx));
        let editor = cx.new(|_| Field(field));
        moon_ui::Root::new(editor, w, cx)
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|w, app| {
        let _ = w.draw(app);
    });
    let key = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    visual.simulate_keystrokes(&format!("{key}-a {key}-c"));
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("UNIT_01")
    );
    visual.simulate_keystrokes(&format!("{key}-x"));
    handle
        .update(cx, |root, _, app| {
            let view = root.view().clone().downcast::<Field>().expect("field");
            let field = view.read(app);
            assert!(field.0.read(app).value().is_empty())
        })
        .expect("cut");
    cx.write_to_clipboard(ClipboardItem::new_string("UNIT_02".into()));
    visual.simulate_keystrokes(&format!("{key}-v"));
    handle
        .update(cx, |root, _, app| {
            let view = root.view().clone().downcast::<Field>().expect("field");
            let field = view.read(app);
            assert_eq!(field.0.read(app).value().as_ref(), "UNIT_02")
        })
        .expect("paste");
    assert_eq!(reports.get(), 0);
    visual.simulate_keystrokes("ctrl-shift-f9");
    assert_eq!(reports.get(), 1);
    visual.update(|w, _| w.remove_window());
}
