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
