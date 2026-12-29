//! Coins row routing, keyboard priority and legacy docks with no visible chart.
use super::*;

/// Use exactly the Coins row callback with the visible copy installed, then let Shell reconcile.
fn coin_click(t: &mut Terminal, market: &str) {
    t.with_shell(|s, _, cx| {
        assert!(
            s.dock
                .read(cx)
                .topology_by_name(cx)
                .panel_names()
                .iter()
                .any(|n| n == "Coins~copy")
        );
        s.backend.update(cx, |b, c| {
            assert!(ExchangeBooksPanel::route_coin(
                b,
                GROUP,
                (3, market.into()),
                c
            ))
        });
    });
    t.settle();
}

/// An absent chart must not route a fallback trade, and AUTO navigation cannot insert a bare twin.
#[test]
fn coins_copy_opens_only_the_installed_chart() {
    run(
        concat!(
            module_path!(),
            "::coins_copy_opens_only_the_installed_chart"
        ),
        |t| {
            for mode in [PresetMode::Manual, PresetMode::Auto] {
                if mode == PresetMode::Auto {
                    t.backend.update(&mut t.cx, |b, c| {
                        b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c);
                        b.select_auto_workspace_core(GROUP, Some(3), c);
                    });
                    t.settle();
                }
                choose(t, mode, &row(&["Coins~copy"]), BlocksSection::default());
                coin_click(t, A);
                assert!(roster(t, &[]).is_empty());
                take_sent_core_commands();
                t.with_shell(|s, w, c| {
                    let b = s.backend.read(c);
                    assert!(b.main_chart_target(GROUP).is_none());
                    assert!(crate::hotkeys::new_long(
                        &s.backend,
                        false,
                        b.window_target(GROUP),
                        GROUP,
                        w,
                        c
                    ));
                });
                assert!(take_sent_core_commands().is_empty());
                choose(
                    t,
                    mode,
                    &row(&[OTHER, "Coins~copy"]),
                    BlocksSection::default(),
                );
                let prior = t.backend.update(&mut t.cx, |b, _| {
                    b.auto_dock_dirty = false;
                    b.auto_dock_topology().cloned()
                });
                coin_click(t, B);
                t.with_shell(|s, w, c| {
                    let b = s.backend.read(c);
                    assert_eq!(b.preset_charts[GROUP].order, [OTHER]);
                    assert_eq!(b.main_chart_target_ref(GROUP), Some((3, B)));
                    assert_eq!(b.auto_dock_topology(), prior.as_ref());
                    assert!(!b.auto_dock_dirty);
                    take_sent_core_commands();
                    assert!(crate::hotkeys::new_long(
                        &s.backend,
                        false,
                        b.window_target(GROUP),
                        GROUP,
                        w,
                        c
                    ));
                });
                accepted(B);
            }
        },
    );
}

/// The row owns New Long even when the key cannot place a limit order.
#[test]
fn auto_book_spends_new_long_on_a_row_and_its_header() {
    run(
        concat!(
            module_path!(),
            "::auto_book_spends_new_long_on_a_row_and_its_header"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, c| {
                b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c);
                b.select_auto_workspace_core(GROUP, Some(3), c);
            });
            t.settle();
            let mode = PresetMode::Auto;
            let mut blocks = charts(mode);
            blocks.entries.insert(
                BOOK.into(),
                BlockEntry {
                    settings: Some(BlockSettings::Books(BooksBlock {
                        style: Some(BookKind::Ladder),
                        // A fallback market entry would trade A instead.
                        coin: CoinRef::Fixed(B.into()),
                        venues: None,
                    })),
                    ..Default::default()
                },
            );
            choose(t, mode, &row(&[FIRST, BOOK]), blocks);
            let p = books(t).remove(0);
            p.update(&mut t.cx, |p, c| {
                p.probe_book(c);
                c.notify();
            });
            t.settle();
            let visual = &mut gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
            let [bid, head] = visual.update(|w, c| {
                w.refresh();
                let _ = w.draw(c);
                p.read(c).bid_and_header(3, w.scale_factor())
            });
            for at in [bid, head] {
                visual.simulate_mouse_move(at, None, gpui::Modifiers::none());
                visual.simulate_keystrokes("f13");
                take_sent_core_commands();
                visual.update(|w, c| ExchangeBooksPanel::press_over_book(&t.backend, GROUP, w, c));
                if at == head {
                    assert!(take_sent_core_commands().is_empty());
                } else {
                    accepted(B);
                }
            }
        },
    );
}

