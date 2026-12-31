//! A replayed chart or panel is a visible host. A forced refresh would conceal missed notices.

use super::*;

mod cut;
use moon_core_settings::{SharedConfig, core_config_from_proto};

/// One action with the same authority in all four real hosts. The immediate before and
/// after clicks protect against passing because of a dead or misplaced trigger.
#[test]
fn editing_blocks_every_live_copy_and_releases_all_four_rows() {
    run(
        concat!(
            module_path!(),
            "::editing_blocks_every_live_copy_and_releases_all_four_rows"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            seed(t);
            dock(t, PresetMode::Manual, 500.);
            let mut rows = empty();
            let targets = [
                BarId::Header,
                BarId::Trading,
                BarId::Chart,
                BarId::Panel(PANEL.into()),
            ]
            .map(|row| {
                let id = append(&mut rows, &row, "toolbar.live");
                (row, id)
            });
            install(t, &rows);
            for editing in [false, true, false] {
                lock(t, v, editing);
                for (row, place) in &targets {
                    let at = painted(t, v, row, place).expect("live placement").center();
                    let was = t.backend.read_with(&t.cx, |b, _| b.follow);
                    v.simulate_click(at, Modifiers::none());
                    t.settle();
                    let now = t.backend.read_with(&t.cx, |b, _| b.follow);
                    assert_eq!(was == now, editing, "{row:?} lock={editing}");
                }
            }
        },
    );
}

/// Half a dozen unchanged backend notifications must not rebuild any of the four hosts.
/// A real change must invalidate every copy before the next quiet series.
#[test]
fn idle_frames_replay_all_rows_and_a_shared_change_reaches_every_copy() {
    run(
        concat!(
            module_path!(),
            "::idle_frames_replay_all_rows_and_a_shared_change_reaches_every_copy"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let _clock = fixtures::freeze_clock(0);
            seed(t);
            let mut rows = empty();
            for row in [
                BarId::Header,
                BarId::Trading,
                BarId::Chart,
                BarId::Panel(PANEL.into()),
            ] {
                append(&mut rows, &row, controls::SELLS);
            }
            // Mount the panel with its final rows before measuring backend notices.
            install(t, &rows);
            dock(t, PresetMode::Manual, 500.);
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(b.stored_bars(GROUP, PresetMode::Manual), Some(&rows));
            });
            // The first publication includes the newly registered chart host. Let the
            // strip consume that revision before sending identical feed notifications.
            t.backend.update(&mut t.cx, |_, cx| cx.notify());
            frames(t, v);
            v.update(|_, cx| cx.set_view_render_tracking(true));
            let draw = |v: &mut VisualTestContext| {
                v.update(|w, cx| {
                    w.draw(cx).clear();
                    let counts = cx.take_view_render_counts();
                    [
                        "regions::Header",
                        "ToolbarInputs",
                        "chart_tabs::ChartTabs",
                        "buttons_panel::ButtonsPanel",
                    ]
                    .map(|part| counts.iter().any(|(name, n)| name.contains(part) && *n > 0))
                })
            };
            for _ in 0..3 {
                draw(v);
            }
            for (phase, changed) in [false, true, false].into_iter().enumerate() {
                for pulse in 0..if changed { 1 } else { 6 } {
                    t.backend.update(&mut t.cx, |b, cx| {
                        if changed {
                            // Unlike Live, a sell percentage is not part of the chart signature.
                            assert!(b.edit_group_exit(
                                GROUP,
                                moon_core::feed::ClientSettingsEdit::SetFixedSellPct {
                                    slot: 1,
                                    pct: 31.
                                },
                            ));
                        }
                        cx.notify();
                    });
                    t.cx.run_until_parked();
                    if changed {
                        // The unchanged burst consumed this interval. Let the trailing
                        // comparison observe the changed value without a second notice.
                        t.cx.executor()
                            .advance_clock(std::time::Duration::from_millis(250));
                        t.cx.run_until_parked();
                    }
                    assert_eq!(
                        draw(v),
                        [changed; 4],
                        "phase={phase} pulse={pulse} changed={changed}"
                    );
                }
                if changed {
                    frames(t, v);
                    draw(v);
                }
            }
        },
    );
}

