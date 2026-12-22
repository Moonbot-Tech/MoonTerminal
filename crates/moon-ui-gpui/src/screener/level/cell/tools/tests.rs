//! The ruler and the alerts of a cell, over a chart that has been painted.

use gpui::{
    Context, Entity, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, TestAppContext,
    VisualTestContext, Window, point, px,
};
use moon_core::config::auto_figures::TfId;

use super::super::LevelCell;
use super::super::tests::{cell, draw, on_screen, shown};
use super::{AlertAct, Measure};
use crate::screener::level::alerts::Hot;
use crate::screener::level::armed::Tool;
use crate::test_locale;

fn press(x: f32, y: f32, shift: bool) -> MouseDownEvent {
    MouseDownEvent {
        button: MouseButton::Left,
        position: point(px(x), px(y)),
        modifiers: Modifiers {
            shift,
            ..Modifiers::default()
        },
        click_count: 1,
        ..MouseDownEvent::default()
    }
}

fn drag(x: f32, y: f32) -> MouseMoveEvent {
    MouseMoveEvent {
        position: point(px(x), px(y)),
        pressed_button: Some(MouseButton::Left),
        ..MouseMoveEvent::default()
    }
}

/// Press the button of `tool` in the cell's header.
fn take_up(cell: &mut LevelCell, tool: Tool, window: &mut Window, cx: &mut Context<LevelCell>) {
    cell.armed
        .update(cx, |armed, cx| armed.press(tool, window, cx));
}

fn in_hand(cell: &LevelCell, cx: &mut Context<LevelCell>) -> Option<Tool> {
    cell.armed.read(cx).tool()
}

/// Set an alert at the level the cell stands here for.
///
/// Returns:
///     Its price, and how far down the window it is drawn.
fn alert_at_the_level(cell: &Entity<LevelCell>, cx: &mut VisualTestContext) -> (f64, f32) {
    let price = cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            let price = cell.level_price().expect("a level");
            let on = cell.shown.clone().expect("a coin");
            cell.act(&on, &AlertAct::AtLevel(price), cx);
            price
        })
    });
    draw(cx);
    let y = cx.update(|_, cx| cell.read(cx).chart.scale().expect("painted").y(price));
    (price, y)
}

/// A shifted drag measures: it neither pans the chart nor opens the coin, costs no new picture and
/// leaves nothing behind. Without the modifier the same drag pans.
///
/// Breakage: the ruler beside the press instead of in its place — the release opens the coin.
#[gpui::test]
fn a_shifted_drag_measures_and_opens_nothing(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let (cell, desk, mut cx) = on_screen(cx);
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            let view = cell.view;
            cell.press_down(&press(100.0, 100.0, true), cx);
            assert!(cell.ruler.is_some() && cell.press.is_none());
            cell.press_move(&drag(180.0, 60.0), cx);
            assert_eq!(cell.view, view);
            cell.press_up(cx);
            assert!(cell.ruler.is_none());
            // A shifted click that went nowhere is still not a click on the coin.
            cell.press_down(&press(100.0, 100.0, true), cx);
            cell.press_up(cx);
            assert!(desk.opened.borrow().is_empty());
            cell.press_down(&press(100.0, 100.0, false), cx);
            cell.press_move(&drag(180.0, 60.0), cx);
            assert_ne!(cell.view, view);
            cell.press_up(cx);
            assert!(desk.opened.borrow().is_empty());
            cell.press_down(&press(100.0, 100.0, false), cx);
            cell.press_up(cx);
            assert_eq!(desk.opened.take(), ["SOL"]);
        });
    });
}

