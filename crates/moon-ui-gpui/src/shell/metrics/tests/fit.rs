//! Measure the actual row after edits. The preset's stored list alone cannot prove visibility.

use super::*;
use crate::design;

/// Repacking every stored toolbar would change the native fold or the launchers' alignment.
#[test]
fn a_header_only_edit_preserves_the_native_toolbar_and_its_editors() {
    run(
        concat!(
            module_path!(),
            "::a_header_only_edit_preserves_the_native_toolbar_and_its_editors"
        ),
        |t, v| {
            t.backend.update(&mut t.cx, |b, cx| {
                b.edit_lite(GROUP, |cfg| cfg.on = false, cx)
            });
            t.settle();
            let mut rows = t
                .backend
                .read_with(&t.cx, |b, _| b.bars(GROUP).effective.rows.clone());
            let geometry = |v: &mut VisualTestContext| {
                [
                    "toolbar-size-caption",
                    "toolbar-sl",
                    "toolbar-tp",
                    "folded-launchers",
                ]
                .map(|name| v.debug_bounds(name))
            };
            let wide = geometry(v);
            v.simulate_resize(size(px(680.), px(900.)));
            t.settle();
            let narrow = geometry(v);
            assert!(narrow[3].is_some());
            place(
                &mut rows,
                Source::Move(PlaceId("header.clock".into())),
                BarId::Header,
                3,
            );
            install(t, &rows);
            assert_eq!(geometry(v), narrow, "a header edit changed the native fold");
            v.simulate_resize(size(px(1800.), px(900.)));
            t.settle();
            assert_eq!(geometry(v), wide);
            let tp = bounds(v, "toolbar-tp");
            v.simulate_click(tp.center(), Modifiers::none());
            t.settle();
            t.with_shell(|s, _, _| assert!(s.open_metric_popup.as_ref().unwrap().place.is_none()));
            place(
                &mut rows,
                Source::Move(PlaceId("trading.take_profit".into())),
                BarId::Trading,
                0,
            );
            install(t, &rows);
            assert!(v.debug_bounds("toolbar-tp-popover:popup").is_none());
            let strip = bounds(v, "toolbar-size-caption");
            assert!(bounds(v, "toolbar-tp").right() <= strip.left());
        },
    );
}

/// A configured count is a viewport, never an upper bound on the amount an unsilenced key can select.
#[test]
fn short_size_strips_follow_the_key_then_hold_the_clicked_cell() {
    run(
        concat!(
            module_path!(),
            "::short_size_strips_follow_the_key_then_hold_the_clicked_cell"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            for (row, index) in [(BarId::Header, 3), (BarId::Trading, 2)] {
                let mut rows = bars::derive(&|k| k == TP, 2, 0);
                place(
                    &mut rows,
                    Source::Move(PlaceId("trading.size_buttons".into())),
                    row.clone(),
                    index,
                );
                t.backend.update(&mut t.cx, |b, _| {
                    b.layout.lite_silence_by_group.insert(GROUP.into(), false);
                    b.set_order_size_sel(GROUP, 0);
                    b.set_order_size_value(GROUP, 4, 500.);
                    b.set_order_size_value(GROUP, 5, 500.);
                });
                install(t, &rows);
                t.backend.update(&mut t.cx, |b, cx| {
                    use crate::hotkeys::{self, HotkeyAction, KeyAim};
                    assert!(hotkeys::apply(
                        HotkeyAction::OrderSize(5),
                        b,
                        cx,
                        GROUP,
                        crate::shell::own_button::Origin::Key(KeyAim {
                            target: None,
                            active_core: None
                        })
                    ));
                });
                t.settle();
                let strip = bounds(v, "toolbar-size-caption");
                let last = point(strip.right() - px(9.), strip.center().y);
                let mut expected = t
                    .backend
                    .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP).0);
                step(v, last);
                t.settle();
                expected[5] = 600.;
                assert_eq!(
                    t.backend
                        .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP)),
                    (expected, 5),
                    "{row:?} B6"
                );
                let one = t.with_shell(|_, _, cx| {
                    moon_ui::MoonSegmentItem::new("", "600")
                        .density(moon_ui::MoonSegmentDensity::Regular)
                        .fit_width(cx, 34., 104.)
                        .resolved_width()
                });
                double_click(t, v, point(strip.right() - px(one + 9.), strip.center().y));
                t.with_shell(|s, w, cx| {
                    assert_eq!(
                        s.backend.read(cx).write_aligned_order_sizes(GROUP).1,
                        0,
                        "{row:?} B1"
                    );
                    assert_eq!(
                        s.size_edit.as_ref().unwrap().1.index,
                        0,
                        "{row:?} B1 editor"
                    );
                    assert!(s.size_input.read(cx).focus_handle(cx).is_focused(w));
                });
                v.simulate_keystrokes("escape");
                t.settle();
            }
        },
    );
}

