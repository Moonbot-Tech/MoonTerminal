//! An owned workspace supplies the monitor, while this tool keeps the application zoom.

use gpui::{AppContext as _, px, size};
use moon_core::config::UiThemeMode;
use moon_ui::{MoonTheme, Root};

use crate::{design::window_look, test_support::fixtures};

/// Reproduce opening Jobs from the status bar under a 200% preset. Inspect the options
/// passed to the native factory without starting the tape worker or querying exchanges.
#[test]
fn status_bar_download_window_uses_the_common_minimum_and_opening_size() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::status_bar_download_window_uses_the_common_minimum_and_opening_size"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
                backend.update(&mut app, |b, cx| {
                    b.config.ui_theme_mode = UiThemeMode::Light;
                    b.config.ui_scale = 1.;
                    crate::install_moon_theme_for_config(&b.config, cx);
                    let mode = b.workspace_mode("UNIT_01");
                    b.window_looks
                        .entry("UNIT_01".into())
                        .or_default()
                        .set(mode, window_look::Look::new(None, Some(2.)));
                });
                let host = app.open_window(size(px(1800.), px(1200.)), |window, cx| {
                    window_look::bind(&backend, "UNIT_01", window, cx);
                    let body = cx.new(|_| gpui::Empty);
                    Root::new(body, window, cx)
                });
                host.update(&mut app, |_, window, cx| {
                    assert_eq!(MoonTheme::content_zoom(cx), 2.);
                    let (tool, minimum) = super::opening_geometry(cx);
                    let opts = tool.tool_window_options(
                        super::title(cx),
                        None,
                        minimum,
                        Some(window.window_handle()),
                        crate::window::windowing::window_display_id(window, cx),
                        cx,
                    );
                    assert_eq!(opts.window_min_size, Some(size(px(440.), px(380.))));
                    let actual = opts
                        .window_bounds
                        .expect("positioned tool")
                        .get_bounds()
                        .size;
                    assert!(actual.width <= px(840.) && actual.height <= px(640.));
                    assert!(actual.width >= px(440.) && actual.height >= px(380.));
                })
                .unwrap();
                app.quit();
            })
        },
    );
}