/// The ruler goes with whatever takes its ground away: a button let go out of the cell's sight, and
/// another coin put into the cell under the hand.
#[gpui::test]
fn a_ruler_does_not_outlive_its_drag(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let (cell, _, mut cx) = on_screen(cx);
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            cell.press_down(&press(100.0, 100.0, true), cx);
            let let_go = MouseMoveEvent {
                pressed_button: None,
                ..drag(150.0, 100.0)
            };
            cell.press_move(&let_go, cx);
            assert!(cell.ruler.is_none());
            cell.press_down(&press(100.0, 100.0, true), cx);
            cell.show(Some(shown("DOGE", TfId::M5)), cell.rows.clone(), cx);
            assert!(cell.ruler.is_none());
        });
    });
}

/// The header's ruler measures once: the next drag, without a modifier. What it measured stays on the
/// chart, whatever the pointer does over it, until the next press, which does nothing but take it off;
/// the one after it opens the coin again. A click that went nowhere leaves the ruler waiting.
///
/// Breakage: a measurement that goes with the button, or that no press takes off; a button still lit
/// after its drag, so that the next pan measures instead.
#[gpui::test]
fn a_measurement_of_the_button_stays_until_the_next_press(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let (cell, desk, mut cx) = on_screen(cx);
    let hover = MouseMoveEvent {
        pressed_button: None,
        ..drag(200.0, 90.0)
    };
    cx.update(|window, cx| {
        cell.update(cx, |cell, cx| take_up(cell, Tool::Ruler, window, cx));
    });
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            let view = cell.view;
            cell.press_down(&press(100.0, 100.0, false), cx);
            cell.press_move(&drag(102.0, 100.0), cx);
            cell.press_up(cx);
            assert!(cell.ruler.is_none() && in_hand(cell, cx) == Some(Tool::Ruler));
            cell.press_down(&press(100.0, 100.0, false), cx);
            cell.press_move(&drag(180.0, 60.0), cx);
            cell.press_up(cx);
            assert_eq!(cell.view, view);
        });
    });
    // The button going off is heard by every cell, this one too.
    cx.run_until_parked();
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            assert_eq!(cell.ruler, Some(Measure::Done));
            assert_eq!(in_hand(cell, cx), None);
            cell.press_move(&hover, cx);
            cell.leave_ruler(cx);
            assert_eq!(cell.ruler, Some(Measure::Done));
            cell.press_down(&press(100.0, 100.0, false), cx);
            cell.press_up(cx);
            assert!(cell.ruler.is_none() && desk.opened.borrow().is_empty());
            cell.press_down(&press(100.0, 100.0, false), cx);
            cell.press_up(cx);
            assert_eq!(desk.opened.take(), ["SOL"]);
        });
    });
}

/// The bell and the ruler are never in the hand together. A ruler put down in the middle of its drag
/// measures nothing, what it measured is gone with a press anywhere in the window, and an alert set
/// from the menu does not put it down.
#[gpui::test]
fn one_tool_at_a_time(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let (cell, desk, mut cx) = on_screen(cx);
    let take = |tool: Tool, cx: &mut VisualTestContext| {
        cx.update(|window, cx| cell.update(cx, |cell, cx| take_up(cell, tool, window, cx)));
        cx.run_until_parked();
        cx.update(|_, cx| cell.update(cx, |cell, cx| in_hand(cell, cx)))
    };
    let measure = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            cell.update(cx, |cell, cx| {
                cell.press_down(&press(100.0, 100.0, false), cx);
                cell.press_move(&drag(180.0, 60.0), cx);
            });
        });
    };
    assert_eq!(take(Tool::Bell, &mut cx), Some(Tool::Bell));
    assert_eq!(take(Tool::Ruler, &mut cx), Some(Tool::Ruler));
    measure(&mut cx);
    assert!(desk.prices("SOL").is_empty(), "the press was the ruler's");
    assert_eq!(take(Tool::Ruler, &mut cx), None, "put down again");
    let ruler = |cx: &mut VisualTestContext| cx.update(|_, cx| cell.read(cx).ruler);
    assert_eq!(ruler(&mut cx), None);
    take(Tool::Ruler, &mut cx);
    measure(&mut cx);
    cx.update(|_, cx| cell.update(cx, |cell, cx| cell.press_up(cx)));
    cx.run_until_parked();
    assert_eq!(ruler(&mut cx), Some(Measure::Done));
    draw(&mut cx);
    // Far from this cell, on another part of the window.
    cx.simulate_mouse_down(
        point(px(700.0), px(500.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    assert_eq!(ruler(&mut cx), None, "a press elsewhere takes it off");
    assert_eq!(take(Tool::Ruler, &mut cx), Some(Tool::Ruler));
    alert_at_the_level(&cell, &mut cx);
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            assert_eq!(in_hand(cell, cx), Some(Tool::Ruler));
        });
    });
}

