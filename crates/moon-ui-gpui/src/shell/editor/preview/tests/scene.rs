//! Real scene slots under the input shield, plus the hidden siblings retained across edits.

use gpui::{Modifiers, MouseButton, VisualTestContext, point};
use moon_core::config::{
    ChartBucket,
    presets::{PresetNode, sections::columns::TableColumns},
};

use super::*;
use crate::{
    chart_tabs::ChartTabs,
    panels::{ExchangeBooksPanel, OrdersPanel},
    persistence::chart_persist::ChartTabSpec,
};

/// Start with an unanchored, populated feed. Merely constructing News used to mark it read.
#[test]
fn reading_a_news_preview_preserves_the_unread_ring() {
    use moon_core::feed::{FeedMsg, NewsItem, NewsSnapshot};
    use moon_ui::Panel as _;
    run(
        concat!(
            module_path!(),
            "::reading_a_news_preview_preserves_the_unread_ring"
        ),
        |t, slot| {
            t.backend.update(&mut t.cx, |b, _| {
                assert_eq!(b.tab_badges.watermark("News", GROUP), 0);
                b.session
                    .store_mut()
                    .core_mut(2)
                    .unwrap()
                    .apply(FeedMsg::News(NewsSnapshot {
                        items: vec![NewsItem {
                            id: "item".into(),
                            time_ms: 1234,
                            en: "Update".into(),
                            ..Default::default()
                        }],
                        catalog: Vec::new(),
                    }));
            });
            let before = t.backend.read_with(&t.cx, |b, _| stores(b));
            let files = profile();
            let mut d = draft(&["News"]);
            set(&mut d, K::News, 1);
            let panels = t.with_shell(|s, w, cx| {
                let mut p = Previews::new(s, cx);
                p.sync_draft(&d, w, cx);
                p
            });
            let view = panels.view("News").unwrap();
            slot.update(&mut t.cx, |slot, c| {
                slot.panel = Some(view.clone());
                c.notify();
            });
            t.settle();
            let news = view.downcast::<crate::panels::NewsView>().ok().unwrap();
            assert!(t.with_shell(|_, w, cx| {
                news.update(cx, |news, c| news.title_suffix(w, c).is_some())
            }));
            unchanged(t, &before, &files, "news");
        },
    );
}

/// A real Add tab can request data. Record its complete traffic with and without a scene
/// so even one additional request for the same market would fail the comparison.
fn replay_detect(preview: bool) -> Vec<(u64, String, String)> {
    let (mut t, _) = open_scene();
    let panels = preview.then(|| {
        let mut d = draft(&["ChartTabs"]);
        let mut value = entry(K::Chart, 1);
        let Some(S::Chart(chart)) = &mut value.settings else {
            unreachable!()
        };
        chart.tabs[1].coin = CoinRef::Stack;
        chart.tabs[1].core = CoreRef::All;
        d.apply(
            EditOp::SetBlock {
                name: "ChartTabs".into(),
                entry: Box::new(value),
            },
            AREA,
        )
        .unwrap();
        let panels = t.with_shell(|s, w, cx| {
            let mut p = Previews::new(s, cx);
            p.sync_draft(&d, w, cx);
            p
        });
        assert_eq!(displayed(&t, &panels, "ChartTabs"), None);
        panels
    });
    let sent = take_sent_core_commands();
    assert!(sent.is_empty(), "opening the scene sent {sent:?}");
    t.backend.update(&mut t.cx, |b, cx| {
        let src = fixtures::core_store(1, 1, 0, 0, 1);
        let mut row = (**src.core(1).unwrap().detects.front().unwrap()).clone();
        row.market = B.into();
        row.add_to_chart = 3;
        row.keep_in_chart_secs = 0;
        b.session
            .store_mut()
            .core_mut(2)
            .unwrap()
            .apply(moon_core::feed::FeedMsg::Detects(vec![row]));
        cx.notify();
    });
    t.settle();
    assert!(t.backend.read_with(&t.cx, |b, c| {
        b.preset_charts[GROUP]
            .named("ChartTabs")
            .unwrap()
            .read(c)
            .preset_kinds(c)
            .contains(&TabKind::Add)
    }));
    if let Some(panels) = panels {
        assert_eq!(displayed(&t, &panels, "ChartTabs"), None);
        drop(panels);
    }
    t.settle();
    take_sent_core_commands()
        .into_iter()
        .map(|message| (message.core, message.action, message.command))
        .collect()
}

