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

/// A legacy book exposes the retained Main only until its tab is covered or removed.
#[test]
fn legacy_book_follows_main_while_visible() {
    run(
        concat!(module_path!(), "::legacy_book_follows_main_while_visible"),
        |t| {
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
