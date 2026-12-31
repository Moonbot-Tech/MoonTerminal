//! Actual shelf clicks and drag surfaces, including lanes with no painted controls.

use super::*;
use moon_core::config::presets::edit::bars::apply;

/// Removing the last S strip should park that very strip, including its non-default count.
#[test]
fn the_shelf_returns_the_moved_sell_interval_by_click_and_by_drag() {
    run(
        concat!(
            module_path!(),
            "::the_shelf_returns_the_moved_sell_interval_by_click_and_by_drag"
        ),
        |t| {
            let mut initial = rows();
            let id = PlaceId("trading.sell_buttons".into());
            apply(
                &mut initial,
                &BarOp::SetCount {
                    place: id.clone(),
                    count: 2,
                },
                32,
            )
            .unwrap();
            let (ed, mut v) = start(t, &initial);
            let from = at(t, &ed, id.as_str());
            let pane = rect(&mut v, "editor-pane");
            transfer(
                t,
                &mut v,
                from.center(),
                pane.center(),
                "editor-button-remove",
            );
            let removed = saved(t, &ed);
            assert!(removed.find(&id).is_none());
            click(&mut v, "editor-search");
            v.simulate_input("S buttons");
            t.settle();
            let spare = "editor-spare-toolbar.sell_buttons";
            let chip = rect(&mut v, spare);
            let to = at(t, &ed, "header.clock").center();
            drag(&mut v, chip.center(), to);
            let flyer = rect(&mut v, "editor-button-flyer");
            let caret = rect(&mut v, "editor-button-caret");
            assert!(!flyer.intersects(&caret));
            assert!(
                flyer.size.width >= from.size.width,
                "the carried strip lost its cells"
            );
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            let check = |t: &Terminal| {
                let placed = saved(t, &ed);
                let (row, item) = placed.find(&id).unwrap();
                assert_eq!(row, &BarId::Trading);
                assert_eq!(item.count(), Some(2));
            };
            check(t);
            click(&mut v, "editor-undo");
            t.settle();
            assert_eq!(saved(t, &ed), removed);
            click(&mut v, spare);
            t.settle();
            check(t);
            click(&mut v, "editor-undo");
            click(&mut v, "editor-undo");
            t.settle();
            assert_eq!(saved(t, &ed), initial);
        },
    );
}

/// A fresh or switched-off strip previews the full group instead of the shelf label.
#[test]
fn a_zero_count_sell_chip_carries_the_six_cells_it_will_restore() {
    run(
        concat!(
            module_path!(),
            "::a_zero_count_sell_chip_carries_the_six_cells_it_will_restore"
        ),
        |t| {
            let mut initial = rows();
            let id = PlaceId("trading.sell_buttons".into());
            apply(
                &mut initial,
                &BarOp::SetCount {
                    place: id.clone(),
                    count: 0,
                },
                32,
            )
            .unwrap();
            let (ed, mut v) = start(t, &initial);
            click(&mut v, "editor-search");
            v.simulate_input("S buttons");
            t.settle();
            let chip = rect(&mut v, "editor-spare-trading.sell_buttons");
            let to = at(t, &ed, "header.clock").center();
            drag(&mut v, chip.center(), to);
            let flyer = rect(&mut v, "editor-button-flyer");
            assert!(flyer.size.width >= px(6. * 34.));
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            let placed = saved(t, &ed);
            assert_eq!(placed.find(&id).unwrap().1.count(), Some(6));
            let landed = at(t, &ed, id.as_str());
            assert!((flyer.size.width - landed.size.width - px(16.)).abs() <= px(2.));
        },
    );
}

/// A member list is an inspector, not a deletion target for drags starting inside it.
#[test]
fn a_six_pixel_move_on_a_member_chip_only_selects_it() {
    run(
        concat!(
            module_path!(),
            "::a_six_pixel_move_on_a_member_chip_only_selects_it"
        ),
        |t| {
            let initial = rows();
            let (ed, mut v) = start(t, &initial);
            click(&mut v, "editor-block-Buttons");
            t.settle();
            let page = rect(&mut v, "editor-page");
            matrix::reach(&mut v, page, "editor-spare-header.quiet");
            let from = rect(&mut v, "editor-spare-header.quiet").center();
            let to = from + point(px(6.), px(0.));
            drag(&mut v, from, to);
            assert!(v.debug_bounds("editor-button-remove").is_none());
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            assert_eq!(saved(t, &ed), initial);
            ed.read_with(&t.cx, |e, _| {
                assert_eq!(e.buttons.selected(), Some(PlaceId("header.quiet".into())));
                assert!(!e.record.draft.can_undo());
            });
        },
    );
}

/// Only the last required control is locked. The inspector and the drag must agree.
#[test]
fn a_duplicate_stop_can_leave_by_either_route_and_the_survivor_is_locked() {
    run(
        concat!(
            module_path!(),
            "::a_duplicate_stop_can_leave_by_either_route_and_the_survivor_is_locked"
        ),
        |t| {
            let mut initial = rows();
            let original = PlaceId("trading.stop_loss".into());
            let copy = apply(
                &mut initial,
                &BarOp::Place {
                    source: Source::Duplicate(original.clone()),
                    row: BarId::Header,
                    index: 3,
                },
                33,
            )
            .unwrap()
            .place
            .unwrap();
            let (ed, mut v) = start(t, &initial);
            v.simulate_click(at(t, &ed, copy.as_str()).center(), Modifiers::none());
            t.settle();
            assert!(v.debug_bounds("editor-button-locked").is_none());
            click(&mut v, "editor-button-delete");
            t.settle();
            let left = saved(t, &ed);
            assert!(left.find(&copy).is_none() && left.find(&original).is_some());
            click(&mut v, "editor-undo");
            t.settle();
            assert_eq!(saved(t, &ed), initial);
            let from = at(t, &ed, original.as_str()).center();
            let to = rect(&mut v, "editor-pane").center();
            transfer(t, &mut v, from, to, "editor-button-remove");
            v.simulate_click(at(t, &ed, copy.as_str()).center(), Modifiers::none());
            t.settle();
            rect(&mut v, "editor-button-locked");
            assert!(v.debug_bounds("editor-button-delete").is_none());
            let last = saved(t, &ed);
            assert!(last.find(&copy).is_some() && last.find(&original).is_none());
        },
    );
}

