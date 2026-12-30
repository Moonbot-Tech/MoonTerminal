//! A group can now have several independent coordinate spaces and chart routes.

use super::*;
use crate::hotkeys::{HotkeyAction, cancel_hold::HoldKey};

/// Give every GPUI window a frame so the real book and chart hit areas are attached.
fn pair(t: &mut Terminal, main: &[&str], other: &[&str]) -> AnyWindowHandle {
    let mode = PresetMode::Manual;
    let id = save(
        t,
        mode,
        main,
        copies::charts(mode),
        Some(vec![separate(1, other)]),
    );
    t.choose(&id);
    let host = *secondary(t).first().expect("second chart");
    paint(t, host);
    host
}

/// Force a frame in this host even on a headless platform without a native repaint timer.
fn paint(t: &mut Terminal, host: AnyWindowHandle) {
    let mut visual = VisualTestContext::from_window(host, &t.cx);
    visual.update(|w, _| w.refresh());
    visual.simulate_frame();
    t.settle();
}

/// An inactive host disappears before an OS repeat can arrive in the main window.
#[test]
fn retiring_the_window_clears_its_cancel_key() {
    run(
        concat!(
            module_path!(),
            "::retiring_the_window_clears_its_cancel_key"
        ),
        |t| {
            let home = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, PresetMode::Manual));
            let host = pair(t, &[FIRST], &[OTHER]);
            t.backend.update(&mut t.cx, |b, _| {
                b.cancel_hold
                    .press(Some(HoldKey::Tab), host, false, std::time::Instant::now());
            });
            t.choose(&home);
            assert!(secondary(t).is_empty());
            assert!(!t.backend.read_with(&t.cx, |b, _| b.cancel_hold.is_armed()));
        },
    );
}

/// A group with two visible strips is unambiguous in either actual window.
#[test]
fn navigation_and_the_chart_accent_belong_to_one_window() {
    run(
        concat!(
            module_path!(),
            "::navigation_and_the_chart_accent_belong_to_one_window"
        ),
        |t| {
            let host = pair(t, &[FIRST], &[OTHER]);
            for (window, name) in [(host, OTHER), (t.window.into(), FIRST)] {
                window
                    .update(&mut t.cx, |_, w, app| {
                        let b = t.backend.read(app);
                        let pane =
                            crate::chart_tabs::active::active_chart(b, window.window_id(), app)
                                .unwrap();
                        assert_eq!(pane.host, name);
                        for action in [
                            HotkeyAction::SuperZoomIn,
                            HotkeyAction::SwitchCharts,
                            HotkeyAction::CloseActiveChart,
                        ] {
                            assert!(crate::hotkeys::dispatch_from_chart(
                                action, None, &t.backend, w, app
                            ));
                        }
                        let b = t.backend.read(app);
                        assert_eq!(b.super_zoom_host, name);
                        assert_eq!(b.switch_charts_host, name);
                        assert_eq!(b.close_active_chart_host, name);
                    })
                    .unwrap();
                t.settle();
            }
        },
    );
}

/// Dragging on the map changes the rectangle, not the live Main or any market it holds.
#[test]
fn moving_a_window_retains_its_native_host_and_open_markets() {
    run(
        concat!(
            module_path!(),
            "::moving_a_window_retains_its_native_host_and_open_markets"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let platform = std::rc::Rc::new(t.cx.clone());
            t.cx.update(|app| {
                app.set_global(
                    crate::window::preset_window::main_placement::tests::Platform(
                        std::rc::Rc::downgrade(&platform),
                    ),
                )
            });
            let mut child = separate(1, &[OTHER]);
            child.rect.display_uuid =
                Some(t.cx.update(|app| app.primary_display().unwrap().uuid().unwrap()));
            let id = save(
                t,
                mode,
                &["Orders"],
                Default::default(),
                Some(vec![child.clone()]),
            );
            t.choose(&id);
            let host = secondary(t)[0];
            host.update(&mut t.cx, |_, w, _| w.activate_window())
                .unwrap();
            let markets = [(1, "XALPHAUSDT".to_owned()), (2, "XBETAUSDT".to_owned())];
            for market in &markets {
                t.backend.update(&mut t.cx, |b, c| {
                    assert!(b.open_on_main_if_authorized(Some(GROUP), market.clone(), true));
                    c.notify();
                });
                paint(t, host);
            }
            let strip = |t: &Terminal| {
                t.backend.read_with(&t.cx, |b, _| {
                    let hosts = &b.preset_charts[GROUP];
                    assert_eq!(hosts.by_name[OTHER].open, markets);
                    hosts.named(OTHER).unwrap().entity_id()
                })
            };
            let before = strip(t);
            child.rect.x = 130;
            child.rect.y = 107;
            t.act(|s, w, c| {
                let mut state = s.backend.read(c).presets.clone();
                let set = WindowsSection {
                    main: None,
                    windows: vec![child],
                };
                state.remember(GROUP, &id, Sections::from([("windows".into(), json!(set))]));
                s.lease(mode, w, c).publish(state);
            });
            assert_eq!(secondary(t), [host]);
            assert_eq!(strip(t), before);
            let bounds = host.update(&mut t.cx, |_, w, _| w.bounds()).unwrap();
            assert_eq!(bounds.origin, gpui::point(gpui::px(130.), gpui::px(107.)));
        },
    );
}

