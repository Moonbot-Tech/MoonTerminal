//! A real shell must leave the report entry intact when its metrics overflow.
use crate::test_support::fixtures;
use gpui::{AppContext, VisualTestContext, px, size};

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
            });
        },
    );
}
