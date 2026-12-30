//! Hit the projected secondary dock through the same painted controls as the main window.

use super::super::{
    buttons::{at, rows, saved, transfer},
    corners::verify,
    matrix::reach,
};
use super::*;
use moon_core::config::presets::sections::{
    bars::{BarId, PlaceId},
    blocks::{BlockEntry, BlocksSection},
};

/// Keep the same data in both surfaces, and mount the real floating workspace through its map.
fn opened(
    t: &mut Terminal,
    main: &[&str],
    other: &[&str],
    blocks: BlocksSection,
) -> (Entity<Editor>, VisualTestContext) {
    let mut item = child();
    item.dock = copies::row(other);
    let ed = desktop(
        t,
        item,
        main,
        Sections::from([
            ("bars".into(), json!(rows())),
            ("blocks".into(), json!(blocks)),
        ]),
    );
    let mut v = view(t);
    click(&mut v, "moon-tab:1");
    click(&mut v, "editor-win-open-1");
    t.settle();
    (ed, v)
}

/// The row belongs to the selected panel, even when the previous gesture began in the other dock.
#[test]
fn a_control_crosses_both_docks_and_undo_retraces_each_drop() {
    run(
        concat!(
            module_path!(),
            "::a_control_crosses_both_docks_and_undo_retraces_each_drop"
        ),
        |t| {
            let start = rows();
            let panel = BarId::Panel("Buttons".into());
            let quiet = start.row(&panel).unwrap()[0].place().clone();
            let clock = PlaceId("header.clock".into());
            let (ed, mut v) = opened(
                t,
                &["Orders", "Log"],
                &["Buttons", "Report"],
                Default::default(),
            );
            let desktop = set(t, &ed);
            let focus = |t: &Terminal| ed.read_with(&t.cx, |e, _| e.record.draft.focused_window());
            let from = at(t, &ed, clock.as_str()).center();
            let member = at(t, &ed, quiet.as_str());
            inside(rect(&mut v, "editor-float-body"), member);
            transfer(
                t,
                &mut v,
                from,
                point(member.left() + px(1.), member.center().y),
                "editor-button-caret",
            );
            let intermediate = saved(t, &ed);
            assert_eq!(intermediate.row(&panel).unwrap()[0].place(), &clock);
            assert_eq!(focus(t), DockId::Window(child().id));
            let from = at(t, &ed, clock.as_str()).center();
            let to = at(t, &ed, "trading.stop_loss").center();
            transfer(t, &mut v, from, to, "editor-button-caret");
            assert_eq!(saved(t, &ed).find(&clock).unwrap().0, &BarId::Trading);
            assert_eq!(focus(t), DockId::Main);
            for expected in [intermediate, start] {
                click(&mut v, "editor-undo");
                t.settle();
                assert_eq!(saved(t, &ed), expected);
                assert_eq!(set(t, &ed), desktop);
            }
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
        },
    );
}

/// Moving a linked face across windows does not duplicate its definition or orphan a block.
#[test]
fn a_secondary_own_block_converts_back_into_a_primary_row_with_one_identity() {
    run(
        concat!(
            module_path!(),
            "::a_secondary_own_block_converts_back_into_a_primary_row_with_one_identity"
        ),
        |t| {
            let (ed, mut v) = opened(
                t,
                &["Buttons", "Log"],
                &["News", "Report"],
                Default::default(),
            );
            let before = set(t, &ed);
            // Opening an existing window preserves the map. Return to the card library.
            click(&mut v, "moon-tab:0");
            t.settle();
            let page = rect(&mut v, "editor-page");
            reach(&mut v, page, "editor-card-Button");
            let from = rect(&mut v, "editor-card-Button").center();
            let to = at(t, &ed, "header.clock").center();
            drag(&mut v, from, to);
            rect(&mut v, "editor-button-caret");
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            let first = saved(t, &ed);
            let selected = |t: &Terminal| ed.read_with(&t.cx, |e, _| e.buttons.selected().unwrap());
            let place = selected(t);
            let link = first.find(&place).unwrap().1.library_id().unwrap();
            let from = at(t, &ed, place.as_str()).center();
            let to = rect(&mut v, "editor-block-News").center();
            transfer(t, &mut v, from, to, "editor-highlight");
            let as_block = set(t, &ed);
            assert!(
                as_block.windows[0]
                    .dock
                    .panel_names()
                    .contains(&"Button".to_owned())
            );
            assert!(saved(t, &ed).find(&place).is_none());
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.record.draft.view().blocks.entries["Button"]
                    .library_id()),
                Some(link)
            );
            let from = rect(&mut v, "editor-block-Button").center();
            let to = at(t, &ed, "header.clock").center();
            drag(&mut v, from, to);
            rect(&mut v, "editor-button-caret");
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            let back = saved(t, &ed);
            let (row, item) = back.find(&selected(t)).unwrap();
            assert_eq!(row, &BarId::Trading);
            assert_eq!(item.library_id(), Some(link));
            assert_eq!(set(t, &ed), before);
            for expected in [as_block, before] {
                click(&mut v, "editor-undo");
                t.settle();
                assert_eq!(set(t, &ed), expected);
            }
            assert_eq!(saved(t, &ed), first);
        },
    );
}

