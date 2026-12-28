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

/// A version-one dock without charts keeps Main and Add for later, never for a hidden trade.
#[test]
fn legacy_hidden_strip_is_not_a_trading_target() {
    run(
        concat!(
            module_path!(),
            "::legacy_hidden_strip_is_not_a_trading_target"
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
