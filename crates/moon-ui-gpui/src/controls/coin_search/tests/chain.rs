//! The clicks that follow a press inside an open coin list, with a chart under the list.

use std::collections::HashSet;

use gpui::{
    AppContext as _, Context, Entity, IntoElement, KeyDownEvent, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseUpEvent, ParentElement as _, Pixels, PlatformInput, Point, Render,
    Styled as _, VisualTestContext, Window, div, px, size,
};

use super::super::{ClosingPress, CoinResults, FieldSpot, dismissible, render_popup};
use super::coin_hit;
use crate::Backend;
use crate::panels::ChartPanel;
use crate::test_support::fixtures;

/// A chart that fills the window, with a coin list over it.
struct Host {
    backend: Entity<Backend>,
    chart: Entity<ChartPanel>,
    open: bool,
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let host = cx.entity();
        let close = move |cx: &mut gpui::App| {
            host.update(cx, |host, cx| {
                host.open = false;
                cx.notify();
            })
        };
        let list = self.open.then(|| {
            let (pick, open_new, end) = (close.clone(), close.clone(), close);
            let hit = coin_hit(1, 2, "XALPHA");
            let selected = HashSet::from([(hit.core, hit.market.clone())]);
            let list = render_popup(
                "chain",
                CoinResults::Query(vec![hit]),
                &selected,
                &HashSet::new(),
                true,
                None,
                None,
                None,
                moon_ui::MoonPalette::active(cx),
                cx,
                move |_, _, _, cx| pick(cx),
                |_, _, _| {},
                |_, _| {},
                move |_, cx| open_new(cx),
            )
            .absolute()
            .top(px(100.))
            .left(px(100.));
            dismissible(
                list,
                &FieldSpot::default(),
                ClosingPress::Passes,
                &self.backend,
                window,
                cx,
                move |_, cx| end(cx),
            )
        });
        div()
            .size_full()
            .relative()
            .child(self.chart.clone())
            .children(list)
    }
}

/// Draw one frame.
fn draw(visual: &mut VisualTestContext) {
    visual.run_until_parked();
    visual.update(|window, cx| {
        window.refresh();
        let _ = window.draw(cx);
    });
}

/// The `count`-th fast click on one spot, with the frame it asks for.
fn click(visual: &mut VisualTestContext, position: Point<Pixels>, count: usize) {
    visual.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::none(),
        click_count: count,
        first_mouse: false,
    });
    visual.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::none(),
        click_count: count,
    });
    draw(visual);
}

/// A pick closes the list under a fast click, and the rest of the series lands on the chart, where a
/// double click places an order. A press that leaves the list open, or a list closed by a key, holds
/// nothing back.
#[test]
fn a_fast_series_on_a_coin_never_trades_on_the_chart_below() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::a_fast_series_on_a_coin_never_trades_on_the_chart_below"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                let mut built = None;
                let state = backend.clone();
                let window = app.open_window(size(px(900.), px(700.)), |window, cx| {
                    let theme = state.read(cx).config.chart_theme().clone();
                    let chart =
                        cx.new(|cx| ChartPanel::new(state.clone(), None, 0., theme, window, cx));
                    let host = cx.new(|_| Host {
                        backend: state,
                        chart,
                        open: false,
                    });
                    built = Some(host.clone());
                    moon_ui::Root::new(host, window, cx)
                });
                let host = built.expect("the host was built");
                let mut visual = VisualTestContext::from_window(window.into(), &app);
                let open = |visual: &mut VisualTestContext| {
                    visual.update(|_, cx| {
                        backend.update(cx, |b, _| b.close_marks = Default::default());
                        host.update(cx, |host, cx| {
                            host.open = true;
                            cx.notify();
                        });
                    });
                    draw(visual);
                };
                let shown =
                    |visual: &mut VisualTestContext| visual.update(|_, cx| host.read(cx).open);
                let seen = |visual: &mut VisualTestContext| {
                    visual.update(|_, cx| host.read(cx).chart.read(cx).last_press_count())
                };
                let mark = |visual: &mut VisualTestContext| {
                    visual.update(|_, cx| backend.read(cx).close_marks.list_mark())
                };

                // A row works on the press, the button on the release.
                for target in ["coin-row", "coin-open-new"] {
                    open(&mut visual);
                    let at = visual.debug_bounds(target).expect(target).center();
                    click(&mut visual, at, 1);
                    assert!(!shown(&mut visual), "{target} closes the list");
                    for count in [2, 3] {
                        click(&mut visual, at, count);
                        assert_eq!(seen(&mut visual), Some(0), "{target}, click {count}");
                    }
                }

                // A key pressed while the button is held changes nothing.
                open(&mut visual);
                let at = visual.debug_bounds("coin-open-new").expect("button");
                let at = at.center();
                visual.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
                visual.simulate_keystrokes("f7");
                draw(&mut visual);
                visual.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
                visual.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
                draw(&mut visual);
                assert!(!shown(&mut visual), "the button works");
                assert!(mark(&mut visual).is_some(), "the key took the mark");

                // Nor does an Escape that comes before the frame without the list.
                open(&mut visual);
                let at = visual.debug_bounds("coin-row").expect("row").center();
                visual.update(|window, cx| {
                    let press = MouseDownEvent {
                        button: MouseButton::Left,
                        position: at,
                        modifiers: Modifiers::none(),
                        click_count: 1,
                        first_mouse: false,
                    };
                    window.dispatch_event(PlatformInput::MouseDown(press), cx);
                    let key = KeyDownEvent {
                        keystroke: Keystroke::parse("escape").expect("key"),
                        is_held: false,
                        prefer_character_input: false,
                    };
                    window.dispatch_event(PlatformInput::KeyDown(key), cx);
                });
                draw(&mut visual);
                assert!(!shown(&mut visual), "the pick closes the list");
                assert!(mark(&mut visual).is_some(), "Escape took the mark");

                open(&mut visual);
                let row = visual.debug_bounds("coin-row").expect("row");
                click(&mut visual, row.origin - gpui::point(px(0.), px(8.)), 1);
                assert!(shown(&mut visual), "the hint is no button");
                visual.simulate_keystrokes("escape");
                draw(&mut visual);
                assert!(!shown(&mut visual), "Escape closes the list");
                assert_eq!(mark(&mut visual), None, "no press closed it");
                visual.update(|window, _| window.remove_window());
            });
        },
    );
}
