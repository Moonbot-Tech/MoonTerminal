//! Shortcuts must still find their controller after its field changes rows.

use super::*;
use crate::chrome::lite::{LiteControl, LiteView};
use moon_core::config::presets::sections::{blocks::CoinRef, chart_tabs::TabKind};

/// Exercise the same reveal mask as a switch to a more complete preset.
fn show_clock(v: &mut VisualTestContext) {
    v.update(|window, app| {
        crate::chrome::lite::start_reveal_mask(
            LiteControl::Clock.bit(),
            window.window_handle(),
            app,
        );
    });
}

/// A short native header would have hidden the clock. The flash must reveal the
/// actual trading position and leave the header untouched.
#[test]
fn show_uses_the_moved_clock_even_when_the_legacy_header_cannot_fit_it() {
    run(
        concat!(
            module_path!(),
            "::show_uses_the_moved_clock_even_when_the_legacy_header_cannot_fit_it"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let mut rows = bars::derive(&|_| true, 6, 6);
            let clock = place(
                &mut rows,
                Source::Move(PlaceId("header.clock".into())),
                BarId::Trading,
                0,
            );
            v.simulate_resize(size(px(720.), px(900.)));
            install(t, &rows);
            show_clock(v);
            t.settle();
            t.with_shell(|s, w, cx| {
                let lite = LiteView::resolve(s.backend.read(cx), GROUP, w.window_handle(), cx);
                assert!(lite.flashing(LiteControl::Clock));
            });
            assert!(painted(t, v, &BarId::Header, &clock).is_none());
            assert!(painted(t, v, &BarId::Trading, &clock).is_some());
        },
    );
}

/// A chart search with no chart and a launcher behind a closed More are configured
/// but have no painted button. Direction, ordinal and the final Done must agree.
#[test]
fn the_tour_walks_only_painted_targets_in_both_directions() {
    use crate::tour::{self, TourTarget};
    run(
        concat!(
            module_path!(),
            "::the_tour_walks_only_painted_targets_in_both_directions"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            v.simulate_resize(size(px(1240.), px(860.)));
            copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["Orders"]),
                Default::default(),
            );
            let mut rows = bars::derive(&|key| key == LiteControl::ChartCoinSearch.key(), 3, 0);
            for _ in 0..28 {
                append(&mut rows, &BarId::Header, "header.clock");
            }
            let hidden = append(&mut rows, &BarId::Header, LiteControl::Live.key());
            install(t, &rows);
            bounds(v, "header-more");
            assert!(painted(t, v, &BarId::Header, &hidden).is_none());
            assert!(t.backend.read_with(&t.cx, |b, _| {
                b.bars(GROUP).shows(LiteControl::ChartCoinSearch)
            }));
            v.update(|w, c| tour::start(&t.backend, w, c));
            t.settle();
            let mode = TourTarget::Lite(LiteControl::WorkspaceMode);
            let sizes = TourTarget::Lite(LiteControl::SizeButtons);
            for (target, progress, button) in [
                (TourTarget::Presets, "tour-progress-1-4", "tour-next"),
                (mode, "tour-progress-2-4", "tour-next"),
                (sizes, "tour-progress-3-4", "tour-back"),
                (mode, "tour-progress-2-4", "tour-next"),
                (sizes, "tour-progress-3-4", "tour-next"),
                (TourTarget::StopLoss, "tour-progress-4-4", "tour-next"),
            ] {
                let actual = v.update(|w, c| tour::hold_in(w.window_handle(), c).unwrap().target);
                assert_eq!(actual, target);
                bounds(v, progress);
                let at = bounds(v, button).center();
                v.simulate_mouse_move(at, None, Modifiers::none());
                v.simulate_click(at, Modifiers::none());
                t.settle();
            }
            assert!(v.update(|w, c| tour::hold_in(w.window_handle(), c).is_none()));
            assert!(painted(t, v, &BarId::Header, &hidden).is_none());
        },
    );
}

