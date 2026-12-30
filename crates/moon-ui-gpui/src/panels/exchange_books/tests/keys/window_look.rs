//! Price-row addressing in a real detached host with its own zoom.

use super::{
    BooksViewModel, GROUP, Place, Sent, Stand, bounds, depth, draw, in_own_data_dir, with_app,
};
use crate::design::window_look::Look;
use moon_core::config::UiThemeMode;

/// A double click in platform pixels must reach the exact bid printed there.
#[test]
fn workspace_look_places_the_book_row_under_the_pointer() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::workspace_look_places_the_book_row_under_the_pointer"
        ),
        || {
            with_app(|app, backend| {
                app.update(|cx| {
                    backend.update(cx, |b, _| {
                        let mode = b.workspace_mode(GROUP);
                        b.window_looks
                            .entry(GROUP.into())
                            .or_default()
                            .modes
                            .insert(mode, Look::new(Some(UiThemeMode::Obsidian), Some(2.)));
                    });
                });
                let mut stand = Stand::open_in(
                    Place::Window,
                    app,
                    backend,
                    BooksViewModel::routed_fixture(3),
                );
                stand
                    .visual
                    .simulate_resize(gpui::size(gpui::px(1280.), gpui::px(1140.)));
                stand.visual.simulate_frame();
                draw(&mut stand.visual);
                stand.visual.update(|window, cx| {
                    assert_eq!(crate::design::window_look::common_zoom(cx), 1.);
                    assert_eq!(window.content_zoom(), 2.);
                });
                let row = bounds(&mut stand.visual, "books-row-2-629");
                let at = row.center().map(|p| p * 2.);
                stand.point_at(at);
                assert_eq!(
                    stand.click(false, at),
                    [Sent {
                        core: 2,
                        market: "XALPHA-2".into(),
                        short: false,
                        price: 629.,
                        size: Some(50.),
                    }]
                );
            })
        },
    );
}

/// A quiet depth plot has no price tick to force a new sample after a theme switch.
#[test]
fn workspace_look_recolours_an_idle_depth_plot() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::workspace_look_recolours_an_idle_depth_plot"
        ),
        || {
            with_app(|app, backend| {
                let mut stand = Stand::open_in(
                    Place::Window,
                    app,
                    backend,
                    depth(BooksViewModel::routed_fixture(3)),
                );
                app.update(|cx| {
                    backend.update(cx, |b, cx| {
                        b.config.theme.obsidian.bg = [23, 24, 25];
                        let mode = b.workspace_mode(GROUP);
                        b.window_looks
                            .entry(GROUP.into())
                            .or_default()
                            .modes
                            .insert(mode, Look::new(Some(UiThemeMode::Obsidian), None));
                        cx.notify();
                    })
                });
                draw(&mut stand.visual);
                let panel = stand.panel.upgrade().expect("depth");
                let bg =
                    panel.read_with(app, |p, _| p.model.depth_theme.as_ref().expect("bars").bg);
                assert_eq!(bg, [23, 24, 25]);
            })
        },
    );
}
