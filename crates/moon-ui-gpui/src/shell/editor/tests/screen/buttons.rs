//! Hit the live row's measured positions through the editor gate, including repeated placements.

use super::*;

mod carry;
use moon_core::config::presets::{
    edit::bars::{BarOp, Source},
    sections::bars::{self, BarId, BarsSection, PlaceId, controls},
};

/// A custom header and toolbar at a known scale with a populated single chart.
fn start(t: &mut Terminal, rows: &BarsSection) -> (Entity<Editor>, VisualTestContext) {
    let v = view(t);
    v.simulate_resize(size(px(2300.), px(1140.)));
    let ed = with_entries(
        t,
        PresetMode::Manual,
        copies::row(&["ChartTabs", "Orders", "Buttons"]),
        Sections::from([("bars".into(), json!(rows))]),
    );
    t.settle();
    (ed, v)
}

/// Keep one distinctive strip in each row. Neither the live group nor its slot values change.
pub(super) fn rows() -> BarsSection {
    let mut list = bars::derive(
        &|key| matches!(key, "header.clock" | "toolbar.live" | "chart.layout"),
        4,
        3,
    );
    for (n, op) in [
        BarOp::CreatePanel {
            name: "Buttons".into(),
            source: Some(Source::Add("header.quiet")),
        },
        BarOp::Place {
            source: Source::Move(PlaceId("trading.sell_buttons".into())),
            row: BarId::Header,
            index: 3,
        },
        BarOp::Place {
            source: Source::Move(PlaceId("header.clock".into())),
            row: BarId::Trading,
            index: 0,
        },
    ]
    .into_iter()
    .enumerate()
    {
        moon_core::config::presets::edit::bars::apply(&mut list, &op, n as u64 + 2).unwrap();
    }
    list
}

/// Read what Undo and a kept draft will see, independently of the hit registry.
pub(super) fn saved(t: &Terminal, ed: &Entity<Editor>) -> BarsSection {
    ed.read_with(&t.cx, |e, _| {
        serde_json::from_value(e.record.draft.section("bars").unwrap().clone()).unwrap()
    })
}

/// The placement, not the key, supplies the hit. Different copies have separate slots.
pub(super) fn at(t: &Terminal, ed: &Entity<Editor>, place: &str) -> Bounds<Pixels> {
    ed.read_with(&t.cx, |e, _| e.buttons.painted(place))
        .unwrap_or_else(|| panic!("missing {place}"))
}

/// Send a complete pointer gesture only after the actual highlight and carried face exist.
pub(super) fn transfer(
    t: &mut Terminal,
    v: &mut VisualTestContext,
    from: Point<Pixels>,
    to: Point<Pixels>,
    mark: &'static str,
) {
    drag(v, from, to);
    let target = rect(v, mark);
    let face = rect(v, "editor-button-flyer");
    if mark == "editor-button-caret" {
        assert!(
            !face.intersects(&target),
            "flyer {face:?} obscures {target:?}"
        );
    }
    if let Some(label) = v.debug_bounds("editor-drop-label") {
        assert!(
            !face.intersects(&label),
            "flyer {face:?} obscures {label:?}"
        );
    }
    // A visible pointer may be over the gap or its dimensions. Keep the flyer nearby.
    assert!(face.dilate(px(100.)).contains(&to), "{face:?} {to:?}");
    v.simulate_mouse_up(to, LEFT, Modifiers::none());
    t.settle();
}

/// Hit one of MoonStepper’s two real buttons within the measured field.
fn step(v: &mut VisualTestContext, more: bool) {
    let count = rect(v, "editor-button-count");
    let offset = count.size.width * if more { 0.85 } else { 0.15 };
    let zoom = v.update(|w, _| w.content_zoom());
    let pos = point(count.left() + offset, count.center().y).map(|p| p * zoom);
    v.simulate_mouse_move(pos, None, Modifiers::none());
    v.simulate_click(pos, Modifiers::none());
    v.simulate_frame();
}