/// A detect reaches the real host, including when its matching scene tab has no market yet.
#[test]
fn a_detect_only_enters_the_running_strip() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::a_detect_only_enters_the_running_strip"),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let live = replay_detect(false);
                let with_preview = replay_detect(true);
                assert!(
                    live.iter().any(|(id, _, cmd)| *id == 2 && cmd.contains(B)),
                    "missing live request for {B}: {live:?}"
                );
                assert_eq!(with_preview, live);
            });
        },
    );
}

/// Read the market the scene actually displays, independently of saved preferences.
fn displayed(t: &Terminal, panels: &Previews, name: &str) -> Option<(u64, String)> {
    let chart = panels
        .view(name)
        .unwrap()
        .downcast::<ChartTabs>()
        .ok()
        .unwrap();
    chart.read_with(&t.cx, |chart, cx| chart.scene_market(cx))
}

/// A shared book must sample the edited neighbour. A fixed book keeps its own market.
#[test]
fn scene_books_and_tabs_use_their_own_market_and_release_sets() {
    run(
        concat!(
            module_path!(),
            "::scene_books_and_tabs_use_their_own_market_and_release_sets"
        ),
        |t, _| {
            t.backend.update(&mut t.cx, |b, _| {
                let mut spec = ChartTabSpec::new(GROUP.into(), 100_006, ChartBucket::Shared);
                spec.custom_coins = Some(vec![(3, A.into())]);
                b.chart_specs.push(spec);
            });
            let mut d = draft(&["ChartTabs", "ExchangeBooks"]);
            let sync = |t: &mut Terminal, panels: &mut Previews, d: &Draft| {
                t.with_shell(|_, w, cx| panels.sync_draft(d, w, cx));
            };
            let mut panels = t.with_shell(|s, _, cx| Previews::new(s, cx));
            let before = t.backend.read_with(&t.cx, |b, _| stores(b));
            let files = profile();
            set(&mut d, K::Books, 1);
            for (n, expected) in [(0, (2, B)), (1, (2, A)), (2, (3, A))] {
                set(&mut d, K::Chart, n);
                sync(t, &mut panels, &d);
                let expected = Some((expected.0, expected.1.to_owned()));
                assert_eq!(displayed(t, &panels, "ChartTabs"), expected);
                let book = panels
                    .view("ExchangeBooks")
                    .unwrap()
                    .downcast::<ExchangeBooksPanel>()
                    .ok()
                    .unwrap();
                let (target, queued, _) = book.update(&mut t.cx, |b, c| b.probe_book(c));
                assert_eq!(target, expected);
                assert!(!queued && !book.read_with(&t.cx, |b, _| b.has_subscriptions()));
                let chart = panels
                    .view("ChartTabs")
                    .unwrap()
                    .downcast::<ChartTabs>()
                    .ok()
                    .unwrap();
                let view = chart.read_with(&t.cx, |p, c| p.preset_view(c));
                assert_eq!(
                    view.main.unwrap().candle_view.tf_min,
                    if n % 2 == 0 { 15 } else { 5 }
                );
                unchanged(t, &before, &files, "chart and shared book");
            }
            let copy = d
                .apply_with_sets(EditOp::Duplicate("ChartTabs".into()), AREA, |_| {
                    Some(100_009)
                })
                .unwrap();
            sync(t, &mut panels, &d);
            assert_eq!(displayed(t, &panels, &copy.name), Some((3, A.into())));
            assert!(d.undo());
            sync(t, &mut panels, &d);
            assert!(panels.view(&copy.name).is_none());
            assert!(
                d.declared_sets().contains(&100_009),
                "redo still owns the set"
            );
            unchanged(t, &before, &files, "reserve sets");
            let gone = panels.view("ChartTabs").unwrap().downgrade();
            drop(panels);
            t.settle();
            assert!(gone.upgrade().is_none());
            assert!(
                d.declared_sets().contains(&100_009),
                "the journal outlives the scene"
            );
            // Apply the saved addresses to the synthetic manual workspace. The allocator
            // must still skip the copied number without any preview entity around.
            assert!(d.redo());
            t.backend.update(&mut t.cx, |b, _| {
                b.presets
                    .group_mut(GROUP)
                    .live_manual
                    .blocks
                    .clone_from(&d.view().blocks);
            });
            let live = t.backend.read_with(&t.cx, |b, _| {
                b.preset_charts[GROUP].named("ChartTabs").unwrap()
            });
            assert_eq!(
                live.update(&mut t.cx, |s, c| s.allocate_live_number(c)),
                Some(100_010)
            );
            assert!(take_sent_core_commands().is_empty());
        },
    );
}

