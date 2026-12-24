//! One check of how an open coin list ends, run over every host of the widget.

use gpui::{
    AnyView, App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, Modifiers, MouseDownEvent, ParentElement, Pixels, Point, Render, Styled,
    TestAppContext, VisualTestContext, Window, div, point, px, size,
};

use crate::Backend;
use crate::panels::ChartPanel;
use crate::panels::chart::click_series::press_is_close_residue;
use crate::panels::chart::screen_pos;

/// Another panel of the same window, left of the host under test.
struct Beside {
    host: AnyView,
    backend: Entity<Backend>,
    focus: FocusHandle,
    /// Presses that reached the panel.
    presses: usize,
    /// Presses a book row would have turned into an order: it asks the same close mark.
    orders: usize,
    /// Presses inside the host that reached the window root.
    inside: usize,
    /// Escape presses nobody consumed on the way to the window root.
    escapes: usize,
}

impl Render for Beside {
    /// Lay the panel and the host side by side, as the dock does.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        moon_ui::h_flex()
            .size_full()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, _| {
                this.escapes += usize::from(ev.keystroke.key == "escape");
            }))
            .child(
                div()
                    .debug_selector(|| "beside".into())
                    .track_focus(&self.focus)
                    .flex_none()
                    .w(px(200.))
                    .h_full()
                    .on_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                        this.presses += 1;
                        let residue = press_is_close_residue(
                            this.backend.read(cx).last_chart_close,
                            moon_chart::paint::now_unix_ms(),
                            screen_pos(window, ev.position),
                        );
                        this.orders += usize::from(!residue);
                    })),
            )
            .child(
                div()
                    .debug_selector(|| "host".into())
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .on_any_mouse_down(cx.listener(|this, _, _, _| this.inside += 1))
                    .child(self.host.clone()),
            )
    }
}

/// Draw the frame the last change asked for.
fn draw(visual: &mut VisualTestContext) {
    for _ in 0..2 {
        visual.run_until_parked();
        visual.update(|window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        });
    }
}