/// Select a sell strip by its own painted hit. Count edits and each drop own exactly one step.
#[test]
fn count_move_remove_and_escape_keep_the_live_generation_untouched() {
    run(
        concat!(
            module_path!(),
            "::count_move_remove_and_escape_keep_the_live_generation_untouched"
        ),
        |t| {
            let start_rows = rows();
            let (ed, mut v) = start(t, &start_rows);
            let live = |t: &Terminal| {
                t.backend.read_with(&t.cx, |b, _| {
                    (
                        b.write_aligned_order_sizes(GROUP),
                        b.write_aligned_group_exit(GROUP),
                    )
                })
            };
            let original = live(t);
            let sell = PlaceId("trading.sell_buttons".into());
            let shown = at(t, &ed, sell.as_str());
            v.simulate_click(shown.center(), Modifiers::none());
            t.settle();
            rect(&mut v, "editor-button-count");
            step(&mut v, false);
            t.settle();
            let two = saved(t, &ed);
            assert_eq!(two.find(&sell).unwrap().1.count(), Some(2));
            let clock = at(t, &ed, "header.clock");
            let from = at(t, &ed, sell.as_str()).center();
            let to = point(clock.left() + px(1.), clock.center().y);
            drag(&mut v, from, to);
            rect(&mut v, "editor-button-caret");
            v.simulate_keystrokes("escape");
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            assert_eq!(saved(t, &ed), two);
            transfer(t, &mut v, from, to, "editor-button-caret");
            let moved = saved(t, &ed);
            assert_eq!(moved.row(&BarId::Trading).unwrap()[0].place(), &sell);
            let pane = rect(&mut v, "editor-pane");
            let from = at(t, &ed, sell.as_str()).center();
            transfer(t, &mut v, from, pane.center(), "editor-button-remove");
            assert!(saved(t, &ed).find(&sell).is_none());
            for before in [moved, two, start_rows] {
                v.simulate_keystrokes("ctrl-z");
                t.settle();
                assert_eq!(saved(t, &ed), before);
            }
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
            assert_eq!(live(t), original);
        },
    );
}

/// Fill the lists with repeated controls so every language has to fold the same full rows.
fn packed() -> BarsSection {
    let mut list = bars::derive(&|_| true, 6, 6);
    let mut seed = 100;
    let mut apply = |list: &mut BarsSection, op| {
        seed += 1;
        moon_core::config::presets::edit::bars::apply(list, &op, seed).unwrap()
    };
    apply(
        &mut list,
        BarOp::CreatePanel {
            name: "Buttons".into(),
            source: Some(Source::Add(controls::GEAR)),
        },
    );
    for row in [
        BarId::Header,
        BarId::Trading,
        BarId::Chart,
        BarId::Panel("Buttons".into()),
    ] {
        for _ in 0..15 {
            let index = list.row(&row).unwrap().len() - usize::from(row == BarId::Header);
            apply(
                &mut list,
                BarOp::Place {
                    source: Source::Add(if matches!(row, BarId::Panel(_)) {
                        controls::GEAR
                    } else {
                        "header.clock"
                    }),
                    row: row.clone(),
                    index,
                },
            );
        }
    }
    list
}

/// Read the same non-layout anchors as live popup dismissal, independently of the editor marks.
fn mounted(
    t: &Terminal,
    v: &mut VisualTestContext,
    rows: &BarsSection,
    row: &BarId,
) -> Vec<(PlaceId, Bounds<Pixels>)> {
    use crate::chrome::controls::{ControlHost, PopupAnchor};
    let frame = PopupAnchor::painted(v);
    rows.row(row)
        .unwrap()
        .iter()
        .filter_map(|item| {
            let control = ControlHost {
                window: t.window.into(),
                group: GROUP,
                row,
                host: if *row == BarId::Chart {
                    "ChartTabs"
                } else {
                    row.as_str()
                },
                place: item.place().as_str(),
                count: item.count(),
                tab: None,
            };
            Some((item.place().clone(), *frame.get(&control.key())?))
        })
        .collect()
}

/// Use the actual zoomed window, with the same full rows before opening the draft.
fn minimum_view(t: &mut Terminal, list: &BarsSection) -> (VisualTestContext, Bounds<Pixels>) {
    use crate::window::group_window::{GROUP_WINDOW_MIN_H, GROUP_WINDOW_MIN_W};
    let mut v = view(t);
    t.backend.update(&mut t.cx, |b, cx| {
        b.layout.editor_pane_width = Some(260.);
        assert!(b.install_bars(GROUP, PresetMode::Manual, Some(list.clone()), cx));
    });
    v.simulate_resize(size(px(GROUP_WINDOW_MIN_W), px(GROUP_WINDOW_MIN_H)));
    v.update(|w, c| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 2.),
            c,
        );
        w.set_content_zoom(2., c);
    });
    t.settle();
    let outer = v.update(|w, _| Bounds::new(Point::default(), w.viewport_size()));
    assert_eq!(
        outer.size,
        size(px(GROUP_WINDOW_MIN_W * 0.5), px(GROUP_WINDOW_MIN_H * 0.5))
    );
    (v, outer)
}