/// A local strip wins even with a nonadjacent book and a rest on the other display.
#[test]
fn isolated_book_uses_its_own_display_and_sends_its_coin() {
    run(
        concat!(
            module_path!(),
            "::isolated_book_uses_its_own_display_and_sends_its_coin"
        ),
        |t| {
            let host = pair(t, &[FIRST], &[OTHER, "Orders", "ExchangeBooks"]);
            t.backend.update(&mut t.cx, |b, _| {
                let hosts = b.preset_charts.get_mut(GROUP).unwrap();
                hosts.rested = Some(hosts.by_name[FIRST].panes[0].clone());
            });
            paint(t, host);
            let book = copies::books(t).remove(0);
            let target = book.update(&mut t.cx, |p, c| p.probe_book(c)).0;
            assert_eq!(target, Some((2, "XBETAUSDT".into())));
            let press = book.read_with(&t.cx, |p, _| p.painted_buy(3));
            take_sent_core_commands();
            assert!(book.update(&mut t.cx, press));
            let sent = take_sent_core_commands();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].core, 3);
            assert!(sent[0].command.contains("XBETAUSDT"), "{sent:?}");
        },
    );
}

/// With no declared numbered tab each physical Main takes the detect once.
#[test]
fn each_main_accepts_the_same_numbered_detect() {
    run(
        concat!(
            module_path!(),
            "::each_main_accepts_the_same_numbered_detect"
        ),
        |t| {
            let host = pair(t, &[FIRST], &[OTHER]);
            t.backend.update(&mut t.cx, |b, c| {
                let source = fixtures::core_store(1, 1, 0, 0, 1);
                let mut row = (**source.core(1).unwrap().detects.front().unwrap()).clone();
                row.market = "XBETAUSDT".into();
                row.add_to_chart = 7;
                row.keep_in_chart_secs = 0;
                b.session
                    .store_mut()
                    .core_mut(3)
                    .unwrap()
                    .apply(moon_core::feed::FeedMsg::Detects(vec![row]));
                c.notify();
            });
            paint(t, host);
            t.backend.read_with(&t.cx, |b, _| {
                for name in [FIRST, OTHER] {
                    let numbers = &b.preset_charts[GROUP].by_name[name].numbers;
                    assert_eq!(numbers.iter().filter(|(n, _)| *n == 7).count(), 1, "{name}");
                }
            });
        },
    );
}

/// Place a row request into the active window's Main. Releasing focus before observers run
/// must not let the other window consume it.
#[test]
fn an_alert_raises_only_the_main_of_the_initiating_window() {
    run(
        concat!(
            module_path!(),
            "::an_alert_raises_only_the_main_of_the_initiating_window"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let mut blocks = copies::charts(mode);
            for entry in blocks.entries.values_mut() {
                if let Some(moon_core::config::presets::sections::blocks::BlockSettings::Chart(
                    chart,
                )) = &mut entry.settings
                {
                    chart.tabs[0].coin =
                        moon_core::config::presets::sections::blocks::CoinRef::Stack;
                }
            }
            let id = save(
                t,
                mode,
                &[FIRST],
                blocks,
                Some(vec![separate(1, &[OTHER, "Alerts"])]),
            );
            t.choose(&id);
            let host = secondary(t)[0];
            host.update(&mut t.cx, |_, w, _| w.activate_window())
                .unwrap();
            paint(t, host);
            t.backend.update(&mut t.cx, |b, c| {
                assert!(b.open_on_main_if_authorized(Some(GROUP), (3, "XBETAUSDT".into()), true));
                c.notify();
            });
            paint(t, host);
            t.backend.read_with(&t.cx, |b, _| {
                let hosts = &b.preset_charts[GROUP].by_name;
                let market = (3, "XBETAUSDT".to_owned());
                assert!(hosts[OTHER].open.contains(&market));
                assert!(!hosts[FIRST].open.contains(&market));
            });
        },
    );
}