/// The hover overlay must use the front dock's bounds, and its dismissal restores every face.
#[test]
fn secondary_headerless_controls_yield_only_the_occupied_corner() {
    run(
        concat!(
            module_path!(),
            "::secondary_headerless_controls_yield_only_the_occupied_corner"
        ),
        |t| {
            let mut blocks = BlocksSection::default();
            blocks.entries.insert(
                "Orders".into(),
                BlockEntry {
                    header: Some(false),
                    ..Default::default()
                },
            );
            let (_ed, mut v) = opened(t, &["Buttons", "Log"], &["Orders"], blocks);
            let body = rect(&mut v, "editor-float-body");
            inside(body, rect(&mut v, "editor-block-Orders"));
            verify(t, "editor-block-Orders", 2);
        },
    );
}

/// A blank part of the foreground workspace must not expose a painted button behind it.
#[test]
fn the_floating_frame_intercepts_a_button_in_the_covered_main_panel() {
    run(
        concat!(
            module_path!(),
            "::the_floating_frame_intercepts_a_button_in_the_covered_main_panel"
        ),
        |t| {
            let start = rows();
            let quiet = start.row(&BarId::Panel("Buttons".into())).unwrap()[0]
                .place()
                .clone();
            let (ed, mut v) = opened(t, &["Log", "Buttons"], &["News"], Default::default());
            let target = at(t, &ed, quiet.as_str()).center();
            let grab = rect(&mut v, "editor-float-header").center();
            let over = point(target.x, target.y - px(25.));
            drag(&mut v, grab, over);
            v.simulate_mouse_up(over, LEFT, Modifiers::none());
            t.settle();
            let target = at(t, &ed, quiet.as_str()).center();
            assert!(
                rect(&mut v, "editor-float").contains(&target),
                "uncovered {target:?}"
            );
            v.simulate_mouse_move(target, None, Modifiers::none());
            v.simulate_click(target, Modifiers::none());
            t.settle();
            assert_eq!(ed.read_with(&t.cx, |e, _| e.buttons.selected()), None);
            assert_eq!(saved(t, &ed), start);
            click(&mut v, "editor-float-close");
            t.settle();
            let target = at(t, &ed, quiet.as_str()).center();
            v.simulate_mouse_move(target, None, Modifiers::none());
            v.simulate_click(target, Modifiers::none());
            t.settle();
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.buttons.selected()),
                Some(quiet)
            );
        },
    );
}

/// The outside group and the click agree when the original panel lives in a disabled window.
#[test]
fn a_disabled_window_returns_its_private_chip_to_the_visible_chart_row() {
    use moon_core::config::presets::{
        actions::{ButtonAction, WindowAction},
        edit::bars::{BarOp, Source, apply},
        library::{Button, OwnBlock},
    };
    run(
        concat!(
            module_path!(),
            "::a_disabled_window_returns_its_private_chip_to_the_visible_chart_row"
        ),
        |t| {
            let mut v = view(t);
            v.simulate_resize(size(px(2300.), px(1140.)));
            let link = t.backend.update(&mut t.cx, |b, _| {
                std::sync::Arc::make_mut(&mut b.presets.library)
                    .add(OwnBlock::Button(Button {
                        label: Some("Quiet choice".into()),
                        action: Some(ButtonAction::Window(WindowAction::Analytics)),
                        ..Default::default()
                    }))
                    .unwrap()
            });
            let mut initial = rows();
            let id = apply(
                &mut initial,
                &BarOp::Place {
                    source: Source::Button(link),
                    row: BarId::Panel("Buttons".into()),
                    index: 1,
                },
                77,
            )
            .unwrap()
            .place
            .unwrap();
            let mut disabled = child();
            disabled.enabled = false;
            disabled.dock = copies::row(&["Buttons", "Log"]);
            let ed = desktop(
                t,
                disabled,
                &["ChartTabs", "Orders"],
                Sections::from([("bars".into(), json!(&initial))]),
            );
            t.settle();
            click(&mut v, "editor-search");
            v.simulate_input("Quiet choice");
            t.settle();
            let page = rect(&mut v, "editor-page");
            reach(&mut v, page, "editor-spare-own.button");
            click(&mut v, "editor-spare-own.button");
            t.settle();
            let placed = saved(t, &ed);
            let (row, item) = placed.find(&id).unwrap();
            assert_eq!(row, &BarId::Chart);
            assert_eq!(item.library_id(), Some(link));
            click(&mut v, "editor-undo");
            t.settle();
            assert_eq!(saved(t, &ed), initial);
        },
    );
}
