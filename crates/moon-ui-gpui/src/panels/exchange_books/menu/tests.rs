//! Keyboard ownership belongs to the popup only until it is dismissed.

use super::{Availability, Chooser, Menu, Stop, VenueRow};
use gpui::{TestAppContext, VisualTestContext, px, size};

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
            win.update(&mut cx, |menu, _, _| matches!(menu.active, Stop::Close))
                .expect("wrapped to close")
        );
        visual.simulate_keystrokes("tab");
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