/// A market accepted by a covered child must actually become visible on that display.
#[test]
fn an_auto_table_reveals_its_own_covered_main() {
    run(
        concat!(
            module_path!(),
            "::an_auto_table_reveals_its_own_covered_main"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, c| {
                b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c);
                b.select_auto_workspace_core(GROUP, Some(3), c);
            });
            t.settle();
            let mut child = separate(1, &[]);
            child.dock.center = moon_core::config::presets::PresetNode::Tabs {
                panels: vec!["Alerts".into(), OTHER.into()],
                active: Some("Alerts".into()),
            };
            let id = save(
                t,
                PresetMode::Auto,
                &[FIRST],
                Default::default(),
                Some(vec![child]),
            );
            t.choose(&id);
            let host = secondary(t)[0];
            host.update(&mut t.cx, |_, w, _| w.activate_window())
                .unwrap();
            paint(t, host);
            let target = (3, "XBETAUSDT".to_owned());
            t.backend.update(&mut t.cx, |b, c| {
                assert!(!b.preset_charts[GROUP].by_name[OTHER].visible);
                assert!(b.open_on_main_if_authorized(Some(GROUP), target.clone(), true));
                c.notify();
            });
            paint(t, host);
            t.backend.read_with(&t.cx, |b, _| {
                let hosts = &b.preset_charts[GROUP].by_name;
                assert!(hosts[OTHER].open.contains(&target));
                assert!(!hosts[FIRST].open.contains(&target));
                assert!(hosts[OTHER].visible, "covered market");
            });
        },
    );
}

/// Treat both enabled and disabled secondary panel names as reserved during a reset.
#[test]
fn reset_cannot_duplicate_a_secondary_panel() {
    run(
        concat!(module_path!(), "::reset_cannot_duplicate_a_secondary_panel"),
        |t| {
            let mode = PresetMode::Manual;
            let mut off = separate(2, &["Report"]);
            off.enabled = false;
            let id = save(
                t,
                mode,
                &[FIRST, "Detects"],
                BlocksSection::default(),
                Some(vec![separate(1, &["Orders"]), off]),
            );
            t.choose(&id);
            t.act(|s, w, c| s.reset_classic_dock_layout(w, c));
            let panels = t.with_shell(|s, _, c| s.dock.read(c).topology_by_name(c).panel_names());
            for name in ["Orders", "Report"] {
                assert!(!panels.iter().any(|panel| panel == name), "{panels:?}");
                assert!(
                    t.backend
                        .read_with(&t.cx, |b, _| b.is_detached(GROUP, name))
                );
            }
            assert_eq!(secondary(t).len(), 1);
        },
    );
}

/// The idle tick grants the full interval while a secondary chart owns focus.
#[test]
fn a_focused_preset_window_refreshes_the_idle_timer() {
    run(
        concat!(
            module_path!(),
            "::a_focused_preset_window_refreshes_the_idle_timer"
        ),
        |t| {
            t.backend
                .update(&mut t.cx, |b, _| b.config.main_idle_close_secs = 1);
            let host = pair(t, &[FIRST], &[OTHER]);
            host.update(&mut t.cx, |_, w, _| w.activate_window())
                .unwrap();
            t.settle();
            let now = t
                .backend
                .read_with(&t.cx, |b, _| b.main_input_at(GROUP).unwrap());
            t.cx.executor()
                .advance_clock(std::time::Duration::from_secs(2));
            t.settle();
            let refreshed = t.backend.read_with(&t.cx, |b, _| b.main_input_at(GROUP));
            assert!(
                refreshed.is_some_and(|then| then > now),
                "{now:?} -> {refreshed:?}"
            );
        },
    );
}

