//! The header's coin list closes from outside it.

use gpui::{AppContext, Focusable as _, Modifiers, VisualTestContext, px, size};

use crate::shell::Shell;
use crate::test_support::{coin_list, fixtures};

/// A closing press that also works on what is under the list, or no Escape at all, must fail.
#[test]
fn the_header_list_closes_from_another_panel() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::the_header_list_closes_from_another_panel"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                let asked = coin_list::check(
                    &mut app,
                    &backend.clone(),
                    coin_list::Host::Header,
                    |window, cx| {
                        cx.new(|cx| {
                            Shell::new(
                                backend,
                                "UNIT_01".into(),
                                None,
                                0.0,
                                Default::default(),
                                window,
                                cx,
                            )
                        })
                    },
                    |shell, window, cx| {
                        shell.update(cx, |shell, cx| shell.toggle_ticker_popup(window, cx))
                    },
                    |shell| shell.ticker_popup_open,
                    |shell, cx| shell.ticker_input.read(cx).focus_handle(cx),
                );
                assert_eq!(asked, 1, "with no list Escape closes the chart");
            });
        },
    );
}

/// With no rate source one click opens the list and the next one closes it. The press alone closes
/// it, so a click that still reaches the ticker opens it again.
#[test]
fn a_click_on_the_ticker_closes_its_open_list() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::a_click_on_the_ticker_closes_its_open_list"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                let mut built = None;
                let window = app.open_window(size(px(2600.), px(800.)), |window, cx| {
                    let shell = cx.new(|cx| {
                        Shell::new(
                            backend,
                            "UNIT_01".into(),
                            None,
                            0.0,
                            Default::default(),
                            window,
                            cx,
                        )
                    });
                    built = Some(shell.clone());
                    moon_ui::Root::new(shell, window, cx)
                });
                let shell = built.expect("the shell was built");
                let mut visual = VisualTestContext::from_window(window.into(), &app);
                for open in [true, false, true] {
                    visual.update(|window, cx| {
                        window.refresh();
                        let _ = window.draw(cx);
                    });
                    let at = visual.debug_bounds("header-ticker").expect("ticker");
                    visual.simulate_click(at.center(), Modifiers::none());
                    visual.run_until_parked();
                    visual.update(|_, cx| assert_eq!(shell.read(cx).ticker_popup_open, open));
                }
                visual.update(|window, _| window.remove_window());
            });
        },
    );
}

/// The list is as wide as the font asks. A frame of a width of its own leaves it sticking out.
#[test]
fn the_list_stands_inside_its_frame_at_every_scale() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::the_list_stands_inside_its_frame_at_every_scale"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                for zoom in [0.5, 1., 2.] {
                    let mut drawn = false;
                    for width in [1110., 1936., 2600.] {
                        app.update(|cx| {
                            moon_ui::MoonTheme::install_config(
                                crate::startup::moon_theme_config_for_presentation(
                                    moon_core::config::UiThemeMode::Light,
                                    zoom,
                                ),
                                cx,
                            )
                        });
                        let mut built = None;
                        let state = backend.clone();
                        let window = app.open_window(size(px(width), px(800.)), |window, cx| {
                            let shell = cx.new(|cx| {
                                Shell::new(
                                    state,
                                    "UNIT_01".into(),
                                    None,
                                    0.0,
                                    Default::default(),
                                    window,
                                    cx,
                                )
                            });
                            built = Some(shell.clone());
                            moon_ui::Root::new(shell, window, cx)
                        });
                        let shell = built.expect("the shell was built");
                        let mut visual = VisualTestContext::from_window(window.into(), &app);
                        visual.update(|window, cx| {
                            window.set_content_zoom(zoom, cx);
                            shell.update(cx, |shell, cx| shell.toggle_ticker_popup(window, cx));
                        });
                        for _ in 0..3 {
                            visual.simulate_frame();
                            visual.run_until_parked();
                        }
                        // A header with no room for the ticker has no list either.
                        if let Some(frame) = visual.debug_bounds("header-ticker-frame") {
                            drawn = true;
                            let at = format!("{width} px at {zoom}: {frame:?}");
                            let list = visual.debug_bounds("header-ticker-list").expect("list");
                            let border = px(1.);
                            assert!(list.left() >= frame.left() + border, "{at}, {list:?}");
                            assert!(list.right() <= frame.right() - border, "{at}, {list:?}");
                            assert!(frame.left() >= px(0.), "{at}");
                            assert!(frame.right() <= px(width / zoom), "{at}");
                        } else {
                            assert!(width / zoom < 1110., "no list in {width} px at {zoom}");
                        }
                        visual.update(|window, _| window.remove_window());
                    }
                    assert!(drawn, "no list at {zoom}");
                }
            });
        },
    );
}