/// The bell takes the price of the next click on the chart, there and not at the level, once: the
/// click opens no coin, and the next one is a click like any other. Beside the plot it goes on waiting.
///
/// Breakage: the terminal choosing the price; a bell that stays lit and sets an alert with every
/// click on a coin.
#[gpui::test]
fn an_armed_bell_sets_one_alert_where_the_trader_clicks(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let (cell, desk, mut cx) = on_screen(cx);
    cx.update(|window, cx| {
        cell.update(cx, |cell, cx| {
            let click = |cell: &mut LevelCell, x, y, cx: &mut Context<LevelCell>| {
                cell.press_down(&press(x, y, false), cx);
                cell.press_up(cx);
            };
            take_up(cell, Tool::Bell, window, cx);
            click(cell, 399.0, 100.0, cx);
            assert!(in_hand(cell, cx) == Some(Tool::Bell) && desk.prices("SOL").is_empty());
            let there = cell.chart.scale().expect("painted").price_at(100.0);
            assert_ne!(Some(there), cell.level_price());
            click(cell, 120.0, 100.0, cx);
            assert_eq!(desk.prices("SOL"), [there]);
            assert_eq!(cell.alerts.lines.len(), 1, "seen at once");
            assert!(in_hand(cell, cx).is_none() && desk.opened.borrow().is_empty());
            click(cell, 120.0, 60.0, cx);
            assert_eq!(desk.prices("SOL"), [there]);
            assert_eq!(desk.opened.take(), ["SOL"]);
            // Pressed twice it is off, and a click opens the coin.
            take_up(cell, Tool::Bell, window, cx);
            take_up(cell, Tool::Bell, window, cx);
            click(cell, 120.0, 60.0, cx);
            assert_eq!(desk.opened.take(), ["SOL"]);
        });
    });
}

/// A coin whose chart is not drawn yet has no price under the pointer: the click sets nothing on it,
/// and the bell goes on waiting.
///
/// Breakage: the scale of the coin before it — DOGE's alert at a price of SOL.
#[gpui::test]
fn a_coin_without_a_chart_takes_no_alert(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let (cell, desk, mut cx) = on_screen(cx);
    cx.update(|window, cx| {
        cell.update(cx, |cell, cx| {
            take_up(cell, Tool::Bell, window, cx);
            cell.show(Some(shown("DOGE", TfId::M5)), cell.rows.clone(), cx);
            cell.press_down(&press(100.0, 100.0, false), cx);
            cell.press_up(cx);
            assert!(desk.alerts.borrow().is_empty() && in_hand(cell, cx).is_some());
            assert!(cell.alert_acts((100.0, 100.0), cx).is_empty());
        });
    });
}