/// A lone panel below a tall chart can receive less than one line. The visible part
/// of its control must still be clickable without taking any of the chart's space.
#[test]
fn squeezed_button_panel_clips_hits_at_the_divider() {
    use moon_core::config::presets::Axis;
    run(
        concat!(
            module_path!(),
            "::squeezed_button_panel_clips_hits_at_the_divider"
        ),
        |t| {
            let list = packed();
            let (mut v, outer) = minimum_view(t, &list);
            let mut tree = copies::row(&["ChartTabs", "Buttons"]);
            let PresetNode::Split { axis, children, .. } = &mut tree.center else {
                unreachable!()
            };
            *axis = Axis::Vertical;
            let PresetNode::Panel { fixed_px, .. } = &mut children[1].0 else {
                unreachable!()
            };
            *fixed_px = Some(44.);
            let ed = with_entries(
                t,
                PresetMode::Manual,
                tree,
                Sections::from([("bars".into(), json!(&list))]),
            );
            t.settle();
            let panel = BarId::Panel("Buttons".into());
            let first = &list.row(&panel).unwrap()[0];
            let lane = ed
                .read_with(&t.cx, |e, _| e.buttons.lane_bounds(&panel))
                .unwrap();
            let chart = rect(&mut v, "editor-block-ChartTabs");
            inside(outer, lane);
            assert!(
                lane.top() >= chart.bottom()
                    && lane.size.height > px(0.)
                    && lane.size.height < px(30.),
                "{lane:?} vs {chart:?}"
            );
            let part = at(t, &ed, first.place().as_str());
            inside(lane, part);
            let zoom = v.update(|w, _| w.content_zoom());
            v.simulate_click(part.center().map(|value| value * zoom), Modifiers::none());
            t.settle();
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.buttons.selected()).as_ref(),
                Some(first.place())
            );
            let outline = ed
                .read_with(&t.cx, |e, _| e.buttons.outline())
                .expect("selected outline");
            inside(lane, outline);
            assert!(outline.contains(&part.center()));
            assert_eq!(saved(t, &ed), list);
        },
    );
}

/// At the real minimum the window has only half as many logical pixels. Check the actual
/// selected forms and the unclipped hits rather than estimating the longest translation.
#[test]
fn the_smallest_edited_window_keeps_full_rows_disjoint_at_double_zoom() {
    use moon_core::config::presets::Axis;
    run(
        concat!(
            module_path!(),
            "::the_smallest_edited_window_keeps_full_rows_disjoint_at_double_zoom"
        ),
        |t| {
            let list = packed();
            let (mut v, outer) = minimum_view(t, &list);
            let live = Language::ALL.map(|lang| {
                rust_i18n::set_locale(lang.code());
                t.settle();
                let name = t.backend.read_with(&t.cx, |b, _| {
                    crate::shell::lite_popup::active_name(b, GROUP)
                });
                let shapes =
                    [BarId::Header, BarId::Trading].map(|row| mounted(t, &mut v, &list, &row));
                (lang, name, shapes)
            });
            // The compact language uses one less title line. Keep the one-line feed above
            // the chart so the bottom band still holds exactly one button line there.
            let mut tree = copies::row(&["DetectsStrip", "ChartTabs", "Buttons"]);
            let PresetNode::Split { axis, children, .. } = &mut tree.center else {
                unreachable!()
            };
            *axis = Axis::Vertical;
            children[2].0 = copies::row(&["Buttons", "Orders"]).center;
            let ed = with_entries(
                t,
                PresetMode::Manual,
                tree,
                Sections::from([("bars".into(), json!(&list))]),
            );
            for (lang, name, shapes) in live {
                rust_i18n::set_locale(lang.code());
                ed.update(&mut t.cx, |e, cx| {
                    e.name = name;
                    cx.notify()
                });
                t.settle();
                let panel = BarId::Panel("Buttons".into());
                let mut lanes = Vec::new();
                for (i, (row, more)) in [
                    (BarId::Header, Some("header-more")),
                    (BarId::Trading, Some("trading-overflow")),
                    (BarId::Chart, Some("chart-more")),
                    (panel.clone(), Some("button-panel-more")),
                ]
                .into_iter()
                .enumerate()
                {
                    let painted = mounted(t, &mut v, &list, &row);
                    let lane = ed
                        .read_with(&t.cx, |e, _| e.buttons.lane_bounds(&row))
                        .unwrap_or_else(|| panic!("{lang:?} missing {row:?}"));
                    inside(outer, lane);
                    for previous in &lanes {
                        let overlap = lane.intersect(previous);
                        assert!(
                            overlap.size.width <= px(1.) || overlap.size.height <= px(1.),
                            "{lang:?} {row:?} {lane:?} covers {previous:?}"
                        );
                    }
                    lanes.push(lane);
                    if let Some(expected) = shapes.get(i) {
                        assert!(!expected.is_empty(), "{lang:?} {row:?}");
                        assert_eq!(painted.len(), expected.len(), "{lang:?} {row:?}");
                        for ((key, actual), (other, live)) in painted.iter().zip(expected) {
                            assert_eq!(key, other, "{lang:?} {row:?}");
                            assert!(
                                (actual.left() - live.left()).abs() <= px(1.)
                                    && (actual.size.width - live.size.width).abs() <= px(1.),
                                "{lang:?} {key:?} {actual:?} vs live {live:?}"
                            );
                        }
                    }
                    if row == panel {
                        assert!(
                            lane.size.height >= px(29.) && lane.size.height <= px(45.),
                            "{lang:?} {lane:?}"
                        );
                    }
                    let mut hits = Vec::new();
                    if let Some(id) = more {
                        hits.push(rect(&mut v, id));
                    }
                    for (id, face) in painted {
                        if row == panel && !lane.contains(&face.center()) {
                            continue;
                        }
                        let marked = at(t, &ed, id.as_str());
                        inside(marked, face);
                        hits.push(face);
                    }
                    assert!(!hits.is_empty(), "{lang:?} {row:?}");
                    for (n, hit) in hits.iter().enumerate() {
                        inside(lane, *hit);
                        for other in &hits[..n] {
                            let overlap = hit.intersect(other);
                            assert!(
                                overlap.size.width <= px(1.) || overlap.size.height <= px(1.),
                                "{lang:?} {row:?} {hit:?} vs {other:?}"
                            );
                        }
                    }
                }
                inside(outer, rect(&mut v, "editor-page"));
                let panel_bounds = *lanes.last().unwrap();
                let last = list.row(&panel).unwrap().last().unwrap().place();
                assert!(ed.read_with(&t.cx, |e, _| e.buttons.painted(last.as_str()).is_none()));
                // A one-line panel folds its suffix into More. Only the menu scrolls.
                inside(panel_bounds, rect(&mut v, "button-panel-more"));
                click(&mut v, "button-panel-more");
                t.settle();
                let popup = rect(&mut v, "editor-folded-Buttons:popup");
                let menu = rect(&mut v, "editor-folded-list");
                inside(outer, popup);
                inside(popup, menu);
                matrix::scroll(&mut v, menu.center(), 2000.);
                t.settle();
                inside(menu, at(t, &ed, last.as_str()));
                matrix::scroll(&mut v, menu.center(), -2000.);
                t.settle();
                click(&mut v, "button-panel-more");
                t.settle();
                assert!(v.debug_bounds("editor-folded-list").is_none());
            }
            assert_eq!(saved(t, &ed), list);
        },
    );
}