/// A panel with stored members but no drawable faces must win over the dock below it.
#[test]
fn a_panel_with_only_a_hidden_strip_is_still_the_destination() {
    run(
        concat!(
            module_path!(),
            "::a_panel_with_only_a_hidden_strip_is_still_the_destination"
        ),
        |t| {
            let mut initial = rows();
            let panel = BarId::Panel("Buttons".into());
            let sell = PlaceId("trading.sell_buttons".into());
            let quiet = initial.row(&panel).unwrap()[0].place().clone();
            for op in [
                BarOp::Remove(quiet),
                BarOp::SetCount {
                    place: sell.clone(),
                    count: 0,
                },
                BarOp::Place {
                    source: Source::Move(sell.clone()),
                    row: panel.clone(),
                    index: 0,
                },
                BarOp::SetCount {
                    place: sell.clone(),
                    count: 0,
                },
            ] {
                apply(&mut initial, &op, 11).unwrap();
            }
            let (ed, mut v) = start(t, &initial);
            let to = rect(&mut v, "editor-block-Buttons").center();
            assert!(
                ed.read_with(&t.cx, |e, _| e.buttons.lane_bounds(&panel))
                    .is_some_and(|lane| lane.contains(&to))
            );
            assert!(v.debug_bounds("button-panel-empty").is_none());
            let clock = at(t, &ed, "header.clock");
            transfer(t, &mut v, clock.center(), to, "editor-button-caret");
            let after = saved(t, &ed);
            assert_eq!(after.row(&panel).unwrap().len(), 2);
            assert_eq!(after.find(&sell).unwrap().1.count(), Some(0));
            assert_eq!(
                after.find(&PlaceId("header.clock".into())).unwrap().0,
                &panel
            );
            click(&mut v, "editor-undo");
            t.settle();
            assert_eq!(saved(t, &ed), initial);
        },
    );
}

/// A visible Detects toolbar remains a gear-only destination when its final member leaves.
#[test]
fn the_last_detects_gear_can_be_carried_home_but_a_clock_cannot() {
    run(
        concat!(
            module_path!(),
            "::the_last_detects_gear_can_be_carried_home_but_a_clock_cannot"
        ),
        |t| {
            let mut initial = rows();
            let id = apply(
                &mut initial,
                &BarOp::Place {
                    source: Source::Add(controls::DETECTS_GEAR),
                    row: BarId::Detects,
                    index: 0,
                },
                55,
            )
            .unwrap()
            .place
            .unwrap();
            let mut v = view(t);
            v.simulate_resize(size(px(2300.), px(1140.)));
            let ed = with_entries(
                t,
                PresetMode::Manual,
                copies::row(&["ChartTabs", "Detects", "Buttons"]),
                Sections::from([("bars".into(), json!(initial))]),
            );
            t.settle();
            let from = at(t, &ed, id.as_str());
            let into = at(t, &ed, "trading.sell_buttons").center();
            transfer(t, &mut v, from.center(), into, "editor-button-caret");
            let away = saved(t, &ed);
            assert_eq!(away.find(&id).unwrap().0, &BarId::Header);
            let lane = ed
                .read_with(&t.cx, |e, _| e.buttons.lane_bounds(&BarId::Detects))
                .expect("empty gear band");
            assert!(lane.size.height >= px(18.));
            let clock = at(t, &ed, "header.clock");
            transfer(
                t,
                &mut v,
                clock.center(),
                lane.center(),
                "editor-button-rejected",
            );
            assert_eq!(saved(t, &ed), away);
            let back = at(t, &ed, id.as_str());
            transfer(
                t,
                &mut v,
                back.center(),
                lane.center(),
                "editor-button-caret",
            );
            assert_eq!(saved(t, &ed), initial);
            at(t, &ed, id.as_str());
        },
    );
}

/// Two equal neighbours must remain distinguishable for the whole drag, including Escape.
#[test]
fn a_drag_dims_only_the_pressed_copy_without_changing_the_other_hit() {
    run(
        concat!(
            module_path!(),
            "::a_drag_dims_only_the_pressed_copy_without_changing_the_other_hit"
        ),
        |t| {
            let mut initial = rows();
            let other = apply(
                &mut initial,
                &BarOp::Place {
                    source: Source::Duplicate(PlaceId("header.clock".into())),
                    row: BarId::Trading,
                    index: 1,
                },
                81,
            )
            .unwrap()
            .place
            .unwrap();
            let (ed, mut v) = start(t, &initial);
            let from = at(t, &ed, "header.clock");
            let next = at(t, &ed, other.as_str());
            let target = at(t, &ed, "trading.sell_buttons").center();
            drag(&mut v, from.center(), target);
            let ghost = rect(&mut v, "editor-moving-member");
            assert!(ghost.contains(&from.center()) && !ghost.contains(&next.center()));
            assert_eq!(next, at(t, &ed, other.as_str()));
            v.simulate_keystrokes("escape");
            v.simulate_mouse_up(target, LEFT, Modifiers::none());
            t.settle();
            assert!(v.debug_bounds("editor-moving-member").is_none());
            assert_eq!(saved(t, &ed), initial);
        },
    );
}