/// The venue on the draft chart is absent from the draft book, even when the real dock
/// draws a book on a different venue for the same coin.
#[test]
fn venues_follow_the_draft_book_toggle_without_leasing_depth() {
    run(
        concat!(
            module_path!(),
            "::venues_follow_the_draft_book_toggle_without_leasing_depth"
        ),
        |t, slot| {
            let mut d = draft(&["ChartTabs", "ExchangeBooks"]);
            set(&mut d, K::Books, 1);
            let mut panels = t.with_shell(|s, _, cx| Previews::new(s, cx));
            let before = t.backend.read_with(&t.cx, |b, _| stores(b));
            let files = profile();
            let mut visual = VisualTestContext::from_window(t.window.into(), &t.cx);
            for drawn in [true, false, true] {
                let mut value = entry(K::Chart, 1);
                let Some(S::Chart(chart)) = &mut value.settings else {
                    unreachable!()
                };
                chart.tabs[1].view.as_mut().unwrap().orderbook_enabled = Some(drawn);
                d.apply(
                    EditOp::SetBlock {
                        name: "ChartTabs".into(),
                        entry: Box::new(value),
                    },
                    AREA,
                )
                .unwrap();
                t.with_shell(|_, w, cx| panels.sync_draft(&d, w, cx));
                let view = panels.view("ExchangeBooks").unwrap();
                slot.update(&mut t.cx, |s, c| {
                    s.panel = Some(view.clone());
                    c.notify();
                });
                t.settle();
                let book = view.downcast::<ExchangeBooksPanel>().ok().unwrap();
                assert!(!book.read_with(&t.cx, |b, _| b.has_subscriptions()));
                assert!(visual.debug_bounds("books-title-1").is_some());
                assert_eq!(visual.debug_bounds("books-title-2").is_none(), drawn);
                assert!(visual.debug_bounds("books-title-3").is_some());
                unchanged(t, &before, &files, "drawn book");
            }
        },
    );
}

/// Changing the live host or a second draft with the same keys must not retarget a preview.
#[test]
fn shared_coin_is_captured_once_per_binding_and_editor() {
    run(
        concat!(
            module_path!(),
            "::shared_coin_is_captured_once_per_binding_and_editor"
        ),
        |t, _| {
            let mut a = draft(&["ChartTabs"]);
            set(&mut a, K::Chart, 1);
            let mut first = t.with_shell(|s, w, cx| {
                let mut p = Previews::new(s, cx);
                p.sync_draft(&a, w, cx);
                p
            });
            assert_eq!(displayed(t, &first, "ChartTabs"), Some((2, A.into())));
            t.backend.update(&mut t.cx, |b, cx| {
                assert!(b.open_on_main_if_authorized(Some(GROUP), (1, B.into()), false));
                cx.notify();
            });
            t.settle();
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.main_chart_target(GROUP)),
                Some((1, B.into()))
            );
            set(&mut a, K::Chart, 4);
            t.with_shell(|_, w, cx| first.sync_draft(&a, w, cx));
            let other = t.with_shell(|s, w, cx| {
                let mut p = Previews::new(s, cx);
                p.sync_draft(&a, w, cx);
                p
            });
            assert_eq!(displayed(t, &other, "ChartTabs"), Some((2, B.into())));
            assert_eq!(displayed(t, &first, "ChartTabs"), Some((2, A.into())));
            assert_ne!(
                other.view("ChartTabs").unwrap().entity_id(),
                first.view("ChartTabs").unwrap().entity_id()
            );
        },
    );
}

/// Drop a scene without notifying the backend again. Even a silent feed must lose its listener.
#[test]
fn closing_a_mixed_scene_releases_observers_on_a_quiet_feed() {
    run(
        concat!(
            module_path!(),
            "::closing_a_mixed_scene_releases_observers_on_a_quiet_feed"
        ),
        |t, _| {
            let names = K::ALL
                .iter()
                .map(|k| k.panel_name().to_owned())
                .collect::<Vec<_>>();
            let mut tree = copies::row(&[]);
            tree.center = PresetNode::Tabs {
                panels: names,
                active: Some("ChartTabs".into()),
            };
            let mut d = with_layout(tree);
            for &k in K::ALL {
                set(&mut d, k, 1);
            }
            let before = t.backend.read_with(&t.cx, |b, _| stores(b));
            let files = profile();
            let subscriptions = crate::panels::instance::subscriptions;
            let initial = subscriptions();
            let entities = t.cx.update(|app| app.leak_detector_snapshot());
            let mut p = t.with_shell(|s, _, cx| Previews::new(s, cx));
            for &k in K::ALL {
                d.show(k.panel_name());
                t.with_shell(|_, w, cx| p.sync_draft(&d, w, cx));
                assert!(p.view(k.panel_name()).is_some());
                t.settle();
            }
            assert!(subscriptions() > initial);
            drop(p);
            t.settle();
            assert_eq!(subscriptions(), initial);
            t.cx.update(|app| app.assert_no_new_leaks(&entities));
            unchanged(t, &before, &files, "cancel on a quiet feed");
        },
    );
}