/// The injected reveal mask should light the actual host, including each closed overflow button.
/// No forced redraw is allowed between the request and measuring the observed highlight.
#[test]
fn show_points_to_a_moved_clock_in_a_chart_or_a_button_panel() {
    run(
        concat!(
            module_path!(),
            "::show_points_to_a_moved_clock_in_a_chart_or_a_button_panel"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            seed(t);
            for folded in [false, true] {
                v.simulate_resize(size(px(if folded { 1180. } else { 2300. }), px(900.)));
                dock(t, PresetMode::Manual, if folded { 110. } else { 500. });
                for (row, more) in [
                    (BarId::Chart, "chart-more"),
                    (BarId::Panel(PANEL.into()), "button-panel-more"),
                ] {
                    let mut rows = empty();
                    if folded {
                        for _ in 0..5 {
                            append(&mut rows, &row, controls::SELLS);
                        }
                    }
                    let id = append(&mut rows, &row, "header.clock");
                    install(t, &rows);
                    let face = painted(t, v, &row, &id);
                    assert_eq!(face.is_none(), folded);
                    let target = face.unwrap_or_else(|| bounds(v, more));
                    show_clock(v);
                    t.cx.run_until_parked();
                    v.simulate_frame();
                    let ring = bounds(v, "lite-reveal-ring");
                    assert!(
                        ring.contains(&target.center()),
                        "{row:?} {target:?} {ring:?}"
                    );
                    assert!(v.debug_bounds("header-place:header.clock").is_none());
                }
            }
        },
    );
}

/// Required sizes must remain usable when the header has room for only one strip.
/// A selection changes the highlighted cell, never which placement the row reserves.
#[test]
fn the_header_reserves_the_largest_strip_and_the_later_tie() {
    run(
        concat!(
            module_path!(),
            "::the_header_reserves_the_largest_strip_and_the_later_tie"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let mut rows = empty();
            for _ in 0..6 {
                append(&mut rows, &BarId::Header, controls::SELLS);
            }
            let short = append(&mut rows, &BarId::Header, controls::SIZES);
            let full = append(&mut rows, &BarId::Header, controls::SIZES);
            let last = append(&mut rows, &BarId::Header, controls::SIZES);
            let count = |place: &PlaceId, count| BarOp::SetCount {
                place: place.clone(),
                count,
            };
            edit::apply(&mut rows, &count(&short, 2), 0).unwrap();
            edit::apply(&mut rows, &count(&last, 3), 0).unwrap();
            v.simulate_resize(size(px(1040.), px(900.)));
            t.backend
                .update(&mut t.cx, |b, _| b.set_order_size_sel(GROUP, 4));
            install(t, &rows);
            assert!(v.debug_bounds("header-more").is_some());
            assert!(painted(t, v, &BarId::Header, &short).is_none());
            assert!(painted(t, v, &BarId::Header, &last).is_none());
            let strip = painted(t, v, &BarId::Header, &full).expect("six visible cells");
            let first = strip.right() - px(super::super::fit::compact_width(t, 6)) + px(8.);
            double_click(t, v, point(first, strip.center().y));
            t.with_shell(|s, w, cx| {
                let cell = &s.size_edit.as_ref().expect("B1 editor").1;
                assert_eq!(cell.index, 0);
                assert_eq!(cell.place.as_ref().unwrap().id(), &full);
                assert!(s.size_input.read(cx).focus_handle(cx).is_focused(w));
            });
            v.simulate_keystrokes("enter");
            edit::apply(&mut rows, &count(&last, 6), 0).unwrap();
            install(t, &rows);
            assert!(painted(t, v, &BarId::Header, &full).is_none());
            assert!(painted(t, v, &BarId::Header, &last).is_some());
        },
    );
}