/// A fresh command gets a definition only at release. The same definition can be brought
/// back from its dock tab and removed everywhere without affecting a fork.
#[test]
fn own_cards_cross_dock_and_rows_and_keep_the_same_inspector() {
    use super::{matrix::reach, own::press};
    use moon_core::config::{
        KeySlot,
        presets::{
            actions::ButtonAction,
            library::{Button, ButtonColor, ButtonIcon, OwnBlock},
        },
    };
    run(
        concat!(
            module_path!(),
            "::own_cards_cross_dock_and_rows_and_keep_the_same_inspector"
        ),
        |t| {
            let start_rows = rows();
            let (ed, mut v) = start(t, &start_rows);
            let page = rect(&mut v, "editor-page");
            reach(&mut v, page, "editor-card-Button");
            let from = rect(&mut v, "editor-card-Button").center();
            let to = at(t, &ed, "header.clock").center();
            drag(&mut v, from, to);
            rect(&mut v, "editor-button-caret");
            assert_eq!(saved(t, &ed), start_rows);
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            let find = |t: &Terminal| {
                ed.read_with(&t.cx, |e, cx| {
                    let place = e.buttons.selected().unwrap();
                    let id = e
                        .rows(cx)
                        .placements()
                        .find(&place)
                        .unwrap()
                        .1
                        .library_id()
                        .unwrap();
                    (place, id, e.own_button(id, cx).unwrap().clone())
                })
            };
            let (place, link, _) = find(t);
            assert_eq!(saved(t, &ed).find(&place).unwrap().0, &BarId::Trading);
            press(&mut v, "editor-action-11");
            t.settle();
            press(&mut v, "editor-field-own-caption");
            v.simulate_input("Choice");
            t.settle();
            press(&mut v, "editor-icon-1");
            press(&mut v, "editor-color-2");
            t.settle();
            let command = Button {
                action: Some(ButtonAction::Key(KeySlot::OrderSize(0))),
                label: Some("Choice".into()),
                icon: Some(ButtonIcon::ArrowUp),
                color: ButtonColor::Green,
            };
            assert_eq!(find(t), (place.clone(), link, command.clone()));
            let original = saved(t, &ed);
            press(&mut v, "editor-duplicate");
            t.settle();
            let (copy, fork, second) = find(t);
            assert_ne!(copy, place);
            assert_ne!(fork, link);
            assert_eq!(second, command);
            press(&mut v, "editor-remove");
            t.settle();
            assert_eq!(saved(t, &ed), original);
            let from = at(t, &ed, place.as_str()).center();
            let to = rect(&mut v, "editor-block-Orders").center();
            transfer(t, &mut v, from, to, "editor-highlight");
            assert!(saved(t, &ed).find(&place).is_none());
            let block = ed.read_with(&t.cx, |e, _| {
                let name = e.selected.clone().unwrap();
                assert_eq!(
                    e.record.draft.view().blocks.entries[&name].library_id(),
                    Some(link)
                );
                name
            });
            assert_eq!(block, "Button");
            let from = rect(&mut v, "editor-block-Button").center();
            let to = at(t, &ed, "trading.sell_buttons").center();
            drag(&mut v, from, to);
            rect(&mut v, "editor-button-caret");
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            let (returned, id, current) = find(t);
            assert_eq!((id, current), (link, command));
            let back = saved(t, &ed);
            assert_eq!(back.find(&returned).unwrap().0, &BarId::Header);
            assert!(!ed.read_with(&t.cx, |e, _| {
                e.record.draft.view().blocks.entries.contains_key(&block)
            }));
            press(&mut v, "editor-back");
            t.settle();
            press(&mut v, "editor-own-delete-0");
            t.settle();
            assert!(saved(t, &ed).find(&returned).is_none());
            assert!(ed.read_with(&t.cx, |e, cx| {
                let library = &e.backend.read(cx).presets.library;
                e.record.draft.own(library, link).is_none()
                    && matches!(e.record.draft.own(library, fork), Some(OwnBlock::Button(_)))
            }));
            click(&mut v, "editor-undo");
            t.settle();
            assert_eq!(saved(t, &ed), back);
            at(t, &ed, returned.as_str());
            assert!(
                t.backend
                    .read_with(&t.cx, |b, _| b.presets.library.entries().next().is_none())
            );
        },
    );
}