/// A retained strip keeps its tabs but offers no panel or command a coin without a visible reader.
#[test]
fn legacy_strip_without_a_book_keeps_tabs_but_has_no_target() {
    run(
        concat!(
            module_path!(),
            "::legacy_strip_without_a_book_keeps_tabs_but_has_no_target"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let mut tree = row(&[FIRST, "Orders"]);
            tree.engine = None;
            let shown = choose(t, mode, &tree, BlocksSection::default());
            t.backend.update(&mut t.cx, |b, c| {
                b.open_on_main((3, A.into()), false);
                c.notify();
            });
            t.settle();
            let strip = t
                .backend
                .read_with(&t.cx, |b, _| b.preset_charts[GROUP].upgrade().unwrap());
            strip.update(&mut t.cx, |s, c| {
                s.add_preset_tabs(&[TabKind::Main, TabKind::Add], c)
            });
            t.settle();
            let before = strip.read_with(&t.cx, |s, c| s.preset_kinds(c));
            assert!(before.contains(&TabKind::Add));
            let mut hidden = row(&["Orders"]);
            hidden.engine = None;
            choose(t, mode, &hidden, BlocksSection::default());
            t.with_shell(|s, w, c| {
                assert_eq!(s.backend.read(c).main_chart_target_ref(GROUP), None);
                assert_eq!(s.backend.read(c).books_target_ref(GROUP), None);
                let target = s.backend.read(c).window_target(GROUP);
                assert_eq!(target, crate::hotkeys::WindowTarget::NoChart);
                take_sent_core_commands();
                assert!(crate::hotkeys::new_long(
                    &s.backend, false, target, GROUP, w, c
                ));
                assert!(take_sent_core_commands().is_empty());
                s.backend.update(c, |b, c| {
                    b.open_on_main((3, B.into()), false);
                    assert!(b.pending_open_main_request_for_group(GROUP).is_none());
                    c.notify();
                });
            });
            t.choose(&shown);
            assert_eq!(strip.read_with(&t.cx, |s, c| s.preset_kinds(c)), before);
            assert_eq!(roster(t, &[FIRST]), [(3, A.to_owned())]);
        },
    );
}

/// Separate any subscription changes during navigation from the following press.
fn finish_navigation() {
    let sent = take_sent_core_commands();
    assert!(
        sent.iter()
            .all(|cmd| !matches!(cmd.action.as_str(), "place order" | "place pending order")),
        "{sent:?}"
    );
}

/// Leave a running Main behind an unmarked layout containing just a book and Orders.
fn legacy_book(t: &mut Terminal) -> Entity<ExchangeBooksPanel> {
    let mode = PresetMode::Manual;
    let mut tree = row(&[FIRST, BOOK]);
    tree.engine = None;
    choose(t, mode, &tree, BlocksSection::default());
    t.backend.update(&mut t.cx, |b, c| {
        b.open_on_main((1, A.into()), false);
        c.notify();
    });
    t.settle();
    tree.center = PresetNode::Tabs {
        panels: vec![BOOK.into(), "Orders".into()],
        active: Some(BOOK.into()),
    };
    choose(t, mode, &tree, BlocksSection::default());
    books(t).remove(0)
}

/// Dispatch through the group so both the key host and the strip observer participate.
fn chart_key(t: &mut Terminal, action: crate::hotkeys::HotkeyAction) {
    assert!(t.act(|s, w, c| s.dispatch_hotkey(action, crate::hotkeys::HotkeyPress::POINTER, w, c)));
}

/// A retained strip can cycle its markets, but Escape cannot close an inactive Main.
#[test]
fn legacy_book_switches_but_escape_keeps_inactive_main() {
    run(
        concat!(
            module_path!(),
            "::legacy_book_switches_but_escape_keeps_inactive_main"
        ),
        |t| {
            use crate::hotkeys::HotkeyAction;
            let book = legacy_book(t);
            t.backend.update(&mut t.cx, |b, c| {
                assert!(ExchangeBooksPanel::route_coin(b, GROUP, (3, B.into()), c));
            });
            t.settle();
            assert_eq!(roster(t, &[FIRST]), [(1, A.into()), (3, B.into())]);
            let market = |t: &mut Terminal| book.update(&mut t.cx, |p, c| p.probe_book(c)).0;
            assert_eq!(market(t), Some((3, B.into())));
            chart_key(t, HotkeyAction::SwitchCharts);
            assert_eq!(market(t), Some((1, A.into())));
            assert!(
                !t.backend
                    .read_with(&t.cx, |b, _| b.preset_charts[GROUP].by_name[FIRST].visible)
            );
            chart_key(t, HotkeyAction::CloseActiveChart);
            assert_eq!(roster(t, &[FIRST]), [(1, A.into()), (3, B.into())]);
            assert_eq!(market(t), Some((1, A.into())));
        },
    );
}