/// The plus sign borrows the chart's original editor even if the preset only lists the
/// search field in the header. Picking a coin must leave Main and the saved layout intact.
#[test]
fn plus_opens_a_custom_tab_when_search_lives_in_the_header() {
    run(
        concat!(
            module_path!(),
            "::plus_opens_a_custom_tab_when_search_lives_in_the_header"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            seed(t);
            dock(t, PresetMode::Manual, 500.);
            let mut rows = bars::derive(&|key| key == "chart.coin_search", 6, 0);
            let header = rows.row(&BarId::Header).unwrap().len() - 1;
            let moved = place(
                &mut rows,
                Source::Move(PlaceId("chart.coin_search".into())),
                BarId::Header,
                header,
            );
            t.backend
                .update(&mut t.cx, |b, _| b.push_recent_coin(1, "XBETAUSDT"));
            install(t, &rows);
            assert!(painted(t, v, &BarId::Header, &moved).is_some());
            assert!(painted(t, v, &BarId::Chart, &moved).is_none());
            let plus = bounds(v, "moon-tab:1");
            v.simulate_click(plus.center(), Modifiers::none());
            t.settle();
            let list = bounds(v, "chart-coin-list");
            let hit = bounds(v, "coin-row").center();
            assert!(list.contains(&hit));
            v.simulate_click(hit, Modifiers::none());
            t.settle();
            assert!(v.debug_bounds("chart-coin-list").is_none());
            assert!(painted(t, v, &BarId::Header, &moved).is_some());
            assert!(painted(t, v, &BarId::Chart, &moved).is_none());
            t.backend.read_with(&t.cx, |b, cx| {
                assert_eq!(b.stored_bars(GROUP, PresetMode::Manual), Some(&rows));
                let chart = b.preset_charts[GROUP].named(CHART).unwrap();
                // tab_views includes the active stack twice for its preference pass.
                // The live kinds and bindings identify actual tabs without that repetition.
                let chart = chart.read(cx);
                assert_eq!(chart.preset_kinds(cx), [TabKind::Main, TabKind::Custom]);
                let block = crate::chart_tabs::blocks::chart(b, GROUP, CHART).unwrap();
                assert_eq!(block.tabs.len(), 2);
                assert_eq!(block.tabs[0].kind, TabKind::Main);
                assert_eq!(block.tabs[0].coin, CoinRef::Fixed(SYMBOL.into()));
                assert_eq!(block.tabs[1].kind, TabKind::Custom);
                assert_eq!(block.shown.as_ref(), Some(&block.tabs[1].id));
                let numbers = chart.preset_numbers(cx);
                assert_eq!(numbers.len(), 2);
                assert_eq!(numbers.get(&block.tabs[0].id), Some(&0));
                assert_eq!(numbers.get(&block.tabs[1].id), block.tabs[1].set.as_ref());
                let mut sets = b.chart_specs.iter().filter_map(|s| s.custom_coins.as_ref());
                assert_eq!(sets.next(), Some(&vec![(1, "XBETAUSDT".into())]));
                assert!(sets.next().is_none());
            });
        },
    );
}