/// The event is spent exactly once by the Shell acting for this native window.
#[test]
fn a_secondary_window_drains_its_own_trade_toast() {
    use moon_core::feed::trade_sound::{TradeEdge, TradeSound};
    run(
        concat!(
            module_path!(),
            "::a_secondary_window_drains_its_own_trade_toast"
        ),
        |t| {
            let host = pair(t, &[FIRST], &[OTHER]);
            host.update(&mut t.cx, |_, w, _| w.activate_window())
                .unwrap();
            t.settle();
            let counts = |t: &mut Terminal| {
                [host, t.window.into()].map(|window| {
                    window
                        .update(&mut t.cx, |_, w, c| {
                            moon_ui::Root::read(w, c).notification_count(c)
                        })
                        .unwrap()
                })
            };
            let before = counts(t);
            t.backend.update(&mut t.cx, |b, c| {
                b.trade_sound_toast = Some(crate::backend::trade_sound::TradeSoundToast {
                    window: host,
                    owner: t.window.into(),
                    core: 11,
                    core_group: PEER.into(),
                    core_name: "CORE_A".into(),
                    event: TradeSound {
                        uid: 3,
                        market: "XALPHAUSDT".into(),
                        is_short: false,
                        platform: 1,
                        edge: TradeEdge::Open,
                    },
                });
                c.notify();
            });
            t.settle();
            t.backend.read_with(&t.cx, |b, cx| {
                assert_eq!(cx.active_window(), Some(host));
                assert!(b.trade_sound_toast.is_none());
            });
            assert_eq!(counts(t), [before[0] + 1, before[1]]);
        },
    );
}

/// A guard can leave the pending child active after the selection has already changed.
#[test]
fn guarded_toast_reaches_the_owner_once_after_revocation() {
    use moon_core::feed::trade_sound::{TradeEdge, TradeSound};
    run(
        concat!(
            module_path!(),
            "::guarded_toast_reaches_the_owner_once_after_revocation"
        ),
        |t| {
            let home = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, PresetMode::Manual));
            t.open_peer(PEER, [1450., 800.]);
            let child = pair(t, &[FIRST], &[OTHER]);
            let owner = AnyWindowHandle::from(t.window);
            let counts = |t: &mut Terminal| {
                [owner, child].map(|h| {
                    h.update(&mut t.cx, |_, w, c| {
                        moon_ui::Root::read(w, c).notification_count(c)
                    })
                    .unwrap()
                })
            };
            child
                .update(&mut t.cx, |_, w, _| w.activate_window())
                .unwrap();
            t.settle();
            let guard = t
                .backend
                .update(&mut t.cx, |b, _| b.preset_guards.hold(Some(PEER.into())));
            t.backend.update(&mut t.cx, |b, _| {
                b.trade_sound_toast = Some(crate::backend::trade_sound::TradeSoundToast {
                    window: child,
                    owner,
                    core: 11,
                    core_group: PEER.into(),
                    core_name: "CORE_A".into(),
                    event: TradeSound {
                        uid: 3,
                        market: "XALPHAUSDT".into(),
                        is_short: false,
                        platform: 1,
                        edge: TradeEdge::Open,
                    },
                });
            });
            let before = counts(t);
            t.choose(&home);
            assert!(
                t.backend
                    .read_with(&t.cx, |b, _| crate::window::preset_window::retired(
                        b, child
                    ))
            );
            assert_eq!(counts(t), [before[0] + 1, before[1]]);
            t.backend
                .read_with(&t.cx, |b, _| assert!(b.trade_sound_toast.is_none()));
            drop(guard);
            t.settle();
            assert_eq!(
                owner
                    .update(&mut t.cx, |_, w, c| moon_ui::Root::read(w, c)
                        .notification_count(c))
                    .unwrap(),
                before[0] + 1
            );
        },
    );
}