/// The last cell must fit every shortcut without changing the allowed zoom on selection.
#[test]
fn header_can_contract_to_the_selected_amount_before_limiting_zoom() {
    run(
        concat!(
            module_path!(),
            "::header_can_contract_to_the_selected_amount_before_limiting_zoom"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let mut rows = bars::derive(&|_| false, 6, 0);
            for id in ["trading.size_buttons", "trading.stop_loss"] {
                place(
                    &mut rows,
                    Source::Move(PlaceId(id.into())),
                    BarId::Header,
                    3,
                );
            }
            t.backend.update(&mut t.cx, |b, _| {
                for i in 0..6 {
                    b.set_order_size_value(GROUP, i, 1200000.);
                }
                b.set_order_size_value(GROUP, 5, 500.);
                b.set_order_size_sel(GROUP, 5);
            });
            install(t, &rows);
            let price = t.with_shell(|s, w, cx| {
                let layout = s.backend.read(cx).bars(GROUP);
                let item = layout
                    .row(&BarId::Header)
                    .iter()
                    .find(|i| i.key() == controls::SIZES)
                    .unwrap();
                crate::chrome::controls::RowControls::default()
                    .fixed_width(
                        item,
                        &BarId::Header,
                        GROUP,
                        w.window_handle(),
                        &s.backend,
                        cx,
                    )
                    .unwrap()
            });
            let single = t.with_shell(|_, _, cx| {
                let widest =
                    moon_core::util::fmt::short(1200000., moon_core::util::fmt::Form::Label);
                moon_ui::MoonSegmentItem::new("", widest)
                    .density(moon_ui::MoonSegmentDensity::Compact)
                    .fit_width(cx, 34., 104.)
                    .resolved_width()
                    .ceil()
            });
            assert_eq!(price, single);
            let strip = (0..35)
                .find_map(|i| {
                    v.simulate_resize(size(px(260. + i as f32 * 8.), px(840.)));
                    t.settle();
                    v.debug_bounds("header-place:trading.size_buttons")
                        .filter(|area| {
                            (area.size.width - px(single)).abs() <= px(1.)
                                && area.left() >= px(0.)
                                && area.right() <= px(260. + i as f32 * 8.)
                        })
                })
                .expect("one-cell header minimum");
            step(v, strip.center());
            t.settle();
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP).0[5]),
                600.
            );
        },
    );
}

/// A flat list loses the divider after TP/S and strands the last launcher on the left.
#[test]
fn edited_sections_keep_their_dividers_and_trailing_launchers() {
    run(
        concat!(
            module_path!(),
            "::edited_sections_keep_their_dividers_and_trailing_launchers"
        ),
        |t, v| {
            let mut rows = bars::derive(
                &|k| matches!(k, TP | "toolbar.settings" | "toolbar.screener"),
                2,
                2,
            );
            place(
                &mut rows,
                Source::Move(PlaceId("trading.take_profit".into())),
                BarId::Trading,
                0,
            );
            place(
                &mut rows,
                Source::Move(PlaceId("trading.sell_buttons".into())),
                BarId::Trading,
                1,
            );
            install(t, &rows);
            let tp = bounds(v, "trade-place:trading.take_profit");
            let sell = bounds(v, "trade-place:trading.sell_buttons");
            let size = bounds(v, "trade-place:trading.size_buttons");
            let sl = bounds(v, "trade-place:trading.stop_loss");
            let first = bounds(v, "trade-place:trading.screener");
            let last = bounds(v, "trade-place:trading.settings");
            let (gap, end) = v.update(|w, cx| {
                (
                    design::ui_px(cx, design::CHROME_GAP),
                    w.viewport_size().width - design::ui_px(cx, design::HEADER_PAD_X),
                )
            });
            assert_eq!(sell.left() - tp.right(), gap);
            assert_eq!(size.left() - sell.right(), gap * 2. + px(1.));
            assert!(first.left() - sl.right() > gap * 2. + px(1.));
            assert!((end - last.right()).abs() <= px(1.));
        },
    );
}