/// Detaching the reader must preserve its market, row address and group navigation.
#[test]
fn detached_legacy_book_follows_main() {
    run(
        concat!(module_path!(), "::detached_legacy_book_follows_main"),
        |t| {
            let docked = legacy_book(t);
            t.act(|s, _, c| s.defer_detach_panel(BOOK.into(), false, c));
            let book = t.backend.read_with(&t.cx, |b, _| {
                assert!(
                    b.detached_panel_windows
                        .contains_key(&(GROUP.into(), BOOK.into()))
                );
                b.book_panels
                    .iter()
                    .filter_map(|p| p.upgrade())
                    .find(|p| p != &docked)
                    .expect("detached reader")
            });
            assert_eq!(
                book.update(&mut t.cx, |p, c| p.probe_book(c)).0,
                Some((1, A.into()))
            );
            let press = book.read_with(&t.cx, |p, _| p.painted_buy(3));
            take_sent_core_commands();
            assert!(book.update(&mut t.cx, &press));
            accepted(A);
            t.backend.update(&mut t.cx, |b, c| {
                assert!(ExchangeBooksPanel::route_coin(b, GROUP, (3, B.into()), c));
            });
            t.settle();
            finish_navigation();
            assert!(!book.update(&mut t.cx, press));
            assert!(take_sent_core_commands().is_empty());
            assert_eq!(
                book.update(&mut t.cx, |p, c| p.probe_book(c)).0,
                Some((3, B.into()))
            );
            chart_key(t, crate::hotkeys::HotkeyAction::CloseActiveChart);
            assert_eq!(roster(t, &[FIRST]), [(1, A.into()), (3, B.into())]);
            assert_eq!(
                book.update(&mut t.cx, |p, c| p.probe_book(c)).0,
                Some((3, B.into()))
            );
        },
    );
}

/// Exercise the only chart strip under Report, then read the actual pane after revealing it.
fn covered_view_keys(t: &mut Terminal, engine: Option<DockEngine>) {
    use crate::hotkeys::HotkeyAction;
    let tree = PresetTopology {
        engine,
        center: PresetNode::Tabs {
            panels: vec![FIRST.into(), "Report".into()],
            active: Some(FIRST.into()),
        },
        ..Default::default()
    };
    choose(t, PresetMode::Manual, &tree, BlocksSection::default());
    let strip = t
        .backend
        .read_with(&t.cx, |b, _| b.preset_charts[GROUP].upgrade().unwrap());
    strip.update(&mut t.cx, |s, c| s.pick_active_scale(Some(0.10), c));
    let open = |t: &mut Terminal, core, market: &str| {
        t.backend.update(&mut t.cx, |b, c| {
            b.open_on_main((core, market.into()), false);
            c.notify();
        });
        t.settle();
    };
    let activate = |t: &mut Terminal, name: &str| {
        assert!(t.act(|s, w, c| {
            s.dock
                .update(c, |d, c| d.activate_panel_by_name(name, w, c))
        }));
    };
    open(t, 1, A);
    let pane = t.backend.read_with(&t.cx, |b, _| {
        b.preset_charts[GROUP]
            .active()
            .unwrap()
            .pane
            .upgrade()
            .unwrap()
    });
    let span = |t: &Terminal| {
        pane.read_with(&t.cx, |p, _| {
            let (from, to) = p.shown_time_range().expect("drawn time axis");
            to - from
        })
    };
    let before = span(t);
    open(t, 3, B);
    assert_eq!(roster(t, &[FIRST]), [(1, A.into()), (3, B.into())]);
    activate(t, "Report");
    t.backend.read_with(&t.cx, |b, _| {
        let host = &b.preset_charts[GROUP].by_name[FIRST];
        assert!(!host.visible);
        assert_eq!(host.target, Some((3, B.into())));
    });
    chart_key(t, HotkeyAction::SwitchCharts);
    chart_key(t, HotkeyAction::ScalePlus);
    chart_key(t, HotkeyAction::SuperZoomIn);
    activate(t, FIRST);
    t.backend.read_with(&t.cx, |b, c| {
        let active = b.preset_charts[GROUP].active().unwrap();
        assert_eq!(active.market, (1, A.into()));
        assert_eq!(active.pane.entity_id(), pane.entity_id());
        assert_eq!(pane.read(c).scale(), Some(0.20));
    });
    let after = span(t);
    assert!((after / before - 0.5).abs() < 0.01, "{before} -> {after}");
}