/// A dozen AUTO tables survive rail, selection and column edits over an untouched live dock.
#[test]
fn twelve_tables_rebind_once_without_rebuilding_or_leaking() {
    run(
        concat!(
            module_path!(),
            "::twelve_tables_rebind_once_without_rebuilding_or_leaking"
        ),
        |t, _| {
            let names: Vec<_> = (0..12).map(|i| format!("Orders~{i:04}")).collect();
            let mut tree = copies::row(&[]);
            tree.center = PresetNode::Tabs {
                panels: names.clone(),
                active: names.first().cloned(),
            };
            let mut d = draft_in(PresetMode::Auto, tree);
            let dump = |t: &Terminal| {
                t.shell
                    .read_with(&t.cx, |s, app| s.dock.read(app).dump(app))
            };
            let original_dock = dump(t);
            let edit = |d: &mut Draft, name: &str, keys: [&str; 2]| {
                let mut value = entry(K::Orders, 1);
                let Some(S::Table(table)) = value.settings.as_mut() else {
                    unreachable!()
                };
                table.columns = Some(TableColumns {
                    order: keys.into_iter().map(str::to_owned).collect(),
                    visible: vec!["core".into(), "size".into()],
                });
                d.apply(
                    EditOp::SetBlock {
                        name: name.into(),
                        entry: Box::new(value),
                    },
                    AREA,
                )
                .unwrap();
            };
            for name in &names {
                edit(&mut d, name, ["size", "core"]);
            }
            let before = t.backend.read_with(&t.cx, |b, _| stores(b));
            let files = profile();
            let subscriptions = crate::panels::instance::subscriptions;
            let initial = subscriptions();
            let entities = t.cx.update(|app| app.leak_detector_snapshot());
            let mut panels = t.with_shell(|s, w, cx| {
                let mut p = Previews::new(s, cx);
                p.sync_draft(&d, w, cx);
                p
            });
            let ids = |t: &Terminal, panels: &Previews| {
                names
                    .iter()
                    .map(|name| {
                        let view = panels
                            .view(name)
                            .unwrap()
                            .downcast::<OrdersPanel>()
                            .ok()
                            .unwrap();
                        (
                            view.entity_id(),
                            view.read_with(&t.cx, |p, _| p.table_state().entity_id()),
                        )
                    })
                    .collect::<Vec<_>>()
            };
            let builds = |t: &Terminal, panels: &Previews| {
                names
                    .iter()
                    .map(|name| {
                        let panel = panels
                            .view(name)
                            .unwrap()
                            .downcast::<OrdersPanel>()
                            .ok()
                            .unwrap();
                        panel.read_with(&t.cx, |v, _| v.preview_cache_builds())
                    })
                    .collect::<Vec<_>>()
            };
            let original = ids(t, &panels);
            let mut expected = vec![0; names.len()];
            expected[0] = 1;
            assert_eq!(
                builds(t, &panels),
                expected,
                "only the visible table reads rows"
            );
            assert_eq!(
                original
                    .iter()
                    .collect::<std::collections::HashSet<_>>()
                    .len(),
                names.len()
            );
            let mounted = t.cx.update(|app| app.leak_detector_snapshot());
            let observers = subscriptions();
            assert!(observers >= initial + names.len());
            let chosen = &names[7];
            d.show(chosen);
            edit(&mut d, chosen, ["core", "size"]);
            expected[7] = 1;
            for width in [90., 340., 220., 120.] {
                d.apply(EditOp::RailWidth(width), AREA).unwrap();
                t.with_shell(|_, w, cx| panels.sync_draft(&d, w, cx));
                t.backend.update(&mut t.cx, |_, cx| cx.notify());
                t.settle();
                assert_eq!(original, ids(t, &panels));
                assert_eq!(builds(t, &panels), expected, "one catch-up, no resize work");
                assert_eq!(subscriptions(), observers);
                assert_eq!(dump(t), original_dock);
            }
            for name in &names {
                let view = panels
                    .view(name)
                    .unwrap()
                    .downcast::<OrdersPanel>()
                    .ok()
                    .unwrap();
                view.read_with(&t.cx, |p, app| {
                    let table = p.table_state();
                    let first = table.read(app).column_order.first().unwrap().to_string();
                    assert_eq!(first, if name == chosen { "core" } else { "size" });
                });
            }
            t.cx.update(|app| app.assert_no_new_leaks(&mounted));
            unchanged(t, &before, &files, "twelve tabs before feed");
            let old = t.backend.read_with(&t.cx, |b, _| {
                b.session.store().core(2).unwrap().orders.clone()
            });
            super::regression::covered::publish_order(t);
            expected[7] += 1;
            assert_eq!(builds(t, &panels), expected, "covered copies skip the feed");
            // Restore the original rows through a second feed revision, then compare the
            // complete store with the original snapshot, including the order data itself.
            t.backend.update(&mut t.cx, |b, cx| {
                b.session
                    .store_mut()
                    .core_mut(2)
                    .unwrap()
                    .apply(moon_core::feed::FeedMsg::Orders(old.into()));
                cx.notify();
            });
            t.settle();
            expected[7] += 1;
            assert_eq!(builds(t, &panels), expected, "one build per publication");
            drop(panels);
            t.settle();
            t.cx.update(|app| app.assert_no_new_leaks(&entities));
            assert_eq!(subscriptions(), initial);
            unchanged(t, &before, &files, "twelve tabs");
        },
    );
}