/// The cross deletes its alert and nothing else happens; a click on the line itself deletes nothing.
/// With the core away the cross does nothing, and says so by the pointer.
///
/// Breakage: a press on the cross that also opens the coin; a line gone from the terminal while its
/// core still holds the alert.
#[gpui::test]
fn the_cross_deletes_the_alert(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let (cell, desk, mut cx) = on_screen(cx);
    let (was, y) = alert_at_the_level(&cell, &mut cx);
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            let x = cell.chart.scale().expect("painted").plot().right - 8.0;
            cell.press_down(&press(100.0, y, false), cx);
            cell.press_up(cx);
            assert_eq!(
                (desk.prices("SOL"), desk.opened.take().len()),
                (vec![was], 1)
            );
            desk.core_ready.set(false);
            assert_eq!(cell.under(point(px(x), px(y)), cx), Hot::Locked);
            cell.press_down(&press(x, y, false), cx);
            cell.press_up(cx);
            assert_eq!(desk.prices("SOL"), [was]);
            desk.core_ready.set(true);
            assert!(matches!(
                cell.under(point(px(x), px(y)), cx),
                Hot::Cross(1, _)
            ));
            cell.press_down(&press(x, y, false), cx);
            cell.press_up(cx);
            assert!(desk.prices("SOL").is_empty() && cell.alerts.lines.is_empty());
            assert!(desk.opened.borrow().is_empty());
        });
    });
}

/// The menu offers an alert at the pointer's price and one at the coin's level while it has none, and
/// to delete a line only under that line, by name.
///
/// Breakage: a second alert offered at one level; a menu that deletes without the pointer on a line.
#[gpui::test]
fn the_menu_sets_and_deletes_alerts(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let (cell, desk, mut cx) = on_screen(cx);
    cx.update(|_, cx| {
        let offered = cell.read(cx).alert_acts((100.0, 100.0), cx);
        let [(AlertAct::Place(_), true), (AlertAct::AtLevel(at), true)] = &offered[..] else {
            panic!("not the price and the level: {offered:?}");
        };
        assert_eq!(Some(*at), cell.read(cx).level_price());
    });
    let (_, y) = alert_at_the_level(&cell, &mut cx);
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            let on_it = cell.alert_acts((100.0, y + 3.0), cx);
            let AlertAct::Remove(line) = &on_it[0].0 else {
                panic!("no way to take the line off: {on_it:?}");
            };
            assert_eq!(line.core, 1);
            assert_eq!(cell.alert_acts((100.0, y + 40.0), cx).len(), 1);
            assert!(cell.alert_acts((399.0, y), cx).is_empty(), "the price axis");
            // Chosen after a ranking has put another coin into the cell: still SOL's.
            let sol = shown("SOL", TfId::M5);
            cell.show(Some(shown("DOGE", TfId::M5)), cell.rows.clone(), cx);
            cell.act(&sol, &AlertAct::Place(99.0), cx);
            assert!(cell.alerts.lines.is_empty(), "SOL's alert on DOGE's chart");
            cell.act(&sol, &on_it[0].0, cx);
        });
    });
    assert_eq!(desk.prices("SOL"), [99.0]);
    assert!(desk.prices("DOGE").is_empty());
}

/// An alert line under the hand goes with it and its core is told once, where it is let go; the chart
/// under it stands still and the coin is not opened. A press that went nowhere opens the coin.
///
/// Breakage: telling the core of every step; a drag that also pans; a line that cannot be clicked
/// through.
#[gpui::test]
fn an_alert_line_is_dragged_to_another_price(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let (cell, desk, mut cx) = on_screen(cx);
    let (was, y) = alert_at_the_level(&cell, &mut cx);
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            let view = cell.view;
            cell.press_down(&press(100.0, y + 2.0, false), cx);
            cell.press_up(cx);
            assert_eq!(desk.opened.take(), ["SOL"], "a click on the line");
            cell.press_down(&press(100.0, y + 2.0, false), cx);
            for step in [10.0, 20.0, 30.0] {
                cell.press_move(&drag(100.0, y + 2.0 + step), cx);
            }
            assert_eq!((desk.prices("SOL"), desk.moves.get()), (vec![was], 0));
            cell.press_up(cx);
            assert_eq!((cell.view, desk.moves.get()), (view, 1));
            assert!(desk.opened.borrow().is_empty());
            // Lower on the screen by the thirty pixels the hand went, not by the two it began beside.
            let landed = cell.chart.scale().expect("painted").price_at(y + 30.0);
            let now = desk.prices("SOL")[0];
            assert!(now < was && (now - landed).abs() < 1e-3, "{now} {landed}");
            assert!(cell.alerts.stands_at(now, None), "seen at once");
            // Pulled off the plot it stays where it is drawn, though it was taken above its stroke.
            let scale = cell.chart.scale().expect("painted");
            cell.press_down(&press(100.0, scale.y(now) - 4.0, false), cx);
            cell.press_move(&drag(100.0, scale.plot().bottom + 15.0), cx);
            cell.press_up(cx);
            let (y, edge) = (scale.y(desk.prices("SOL")[0]), scale.plot().bottom);
            assert!(y < edge && y > edge - 10.0, "{y} {edge}");
        });
    });
}