/// Remove a real member, then land it before another row's button. A required placement
/// cannot be dropped into the same panel or discarded by taking it over the inspector.
#[test]
fn panel_members_and_chart_visitors_are_individual_drag_targets() {
    run(
        concat!(
            module_path!(),
            "::panel_members_and_chart_visitors_are_individual_drag_targets"
        ),
        |t| {
            let start_rows = rows();
            let (ed, mut v) = start(t, &start_rows);
            let panel = BarId::Panel("Buttons".into());
            let quiet = start_rows.row(&panel).unwrap()[0].place().clone();
            let sl = at(t, &ed, "trading.stop_loss").center();
            let member = at(t, &ed, quiet.as_str()).center();
            let pane = rect(&mut v, "editor-pane").center();
            for (to, label) in [
                (member, "editor-button-rows-only"),
                (pane, "editor-button-required"),
            ] {
                drag(&mut v, sl, to);
                let refused = rect(&mut v, "editor-button-refused");
                assert!(refused.contains(&to));
                rect(&mut v, label);
                v.simulate_mouse_up(to, LEFT, Modifiers::none());
                t.settle();
                assert_eq!(saved(t, &ed), start_rows);
                assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
            }
            let chart = at(t, &ed, "chart.layout");
            transfer(
                t,
                &mut v,
                member,
                point(chart.left() + px(1.), chart.center().y),
                "editor-button-caret",
            );
            let placed = saved(t, &ed);
            assert!(placed.row(&panel).unwrap().is_empty());
            assert_eq!(placed.find(&quiet).unwrap().0, &BarId::Chart);
            let back = rect(&mut v, "editor-block-Buttons").center();
            let from = at(t, &ed, quiet.as_str()).center();
            transfer(t, &mut v, from, back, "editor-button-caret");
            assert_eq!(saved(t, &ed).find(&quiet).unwrap().0, &panel);
        },
    );
}

/// Exercise both independent count ranges. Neither endpoint wraps, and zero can be restored.
#[test]
fn size_and_sell_endpoints_have_one_undo_step_and_an_accessible_return() {
    run(
        concat!(
            module_path!(),
            "::size_and_sell_endpoints_have_one_undo_step_and_an_accessible_return"
        ),
        |t| {
            let start_rows = rows();
            let (ed, mut v) = start(t, &start_rows);
            for (key, min, start) in [(controls::SIZES, 1, 4), (controls::SELLS, 0, 3)] {
                let id = start_rows
                    .items()
                    .find(|(_, item)| item.key() == key)
                    .unwrap()
                    .1
                    .place();
                v.simulate_click(at(t, &ed, id.as_str()).center(), Modifiers::none());
                t.settle();
                let count = |t: &Terminal| saved(t, &ed).find(id).unwrap().1.count().unwrap();
                for expected in (min..start).rev() {
                    step(&mut v, false);
                    t.settle();
                    assert_eq!(count(t), expected);
                }
                step(&mut v, false);
                t.settle();
                assert_eq!(count(t), min);
                if min == 0 {
                    assert!(ed.read_with(&t.cx, |e, _| e.buttons.painted(id.as_str()).is_none()));
                    click(&mut v, "editor-back");
                    click(&mut v, "editor-search");
                    v.simulate_input("S buttons");
                    t.settle();
                    click(&mut v, "editor-spare-trading.sell_buttons");
                    t.settle();
                    assert_eq!(count(t), 6);
                    at(t, &ed, id.as_str());
                    click(&mut v, "editor-undo");
                    t.settle();
                    assert_eq!(count(t), 0);
                } else {
                    rect(&mut v, "editor-button-locked");
                    for expected in 2..=6 {
                        step(&mut v, true);
                        t.settle();
                        assert_eq!(count(t), expected);
                    }
                    step(&mut v, true);
                    t.settle();
                    assert_eq!(count(t), 6);
                    click(&mut v, "editor-undo");
                    t.settle();
                    assert_eq!(count(t), 5);
                }
            }
            let mut steps = 0;
            while ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()) {
                click(&mut v, "editor-undo");
                t.settle();
                steps += 1;
                assert!(steps <= 10);
            }
            assert_eq!(steps, 10);
            assert_eq!(saved(t, &ed), start_rows);
        },
    );
}