/// Let the normal dirty-view and next-frame paths deliver the result without marking every
/// descendant for repaint as the resize and initial-layout fixtures do.
fn frames(t: &mut Terminal, v: &mut VisualTestContext) {
    for _ in 0..5 {
        t.cx.run_until_parked();
        v.simulate_frame();
    }
    t.cx.run_until_parked();
}

/// A cached replay has no debug bounds. Observe the actual host's render around the
/// action before treating a missing popup rectangle as evidence of dismissal.
fn start_tracking(v: &mut VisualTestContext) {
    v.update(|_, cx| {
        cx.set_view_render_tracking(true);
        cx.take_view_render_counts();
    });
}

/// Test the owner, not the shell: its children can still be replaying a previous frame.
fn repainted(v: &mut VisualTestContext, row: &BarId) -> bool {
    let owner = match row {
        BarId::Chart => "chart_tabs::ChartTabs",
        BarId::Panel(_) => "buttons_panel::ButtonsPanel",
        _ => unreachable!(),
    };
    v.update(|_, cx| {
        cx.take_view_render_counts()
            .iter()
            .any(|(name, n)| name.ends_with(owner) && *n > 0)
    })
}

/// A trade widget can own a shell editor without changing its displayed number.
/// A normal open, cancel and follow-up click must work without any forced window refresh.
#[test]
fn cached_chart_and_panel_mount_trade_editors_on_shell_notifications() {
    run(
        concat!(
            module_path!(),
            "::cached_chart_and_panel_mount_trade_editors_on_shell_notifications"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            seed(t);
            dock(t, PresetMode::Manual, 500.);
            for row in [BarId::Chart, BarId::Panel(PANEL.into())] {
                let mut rows = empty();
                let id = append(&mut rows, &row, TP);
                let sell = append(&mut rows, &row, controls::SELLS);
                edit::apply(
                    &mut rows,
                    &BarOp::SetCount {
                        place: sell.clone(),
                        count: 2,
                    },
                    0,
                )
                .unwrap();
                install(t, &rows);
                let at = painted(t, v, &row, &id).expect("TP").center();
                let strip = painted(t, v, &row, &sell).expect("sells");
                let slot = point(strip.right() - px(12.), strip.center().y);
                frames(t, v);
                v.simulate_click(at, Modifiers::none());
                frames(t, v);
                t.with_shell(|s, _, _| assert!(s.open_metric_popup.is_some()));
                assert!(
                    v.debug_bounds("toolbar-tp-popover:popup").is_some(),
                    "{row:?} failed to paint TP"
                );
                // A pointer dismissal would also dirty the trigger and mask a missing
                // notification from a shell-only close.
                start_tracking(v);
                t.with_shell(|s, w, cx| {
                    s.set_metric_popup_open(crate::controls::TradeMetric::Tp, false, None, w, cx);
                });
                frames(t, v);
                assert!(repainted(v, &row), "{row:?} replayed TP");
                t.with_shell(|s, _, _| assert!(s.open_metric_popup.is_none()));
                assert!(
                    v.debug_bounds("toolbar-tp-popover:popup").is_none(),
                    "{row:?} stale TP"
                );
                v.simulate_click(slot, Modifiers::none());
                frames(t, v);
                v.simulate_event(MouseDownEvent {
                    position: slot,
                    button: MouseButton::Left,
                    click_count: 2,
                    ..Default::default()
                });
                v.simulate_event(MouseUpEvent {
                    position: slot,
                    button: MouseButton::Left,
                    click_count: 2,
                    ..Default::default()
                });
                frames(t, v);
                t.with_shell(|s, w, cx| {
                    assert_eq!(
                        s.sell_edit.as_ref().map(|(_, cell, _)| cell.index),
                        Some(1),
                        "{row:?}"
                    );
                    assert!(s.sell_input.read(cx).focus_handle(cx).is_focused(w));
                });
                let value = if row == BarId::Chart { 37. } else { 43. };
                v.simulate_input(&value.to_string());
                start_tracking(v);
                v.simulate_keystrokes("enter");
                frames(t, v);
                assert!(repainted(v, &row), "{row:?} replayed sell field");
                t.with_shell(|s, w, cx| {
                    assert!(s.sell_edit.is_none());
                    assert!(!s.sell_input.read(cx).focus_handle(cx).is_focused(w));
                    assert_eq!(
                        s.backend
                            .read(cx)
                            .write_aligned_group_exit(GROUP)
                            .fixed_sell_pcts[1],
                        value
                    );
                });
            }
        },
    );
}