/// A line is not taken from a core that is away, and one in the hand is let go of with nothing sent
/// when the core went meanwhile, the release was never seen or another coin came into the cell.
///
/// Breakage: a hold that outlives its press — the next release moves an alert nobody touched.
#[gpui::test]
fn a_line_that_was_not_let_go_here_stays(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let (cell, desk, mut cx) = on_screen(cx);
    let (was, y) = alert_at_the_level(&cell, &mut cx);
    let pull = |cell: &mut LevelCell, cx: &mut Context<LevelCell>| {
        cell.press_down(&press(100.0, y, false), cx);
        cell.press_move(&drag(100.0, y + 30.0), cx);
    };
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            desk.core_ready.set(false);
            pull(cell, cx);
            assert!(cell.alerts.held.is_none(), "taken from a core that is away");
            cell.press_up(cx);
            desk.core_ready.set(true);
            pull(cell, cx);
            assert!(cell.alerts.held.is_some());
            desk.core_ready.set(false);
            cell.press_up(cx);
            assert_eq!(desk.prices("SOL"), [was], "let go with the core gone");
            desk.core_ready.set(true);
            pull(cell, cx);
            let let_go = MouseMoveEvent {
                pressed_button: None,
                ..drag(100.0, y + 40.0)
            };
            cell.press_move(&let_go, cx);
            assert!(cell.alerts.held.is_none());
            pull(cell, cx);
            cell.show(Some(shown("DOGE", TfId::M5)), cell.rows.clone(), cx);
            cell.press_up(cx);
        });
    });
    assert_eq!((desk.prices("SOL"), desk.moves.get()), (vec![was], 0));
}

/// With the core away nothing can be set or deleted, and the cell shows it with its next pulse.
#[gpui::test]
fn a_core_that_is_away_takes_no_alert(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let (cell, desk, mut cx) = on_screen(cx);
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            let on = cell.shown.clone().expect("a coin");
            let level = cell.level_price().expect("a level");
            cell.act(&on, &AlertAct::AtLevel(level), cx);
            desk.core_ready.set(false);
            cell.pulse(cx);
            assert!(!cell.alerts.ready);
            let y = cell.chart.scale().expect("painted").y(level);
            let offered = cell.alert_acts((100.0, y), cx);
            assert_eq!(offered.len(), 2);
            assert!(offered.iter().all(|(_, ready)| !ready), "{offered:?}");
        });
    });
}

/// The store is read again when it moved, not once a second; an alert of another coin repaints
/// nothing here.
///
/// Breakage: reading the whole store on every pulse of every cell.
#[gpui::test]
fn the_store_is_read_only_after_it_moved(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let empty = cx.add_empty_window();
    let (cell, repaints, desk) = cell(empty);
    let pulse = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| cell.update(cx, |cell, cx| cell.follow_alerts(cx)));
        cx.run_until_parked();
        (desk.reads.take(), repaints.take())
    };
    desk.reads.set(0);
    assert_eq!(pulse(empty), (0, 0));
    desk.bump();
    assert_eq!(pulse(empty), (1, 0));
    assert_eq!(pulse(empty), (0, 0));
}
