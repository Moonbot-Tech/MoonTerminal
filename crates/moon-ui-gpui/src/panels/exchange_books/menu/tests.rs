//! Keyboard ownership belongs to the popup only until it is dismissed.

use super::{Availability, Chooser, Menu, Stop, VenueRow};
use gpui::{TestAppContext, VisualTestContext, px, size};

/// Long market names and status explanations cannot move neighboring reorder targets.
#[gpui::test]
fn live4_chooser_rows_share_a_height(cx: &mut TestAppContext) {
    let _locale = crate::test_locale::force("ru");
    cx.update(moon_ui::init);
    let rows = [3, 8].map(|code| {
        let venue = moon_core::venue::CoreVenue::from_id(moon_core::feed::ExchangeId::new(code));
        VenueRow {
            key: super::super::adapter::venue_key(&venue),
            venue,
            names: vec![
                if code == 3 {
                    "CORE_A"
                } else {
                    "LONG_SYNTHETIC_ACCOUNT_NAME_FOR_WRAP"
                }
                .into(),
            ],
            availability: Availability::Available,
        }
    });
    let win = cx.open_window(size(px(1280.), px(420.)), |_, cx| {
        let mut menu = Menu::new(cx);
        menu.list = Chooser::project(&rows, None);
        menu
    });
    let visual = &mut VisualTestContext::from_window(win.into(), cx);
    win.update(&mut *visual, |menu, window, cx| menu.open(true, window, cx))
        .expect("menu");
    visual.simulate_frame();
    visual.simulate_frame();
    let a = visual.debug_bounds("book-venue-0").expect("short");
    let b = visual.debug_bounds("book-venue-1").expect("long");
    assert_eq!(a.size.height, b.size.height);
    assert!(b.size.width <= px(360.));
    assert!(a.bottom() <= b.top());
}

/// Repeating Enter after moving to the top reverses direction, never visibility.
#[test]
fn keyboard_arrows_and_grips_follow_their_venue() {
    use super::super::venues::{Edit, edit};
    use gpui::{Modifiers, MouseButton};
    crate::test_support::fixtures::on_visual_stack(|| {
        let _locale = crate::test_locale::force("en");
        let mut cx = TestAppContext::single();
        cx.update(moon_ui::init);
        let rows = [3, 8].map(|code| {
            let venue =
                moon_core::venue::CoreVenue::from_id(moon_core::feed::ExchangeId::new(code));
            VenueRow {
                key: super::super::adapter::venue_key(&venue),
                venue,
                names: vec!["CORE_A".into()],
                availability: Availability::Unlisted,
            }
        });
        let [a, b] = rows.clone().map(|r| r.key);
        let win = cx.open_window(size(px(420.), px(420.)), |_, cx| {
            let mut menu = Menu::new(cx);
            menu.list = Chooser::project(&rows, None);
            cx.subscribe_self(move |menu: &mut Menu, action: &Edit, cx| {
                edit(&mut menu.list.prefs, action.clone(), &rows);
                menu.list = Chooser::project(&rows, Some(&menu.list.prefs));
                menu.reveal();
                cx.notify();
            })
            .detach();
            menu
        });
        let visual = &mut VisualTestContext::from_window(win.into(), &cx);
        win.update(&mut cx, |menu, window, cx| menu.open(true, window, cx))
            .expect("menu");
        visual.simulate_frame();
        visual.simulate_frame();
        win.update(&mut cx, |menu, _, _| {
            assert_eq!(menu.active, Stop::Tick(a.clone()))
        })
        .expect("first checkbox");
        visual.simulate_keystrokes("tab");
        win.update(&mut cx, |menu, _, _| {
            assert_eq!(menu.active, Stop::Move(a.clone(), 1))
        })
        .expect("down");
        visual.simulate_keystrokes("tab tab tab enter");
        visual.simulate_frame();
        win.update(&mut cx, |menu, _, _| {
            assert_eq!(menu.list.rows[0].key, b);
            assert_eq!(menu.active, Stop::Move(b.clone(), 1));
        })
        .expect("up");
        visual.simulate_keystrokes("enter shift-tab shift-tab alt-up");
        visual.simulate_frame();
        win.update(&mut cx, |menu, _, _| {
            assert_eq!(menu.active, Stop::Grip(b.clone()));
            assert_eq!(menu.list.rows[0].key, b);
            assert!(menu.list.prefs.off.is_empty());
        })
        .expect("grip");
        visual.simulate_keystrokes("alt-down");
        visual.simulate_frame();
        let grip = visual.debug_bounds("book-grip-0").expect("first grip");
        let row = visual.debug_bounds("book-venue-1").expect("second venue");
        let drop = gpui::point(row.center().x, row.bottom() - px(3.));
        visual.simulate_mouse_down(grip.center(), MouseButton::Left, Modifiers::none());
        visual.simulate_mouse_move(drop, MouseButton::Left, Modifiers::none());
        visual.simulate_frame();
        win.update(&mut cx, |menu, _, cx| {
            let ghost = menu
                .dragging
                .as_ref()
                .and_then(gpui::WeakEntity::upgrade)
                .expect("dragging");
            let ghost = ghost.read(cx);
            assert_eq!(ghost.key, a);
            assert_eq!(ghost.availability, Availability::Unlisted);
            assert_eq!(
                super::insertion(ghost, cx.entity_id(), &a, &menu.scroll, 0, drop.y),
                None
            );
            for (y, after) in [(row.top() + px(2.), false), (drop.y, true)] {
                assert_eq!(
                    super::insertion(ghost, cx.entity_id(), &b, &menu.scroll, 1, y),
                    Some(after)
                );
            }
        })
        .expect("preview");
        visual.simulate_mouse_up(drop, MouseButton::Left, Modifiers::none());
        visual.simulate_frame();
        win.update(&mut cx, |menu, _, _| {
            assert_eq!(menu.list.rows[1].key, a);
            assert!(menu.list.prefs.off.is_empty());
        })
        .expect("dropped");
        visual.update(|window, _| window.remove_window());
        cx.quit();
    });
}

