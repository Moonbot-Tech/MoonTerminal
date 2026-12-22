//! Pointing at a line of a cell on screen.

use gpui::{Modifiers, MouseMoveEvent, ScrollWheelEvent, TestAppContext, point, px};

use super::super::tests::{draw, on_screen};
use crate::test_locale;

/// With the modifier the level under the pointer is pointed at, and its card is up; a bare pointer
/// points at nothing. Pressing the modifier over a resting pointer reaches the line and letting it go
/// leaves it, with no move between; so do a press and a wheel turn.
///
/// Breakage: a card that stays up after Ctrl was let go, or one line's card over another line.
#[gpui::test]
fn a_line_is_pointed_at_with_the_modifier_only(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let (cell, _, mut cx) = on_screen(cx);
    let y = cx.update(|_, cx| {
        let cell = cell.read(cx);
        let price = cell.level_price().expect("a level");
        cell.chart.scale().expect("painted").y(price)
    });
    let rest_at = |y: f32, held: bool| MouseMoveEvent {
        position: point(px(100.0), px(y)),
        modifiers: match held {
            true => Modifiers::secondary_key(),
            false => Modifiers::default(),
        },
        pressed_button: None,
    };
    let main = cx.update(|_, cx| {
        let cell = cell.read(cx);
        let main = cell.main().expect("a level");
        cell.loaded.lines.iter().position(|line| line == main)
    });
    cx.update(|window, cx| {
        cell.update(cx, |cell, cx| {
            let p = moon_ui::MoonPalette::active(cx);
            cell.press_move(&rest_at(y, false), cx);
            assert_eq!(cell.pointed, None);
            cell.modifier(true, cx);
            assert_eq!(cell.pointed, main);
            assert!(cell.card(window, p, cx).is_some());
            cell.modifier(false, cx);
            assert_eq!(cell.pointed, None);
            assert!(cell.card(window, p, cx).is_none());

            cell.press_move(&rest_at(y, true), cx);
            assert_eq!(cell.pointed, main);
            cell.wheel(&ScrollWheelEvent::default(), cx);
            assert_eq!(cell.pointed, None);
            cell.press_move(&rest_at(y, true), cx);
            cell.press_down(&Default::default(), cx);
            assert_eq!(cell.pointed, None);
            // The hand is busy: the modifier reaches no line under it.
            cell.modifier(true, cx);
            assert_eq!(cell.pointed, None);
        });
    });
    // Through the window, whose own modifier every render asks.
    cx.simulate_mouse_move(point(px(100.0), px(y)), None, Modifiers::secondary_key());
    draw(&mut cx);
    cx.update(|_, cx| assert_eq!(cell.read(cx).pointed, main));
    // Let go where nothing in the window has the keyboard: the page is not told, the render sees it.
    cx.simulate_modifiers_change(Modifiers::default());
    cx.update(|_, cx| cell.update(cx, |_, cx| cx.notify()));
    draw(&mut cx);
    cx.update(|_, cx| assert_eq!(cell.read(cx).pointed, None));
}