/// Moving a required control to the far end must only displace optional controls.
#[test]
fn the_last_stop_and_size_stay_visible_after_optional_copies_fold() {
    run(
        concat!(
            module_path!(),
            "::the_last_stop_and_size_stay_visible_after_optional_copies_fold"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let mut rows = bars::derive(&|k| k == TP, 6, 0);
            for _ in 0..15 {
                place(
                    &mut rows,
                    Source::Duplicate(PlaceId("trading.take_profit".into())),
                    BarId::Trading,
                    0,
                );
            }
            place(
                &mut rows,
                Source::Move(PlaceId("trading.size_buttons".into())),
                BarId::Trading,
                17,
            );
            install(t, &rows);
            v.simulate_resize(size(px(GROUP_WINDOW_MIN_W), px(GROUP_WINDOW_MIN_H)));
            for zoom in [1., 2.] {
                v.update(|w, app| {
                    moon_ui::MoonTheme::install_config(
                        crate::startup::moon_theme_config_for_presentation(
                            UiThemeMode::Light,
                            zoom,
                        ),
                        app,
                    );
                    w.set_content_zoom(zoom, app);
                });
                for language in Language::ALL {
                    rust_i18n::set_locale(language.code());
                    t.settle();
                    let stop = bounds(v, "toolbar-sl");
                    let sizes = bounds(v, "toolbar-size-caption");
                    let more = bounds(v, "trading-overflow");
                    let right = v.update(|w, _| w.viewport_size().width);
                    assert!(stop.right() <= sizes.left() && sizes.right() <= more.left());
                    assert!(stop.left() >= px(0.) && more.right() <= right);
                }
            }
        },
    );
}

/// A starved strip must retain B6's address for selection, scrolling and inline editing.
#[test]
fn a_shortened_strip_keeps_the_selected_size_and_its_real_index() {
    run(
        concat!(
            module_path!(),
            "::a_shortened_strip_keeps_the_selected_size_and_its_real_index"
        ),
        |t, v| {
            let mut rows = bars::derive(&|k| k == TP, 6, 0);
            place(
                &mut rows,
                Source::Move(PlaceId("trading.size_buttons".into())),
                BarId::Trading,
                2,
            );
            t.backend.update(&mut t.cx, |b, _| {
                b.set_order_size_sel(GROUP, 5);
                b.set_order_size_value(GROUP, 5, 500.);
            });
            install(t, &rows);
            v.simulate_resize(size(px(300.), px(820.)));
            t.settle();
            let strip = bounds(v, "toolbar-size-caption");
            let more = bounds(v, "trading-overflow");
            assert!(
                strip.left() >= bounds(v, "toolbar-sl").right() && strip.right() <= more.left()
            );
            let at = point(strip.right() - px(12.), strip.center().y);
            let before = t
                .backend
                .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP));
            step(v, at);
            t.settle();
            let mut expected = before.0;
            expected[5] = 600.;
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP)),
                (expected, 5)
            );
            double_click(t, v, at);
            v.simulate_input("37");
            t.settle();
            expected[5] = 37.;
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP)),
                (expected, 5)
            );
        },
    );
}

/// Measure raw labels with MoonUI, independently of the visible addresses selected by the row.
pub(super) fn compact_width(t: &mut Terminal, count: usize) -> f32 {
    t.with_shell(|s, _, cx| {
        let values = s.backend.read(cx).write_aligned_order_sizes(GROUP).0;
        values[..count]
            .iter()
            .map(|&amount| {
                let text = moon_core::util::fmt::short(amount, moon_core::util::fmt::Form::Label);
                moon_ui::MoonSegmentItem::new("", text)
                    .density(moon_ui::MoonSegmentDensity::Compact)
                    .fit_width(cx, 34., 104.)
                    .resolved_width()
            })
            .sum()
    })
}

