//! A real shell must leave the report entry intact when its metrics overflow.
use crate::test_support::fixtures;
use gpui::{AppContext, VisualTestContext, px, size};

/// Exercise the real bar target with a harmless stand-in for opening a report.
struct Entry(f32, std::rc::Rc<std::cell::Cell<usize>>);

impl gpui::Render for Entry {
    /// Keep a single tab stop so both keyboard gestures have a deterministic target.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        let calls = self.1.clone();
        super::report_button(
            self.0,
            moon_ui::MoonPalette::active(cx),
            false,
            "Report".into(),
            move |_, _| calls.set(calls.get() + 1),
            cx,
        )
    }
}

/// Losing the icon removes the only visible route to a report in a compact shell.
#[test]
fn compact_bar_keeps_the_report_icon() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::compact_bar_keeps_the_report_icon"),
        || {
            fixtures::on_visual_stack(|| {
                crate::test_locale::warm();
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend(vec![], cx));
                let handle = app.open_window(size(px(547.), px(606.)), |window, cx| {
                    let shell = cx.new(|cx| {
                        crate::shell::Shell::new(
                            backend,
                            "UNIT_01".into(),
                            None,
                            0.,
                            Default::default(),
                            window,
                            cx,
                        )
                    });
                    crate::window::windowing::frame(moon_ui::Root::new(shell, window, cx))
                });
                let mut visual = VisualTestContext::from_window(handle.into(), &app);
                visual.update(|w, cx| {
                    let _ = w.draw(cx);
                });
                let icon = visual
                    .debug_bounds("status-report-icon")
                    .expect("report icon");
                let entry = visual.debug_bounds("status-report").expect("report target");
                let version = visual.debug_bounds("terminal-version").expect("version");
                assert!(
                    icon.left() >= entry.left()
                        && icon.right() <= entry.right()
                        && entry.right() <= version.left()
                );
                assert!(
                    icon.size.width >= px(15.)
                        && icon.right() <= px(547.)
                        && icon.bottom() <= px(606.),
                    "{icon:?}"
                );
                visual.update(|w, _| w.remove_window());
                for (width, caption) in [(1094., true), (1094. / 1.25, false)] {
                    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
                    let h = app
                        .open_window(size(px(width), px(60.)), |_, _| Entry(width, calls.clone()));
                    let mut entry = VisualTestContext::from_window(h.into(), &app);
                    entry.update(|w, app| {
                        let _ = w.draw(app);
                        w.focus_next(app);
                        let _ = w.draw(app);
                    });
                    assert_eq!(
                        entry.debug_bounds("status-report-caption").is_some(),
                        caption
                    );
                    for (n, key) in ["enter", "space"].into_iter().enumerate() {
                        // GPUI activates focused click targets on key release.
                        let keystroke = gpui::Keystroke::parse(key).expect("activation key");
                        entry.simulate_event(gpui::KeyDownEvent {
                            keystroke: keystroke.clone(),
                            is_held: false,
                            prefer_character_input: false,
                        });
                        entry.simulate_event(gpui::KeyUpEvent { keystroke });
                        assert_eq!(calls.get(), n + 1, "{key} at {width}");
                    }
                    entry.update(|w, _| w.remove_window());
                }
            });
        },
    );
}