/// A feed notification that reaches the shell need not invalidate any panel's own facts.
fn config(t: &mut Terminal, available: bool) {
    t.backend.update(&mut t.cx, |b, _| {
        b.session.store_mut().core_mut(1).unwrap().core_config =
            available.then(|| core_config_from_proto(&SharedConfig::default()));
    });
    t.with_shell(|_, _, cx| cx.notify());
}

/// A clock on a chart strip needs the group's second tick even with no incoming quotes.
/// A second notice within the same second must leave the settled strip alone.
#[test]
fn a_clock_in_the_chart_follows_idle_seconds_without_repainting_every_pulse() {
    run(
        concat!(
            module_path!(),
            "::a_clock_in_the_chart_follows_idle_seconds_without_repainting_every_pulse"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let _clock = fixtures::freeze_clock(0);
            seed(t);
            dock(t, PresetMode::Manual, 500.);
            let mut rows = empty();
            let id = append(&mut rows, &BarId::Chart, "header.clock");
            install(t, &rows);
            assert!(painted(t, v, &BarId::Chart, &id).is_some());
            frames(t, v);
            v.update(|_, cx| cx.set_view_render_tracking(true));
            let mut previous = 0;
            for (elapsed, expected) in [(0, false), (1000, true), (1100, false)] {
                v.update(|_, cx| {
                    cx.take_view_render_counts();
                });
                // The reading and the sampling gate use different clocks in the fixture.
                let _tick = fixtures::freeze_clock(elapsed);
                t.cx.executor()
                    .advance_clock(std::time::Duration::from_millis(
                        (elapsed - previous) as u64,
                    ));
                previous = elapsed;
                t.with_shell(|_, _, cx| cx.notify());
                frames(t, v);
                let counts = v.update(|_, cx| cx.take_view_render_counts());
                let chart = counts
                    .iter()
                    .any(|(name, n)| name.ends_with("chart_tabs::ChartTabs") && *n > 0);
                assert_eq!(chart, expected, "{elapsed}ms {counts:?}");
            }
        },
    );
}