/// Fit just B1, B2 and B6 with a wider B5 available. Neither the first click nor
/// the unselected wide value may change the second click target.
fn shortened_click(t: &mut Terminal, v: &mut VisualTestContext, column: usize, placed: bool) {
    let mut rows = bars::derive(&|k| k == TP, 6, 0);
    if placed {
        place(
            &mut rows,
            Source::Move(PlaceId("trading.size_buttons".into())),
            BarId::Trading,
            2,
        );
    }
    let mut values = [50., 100., 250., 25., 1234., 7.];
    t.backend.update(&mut t.cx, |b, _| {
        for (i, value) in values.iter().copied().enumerate() {
            b.set_order_size_value(GROUP, i, value);
        }
        b.set_order_size_sel(GROUP, 5);
    });
    install(t, &rows);
    let [a, b, d, e] = [1, 2, 4, 5].map(|n| compact_width(t, n));
    let three = b + e - d;
    assert!(
        e - d > a,
        "the last cell must reserve room for the wider B5"
    );
    let start = three + v.update(|_, cx| 2. * design::ui_value(cx, design::HEADER_PAD_X));
    // Let each renderer choose its own remaining controls, with no caption in these three cells.
    let strip = (0..24)
        .find_map(|step| {
            v.simulate_resize(size(px(start + step as f32 * 12.), px(820.)));
            t.settle();
            v.debug_bounds("toolbar-size-caption")
                .filter(|bounds| (bounds.size.width - px(three)).abs() <= px(1.))
        })
        .expect("a three-cell size strip");
    let prefix = [0., a, b, three];
    let center = (prefix[column] + prefix[column + 1]) / 2.;
    let at = point(strip.left() + px(center), strip.center().y);
    double_click(t, v, at);
    let expected = column;
    t.with_shell(|s, w, cx| {
        assert_eq!(
            s.backend.read(cx).write_aligned_order_sizes(GROUP).1,
            expected
        );
        assert_eq!(s.size_edit.as_ref().unwrap().1.index, expected);
        assert!(s.size_input.read(cx).focus_handle(cx).is_focused(w));
    });
    v.simulate_input("37");
    t.settle();
    values[expected] = 37.;
    assert_eq!(
        t.backend
            .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP)),
        (values, expected)
    );
}

/// Starting with B5 must not let a two-cell copy take over between two clicks on B1.
/// With equal counts the later placement owns the reserved space.
#[test]
fn a_shorter_copy_cannot_replace_the_clicked_strip_between_presses() {
    run(
        concat!(
            module_path!(),
            "::a_shorter_copy_cannot_replace_the_clicked_strip_between_presses"
        ),
        |t, v| {
            let mut rows = bars::derive(&|_| false, 6, 0);
            let original = PlaceId("trading.size_buttons".into());
            let copy = place(
                &mut rows,
                Source::Duplicate(original.clone()),
                BarId::Trading,
                2,
            );
            let count = |n| BarOp::SetCount {
                place: copy.clone(),
                count: n,
            };
            edit::apply(&mut rows, &count(2), 0).unwrap();
            t.backend.update(&mut t.cx, |b, _| {
                b.set_order_size_value(GROUP, 1, 1234.);
                b.set_order_size_sel(GROUP, 4);
            });
            install(t, &rows);
            let full = compact_width(t, 6);
            let strip = (0..24)
                .find_map(|step| {
                    v.simulate_resize(size(px(full + step as f32 * 10.), px(820.)));
                    t.settle();
                    let area = v.debug_bounds("trade-place:trading.size_buttons")?;
                    (v.debug_bounds("trading-overflow").is_some()
                        && (area.size.width - px(full)).abs() <= px(1.))
                    .then_some(area)
                })
                .expect("only the six-cell strip should fit");
            let at = point(strip.left() + px(12.), strip.center().y);
            double_click(t, v, at);
            t.with_shell(|s, w, cx| {
                assert_eq!(s.backend.read(cx).write_aligned_order_sizes(GROUP).1, 0);
                let cell = &s.size_edit.as_ref().expect("B1 editor").1;
                assert_eq!(cell.index, 0);
                assert_eq!(cell.place.as_ref().unwrap().id(), &original);
                assert!(s.size_input.read(cx).focus_handle(cx).is_focused(w));
            });
            v.simulate_keystrokes("enter");
            edit::apply(&mut rows, &count(6), 0).unwrap();
            install(t, &rows);
            assert!(v.debug_bounds("trade-place:trading.size_buttons").is_none());
            assert!(v.debug_bounds("toolbar-size-caption").is_some());
        },
    );
}

/// B1 remains under the pointer after its selection.
#[test]
fn a_double_click_on_the_first_visible_cell_edits_that_same_size() {
    run(
        concat!(
            module_path!(),
            "::a_double_click_on_the_first_visible_cell_edits_that_same_size"
        ),
        |t, v| shortened_click(t, v, 0, true),
    );
}

/// Editing B2 must leave the replaced last slot alone.
#[test]
fn a_double_click_on_the_middle_visible_cell_edits_that_same_size() {
    run(
        concat!(
            module_path!(),
            "::a_double_click_on_the_middle_visible_cell_edits_that_same_size"
        ),
        |t, v| shortened_click(t, v, 1, true),
    );
}