/// Pointing at a block creates a panel there. A second gesture can reorder that one row.
#[test]
fn spare_to_tab_and_edge_preserves_the_neighbour_and_reorders_in_place() {
    run(
        concat!(
            module_path!(),
            "::spare_to_tab_and_edge_preserves_the_neighbour_and_reorders_in_place"
        ),
        |t| {
            let initial = rows();
            let (ed, mut v) = start(t, &initial);
            click(&mut v, "editor-search");
            v.simulate_input("Rate ticker");
            t.settle();
            for edge in [false, true] {
                let target = rect(&mut v, "editor-block-Orders");
                let to = if edge {
                    point(target.left() + px(25.), target.center().y)
                } else {
                    target.center()
                };
                let from = rect(&mut v, "editor-spare-header.ticker").center();
                transfer(t, &mut v, from, to, "editor-highlight");
                let current = saved(t, &ed);
                let place = PlaceId("header.ticker".into());
                let (BarId::Panel(name), _) = current.find(&place).unwrap() else {
                    panic!("no panel")
                };
                assert_ne!(name, "Buttons");
                assert_eq!(v.debug_bounds("editor-block-Orders").is_some(), edge);
                at(t, &ed, place.as_str());
                click(&mut v, "editor-undo");
                t.settle();
                assert_eq!(saved(t, &ed), initial);
                assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
            }
            let live = at(t, &ed, "trading.live").center();
            let clock = at(t, &ed, "header.clock");
            transfer(
                t,
                &mut v,
                live,
                point(clock.left() + px(1.), clock.center().y),
                "editor-button-caret",
            );
            let moved = saved(t, &ed);
            let row = moved.row(&BarId::Trading).unwrap();
            assert_eq!(row[0].place().as_str(), "trading.live");
            assert_eq!(row[1].place().as_str(), "header.clock");
            click(&mut v, "editor-undo");
            t.settle();
            assert_eq!(saved(t, &ed), initial);
        },
    );
}

/// The selected folded placement highlights More. Pulling it out moves exactly one copy.
#[test]
fn folded_menu_selects_and_carries_only_the_clicked_copy() {
    run(
        concat!(
            module_path!(),
            "::folded_menu_selects_and_carries_only_the_clicked_copy"
        ),
        |t| {
            let mut initial = rows();
            for n in 0..36 {
                moon_core::config::presets::edit::bars::apply(
                    &mut initial,
                    &BarOp::Place {
                        source: Source::Add("header.clock"),
                        row: BarId::Header,
                        index: 3,
                    },
                    n + 96,
                )
                .unwrap();
            }
            let (ed, mut v) = start(t, &initial);
            v.simulate_resize(size(px(1330.), px(910.)));
            t.settle();
            let hidden = ed.read_with(&t.cx, |e, _| {
                initial
                    .row(&BarId::Header)
                    .unwrap()
                    .iter()
                    .find(|item| {
                        item.key() == "header.clock"
                            && e.buttons.painted(item.place().as_str()).is_none()
                    })
                    .unwrap()
                    .place()
                    .clone()
            });
            click(&mut v, "header-more");
            t.settle();
            v.simulate_click(at(t, &ed, hidden.as_str()).center(), Modifiers::none());
            t.settle();
            rect(&mut v, "editor-button-form");
            ed.read_with(&t.cx, |e, _| {
                assert_eq!(e.buttons.selected().as_ref(), Some(&hidden));
                assert!(e.buttons.painted(hidden.as_str()).is_none());
                assert!(e.buttons.highlighted("header"));
            });
            click(&mut v, "header-more");
            t.settle();
            let from = at(t, &ed, hidden.as_str()).center();
            let to = at(t, &ed, "header.clock").center();
            transfer(t, &mut v, from, to, "editor-button-caret");
            let current = saved(t, &ed);
            assert_eq!(current.find(&hidden).unwrap().0, &BarId::Trading);
            assert_eq!(
                current
                    .row(&BarId::Header)
                    .unwrap()
                    .iter()
                    .filter(|item| item.key() == "header.clock")
                    .count(),
                35
            );
            assert!(!ed.read_with(&t.cx, |e, _| e.buttons.highlighted("header")));
            click(&mut v, "editor-undo");
            t.settle();
            assert_eq!(saved(t, &ed), initial);
        },
    );
}