/// The request is identical to a coin's Open Core action. The existing mounted gear must
/// claim it before the header considers adding a second, temporary button.
#[test]
fn a_replayed_gear_claims_the_blacklist_without_a_header_copy() {
    run(
        concat!(
            module_path!(),
            "::a_replayed_gear_claims_the_blacklist_without_a_header_copy"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            seed(t);
            dock(t, PresetMode::Manual, 500.);
            config(t, true);
            for row in [BarId::Chart, BarId::Panel(PANEL.into())] {
                let mut rows = empty();
                let id = append(&mut rows, &row, controls::GEAR);
                install(t, &rows);
                let at = painted(t, v, &row, &id).expect("visible gear").center();
                frames(t, v);
                t.backend.update(&mut t.cx, |b, _| {
                    b.core_settings_goto = Some(crate::shell::CoreSettingsReveal {
                        core: 1,
                        coin: "XALPHA".into(),
                    });
                });
                t.with_shell(|_, _, cx| cx.notify());
                frames(t, v);
                t.with_shell(|s, w, cx| {
                    assert!(s.core_settings_open, "{row:?} lost the shortcut");
                    assert!(!s.header_places.pin_gear, "{row:?} fell back to the header");
                    let input = s
                        .core_settings_editors
                        .input(crate::shell::core_settings_popup::BLACKLIST_FIELD)
                        .expect("blacklist");
                    assert!(input.read(cx).focus_handle(cx).is_focused(w));
                    assert_eq!(
                        s.core_settings_bl_highlight.as_ref().unwrap().coin,
                        "XALPHA"
                    );
                });
                let menu = bounds(v, "core-gear-popover:popup");
                assert!(v.debug_bounds("header-place:header.core_gear").is_none());
                if menu.contains(&at) {
                    // This popup protects the General tab's deferred dropdowns against an
                    // outside press. Dismiss only through the real footer button.
                    let outside = point(px(16.), px(780.));
                    assert!(!menu.contains(&outside), "{row:?} {menu:?}");
                    v.simulate_click(outside, Modifiers::none());
                    frames(t, v);
                    t.with_shell(|s, _, _| assert!(s.core_settings_open));
                }
                let cancel = bounds(v, "core-settings-cancel");
                assert!(menu.contains(&cancel.center()));
                start_tracking(v);
                v.simulate_click(cancel.center(), Modifiers::none());
                frames(t, v);
                assert!(repainted(v, &row), "{row:?} replayed the dismissed gear");
                t.with_shell(|s, _, cx| {
                    assert!(!s.core_settings_open, "{row:?} {at:?} {menu:?}");
                    assert_eq!(
                        s.backend.read(cx).stored_bars(GROUP, PresetMode::Manual),
                        Some(&rows)
                    );
                });
                assert!(
                    v.debug_bounds("core-gear-popover:popup").is_none(),
                    "{row:?} stale gear"
                );
            }
        },
    );
}

/// A configuration can arrive after opening and disappear again when the core reconnects.
/// Neither change requires the host's own face or geometry to change.
#[test]
fn a_cached_popup_tracks_its_shell_when_the_config_arrives_and_leaves() {
    run(
        concat!(
            module_path!(),
            "::a_cached_popup_tracks_its_shell_when_the_config_arrives_and_leaves"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            seed(t);
            dock(t, PresetMode::Manual, 500.);
            for row in [BarId::Panel(PANEL.into()), BarId::Chart] {
                let mut rows = empty();
                let id = append(&mut rows, &row, controls::GEAR);
                config(t, false);
                install(t, &rows);
                let at = painted(t, v, &row, &id).expect("visible gear").center();
                v.simulate_click(at, Modifiers::none());
                frames(t, v);
                assert!(v.debug_bounds("core-gear-popover:popup").is_some());
                t.with_shell(|s, _, _| {
                    assert!(s.core_settings_open && s.core_settings_draft.is_none());
                });
                config(t, true);
                frames(t, v);
                t.with_shell(|s, _, _| {
                    assert!(s.core_settings_draft.is_some(), "{row:?} still waiting");
                });
                assert!(v.debug_bounds("core-gear-popover:popup").is_some());
                start_tracking(v);
                config(t, false);
                frames(t, v);
                assert!(repainted(v, &row), "{row:?} replayed the withdrawn config");
                t.with_shell(|s, _, _| assert!(!s.core_settings_open));
                assert!(
                    v.debug_bounds("core-gear-popover:popup").is_none(),
                    "{row:?} stale popup"
                );
            }
        },
    );
}