/// Leave too little room for the original tab reservation, an input and the overflow button.
#[test]
fn new_tab_keeps_its_focused_market_input_out_of_closed_more() {
    run(
        concat!(
            module_path!(),
            "::new_tab_keeps_its_focused_market_input_out_of_closed_more"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            seed(t);
            v.simulate_resize(size(px(1040.), px(900.)));
            dock(t, PresetMode::Manual, 845.);
            let mut rows = empty();
            for _ in 0..4 {
                append(&mut rows, &BarId::Chart, controls::SELLS);
            }
            t.backend
                .update(&mut t.cx, |b, _| b.push_recent_coin(1, "XBETAUSDT"));
            install(t, &rows);
            let plus = bounds(v, "moon-tab:1");
            assert!(v.debug_bounds("coin-field").is_none());
            bounds(v, "chart-more");
            v.simulate_click(plus.center(), Modifiers::none());
            t.settle();
            // Exercise the fixed field under pressure, then return to the opening width.
            // The seeded catalogue supplies recents only. Typing hides them and clearing
            // the query must bring back the same selectable market.
            for width in [285., 1040.] {
                v.simulate_resize(size(px(width), px(900.)));
                t.settle();
                let field = bounds(v, "coin-field");
                let more = bounds(v, "chart-more");
                assert!(
                    field.size.width >= px(60.)
                        && more.right() <= field.left()
                        && field.right() <= px(width),
                    "{field:?} {more:?}"
                );
                assert!(v.debug_bounds("placed-controls").is_none());
            }
            bounds(v, "coin-row");
            v.simulate_input("x");
            t.settle();
            bounds(v, "chart-coin-list");
            assert!(v.debug_bounds("coin-row").is_none());
            v.simulate_keystrokes("backspace");
            t.settle();
            let hit = bounds(v, "coin-row");
            assert!(bounds(v, "chart-coin-list").contains(&hit.center()));
            v.simulate_click(hit.center(), Modifiers::none());
            t.settle();
            assert!(v.debug_bounds("coin-field").is_none());
            t.backend.read_with(&t.cx, |b, cx| {
                let chart = b.preset_charts[GROUP].named(CHART).unwrap();
                assert_eq!(
                    chart.read(cx).preset_kinds(cx),
                    [TabKind::Main, TabKind::Custom]
                );
                let block = crate::chart_tabs::blocks::chart(b, GROUP, CHART).unwrap();
                assert_eq!(block.shown.as_ref(), Some(&block.tabs[1].id));
                assert_eq!(block.tabs[1].coin, CoinRef::Stack);
                let mut sets = b.chart_specs.iter().filter_map(|s| s.custom_coins.as_ref());
                assert_eq!(sets.next(), Some(&vec![(1, "XBETAUSDT".into())]));
                assert!(sets.next().is_none());
                assert_eq!(b.stored_bars(GROUP, PresetMode::Manual), Some(&rows));
            });
        },
    );
}

/// Redundant places can yield, but even a heavily overfilled row keeps every mandatory action.
#[test]
fn duplicated_required_controls_keep_one_visible_copy_per_key() {
    run(
        concat!(
            module_path!(),
            "::duplicated_required_controls_keep_one_visible_copy_per_key"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            seed(t);
            v.simulate_resize(size(px(1040.), px(920.)));
            for row in [BarId::Trading, BarId::Header] {
                let mut rows = empty();
                for _ in 0..6 {
                    append(&mut rows, &row, controls::SELLS);
                }
                for key in controls::REQUIRED {
                    let first = rows
                        .items()
                        .find(|(_, i)| i.key() == key)
                        .unwrap()
                        .1
                        .place()
                        .clone();
                    let end = rows.row(&row).unwrap().len()
                        - usize::from(row == BarId::Header)
                        - usize::from(rows.find(&first).unwrap().0 == &row);
                    place(&mut rows, Source::Move(first.clone()), row.clone(), end);
                    // Place the redundant copy after an oversized optional prefix.
                    let end = rows.row(&row).unwrap().len() - usize::from(row == BarId::Header);
                    let copy = place(&mut rows, Source::Duplicate(first), row.clone(), end);
                    if key == controls::SIZES {
                        edit::apply(
                            &mut rows,
                            &BarOp::SetCount {
                                place: copy,
                                count: 2,
                            },
                            0,
                        )
                        .unwrap();
                    }
                }
                install(t, &rows);
                for key in controls::REQUIRED {
                    let items: Vec<_> = rows
                        .row(&row)
                        .unwrap()
                        .iter()
                        .filter(|item| item.key() == key)
                        .collect();
                    assert_eq!(items.len(), 2);
                    let visible: Vec<_> = items
                        .into_iter()
                        .filter(|i| painted(t, v, &row, i.place()).is_some())
                        .collect();
                    assert_eq!(visible.len(), 1, "{row:?} {key}");
                    if key == controls::SIZES {
                        assert_eq!(visible[0].count(), Some(6));
                    }
                }
            }
        },
    );
}