/// A disabled last strip must expose its existing placement, including by keyboard.
#[test]
fn the_last_chart_strip_returns_its_buttons_to_the_shelf() {
    run(
        concat!(
            module_path!(),
            "::the_last_chart_strip_returns_its_buttons_to_the_shelf"
        ),
        |t| {
            let initial = rows();
            let (ed, mut v) = start(t, &initial);
            click(&mut v, "editor-block-ChartTabs");
            t.settle();
            let page = rect(&mut v, "editor-page");
            matrix::reach(&mut v, page, "editor-field-strip");
            forms::switch(&mut v, "editor-field-strip");
            t.settle();
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.record.draft.view().row_state(&BarId::Chart)),
                moon_core::config::presets::edit::spare::RowState::Off,
            );
            click(&mut v, "editor-back");
            click(&mut v, "editor-search");
            v.simulate_input("Chart screen settings");
            t.settle();
            rect(&mut v, "editor-chart-row-off");
            rect(&mut v, "editor-spare-chart.layout");
            v.simulate_keystrokes("tab");
            t.settle();
            v.simulate_keystrokes("enter");
            t.settle();
            let returned = saved(t, &ed);
            assert_eq!(
                returned.find(&PlaceId("chart.layout".into())).unwrap().0,
                &BarId::Trading
            );
            assert!(returned.row(&BarId::Chart).unwrap().is_empty());
            at(t, &ed, "chart.layout");
            click(&mut v, "editor-undo");
            t.settle();
            assert_eq!(saved(t, &ed), initial);
            click(&mut v, "editor-undo");
            t.settle();
            at(t, &ed, "chart.layout");
            assert!(v.debug_bounds("editor-chart-row-off").is_none());
        },
    );
}

/// A custom caption cannot crowd the destination off the end of a read-only menu row.
#[test]
fn a_long_command_in_more_keeps_its_icon_recipient_state_and_tip() {
    use moon_core::config::{
        KeySlot,
        presets::{
            actions::ButtonAction,
            library::{Button, ButtonIcon, OwnBlock},
        },
    };
    run(
        concat!(
            module_path!(),
            "::a_long_command_in_more_keeps_its_icon_recipient_state_and_tip"
        ),
        |t| {
            let mut v = view(t);
            let link = t.backend.update(&mut t.cx, |b, _| {
                b.set_order_size_sel(GROUP, 0);
                std::sync::Arc::make_mut(&mut b.presets.library)
                    .add(OwnBlock::Button(Button {
                        label: Some("W".repeat(64)),
                        icon: Some(ButtonIcon::TrendingUp),
                        action: Some(ButtonAction::Key(KeySlot::OrderSize(0))),
                        ..Default::default()
                    }))
                    .unwrap()
            });
            let mut initial = rows();
            let panel = BarId::Panel("Buttons".into());
            let id = moon_core::config::presets::edit::bars::apply(
                &mut initial,
                &BarOp::Place {
                    source: Source::Button(link),
                    row: panel,
                    index: 0,
                },
                92,
            )
            .unwrap()
            .place
            .unwrap();
            let mut tree = copies::row(&["ChartTabs", "Buttons"]);
            let PresetNode::Split { children, .. } = &mut tree.center else {
                unreachable!()
            };
            let PresetNode::Panel { fixed_px, .. } = &mut children[1].0 else {
                unreachable!()
            };
            *fixed_px = Some(110.);
            let ed = with_entries(
                t,
                PresetMode::Manual,
                tree,
                Sections::from([("bars".into(), json!(&initial))]),
            );
            t.settle();
            let live = |t: &Terminal| {
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP))
            };
            let before = live(t);
            click(&mut v, "button-panel-more");
            t.settle();
            let item = at(t, &ed, id.as_str());
            let face = rect(&mut v, "own-row-pressed");
            let reach = rect(&mut v, "own-row-reach");
            let icon = rect(&mut v, "own-row-icon");
            inside(item, face);
            inside(face, reach);
            inside(face, icon);
            assert!(reach.size.width > px(24.) && reach.left() > icon.right());
            v.update(|_, cx| {
                cx.set_view_render_tracking(true);
                cx.take_view_render_counts();
            });
            v.simulate_mouse_move(reach.center(), None, Modifiers::none());
            v.simulate_frame();
            t.cx.run_until_parked();
            t.cx.executor()
                .advance_clock(std::time::Duration::from_millis(850));
            t.cx.run_until_parked();
            v.simulate_frame();
            v.update(|_, cx| {
                let draws = cx.take_view_render_counts();
                cx.set_view_render_tracking(false);
                assert!(
                    draws
                        .iter()
                        .any(|(name, n)| name.ends_with("::common::TooltipFace") && *n > 0),
                    "missing command tooltip: {draws:?}"
                );
            });
            v.simulate_click(face.center(), Modifiers::none());
            t.settle();
            assert_eq!(ed.read_with(&t.cx, |e, _| e.buttons.selected()), Some(id));
            assert_eq!(saved(t, &ed), initial);
            assert_eq!(live(t), before);
        },
    );
}