/// Feed the real ticker painter at 40 Hz, then stop before the gate opens. One
/// visitor follows the final price without a new tick. The other shows only a gear.
fn quote_burst(t: &mut Terminal, v: &mut VisualTestContext, ticker: BarId) {
    use crate::chrome::terminal_chrome::TEST_QUOTE;
    use std::time::Duration;

    let _locale = crate::test_locale::force("en");
    let _clock = fixtures::freeze_clock(0);
    seed(t);
    let hosts = [BarId::Chart, BarId::Panel(PANEL.into())];
    let mut rows = empty();
    for row in &hosts {
        append(
            &mut rows,
            row,
            if *row == ticker {
                "header.ticker"
            } else {
                controls::GEAR
            },
        );
    }
    t.backend
        .update(&mut t.cx, |b, _| b.set_header_ticker(1, SYMBOL.into()));
    TEST_QUOTE.set(Some(100.));
    install(t, &rows);
    dock(t, PresetMode::Manual, 500.);
    t.backend.update(&mut t.cx, |_, c| c.notify());
    t.cx.executor().advance_clock(Duration::from_millis(300));
    frames(t, v);
    t.settle();
    bounds(v, "header-quote:100");
    start_tracking(v);
    for tick in 0..=10 {
        if tick > 0 {
            t.cx.executor().advance_clock(Duration::from_millis(25));
        }
        // Keep the final 25 ms quiet, so only the retry can deliver the last price.
        if tick < 10 {
            TEST_QUOTE.set(Some(101. + f64::from(tick)));
            t.backend.update(&mut t.cx, |_, c| c.notify());
        }
        frames(t, v);
        let counts = v.update(|_, cx| cx.take_view_render_counts());
        for (row, owner) in hosts
            .iter()
            .zip(["chart_tabs::ChartTabs", "buttons_panel::ButtonsPanel"])
        {
            let renders: u64 = counts
                .iter()
                .filter(|(name, _)| name.ends_with(owner))
                .map(|(_, n)| *n)
                .sum();
            let expected = *row == ticker && matches!(tick, 0 | 10);
            assert_eq!(
                renders,
                u64::from(expected),
                "tick={tick} host={row:?} {counts:?}"
            );
        }
        if tick == 0 {
            bounds(v, "header-quote:101");
        }
    }
    bounds(v, "header-quote:110");
    TEST_QUOTE.set(None);
}

/// A panel showing a gear stays asleep during a burst in the chart strip.
#[test]
fn chart_ticker_throttles_quotes_and_paints_the_last_tick() {
    run(
        concat!(
            module_path!(),
            "::chart_ticker_throttles_quotes_and_paints_the_last_tick"
        ),
        |t, v| quote_burst(t, v, BarId::Chart),
    );
}

/// A chart hosting only the gear cannot inherit the panel ticker's subscription.
#[test]
fn panel_ticker_throttles_quotes_without_waking_the_chart_gear() {
    run(
        concat!(
            module_path!(),
            "::panel_ticker_throttles_quotes_without_waking_the_chart_gear"
        ),
        |t, v| quote_burst(t, v, BarId::Panel(PANEL.into())),
    );
}

