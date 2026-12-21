//! The ruler and the alerts of a cell, over a chart that has been painted.

use std::rc::Rc;

use gpui::{
    Context, Entity, IntoElement, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window, div, point, px, size,
};
use moon_core::config::auto_figures::TfId;

use super::super::LevelCell;
use super::super::tests::{Desk, T0, cell, near_levels, shown};
use super::AlertAct;
use crate::test_locale;

struct Frame(Entity<LevelCell>);

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(400.0)).h(px(300.0)).child(self.0.clone())
    }
}

/// A cell on screen with bars and levels in it, and the window it is in.
fn on_screen(cx: &mut TestAppContext) -> (Entity<LevelCell>, Rc<Desk>, VisualTestContext) {
    cx.update(moon_ui::init);
    let empty = cx.add_empty_window();
    let (cell, _, desk) = cell(empty);
    empty.update(|_, cx| {
        cell.update(cx, |cell, cx| cell.take(Some(near_levels(400)), T0, cx));
    });
    let shown = cell.clone();
    let window = empty.open_window(size(px(900.0), px(600.0)), |_, _| Frame(shown));
    let mut cx = VisualTestContext::from_window(window.into(), empty);
    draw(&mut cx);
    (cell, desk, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
}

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

/// Set an alert at the level the cell stands here for.
///
/// Returns:
///     Its price, and how far down the window it is drawn.
fn alert_at_the_level(cell: &Entity<LevelCell>, cx: &mut VisualTestContext) -> (f64, f32) {
    let price = cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            cell.alert_at_level(cx);
            cell.level_price().expect("a level")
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

/// The bell sets one alert at the level the coin stands here for and rests on it; the menu offers
/// one at the pointer's price, and to delete a line only under that line, by name.
///
/// Breakage: a bell that knows nothing of what stands there already — each press another line at
/// one price; a menu that deletes without the pointer on a line.
#[gpui::test]
fn alerts_are_set_at_the_level_and_at_the_pointer(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let (cell, desk, mut cx) = on_screen(cx);
    let level = cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            let level = cell.level_price().expect("a level");
            cell.alert_at_level(cx);
            assert_eq!(desk.prices("SOL"), [level]);
            assert!(
                cell.alerts.stand_at(level, None).is_some(),
                "seen at once, not with the next pulse"
            );
            level
        })
    });
    draw(&mut cx);
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            let y = cell.chart.scale().expect("painted").y(level);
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
            assert!(cell.alerts.stand_at(now, None).is_some(), "seen at once");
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
            cell.alert_at_level(cx);
            desk.core_ready.set(false);
            cell.pulse(cx);
            assert!(!cell.alerts.ready);
            let y = cell.chart.scale().expect("painted").y(106.2);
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