/// A pending order on another terminal may keep the old host alive. Its painted command
/// and the next real mouse event must already be inert, even before the next reconcile.
#[test]
fn guarded_handoff_spends_the_retired_books_pointer() {
    use crate::shell::editor::gate;
    run(
        concat!(
            module_path!(),
            "::guarded_handoff_spends_the_retired_books_pointer"
        ),
        |t| {
            let home = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, PresetMode::Manual));
            t.open_peer(PEER, [1450., 800.]);
            let host = pair(t, &[FIRST], &[OTHER, "Orders", "ExchangeBooks"]);
            let book = copies::books(t).remove(0);
            assert_eq!(
                book.update(&mut t.cx, |p, c| p.probe_book(c)).0,
                Some((2, "XBETAUSDT".into()))
            );
            let mut view = VisualTestContext::from_window(host, &t.cx);
            view.simulate_resize(gpui::size(gpui::px(1560.), gpui::px(760.)));
            for _ in 0..3 {
                book.update(&mut t.cx, |b, c| {
                    b.probe_book(c);
                    c.notify();
                });
                view.update(|w, c| {
                    w.refresh();
                    let _ = w.draw(c);
                });
                view.simulate_frame();
            }
            let [bid, _] = view.update(|w, c| book.read(c).bid_and_header(3, w.scale_factor()));
            let buy = |view: &mut VisualTestContext| {
                view.simulate_mouse_move(bid, None, gpui::Modifiers::none());
                for click_count in [1, 2] {
                    view.simulate_event(gpui::MouseDownEvent {
                        button: gpui::MouseButton::Left,
                        position: bid,
                        click_count,
                        ..Default::default()
                    });
                    view.simulate_mouse_up(bid, gpui::MouseButton::Left, gpui::Modifiers::none());
                }
            };
            take_sent_core_commands();
            buy(&mut view);
            let sent = take_sent_core_commands();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].core, 3);
            assert!(sent[0].command.contains("XBETAUSDT"));
            let guard = t
                .backend
                .update(&mut t.cx, |b, _| b.preset_guards.hold(Some(PEER.into())));
            t.choose(&home);
            assert_eq!(secondary(t), [host]);
            buy(&mut view);
            assert!(take_sent_core_commands().is_empty());
            paint(t, host);
            host.update(&mut t.cx, |_, w, c| {
                assert!(gate::is_edited(t.backend.read(c), host));
                assert!(gate::blocked(&t.backend, w, c));
                let hit = w.dispatch_event(
                    PlatformInput::MouseDown(gpui::MouseDownEvent {
                        position: bid,
                        button: gpui::MouseButton::Left,
                        click_count: 2,
                        ..Default::default()
                    }),
                    c,
                );
                assert!(hit.default_prevented && !hit.propagate);
            })
            .unwrap();
            let during_guard = take_sent_core_commands();
            assert!(
                during_guard.is_empty(),
                "retired window sent {during_guard:?}"
            );
            drop(guard);
            t.cx.executor()
                .advance_clock(std::time::Duration::from_millis(110));
            t.settle();
            assert!(secondary(t).is_empty());
            // Closing the last chart on core 2 releases its text overlay. No click
            // may add a command to that release, on core 3 or anywhere else.
            let after_guard = take_sent_core_commands();
            let [release] = after_guard.as_slice() else {
                panic!("unexpected handoff commands: {after_guard:?}");
            };
            assert_eq!(release.core, 2);
            assert_eq!(
                release.command,
                r#"SetChartText { market: "", need_filters: false }"#
            );
        },
    );
}

/// Native release also occurs without the application's final window-closed observer.
#[test]
fn a_released_chart_cannot_keep_the_keyboard_or_hover_target() {
    run(
        concat!(
            module_path!(),
            "::a_released_chart_cannot_keep_the_keyboard_or_hover_target"
        ),
        |t| {
            let host = pair(t, &[FIRST], &[OTHER]);
            t.backend.update(&mut t.cx, |b, c| {
                let pane = crate::chart_tabs::active::active_chart(b, host.window_id(), c)
                    .unwrap()
                    .pane;
                b.last_chart.insert(host, pane.clone());
                b.hovered_chart = Some(pane);
                crate::shell::editor::gate::closed(b, host.window_id(), c);
                assert!(b.hovered_chart.is_none());
                assert!(!b.last_chart.contains_key(&host));
            });
        },
    );
}

/// A read-only profile cannot write a journal, but it can still retire the prior mode.
#[test]
fn a_read_only_mode_change_closes_the_departing_host() {
    run(
        concat!(
            module_path!(),
            "::a_read_only_mode_change_closes_the_departing_host"
        ),
        |t| {
            let host = pair(t, &[FIRST], &[OTHER]);
            t.backend.update(&mut t.cx, |b, c| {
                b.presets_writable = false;
                b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c);
                c.notify();
            });
            t.settle();
            assert!(host.update(&mut t.cx, |_, _, _| ()).is_err());
            assert!(secondary(t).is_empty());
        },
    );
}