/// A quote consumes the comparison interval before each click. Selection changes must
/// reach the actual pressed face in one frame without making subsequent quotes read facts.
#[test]
fn trading_selections_repaint_on_the_next_frame_during_a_quote_burst() {
    use crate::{
        chrome::controls::tests::ROW_FACTS,
        hotkeys::{self, HotkeyAction, KeyAim},
        shell::own_button::Origin,
    };
    use moon_core::config::KeySlot;

    run(
        concat!(
            module_path!(),
            "::trading_selections_repaint_on_the_next_frame_during_a_quote_burst"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let _clock = fixtures::freeze_clock(0);
            seed(t);
            dock(t, PresetMode::Manual, 580.);
            for row in [BarId::Panel(PANEL.into()), BarId::Chart] {
                let mut rows = empty();
                append(&mut rows, &BarId::Trading, TP);
                let [size, sell] = [KeySlot::OrderSize(4), KeySlot::SellPreset(4)].map(|slot| {
                    let link = own::insert(t, slot);
                    place(&mut rows, Source::Button(link), row.clone(), 0)
                });
                t.backend.update(&mut t.cx, |b, _| {
                    b.set_order_size_sel(GROUP, 0);
                    b.edit_group_exit(
                        GROUP,
                        moon_core::feed::ClientSettingsEdit::EngageMainTakeProfit,
                    );
                });
                install(t, &rows);
                let size_at = painted(t, v, &row, &size).expect("B5");
                let sell_at = painted(t, v, &row, &sell).expect("S5");
                let main_tp = bounds(v, "toolbar-tp").center();
                t.cx.executor()
                    .advance_clock(std::time::Duration::from_millis(300));
                frames(t, v);
                t.backend.update(&mut t.cx, |_, cx| cx.notify());
                frames(t, v);
                for (action, lit) in [
                    (HotkeyAction::OrderSize(4), Some(size_at)),
                    (HotkeyAction::OrderSize(0), None),
                    (HotkeyAction::SellPreset(4), Some(sell_at)),
                ] {
                    ROW_FACTS.take();
                    for _ in 0..3 {
                        t.backend.update(&mut t.cx, |_, cx| cx.notify());
                    }
                    t.cx.run_until_parked();
                    assert_eq!(ROW_FACTS.take(), (0, 0), "quiet burst before {action:?}");
                    start_tracking(v);
                    t.backend.update(&mut t.cx, |b, cx| {
                        let origin = Origin::Key(KeyAim {
                            target: None,
                            active_core: Some(1),
                        });
                        assert!(hotkeys::apply(action, b, cx, GROUP, origin));
                    });
                    t.cx.run_until_parked();
                    v.simulate_frame();
                    assert!(
                        repainted(v, &row),
                        "{row:?} waited for the timer on {action:?}"
                    );
                    let active = v.debug_bounds("own-row-pressed");
                    assert_eq!(active.is_some(), lit.is_some(), "{row:?} {action:?}");
                    if let Some(expected) = lit {
                        assert!(
                            expected.contains(&active.unwrap().center()),
                            "{row:?} {action:?}"
                        );
                    }
                }
                // A native TP click also disengages a fixed sell in every cached copy.
                let state = |t: &Terminal| {
                    t.backend.read_with(&t.cx, |b, _| {
                        (
                            b.order_size_rev,
                            b.write_aligned_group_exit(GROUP).fixed_sell_slot,
                        )
                    })
                };
                let (revision, active) = state(t);
                assert_eq!(active, Some(5));
                start_tracking(v);
                v.simulate_click(main_tp, Modifiers::none());
                t.cx.run_until_parked();
                v.simulate_frame();
                assert_eq!(state(t).1, None, "TP left S5 engaged on {row:?}");
                assert_eq!(
                    state(t).0,
                    revision.wrapping_add(1),
                    "TP revision on {row:?}"
                );
                assert!(repainted(v, &row), "{row:?} waited for the timer on TP");
                assert!(
                    v.debug_bounds("own-row-pressed").is_none(),
                    "{row:?} kept S5 lit"
                );
                v.simulate_keystrokes("escape");
                frames(t, v);
            }
        },
    );
}

/// Wake counts alone miss the cost of rebuilding an unchanged trade snapshot at feed rate.
#[test]
fn a_quiet_row_samples_the_burst_instead_of_reading_every_quote() {
    use crate::chrome::controls::tests::ROW_FACTS;
    use std::time::Duration;
    run(
        concat!(
            module_path!(),
            "::a_quiet_row_samples_the_burst_instead_of_reading_every_quote"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let _clock = fixtures::freeze_clock(0);
            seed(t);
            let mut rows = empty();
            for row in [BarId::Chart, BarId::Panel(PANEL.into())] {
                append(&mut rows, &row, controls::SELLS);
            }
            install(t, &rows);
            dock(t, PresetMode::Manual, 520.);
            frames(t, v);
            t.cx.executor().advance_clock(Duration::from_millis(300));
            frames(t, v);
            t.cx.executor().advance_clock(Duration::from_millis(300));
            frames(t, v);
            // Settle the chart's own publication before counting a quiet feed burst.
            t.backend.update(&mut t.cx, |_, c| c.notify());
            frames(t, v);
            t.cx.executor().advance_clock(Duration::from_millis(300));
            frames(t, v);
            ROW_FACTS.take();
            for _ in 0..40 {
                t.backend.update(&mut t.cx, |_, cx| cx.notify());
            }
            t.cx.run_until_parked();
            assert_eq!(ROW_FACTS.take(), (1, 1), "one read per available host");
            t.cx.executor().advance_clock(Duration::from_millis(251));
            frames(t, v);
            assert_eq!(
                ROW_FACTS.take(),
                (1, 1),
                "one final comparison of the last quote"
            );
            t.cx.executor().advance_clock(Duration::from_millis(500));
            frames(t, v);
            assert_eq!(
                ROW_FACTS.take(),
                (0, 0),
                "no periodic polling once the burst stops"
            );
        },
    );
}