/// An unsaved row link is absent from the live group throughout a preview.
#[test]
fn draft_only_chart_commands_have_complete_replay_inputs() {
    use crate::chrome::controls::{ControlHost, Facts, RowControls, refresh::Inputs};
    use moon_core::config::{
        KeySlot,
        presets::{
            actions::ButtonAction,
            library::{Button, OwnBlock},
        },
    };
    run(
        concat!(
            module_path!(),
            "::draft_only_chart_commands_have_complete_replay_inputs"
        ),
        |t| {
            let link = t.backend.update(&mut t.cx, |b, _| {
                std::sync::Arc::make_mut(&mut b.presets.library)
                    .add(OwnBlock::Button(Button {
                        action: Some(ButtonAction::Key(KeySlot::OrderSize(2))),
                        ..Default::default()
                    }))
                    .unwrap()
            });
            let mut initial = rows();
            let id = moon_core::config::presets::edit::bars::apply(
                &mut initial,
                &BarOp::Place {
                    source: Source::Button(link),
                    row: BarId::Chart,
                    index: 0,
                },
                72,
            )
            .unwrap()
            .place
            .unwrap();
            let (ed, _) = start(t, &initial);
            ed.read_with(&t.cx, |e, cx| {
                let mut rows = e.rows(cx);
                rows.editor = Some(e.buttons.clone());
                let item = &rows.row(&BarId::Chart)[0];
                assert_eq!(item.place(), &id);
                let host = ControlHost {
                    window: e.window,
                    group: &e.group,
                    row: &BarId::Chart,
                    host: "ChartTabs",
                    place: id.as_str(),
                    count: None,
                    tab: None,
                };
                assert!(
                    e.backend
                        .read(cx)
                        .bars(&e.group)
                        .link(&BarId::Chart, id.as_str())
                        .is_none()
                );
                let source = RowControls::for_rows(&rows);
                let facts = source.facts(item.key(), &host, &e.backend, cx);
                assert!(matches!(facts, Some(Facts::Button(_))));
                let mut inputs = Inputs::for_chart(&rows);
                inputs.record(item, facts, true);
                assert!(inputs.unchanged(false, std::iter::once((item, host)), &e.backend, cx));
            });
        },
    );
}

/// Missing settings and currency are independent reasons to retain a chip for the original place.
#[test]
fn offline_header_readouts_stay_selectable_in_the_editor() {
    use moon_core::{feed::ExchangeId, venue::CoreVenue};
    run(
        concat!(
            module_path!(),
            "::offline_header_readouts_stay_selectable_in_the_editor"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                for core in 1..=3 {
                    b.session
                        .seed_venue(core, CoreVenue::from_id(ExchangeId::new(core as _)), "");
                    b.session
                        .store_mut()
                        .core_mut(core)
                        .unwrap()
                        .client_settings = None;
                }
            });
            let mut initial = rows();
            moon_core::config::presets::edit::bars::apply(
                &mut initial,
                &BarOp::Place {
                    source: Source::Add(controls::MARKET),
                    row: BarId::Header,
                    index: 3,
                },
                33,
            )
            .unwrap();
            let (ed, mut v) = start(t, &initial);
            for (id, name, key) in [
                (
                    "editor-spare-header.trade_mode",
                    "Emulator or live trading",
                    controls::TRADE_MODE,
                ),
                (
                    "editor-spare-header.market_badge",
                    "Core currency",
                    controls::MARKET,
                ),
            ] {
                assert!(ed.read_with(&t.cx, |e, _| e.buttons.painted(key)).is_none());
                click(&mut v, "editor-search");
                v.simulate_keystrokes("ctrl-a");
                v.simulate_input(name);
                t.settle();
                let page = rect(&mut v, "editor-page");
                matrix::reach(&mut v, page, id);
                click(&mut v, id);
                t.settle();
                assert_eq!(
                    ed.read_with(&t.cx, |e, _| e.buttons.selected()),
                    Some(PlaceId(key.into()))
                );
                click(&mut v, "editor-back");
                t.settle();
            }
            assert_eq!(saved(t, &ed), initial);
        },
    );
}