/// Press through the actual capture and occlusion layers over each live family and its replacement.
#[test]
fn painted_charts_books_and_rows_give_no_hover_focus_menu_or_command() {
    run(
        concat!(
            module_path!(),
            "::painted_charts_books_and_rows_give_no_hover_focus_menu_or_command"
        ),
        |t, slot| {
            let mut d = draft(&["ChartTabs", "Orders", "ExchangeBooks"]);
            let mut panels = t.with_shell(|s, _, cx| Previews::new(s, cx));
            let mut visual = VisualTestContext::from_window(t.window.into(), &t.cx);
            let before = t.backend.read_with(&t.cx, |b, _| stores(b));
            let files = profile();
            for replaced in [false, true] {
                if replaced {
                    set(&mut d, K::Chart, 0);
                    set(&mut d, K::Books, 2);
                    set(&mut d, K::Orders, 1);
                }
                t.with_shell(|_, w, cx| panels.sync_draft(&d, w, cx));
                for name in ["ChartTabs", "ExchangeBooks", "Orders"] {
                    let view = panels.view(name).unwrap();
                    let live = t.with_shell(|s, _, c| {
                        crate::panels::instance::live::view(s.dock.entity_id(), name, c)
                            .expect(name)
                            .entity_id()
                    });
                    // The book must follow the scene even if only its neighbouring chart changed.
                    assert_eq!(
                        view.entity_id() == live,
                        !replaced && name != "ExchangeBooks",
                        "{name}"
                    );
                    slot.update(&mut t.cx, |slot, c| {
                        slot.panel = Some(view.clone());
                        c.notify();
                    });
                    t.settle();
                    let at = match name {
                        "Orders" => {
                            let col = visual
                                .debug_bounds("orders-table:header-title:token")
                                .expect("token column");
                            let row = visual
                                .debug_bounds("moon-table-cell-0-0")
                                .expect("order row");
                            point(col.center().x, row.center().y)
                        }
                        "ExchangeBooks" => {
                            let book = view.downcast::<ExchangeBooksPanel>().ok().unwrap();
                            let target = book.update(&mut t.cx, |b, c| {
                                let target = b.probe_book(c).0.expect("market");
                                c.notify();
                                target
                            });
                            assert_eq!(target.1, if replaced { B } else { A });
                            t.settle();
                            // Either chart may already show its own book. Pick another exchange.
                            visual.update(|w, c| {
                                w.refresh();
                                let _ = w.draw(c);
                                book.read(c).bid_and_header(3, w.scale_factor())[0]
                            })
                        }
                        _ => {
                            assert!(displayed(t, &panels, name).is_some());
                            point(px(420.), px(280.))
                        }
                    };
                    let focus = visual.update(|w, c| w.focused(c));
                    visual.simulate_mouse_move(at, None, Modifiers::none());
                    for button in [MouseButton::Left, MouseButton::Right] {
                        visual.simulate_mouse_down(at, button, Modifiers::none());
                        visual.simulate_mouse_up(at, button, Modifiers::none());
                    }
                    t.cx.executor()
                        .advance_clock(std::time::Duration::from_millis(500));
                    t.settle();
                    assert!(
                        focus == visual.update(|w, c| w.focused(c)),
                        "focus moved to {name}"
                    );
                    assert!(
                        !t.window
                            .read_with(&t.cx, |root, _| root.has_active_context_menu())
                            .unwrap(),
                        "{name}"
                    );
                    unchanged(t, &before, &files, name);
                }
            }
        },
    );
}