/// A visible chart with its strip off must release even the shell clock subscription.
#[test]
fn a_disabled_chart_strip_performs_no_visitor_reads() {
    use crate::chrome::controls::tests::ROW_FACTS;
    use moon_core::config::presets::sections::blocks::BlockSettings;
    run(
        concat!(
            module_path!(),
            "::a_disabled_chart_strip_performs_no_visitor_reads"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            seed(t);
            dock(t, PresetMode::Manual, 500.);
            let mut rows = empty();
            append(&mut rows, &BarId::Chart, controls::SELLS);
            append(&mut rows, &BarId::Chart, "header.clock");
            install(t, &rows);
            for visible in [true, false, true] {
                t.backend.update(&mut t.cx, |b, cx| {
                    b.edit_block(
                        GROUP,
                        CHART,
                        |block| {
                            let Some(BlockSettings::Chart(chart)) = &mut block.settings else {
                                panic!("missing chart")
                            };
                            chart.strip = Some(visible);
                        },
                        cx,
                    )
                });
                t.settle();
                ROW_FACTS.take();
                t.with_shell(|_, _, cx| cx.notify());
                t.backend.update(&mut t.cx, |_, cx| cx.notify());
                t.cx.executor()
                    .advance_clock(std::time::Duration::from_millis(300));
                frames(t, v);
                t.settle();
                let (reads, _) = ROW_FACTS.take();
                assert_eq!(
                    reads > 0,
                    visible,
                    "{reads} reads while strip visibility is {visible}"
                );
            }
        },
    );
}

/// A cached detached strip can be mounted while GPUI has taken the owner's window out of
/// its registry for an update. Nothing in this probe observes the owner except watch_chart.
struct DetachedClock {
    backend: gpui::Entity<crate::Backend>,
    draws: std::rc::Rc<std::cell::Cell<usize>>,
}

impl gpui::Render for DetachedClock {
    /// Mount the production subscription and record only redraws delivered to this window.
    fn render(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use crate::chrome::{controls::RowControls, lite::LiteView};
        let lite = LiteView::resolve(self.backend.read(cx), GROUP, window.window_handle(), cx);
        RowControls::for_rows(&lite).watch_chart(GROUP, CHART, &self.backend, &lite, window, cx);
        self.draws.set(self.draws.get() + 1);
        gpui::div()
    }
}

/// A quiet new chart must receive the first changed second after its owner becomes readable.
#[test]
fn a_clock_mounted_during_an_owner_update_still_hears_the_next_second() {
    run(
        concat!(
            module_path!(),
            "::a_clock_mounted_during_an_owner_update_still_hears_the_next_second"
        ),
        |t, _| {
            use gpui::AppContext as _;
            let _locale = crate::test_locale::force("en");
            let _clock = fixtures::freeze_clock(0);
            let mut rows = empty();
            append(&mut rows, &BarId::Chart, "header.clock");
            install(t, &rows);
            let draws = std::rc::Rc::new(std::cell::Cell::new(0));
            let backend = t.backend.clone();
            let other = t.with_shell(|_, _, cx| {
                assert!(backend.read(cx).group_windows[GROUP].read(cx).is_err());
                cx.open_window(Default::default(), |_, app| {
                    app.new(|_| DetachedClock {
                        backend,
                        draws: draws.clone(),
                    })
                })
                .unwrap()
            });
            let mut child = VisualTestContext::from_window(other.into(), &t.cx);
            frames(t, &mut child);
            t.cx.executor()
                .advance_clock(std::time::Duration::from_millis(300));
            frames(t, &mut child);
            let before = draws.get();
            assert!(before > 0);
            let _later = fixtures::freeze_clock(1000);
            t.with_shell(|_, _, cx| cx.notify());
            frames(t, &mut child);
            assert!(draws.get() > before, "the owner was never observed");
            child.update(|w, _| w.remove_window());
        },
    );
}