/// Use a real popover so a focus handoff to the shell or a missing keyboard handler fails.
#[test]
fn gear_enter_traps_tab_and_escape_returns_focus() {
    crate::test_support::fixtures::on_visual_stack(|| {
        let _locale = crate::test_locale::force("en");
        let mut cx = TestAppContext::single();
        cx.update(moon_ui::init);
        let win = cx.open_window(size(px(420.), px(420.)), |_, cx| {
            let mut menu = Menu::new(cx);
            let venue = moon_core::venue::CoreVenue::from_id(moon_core::feed::ExchangeId::new(1));
            let row = VenueRow {
                key: super::super::adapter::venue_key(&venue),
                venue,
                names: vec!["CORE_A".into()],
                availability: Availability::Unlisted,
            };
            menu.list = Chooser::project(&[row], None);
            menu
        });
        let visual = &mut VisualTestContext::from_window(win.into(), &cx);
        let (gear, focus) = win
            .update(&mut cx, |menu, window, cx| {
                let (_, hint, tip) = super::captions(&menu.list.rows[0]);
                assert!(tip.contains("CORE_A") && tip.contains(&hint) && !hint.contains("CORE_A"));
                menu.gear.focus(window, cx);
                (menu.gear.clone(), menu.focus.clone())
            })
            .expect("menu window");
        visual.simulate_frame();
        visual.simulate_keystrokes("enter");
        visual.simulate_frame();
        visual.simulate_frame();
        assert!(visual.debug_bounds("book-chooser").is_some());
        let row = visual
            .debug_bounds("book-venue-0")
            .expect("unavailable row");
        let hint = visual.debug_bounds("book-venue-hint").expect("reason");
        assert!(hint.left() >= row.left() && hint.right() <= row.right());
        assert!(hint.size.width > px(48.) && hint.bottom() <= row.bottom());
        assert!(visual.update(|window, _| focus.is_focused(window)));
        visual.simulate_keystrokes("shift-tab");
        assert!(
            win.update(&mut cx, |menu, _, _| matches!(menu.active, Stop::Grip(_)))
                .expect("grip")
        );
        visual.simulate_keystrokes("shift-tab");
        assert!(
            win.update(&mut cx, |menu, _, _| matches!(menu.active, Stop::Close))
                .expect("wrapped to close")
        );
        visual.simulate_keystrokes("tab tab");
        assert!(
            win.update(&mut cx, |menu, _, _| matches!(menu.active, Stop::Tick(_)))
                .expect("tick")
        );
        visual.simulate_keystrokes("escape");
        visual.simulate_frame();
        assert!(visual.debug_bounds("book-chooser").is_none());
        assert!(visual.update(|window, _| gear.is_focused(window)));
        visual.update(|window, _| window.remove_window());
        cx.quit();
    });
}
