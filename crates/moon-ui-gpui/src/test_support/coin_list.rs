//! One check of how an open coin list ends, run over every host of the widget.

use gpui::{
    AnyView, App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, ParentElement, Pixels, Point,
    Render, StatefulInteractiveElement, Styled, TestAppContext, VisualTestContext, Window, div,
    point, px, size,
};

use crate::Backend;
use crate::panels::ChartPanel;
use crate::panels::chart::click_series::double_click_ms;
use crate::panels::chart::{screen_pos, watch_presses};

/// What kind of host the list under test belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Host {
    /// The field stands beside the list, and the closing press still does its own work.
    BesideField,
    /// The same in the root view of a window of its own.
    Window,
    /// The header's box holds its field, and the closing press does nothing else.
    Header,
}

/// Another panel of the same window, left of the host under test.
struct Beside {
    host: AnyView,
    backend: Entity<Backend>,
    /// Whether this view stands in for the root of the host's window. A host that is such a root
    /// itself has to see the presses on its own.
    root: bool,
    /// Make the next frame outlast a double click.
    stall: bool,
    focus: FocusHandle,
    /// A chart that takes the panel's place.
    chart: Option<Entity<ChartPanel>>,
    /// Presses that reached the panel.
    presses: usize,
    /// Clicks a command cell filling the panel would have sent.
    clicks: usize,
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
        if std::mem::take(&mut self.stall) {
            let ms = double_click_ms() as u64 + 50;
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
        moon_ui::h_flex()
            .size_full()
            .children(self.root.then(|| watch_presses(&self.backend)))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, _| {
                this.escapes += usize::from(ev.keystroke.key == "escape");
            }))
            .child(
                div()
                    .id("beside")
                    .relative()
                    .debug_selector(|| "beside".into())
                    .track_focus(&self.focus)
                    .flex_none()
                    .w(px(200.))
                    .h_full()
                    .on_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                        this.presses += 1;
                        let pos = screen_pos(window, ev.position);
                        let now = moon_chart::paint::now_unix_ms();
                        let residue = this
                            .backend
                            .update(cx, |b, _| b.close_marks.refuse(now, pos));
                        this.orders += usize::from(!residue);
                    }))
                    .on_click(cx.listener(|this, _, _, _| this.clicks += 1))
                    .children(self.chart.clone())
                    // A button over the chart keeps its presses, as those of `market_actions` do.
                    .children(self.chart.is_some().then(|| {
                        div()
                            .absolute()
                            .left(px(60.))
                            .top(px(580.))
                            .w(px(43.))
                            .h(px(40.))
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
///     kind: What the host promises about its field and the closing press.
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
    kind: Host,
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
            root: kind == Host::BesideField,
            stall: false,
            focus: cx.focus_handle(),
            chart: None,
            presses: 0,
            clicks: 0,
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
    let clicks = |visual: &mut VisualTestContext| visual.update(|_, cx| beside.read(cx).clicks);
    // How many of the closing presses go on to what is under the list.
    let passed = usize::from(kind != Host::Header);
    let area = visual.debug_bounds("beside").expect("the other panel");
    let spot = |down: f32| area.origin + point(px(100.), px(down));

    // A press on the field is not outside.
    open_list(&mut visual);
    if kind != Host::Header {
        let field = visual
            .debug_bounds("coin-field")
            .expect("the field is drawn");
        press(&mut visual, field.center());
        visual.update(|_, cx| assert!(shown(host.read(cx)), "a press on the field closes it"));
        visual.update(|window, cx| {
            let focus = beside.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        draw(&mut visual);
    }

    // On a book row the press closes the list and is no order; a later one elsewhere is.
    press(&mut visual, spot(100.));
    closed(&mut visual, "a press on another panel");
    assert_eq!(counts(&mut visual), (passed, 0, 0), "a press, no order");
    assert_eq!(clicks(&mut visual), passed, "the element under the list");
    press(&mut visual, spot(300.));
    assert_eq!(
        counts(&mut visual),
        (passed + 1, 1, 0),
        "with no list the row trades"
    );
    assert_eq!(clicks(&mut visual), passed + 1, "with no list it works");

    // The mark runs out with the double click: a deliberate press on the same row is an order.
    visual.update(|window, cx| {
        let mut marks = backend.read(cx).close_marks;
        assert_ne!(marks, Default::default(), "the press left a mark");
        let later = moon_chart::paint::now_unix_ms() + 1_000.;
        assert!(!marks.refuse(later, screen_pos(window, spot(100.))));
    });

    // Inside the host the press that closes its list fares as it does beside it.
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
    assert_eq!(
        inside(&mut visual),
        before + 1 + passed,
        "a press in the host"
    );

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

    let escape = |visual: &mut VisualTestContext, is_held| {
        visual.simulate_event(KeyDownEvent {
            keystroke: Keystroke::parse("escape").expect("key"),
            is_held,
            prefer_character_input: false,
        });
        draw(visual);
    };
    // Held down, the Escape that left the armed mode does not go on to the list.
    open_list(&mut visual);
    visual.update(|_, cx| backend.update(cx, |b, _| b.toggle_sells_zone_arm()));
    draw(&mut visual);
    for is_held in [false, true, true] {
        escape(&mut visual, is_held);
        assert!(!armed(&mut visual), "the mode stays armed");
        visual.update(|_, cx| assert!(shown(host.read(cx)), "the repeat closed the list"));
    }
    escape(&mut visual, false);
    closed(&mut visual, "the next Escape");

    // Nor does the one that closed the list go on to the chart.
    open_list(&mut visual);
    visual.update(|window, cx| {
        let field = field(host.read(cx), cx);
        window.focus(&field, cx);
    });
    draw(&mut visual);
    for is_held in [false, true, true] {
        escape(&mut visual, is_held);
        closed(&mut visual, "a held Escape");
    }
    assert_eq!(
        chart_closes(&mut visual),
        asked,
        "the repeat closed a chart"
    );
    visual.simulate_keystrokes("escape");
    let asked = chart_closes(&mut visual) - asked;

    // Over a chart the press goes no further than the list, and the next one is no order there.
    let chart = visual.update(|window, cx| {
        let theme = backend.read(cx).config.chart_theme().clone();
        let backend = backend.clone();
        cx.new(|cx| ChartPanel::new(backend, None, 0., theme, window, cx))
    });
    let shown_chart = chart.clone();
    visual.update(|_, cx| {
        beside.update(cx, |beside, cx| {
            beside.chart = Some(shown_chart);
            cx.notify();
        });
        backend.update(cx, |b, _| b.close_marks = Default::default());
    });
    draw(&mut visual);
    let seen =
        |visual: &mut VisualTestContext| visual.update(|_, cx| chart.read(cx).last_press_count());
    let at = spot(500.);
    open_list(&mut visual);
    visual.simulate_mouse_move(at, None, Modifiers::none());
    draw(&mut visual);
    visual.update(|_, cx| {
        assert!(crate::hotkeys::chart_hovered(backend, cx), "a drawn chart");
        assert!(shown(host.read(cx)), "the pointer alone closes nothing");
    });
    // The frame that takes the list away outlasts a double click; the next press was made before it.
    visual.update(|_, cx| beside.update(cx, |beside, _| beside.stall = true));
    let pressed_ms = moon_chart::paint::now_unix_ms();
    press(&mut visual, at);
    closed(&mut visual, "a press on a chart");
    assert_eq!(seen(&mut visual), None, "the press reached the chart");
    visual.update(|window, cx| {
        let pos = screen_pos(window, at);
        let mark = backend.read(cx).close_marks.list_mark();
        let (at_ms, marked) = mark.expect("the press left no mark");
        assert_eq!(marked, pos, "the mark is elsewhere");
        assert!(!beside.read(cx).stall, "no frame was slow");
        assert!(
            at_ms >= pressed_ms + double_click_ms(),
            "the slow frame used up the mark"
        );
    });
    // Dated anew before a click, a mark does not depend on how fast this machine draws.
    let date = |visual: &mut VisualTestContext, at_ms: f64| {
        visual.update(|_, cx| backend.update(cx, |b, _| b.close_marks.date_list(at_ms)));
    };
    date(&mut visual, moon_chart::paint::now_unix_ms());
    press(&mut visual, at);
    assert_eq!(seen(&mut visual), Some(0), "the chart must refuse it");
    visual.update(|_, cx| {
        backend.update(cx, |b, _| b.close_marks = Default::default());
    });
    press(&mut visual, at);
    assert_eq!(seen(&mut visual), Some(1), "a deliberate press counts");

    // A chain that goes over a button of the chart is still one chain. Its presses are 0.6 of a
    // double click apart, and the last one slips off the button.
    let button = area.origin + point(px(100.), px(600.));
    open_list(&mut visual);
    press(&mut visual, button);
    closed(&mut visual, "a press on a chart button");
    let part = double_click_ms() * 0.6;
    date(&mut visual, moon_chart::paint::now_unix_ms() - part);
    visual.simulate_click(button, Modifiers::none());
    assert_eq!(seen(&mut visual), Some(1), "the button keeps its press");
    let (last_ms, _) = visual
        .update(|_, cx| backend.read(cx).close_marks.list_mark())
        .expect("the closing press left a mark");
    date(&mut visual, last_ms - part);
    visual.simulate_click(button + point(px(6.), px(0.)), Modifiers::none());
    assert_eq!(
        seen(&mut visual),
        Some(0),
        "the chain went on over a button"
    );
    visual.update(|window, _| window.remove_window());
    asked
}