/// Shell-only paints replay the chart panel. Covering its tab must actually remove the step.
#[test]
fn the_tour_keeps_cached_chart_search_until_its_real_tab_is_covered() {
    use crate::tour::{self, TourTarget};
    run(
        concat!(
            module_path!(),
            "::the_tour_keeps_cached_chart_search_until_its_real_tab_is_covered"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            seed(t);
            let mut tree = copies::row(&[CHART, PANEL]);
            let PresetNode::Split { children, .. } = &mut tree.center else {
                unreachable!()
            };
            children[0].0 = PresetNode::Tabs {
                panels: vec![CHART.into(), "Orders".into()],
                active: Some(CHART.into()),
            };
            let mut blocks = copies::charts(PresetMode::Manual);
            blocks.entries.retain(|name, _| name == CHART);
            copies::choose(t, PresetMode::Manual, &tree, blocks);
            let mut rows = empty();
            append(&mut rows, &BarId::Chart, LiteControl::ChartCoinSearch.key());
            install(t, &rows);
            bounds(v, "coin-field");
            v.update(|w, c| tour::start(&t.backend, w, c));
            t.settle();
            for _ in 0..2 {
                let at = bounds(v, "tour-next").center();
                v.simulate_click(at, Modifiers::none());
                t.settle();
            }
            let current = |v: &mut VisualTestContext| v.update(|w, c| tour::tests::anchor(w, c));
            let expected = current(v);
            assert!(expected.0.is_some());
            assert_eq!(expected.1, (3, 5));
            assert_eq!(
                v.update(|w, c| tour::hold_in(w.window_handle(), c).unwrap().target),
                TourTarget::Lite(LiteControl::ChartCoinSearch)
            );
            v.update(|_, c| {
                c.set_view_render_tracking(true);
                c.take_view_render_counts();
            });
            for _ in 0..4 {
                t.with_shell(|_, _, cx| cx.notify());
                v.update(|w, c| w.draw(c).clear());
                assert_eq!(current(v), expected, "a cached face lost its tour popup");
            }
            v.update(|_, cx| {
                let draws = cx.take_view_render_counts();
                cx.set_view_render_tracking(false);
                assert!(
                    !draws
                        .iter()
                        .any(|(name, n)| name.ends_with("chart_tabs::ChartTabs") && *n > 0),
                    "a cached chart was forced awake: {draws:?}"
                );
            });
            let at = bounds(v, "tour-back").center();
            v.simulate_click(at, Modifiers::none());
            t.settle();
            assert_eq!(current(v).1, (2, 5));
            assert!(t.activate_panel("Orders"));
            t.settle();
            assert_eq!(
                current(v).1,
                (2, 4),
                "a covered chart left a stale tour target"
            );
            v.update(tour::close);
        },
    );
}