/// Native and placed strips keep B1 at the same address during a double click.
#[test]
fn native_shortening_keeps_the_first_visible_cell_under_both_clicks() {
    run(
        concat!(
            module_path!(),
            "::native_shortening_keeps_the_first_visible_cell_under_both_clicks"
        ),
        |t, v| shortened_click(t, v, 0, false),
    );
}

/// A selection within the visible range cannot shift the native strip by one cell.
#[test]
fn native_shortening_keeps_the_middle_visible_cell_under_both_clicks() {
    run(
        concat!(
            module_path!(),
            "::native_shortening_keeps_the_middle_visible_cell_under_both_clicks"
        ),
        |t, v| shortened_click(t, v, 1, false),
    );
}

/// Once a whole sell strip folds there is room for the original size caption again.
#[test]
fn freed_overflow_space_restores_the_size_caption() {
    run(
        concat!(
            module_path!(),
            "::freed_overflow_space_restores_the_size_caption"
        ),
        |t, v| {
            let mut rows = bars::derive(&|_| false, 1, 6);
            place(
                &mut rows,
                Source::Move(PlaceId("trading.stop_loss".into())),
                BarId::Trading,
                0,
            );
            install(t, &rows);
            let full = bounds(v, "toolbar-size-caption");
            v.simulate_resize(size(full.right() + px(60.), px(820.)));
            t.settle();
            let restored = bounds(v, "toolbar-size-caption");
            assert!(v.debug_bounds("toolbar-sell-caption").is_none());
            assert!(restored.right() <= bounds(v, "trading-overflow").left());
            assert_eq!(restored.size.width, full.size.width);
        },
    );
}

/// A wheel event on the shorter copy must step its own last cell in the private generation.
/// A move before repaint invalidates the old hitbox even if the destination core is unchanged.
#[test]
fn wheel_on_a_duplicate_steps_the_displayed_slot_and_rejects_a_moved_copy() {
    use moon_core::feed::ClientSettingsEdit;
    run(
        concat!(
            module_path!(),
            "::wheel_on_a_duplicate_steps_the_displayed_slot_and_rejects_a_moved_copy"
        ),
        |t, v| {
            t.backend.update(&mut t.cx, |b, _| {
                b.set_order_size_value(GROUP, 1, 100.);
                b.set_core_own_trade(1, true);
                // Start on B1 so the short copy presents B2 at its right edge.
                b.set_order_size_sel(GROUP, 0);
                b.set_order_size_value(GROUP, 1, 230.);
                assert!(b.edit_group_exit(
                    GROUP,
                    ClientSettingsEdit::SetFixedSellPct { slot: 2, pct: 3. }
                ));
            });
            for (id, selector, sell) in [
                ("trading.size_buttons", "toolbar-size-caption", false),
                ("trading.sell_buttons", "toolbar-sell-caption", true),
            ] {
                let mut rows = bars::derive(&|_| false, 4, 4);
                let copy = place(
                    &mut rows,
                    Source::Duplicate(PlaceId(id.into())),
                    BarId::Trading,
                    3,
                );
                edit::apply(
                    &mut rows,
                    &BarOp::SetCount {
                        place: copy.clone(),
                        count: 2,
                    },
                    0,
                )
                .unwrap();
                install(t, &rows);
                let values = |t: &Terminal| {
                    t.backend.read_with(&t.cx, |b, _| {
                        (
                            b.write_aligned_order_sizes(GROUP).0,
                            b.write_aligned_group_exit(GROUP).fixed_sell_pcts,
                            b.effective_order_size_state(GROUP, None).0,
                            b.effective_group_exit(GROUP, None).0,
                        )
                    })
                };
                let mut expected = values(t);
                if sell {
                    expected.1[1] = 3.5;
                } else {
                    expected.0[1] = 300.;
                }
                let cell = |v: &mut VisualTestContext| {
                    let strip = bounds(v, selector);
                    point(strip.right() - px(12.), strip.center().y)
                };
                let at = cell(v);
                step(v, at);
                t.settle();
                assert_eq!(values(t), expected);
                let at = cell(v);
                place(&mut rows, Source::Move(copy), BarId::Trading, 0);
                t.backend.update(&mut t.cx, |b, cx| {
                    assert!(b.install_bars(GROUP, PresetMode::Manual, Some(rows), cx));
                });
                step(v, at);
                t.settle();
                assert_eq!(values(t), expected);
            }
        },
    );
}