/// Drive a host's open list with real presses and keys while another panel holds the focus.
///
/// Args:
///     app: Headless app with the theme installed.
///     backend: State the host was built over.
///     build: Builds the host in its window.
///     open: Opens the host's list the way its field does.
///     shown: Whether the host's list is open.
///     field: Focus handle of the host's search field.
///
/// Returns:
///     How many times an Escape with no list left asked to close the active chart.
pub(crate) fn check<V: Render>(
    app: &mut TestAppContext,
    backend: &Entity<Backend>,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
    open: impl Fn(&Entity<V>, &mut Window, &mut App),
    shown: impl Fn(&V) -> bool,
    field: impl Fn(&V, &App) -> FocusHandle,
) -> u64 {
    app.update(moon_ui::init);
    let mut built = None;
    let state = backend.clone();
    let window = app.open_window(size(px(2800.), px(800.)), |window, cx| {
        let host = build(window, cx);
        let beside = cx.new(|cx| Beside {
            host: host.clone().into(),
            backend: state,
            focus: cx.focus_handle(),
            presses: 0,
            orders: 0,
            inside: 0,
            escapes: 0,
        });
        built = Some((host, beside.clone()));
        moon_ui::Root::new(beside, window, cx)
    });
    let (host, beside) = built.expect("the host was built");
    let mut visual = VisualTestContext::from_window(window.into(), app);
    draw(&mut visual);

    let open_list = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| {
            open(&host, window, cx);
            let focus = beside.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        draw(visual);
        visual.update(|_, cx| assert!(shown(host.read(cx)), "the list opens"));
    };
    let press = |visual: &mut VisualTestContext, at: Point<Pixels>| {
        visual.simulate_click(at, Modifiers::none());
        draw(visual);
    };
    let closed = |visual: &mut VisualTestContext, by: &str| {
        visual.update(|_, cx| assert!(!shown(host.read(cx)), "{by} leaves the list open"));
    };
    let counts = |visual: &mut VisualTestContext| {
        visual.update(|_, cx| {
            let b = beside.read(cx);
            (b.presses, b.orders, b.escapes)
        })
    };
    let area = visual.debug_bounds("beside").expect("the other panel");
    let spot = |down: f32| area.origin + point(px(100.), px(down));

    // A press on the field is not outside.
    open_list(&mut visual);
    if let Some(field) = visual.debug_bounds("coin-field") {
        press(&mut visual, field.center());
        visual.update(|_, cx| assert!(shown(host.read(cx)), "a press on the field closes it"));
        visual.update(|window, cx| {
            let focus = beside.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        draw(&mut visual);
    }

    // On a book row the press arrives and closes, but is no order; a later one elsewhere is.
    press(&mut visual, spot(100.));
    closed(&mut visual, "a press on another panel");
    assert_eq!(counts(&mut visual), (1, 0, 0), "one press, no order");
    press(&mut visual, spot(300.));
    assert_eq!(
        counts(&mut visual),
        (2, 1, 0),
        "with no list the row trades"
    );

    // The mark runs out with the double click: a deliberate press on the same row is an order.
    visual.update(|_, cx| {
        let mark = backend
            .read(cx)
            .last_chart_close
            .expect("the press left a mark");
        let later = moon_chart::paint::now_unix_ms() + 1_000.;
        assert!(!press_is_close_residue(Some(mark), later, mark.1));
    });

    // Nor does the host itself swallow the press that closes its list.
    let host_area = visual.debug_bounds("host").expect("the host");
    let within = point(host_area.center().x, host_area.bottom() - px(120.));
    let inside = |visual: &mut VisualTestContext| visual.update(|_, cx| beside.read(cx).inside);
    let before = inside(&mut visual);
    press(&mut visual, within);
    let free = "the spot must be one the host leaves alone";
    assert_eq!(inside(&mut visual), before + 1, "{free}");
    open_list(&mut visual);
    press(&mut visual, within);
    closed(&mut visual, "a press elsewhere in the host");
    assert_eq!(inside(&mut visual), before + 2, "the host swallowed it");

    // Escape closes the list and does nothing else; the next one is the window's again.
    open_list(&mut visual);
    visual.simulate_keystrokes("escape");
    draw(&mut visual);
    closed(&mut visual, "Escape");
    assert_eq!(counts(&mut visual).2, 0, "Escape did something else too");
    visual.simulate_keystrokes("escape");
    assert_eq!(counts(&mut visual).2, 1, "a closed list keeps Escape");

    // An armed Sells-to-zone mode goes first, Ctrl held or not, wherever the focus is: a list that
    // takes that Escape leaves the next Ctrl+click moving orders.
    let armed =
        |visual: &mut VisualTestContext| visual.update(|_, cx| backend.read(cx).sells_zone_armed());
    let chart_closes = |visual: &mut VisualTestContext| {
        visual.update(|_, cx| backend.read(cx).close_active_chart_rev)
    };
    let asked = chart_closes(&mut visual);
    let escapes = counts(&mut visual).2;
    for in_field in [false, true] {
        for key in ["escape", "ctrl-escape"] {
            let at = format!("{key}, focus in the field: {in_field}");
            open_list(&mut visual);
            visual.update(|window, cx| {
                if in_field {
                    let field = field(host.read(cx), cx);
                    window.focus(&field, cx);
                }
                backend.update(cx, |b, _| b.toggle_sells_zone_arm());
            });
            draw(&mut visual);
            assert!(armed(&mut visual), "{at}");
            visual.simulate_keystrokes(key);
            draw(&mut visual);
            assert!(!armed(&mut visual), "the mode stays armed: {at}");
            visual.update(|_, cx| assert!(shown(host.read(cx)), "the list went first: {at}"));
            visual.simulate_keystrokes("escape");
            draw(&mut visual);
            closed(&mut visual, &at);
        }
    }
    assert_eq!(
        counts(&mut visual).2,
        escapes,
        "an Escape went past the list"
    );
    assert_eq!(
        chart_closes(&mut visual),
        asked,
        "the chart under the list closed"
    );
    visual.simulate_keystrokes("escape");
    let asked = chart_closes(&mut visual) - asked;

    // Over a chart the press goes no further than the list.
    let chart = visual.update(|window, cx| {
        let theme = backend.read(cx).config.chart_theme().clone();
        let backend = backend.clone();
        cx.new(|cx| ChartPanel::new(backend, None, 0., theme, window, cx))
    });
    open_list(&mut visual);
    visual.update(|_, cx| {
        backend.update(cx, |b, _| b.hovered_chart = Some(chart.downgrade()));
    });
    press(&mut visual, spot(500.));
    closed(&mut visual, "a press on a chart");
    assert_eq!(counts(&mut visual).0, 2, "the press reached the chart");
    press(&mut visual, spot(500.));
    assert_eq!(counts(&mut visual).0, 3, "with no list the chart gets it");
    visual.update(|window, _| window.remove_window());
    asked
}