/// A repaint appends the first chart's new face after its neighbour's cached one.
/// Keep the anchor through that frame and only hand it off when its tab disappears.
#[test]
fn the_tour_keeps_the_same_chart_when_only_that_strip_repaints() {
    use crate::tour::{self, TourTarget};
    run(
        concat!(
            module_path!(),
            "::the_tour_keeps_the_same_chart_when_only_that_strip_repaints"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            seed(t);
            v.simulate_resize(size(px(2400.), px(900.)));
            let mut tree = copies::row(&[CHART, "ChartTabs~copy"]);
            let PresetNode::Split { children, .. } = &mut tree.center else {
                unreachable!()
            };
            children[0].0 = PresetNode::Tabs {
                panels: vec![CHART.into(), "Orders".into()],
                active: Some(CHART.into()),
            };
            children[1].0 = PresetNode::Tabs {
                panels: vec!["ChartTabs~copy".into(), PANEL.into()],
                active: Some("ChartTabs~copy".into()),
            };
            copies::choose(
                t,
                PresetMode::Manual,
                &tree,
                copies::charts(PresetMode::Manual),
            );
            let mut rows = empty();
            append(&mut rows, &BarId::Chart, LiteControl::ChartCoinSearch.key());
            install(t, &rows);
            let first = t.backend.read_with(&t.cx, |b, _| {
                let hosts = &b.preset_charts[GROUP];
                assert_eq!(hosts.live().filter(|(_, s)| s.visible).count(), 2);
                hosts.named(CHART).expect("left chart")
            });
            v.update(|w, c| tour::start(&t.backend, w, c));
            t.settle();
            for _ in 0..2 {
                let at = bounds(v, "tour-next").center();
                v.simulate_click(at, Modifiers::none());
                t.settle();
            }
            let anchor = |v: &mut VisualTestContext| {
                v.update(|w, c| {
                    assert_eq!(
                        tour::hold_in(w.window_handle(), c).unwrap().target,
                        TourTarget::Lite(LiteControl::ChartCoinSearch)
                    );
                    let (rect, progress) = tour::tests::anchor(w, c);
                    assert_eq!(progress, (3, 5));
                    rect.expect("chart search")
                })
            };
            let left = anchor(v);
            assert!(left.center().x < px(1200.), "{left:?}");
            v.update(|_, c| {
                c.set_view_render_tracking(true);
                c.take_view_render_counts();
            });
            for _ in 0..3 {
                first.update(&mut t.cx, |_, cx| cx.notify());
                v.update(|w, c| w.draw(c).clear());
                let charts = v.update(|_, cx| {
                    cx.take_view_render_counts()
                        .into_iter()
                        .filter(|(name, _)| name.ends_with("chart_tabs::ChartTabs"))
                        .map(|(_, n)| n)
                        .sum::<u64>()
                });
                assert_eq!(charts, 1, "the second strip must replay from cache");
                assert_eq!(anchor(v), left, "the popup followed paint order");
            }
            v.update(|_, c| c.set_view_render_tracking(false));
            assert!(t.activate_panel("Orders"));
            t.settle();
            let right = anchor(v);
            assert!(right.center().x > px(1200.), "{right:?}");
            assert!(t.activate_panel(CHART));
            t.settle();
            assert_eq!(
                anchor(v),
                right,
                "the returning left strip took over a live step"
            );
            v.update(tour::close);
        },
    );
}

/// All mounted panel members join the tour before any one of them becomes the held step.
#[test]
fn the_tour_reaches_each_visible_launcher_in_a_button_panel() {
    use crate::tour::{self, TourTarget};
    run(
        concat!(
            module_path!(),
            "::the_tour_reaches_each_visible_launcher_in_a_button_panel"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            seed(t);
            dock(t, PresetMode::Manual, 650.);
            let mut rows = empty();
            let panel = BarId::Panel(PANEL.into());
            let strategies = append(&mut rows, &panel, LiteControl::Strategies.key());
            let settings = append(&mut rows, &panel, LiteControl::Settings.key());
            install(t, &rows);
            let expected = [
                painted(t, v, &panel, &strategies).unwrap(),
                painted(t, v, &panel, &settings).unwrap(),
            ];
            v.update(|w, c| tour::start(&t.backend, w, c));
            t.settle();
            for i in 1..=6 {
                let (anchor, progress) = v.update(|w, c| tour::tests::anchor(w, c));
                assert_eq!(progress, (i, 6));
                if i >= 5 {
                    let key = [LiteControl::Strategies, LiteControl::Settings][i - 5];
                    assert_eq!(
                        v.update(|w, c| tour::hold_in(w.window_handle(), c).unwrap().target),
                        TourTarget::Lite(key)
                    );
                    assert!(anchor.unwrap().contains(&expected[i - 5].center()));
                }
                let at = bounds(v, "tour-next").center();
                v.simulate_click(at, Modifiers::none());
                t.settle();
            }
            assert!(v.update(|w, c| tour::hold_in(w.window_handle(), c).is_none()));
        },
    );
}