/// View keys must survive a dock tab covering the only strip in an ordinary layout.
#[test]
fn covered_plain_strip_keeps_view_keys() {
    run(
        concat!(module_path!(), "::covered_plain_strip_keeps_view_keys"),
        |t| covered_view_keys(t, None),
    );
}

/// A marked single strip keeps the same view controls while Report is in front.
#[test]
fn covered_editor_strip_keeps_view_keys() {
    run(
        concat!(module_path!(), "::covered_editor_strip_keeps_view_keys"),
        |t| covered_view_keys(t, Some(DockEngine::Editor)),
    );
}

/// A covered book can receive a new coin, but cannot authorize a key until it is visible.
#[test]
fn covered_legacy_book_accepts_navigation_only() {
    run(
        concat!(
            module_path!(),
            "::covered_legacy_book_accepts_navigation_only"
        ),
        |t| {
            let book = legacy_book(t);
            let activate = |t: &mut Terminal, name: &str| {
                assert!(t.act(|s, w, c| {
                    s.dock
                        .update(c, |d, c| d.activate_panel_by_name(name, w, c))
                }));
            };
            activate(t, "Orders");
            t.backend.update(&mut t.cx, |b, c| {
                b.open_on_main((3, B.into()), false);
                c.notify();
            });
            t.settle();
            assert_eq!(roster(t, &[FIRST]), [(1, A.into()), (3, B.into())]);
            chart_key(t, crate::hotkeys::HotkeyAction::CloseActiveChart);
            t.with_shell(|s, w, c| {
                let b = s.backend.read(c);
                assert_eq!(b.main_chart_target_ref(GROUP), None);
                take_sent_core_commands();
                assert!(crate::hotkeys::new_long(
                    &s.backend,
                    false,
                    b.window_target(GROUP),
                    GROUP,
                    w,
                    c
                ));
                assert!(take_sent_core_commands().is_empty());
            });
            activate(t, BOOK);
            assert_eq!(
                book.update(&mut t.cx, |p, c| p.probe_book(c)).0,
                Some((3, B.into()))
            );
        },
    );
}

/// A legacy book reclaims its hidden Main after AUTO and exposes it only while visible.
#[test]
fn legacy_book_follows_main_while_visible() {
    run(
        concat!(module_path!(), "::legacy_book_follows_main_while_visible"),
        |t| {
            legacy_book(t);
            for mode in [WorkspaceMode::AutoTrading, WorkspaceMode::Classic] {
                t.backend.update(&mut t.cx, |b, c| {
                    assert!(b.set_workspace_mode(GROUP, mode, c));
                });
                t.settle();
            }
            let book = books(t).remove(0);
            assert_eq!(
                book.update(&mut t.cx, |p, c| p.probe_book(c)).0,
                Some((1, A.into()))
            );
            let old = book.read_with(&t.cx, |p, _| p.painted_buy(3));
            take_sent_core_commands();
            assert!(book.update(&mut t.cx, &old));
            accepted(A);
            let mut visual = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
            let bid = visual.update(|w, c| {
                w.refresh();
                w.draw(c).clear();
                book.read(c).bid_and_header(3, w.scale_factor())[0]
            });
            visual.simulate_mouse_move(bid, None, gpui::Modifiers::none());
            visual.update(|w, c| ExchangeBooksPanel::press_over_book(&t.backend, GROUP, w, c));
            accepted(A);
            t.backend.update(&mut t.cx, |b, c| {
                assert!(ExchangeBooksPanel::route_coin(b, GROUP, (3, B.into()), c));
            });
            t.settle();
            finish_navigation();
            assert!(!book.update(&mut t.cx, old));
            assert!(take_sent_core_commands().is_empty());
            assert_eq!(
                book.update(&mut t.cx, |p, c| p.probe_book(c)).0,
                Some((3, B.into()))
            );
            t.with_shell(|s, w, c| {
                let b = s.backend.read(c);
                assert_eq!(b.main_chart_target_ref(GROUP), Some((3, B)));
                assert!(crate::hotkeys::new_long(
                    &s.backend,
                    false,
                    b.window_target(GROUP),
                    GROUP,
                    w,
                    c
                ));
            });
            accepted(B);
            t.act(|s, w, c| {
                s.dock
                    .update(c, |d, c| d.activate_panel_by_name("Orders", w, c))
            });
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(b.main_chart_target_ref(GROUP), None);
                assert_eq!(
                    b.window_target(GROUP),
                    crate::hotkeys::WindowTarget::NoChart
                );
            });
            t.act(|s, w, c| {
                s.dock
                    .update(c, |d, c| d.activate_panel_by_name(BOOK, w, c))
            });
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.main_chart_target(GROUP)),
                Some((3, B.into()))
            );
            t.act(|s, w, c| s.dock.update(c, |d, c| d.remove_panel_by_name(BOOK, w, c)));
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.main_chart_target(GROUP)),
                None
            );
        },
    );
}

/// Only a legacy AUTO surface may insert a chart for an incoming open.
#[test]
fn legacy_auto_opens_a_missing_strip() {
    run(
        concat!(module_path!(), "::legacy_auto_opens_a_missing_strip"),
        |t| {
            t.backend.update(&mut t.cx, |b, c| {
                b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c);
                b.select_auto_workspace_core(GROUP, Some(3), c);
            });
            t.settle();
            let mut hidden = row(&["Orders"]);
            hidden.engine = None;
            choose(t, PresetMode::Auto, &hidden, BlocksSection::default());
            assert!(roster(t, &[]).is_empty());
            t.backend.update(&mut t.cx, |b, c| {
                assert!(ExchangeBooksPanel::route_coin(b, GROUP, (3, B.into()), c))
            });
            t.settle();
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.main_chart_target(GROUP)),
                Some((3, B.into()))
            );
            assert_eq!(roster(t, &[FIRST]), [(3, B.into())]);
        },
    );
}

/// A price painted for the previous mode cannot be reinterpreted as a buy on the new chart.
#[test]
fn price_bindings_do_not_retarget_across_modes() {
    run(
        concat!(
            module_path!(),
            "::price_bindings_do_not_retarget_across_modes"
        ),
        |t| {
            let mode = PresetMode::Manual;
            choose(t, mode, &row(&[FIRST, BOOK]), charts(mode));
            let manual = books(t).remove(0);
            let buy_a = manual.read_with(&t.cx, |p, _| p.painted_buy(3));
            take_sent_core_commands();
            assert!(manual.update(&mut t.cx, &buy_a));
            accepted(A);
            t.backend.update(&mut t.cx, |b, c| {
                b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c);
                b.select_auto_workspace_core(GROUP, Some(3), c);
            });
            t.settle();
            let mode = PresetMode::Auto;
            choose(t, mode, &row(&[OTHER, BOOK]), charts(mode));
            let auto = books(t).remove(0);
            finish_navigation();
            assert!(!manual.update(&mut t.cx, buy_a));
            assert!(take_sent_core_commands().is_empty());
            let buy_b = auto.read_with(&t.cx, |p, _| p.painted_buy(3));
            assert!(auto.update(&mut t.cx, &buy_b));
            accepted(B);
            t.backend.update(&mut t.cx, |b, c| {
                b.set_workspace_mode(GROUP, WorkspaceMode::Classic, c)
            });
            t.settle();
            finish_navigation();
            assert!(!auto.update(&mut t.cx, buy_b));
            assert!(take_sent_core_commands().is_empty());
            let restored = books(t).remove(0);
            let fresh = restored.read_with(&t.cx, |p, _| p.painted_buy(3));
            assert!(restored.update(&mut t.cx, fresh));
            accepted(A);
            // Mode changes leave displaced stacks in the delayed book suspension timer.
            t.cx.executor()
                .advance_clock(std::time::Duration::from_secs(5));
            t.cx.run_until_parked();
        },
    );
}
