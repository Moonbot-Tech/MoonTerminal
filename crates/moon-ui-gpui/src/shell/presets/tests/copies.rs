//! Real chart strips, book gestures and isolated profile reloads across editor docks.

use gpui::Entity;
use moon_core::config::presets::{
    Axis, DockEngine, PresetId, PresetMode, PresetNode, PresetTopology, Sections,
    sections::{
        blocks::{
            BlockEntry, BlockSettings, BlocksSection, BooksBlock, ChartBlock, ChartTab, CoinRef,
            CoreRef, TableBlock, TableCores, TableKind, VenueChoice,
        },
        chart_tabs::TabKind,
        chart_view::KindView,
    },
    user,
};
use moon_core::config::{BookKind, WorkspaceMode, paths};
use moon_core::feed::{ExchangeId, Level, OrderBook};
use moon_core::market::{CandleViewCfg, MarketQuantityUnit, OrderSizeRules};
use moon_core::session::take_sent_core_commands;
use moon_core::venue::CoreVenue;
use serde_json::json;

use super::{panel, terminal::Terminal};
use crate::{Backend, panels::ExchangeBooksPanel, test_support::fixtures};

mod navigation;
mod neighbours;
mod preferences;
pub(in crate::shell) mod profile;

const GROUP: &str = "UNIT_01";
const A: &str = "XALPHAUSDT";
const B: &str = "XBETAUSDT";
const FIRST: &str = "ChartTabs";
const OTHER: &str = "ChartTabs~copy";
const BOOK: &str = "ExchangeBooks";
const BOOK2: &str = "ExchangeBooks~copy";

/// Feed the same two raw markets to three isolated synthetic sessions.
pub(in crate::shell) fn seed(b: &mut Backend) {
    *b.session.store_mut() = fixtures::core_store(3, 1, 0, 0, 0);
    b.config.charts_split_by_core = false;
    for core in 1..=3 {
        seed_markets(b, core);
    }
}

/// A second test window needs the same prices on its own first core.
pub(in crate::shell) fn seed_markets(b: &mut Backend, core: u64) {
    b.session
        .seed_venue(core, CoreVenue::from_id(ExchangeId::new(core as _)), "USDT");
    for name in [A, B] {
        b.session.market_source().seed_market(
            core,
            name,
            1.,
            OrderSizeRules {
                unit: MarketQuantityUnit::Coins,
                min_order_usd: Some(1.),
            },
            &OrderBook {
                bids: vec![Level {
                    price: 99.,
                    qty: 5.,
                }],
                asks: vec![Level {
                    price: 101.,
                    qty: 6.,
                }],
            },
        );
    }
}

/// Keep each case on an isolated filesystem and a stack large enough for cold localization.
fn run(test: &str, check: fn(&mut Terminal)) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            let _locale = crate::test_locale::force("en");
            let mut cx = Terminal::app();
            let backend = cx.update(|app| fixtures::backend_with_cores(3, app));
            backend.update(&mut cx, |b, _| {
                seed(b);
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), WorkspaceMode::Classic);
                b.presets.group_mut(GROUP);
                b.presets_writable = true;
                b.auto_dock_automatic_persistence_allowed = true;
            });
            let mut t = Terminal::open(cx, backend, GROUP, [1600., 900.], None);
            check(&mut t);
        })
    });
}

/// Use real dock dividers and borders so a panel between charts has two candidate edges.
pub(in crate::shell) fn row(names: &[&str]) -> PresetTopology {
    let center = match names {
        [] => PresetNode::Empty,
        [name] => panel(name),
        _ => PresetNode::Split {
            axis: Axis::Horizontal,
            children: names.iter().map(|name| (panel(name), None)).collect(),
            fixed_px: None,
        },
    };
    PresetTopology {
        engine: Some(DockEngine::Editor),
        center,
        ..Default::default()
    }
}

/// The chart's own book is off, so the venue remains eligible for an AUTO order.
pub(in crate::shell) fn charts(mode: PresetMode) -> BlocksSection {
    let mut blocks = BlocksSection::default();
    for (name, market, core, tf_min) in [(FIRST, A, 1, 5), (OTHER, B, 2, 15)] {
        let tab = ChartTab {
            id: "main".into(),
            kind: TabKind::Main,
            set: None,
            coin: CoinRef::Fixed(market.into()),
            core: CoreRef::Uid(if mode == PresetMode::Auto { 3 } else { core }),
            view: Some(KindView {
                candle_view: CandleViewCfg {
                    tf_min,
                    ..Default::default()
                },
                orderbook_enabled: Some(false),
                ..Default::default()
            }),
            main_detects: None,
        };
        blocks.entries.insert(
            name.into(),
            BlockEntry {
                settings: Some(BlockSettings::Chart(ChartBlock {
                    tabs: vec![tab],
                    shown: Some("main".into()),
                    strip: None,
                })),
                ..Default::default()
            },
        );
    }
    blocks
}

/// Install through the file-backed picker so every observer sees the production transition.
pub(in crate::shell) fn choose(
    t: &mut Terminal,
    mode: PresetMode,
    tree: &PresetTopology,
    blocks: BlocksSection,
) -> PresetId {
    let (dock, key) = if mode == PresetMode::Manual {
        ("manual_dock", "blocks")
    } else {
        ("auto_dock", "auto_blocks")
    };
    let preset = user::snapshot(
        "Pairs",
        mode,
        Sections::from([(dock.into(), json!(tree)), (key.into(), json!(blocks))]),
    )
    .unwrap();
    let id = t.backend.update(&mut t.cx, |b, _| {
        b.presets
            .add_user(&paths::user_presets_dir(), preset, &[], false)
            .unwrap()
    });
    t.choose(&id);
    id
}

/// Find the actual painted books in screen order and sample the live market source.
pub(in crate::shell) fn books(t: &mut Terminal) -> Vec<Entity<ExchangeBooksPanel>> {
    t.cx.update(|app| {
        let mut panels: Vec<_> = t
            .backend
            .read(app)
            .book_panels
            .iter()
            .filter_map(|p| p.upgrade())
            .filter_map(|p| Some((p.read(app).painted_left()?, p)))
            .collect();
        panels.sort_by(|a, b| a.0.total_cmp(&b.0));
        panels
            .into_iter()
            .map(|(_, p)| {
                p.update(app, |p, c| p.probe_book(c));
                p
            })
            .collect()
    })
}

/// Insist on the actual command accepted by the channel, including its destination.
fn accepted(market: &str) {
    let sent = take_sent_core_commands();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].core, 3);
    assert_eq!(sent[0].action, "place order");
    assert!(
        sent[0].command.contains(&format!("market: {market:?}")),
        "{sent:?}"
    );
}

/// A covered left neighbour cannot authorize its painted press against the new right neighbour.
#[test]
fn neighbour_switch_refuses_old_price() {
    run(
        concat!(module_path!(), "::neighbour_switch_refuses_old_price"),
        |t| {
            let mode = PresetMode::Manual;
            let mut tree = row(&[FIRST, BOOK, OTHER]);
            if let PresetNode::Split { children, .. } = &mut tree.center {
                children[0].0 = PresetNode::Tabs {
                    panels: vec![FIRST.into(), "Orders".into()],
                    active: Some(FIRST.into()),
                };
            }
            choose(t, mode, &tree, charts(mode));
            t.backend.update(&mut t.cx, |b, _| {
                let hosts = b.preset_charts.get_mut(GROUP).unwrap();
                hosts.rested = Some(hosts.by_name[OTHER].panes.first().unwrap().clone());
                assert_eq!(b.books_target_ref(GROUP), Some((2, B)));
            });
            let p = books(t).remove(0);
            let first = p.update(&mut t.cx, |p, c| p.probe_book(c));
            assert_eq!(first.0, Some((1, A.into())));
            let press = p.read_with(&t.cx, |p, _| p.painted_buy(3));
            take_sent_core_commands();
            assert!(p.update(&mut t.cx, &press));
            accepted(A);
            t.act(|shell, window, cx| {
                shell
                    .dock
                    .update(cx, |d, c| d.activate_panel_by_name("Orders", window, c))
            });
            take_sent_core_commands();
            assert!(!p.update(&mut t.cx, &press));
            assert!(take_sent_core_commands().is_empty());
            assert_eq!(
                p.update(&mut t.cx, |p, c| p.probe_book(c)).0,
                Some((2, B.into()))
            );
            choose(t, mode, &row(&[BOOK]), BlocksSection::default());
            let p = books(t).remove(0);
            assert_eq!(p.update(&mut t.cx, |p, c| p.probe_book(c)).0, None);
            take_sent_core_commands();
            assert!(!p.update(&mut t.cx, press));
            assert!(take_sent_core_commands().is_empty());
        },
    );
}

/// A table between the rightmost chart and the book prevents either plot from lending its axis.
#[test]
fn separated_book_tracks_the_rested_chart_without_an_inset() {
    run(
        concat!(
            module_path!(),
            "::separated_book_tracks_the_rested_chart_without_an_inset"
        ),
        |t| {
            let mode = PresetMode::Manual;
            choose(t, mode, &row(&[FIRST, OTHER, "Orders", BOOK]), charts(mode));
            let p = books(t).remove(0);
            for (host, core, market) in [(OTHER, 2, B), (FIRST, 1, A)] {
                t.backend.update(&mut t.cx, |b, _| {
                    let hosts = b.preset_charts.get_mut(GROUP).unwrap();
                    hosts.rested = Some(hosts.by_name[host].panes.first().unwrap().clone());
                });
                let (target, _, aligned) = p.update(&mut t.cx, |p, c| p.probe_book(c));
                assert_eq!(target, Some((core, market.to_owned())));
                assert!(!aligned);
            }
        },
    );
}

/// An accepted order lights both columns without suppressing a deliberate second press.
#[test]
fn shared_placement_feedback_allows_repeats() {
    run(
        concat!(module_path!(), "::shared_placement_feedback_allows_repeats"),
        |t| {
            let mode = PresetMode::Manual;
            choose(t, mode, &row(&[BOOK, FIRST, BOOK2]), charts(mode));
            let pair = books(t);
            assert_eq!(pair.len(), 2);
            for p in &pair {
                p.update(&mut t.cx, |p, c| p.probe_book(c));
                let press = p.read_with(&t.cx, |p, _| p.painted_buy(3));
                take_sent_core_commands();
                assert!(p.update(&mut t.cx, press));
                accepted(A);
                for reader in &pair {
                    assert!(reader.update(&mut t.cx, |p, c| p.probe_book(c)).1);
                }
            }
            t.backend.update(&mut t.cx, |b, c| {
                b.edit_block(
                    GROUP,
                    BOOK2,
                    |e| {
                        e.settings = Some(BlockSettings::Books(BooksBlock {
                            style: Some(BookKind::Ladder),
                            coin: CoinRef::Fixed(B.into()),
                            venues: None,
                        }))
                    },
                    c,
                );
            });
            assert_eq!(
                pair[1].update(&mut t.cx, |p, c| p.probe_book(c)).0,
                Some((1, B.into()))
            );
            assert!(!pair[1].read_with(&t.cx, |p, _| p.queued_mark()));
            assert!(pair[0].read_with(&t.cx, |p, _| p.queued_mark()));
            t.cx.executor()
                .advance_clock(std::time::Duration::from_secs(2));
            t.cx.run_until_parked();
            for reader in &pair {
                assert!(!reader.update(&mut t.cx, |p, c| p.probe_book(c)).1);
            }
        },
    );
}

/// Changing the selected AUTO core invalidates an already painted row; removal drops leases.
#[test]
fn auto_book_uses_only_selected_core() {
    run(
        concat!(module_path!(), "::auto_book_uses_only_selected_core"),
        |t| {
            t.backend.update(&mut t.cx, |b, c| {
                b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c);
                b.select_auto_workspace_core(GROUP, Some(3), c);
            });
            t.settle();
            let mode = PresetMode::Auto;
            choose(t, mode, &row(&[FIRST, BOOK]), charts(mode));
            let p = books(t).remove(0);
            let press = p.read_with(&t.cx, |p, _| p.painted_buy(3));
            take_sent_core_commands();
            assert!(p.update(&mut t.cx, &press));
            accepted(A);
            t.backend.update(&mut t.cx, |b, c| {
                assert!(b.select_auto_workspace_core(GROUP, Some(1), c));
            });
            take_sent_core_commands();
            assert!(!p.update(&mut t.cx, press));
            assert!(take_sent_core_commands().is_empty());
            choose(t, mode, &row(&[FIRST]), charts(mode));
            p.update(&mut t.cx, |p, c| {
                p.probe_book(c);
                assert!(!p.has_subscriptions());
            });
        },
    );
}

/// Read the actual host roster and the markets owned by each strip, without deduplication.
fn roster(t: &mut Terminal, order: &[&str]) -> Vec<(u64, String)> {
    t.backend.read_with(&t.cx, |b, _| {
        let hosts = &b.preset_charts[GROUP];
        assert_eq!(hosts.order, order);
        let mut open: Vec<_> = hosts.live().flat_map(|(_, s)| s.open.clone()).collect();
        open.sort();
        open
    })
}

/// A parked strip keeps its own charts. A removed one hands its charts to the next Main once.
#[test]
fn dock_removal_and_mode_parking_have_different_owners() {
    run(
        concat!(
            module_path!(),
            "::dock_removal_and_mode_parking_have_different_owners"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let both = choose(t, mode, &row(&[OTHER, FIRST]), BlocksSection::default());
            let open = |t: &mut Terminal, core, market: &str| {
                t.backend.update(&mut t.cx, |b, c| {
                    b.open_on_main((core, market.into()), false);
                    c.notify();
                });
                t.settle();
            };
            open(t, 2, B);
            let markets = vec![(2, B.to_owned())];
            assert_eq!(roster(t, &[OTHER, FIRST]), markets);
            t.backend.update(&mut t.cx, |b, c| {
                b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c);
            });
            t.settle();
            t.backend.read_with(&t.cx, |b, _| {
                let hosts = &b.preset_charts[GROUP];
                assert!(hosts.parked.iter().any(|name| name == OTHER));
                assert!(hosts.named(OTHER).is_none());
                assert_eq!(hosts.by_name[OTHER].open, markets);
            });
            t.backend.update(&mut t.cx, |b, c| {
                b.set_workspace_mode(GROUP, WorkspaceMode::Classic, c);
            });
            t.settle();
            assert_eq!(roster(t, &[OTHER, FIRST]), markets);
            choose(t, mode, &row(&[FIRST]), BlocksSection::default());
            assert_eq!(roster(t, &[FIRST]), markets);
            choose(t, mode, &row(&["Orders"]), BlocksSection::default());
            assert!(roster(t, &[]).is_empty());
            assert!(matches!(
                t.backend.read_with(&t.cx, |b, _| b.window_target(GROUP)),
                crate::hotkeys::WindowTarget::NoChart
            ));
            t.choose(&both);
            assert_eq!(roster(t, &[OTHER, FIRST]), markets);
            t.act(|s, w, c| s.dock.update(c, |d, c| d.remove_panel_by_name(OTHER, w, c)));
            assert_eq!(roster(t, &[FIRST]), markets);
        },
    );
}

/// A change to parking alone must drain the abandoned strip exactly once.
#[test]
fn discarded_parked_strip_hands_over_without_a_reorder() {
    run(
        concat!(
            module_path!(),
            "::discarded_parked_strip_hands_over_without_a_reorder"
        ),
        |t| {
            choose(
                t,
                PresetMode::Manual,
                &row(&[OTHER, FIRST]),
                BlocksSection::default(),
            );
            t.backend.update(&mut t.cx, |b, c| {
                b.open_on_main((2, B.into()), false);
                c.notify();
            });
            t.settle();
            let other = t.backend.read_with(&t.cx, |b, c| {
                b.preset_charts[GROUP]
                    .named(OTHER)
                    .unwrap()
                    .read(c)
                    .preset_view(c)
            });
            assert!(other.main.is_some());
            for parked in [vec![OTHER.to_string()], vec![], vec![]] {
                t.backend.update(&mut t.cx, |b, c| {
                    b.sync_chart_hosts(GROUP, &[FIRST.into()], &parked, c)
                });
                t.cx.run_until_parked();
                let open = roster(t, &[FIRST]);
                if parked.is_empty() {
                    assert_eq!(open, [(2, B.to_owned())]);
                } else {
                    assert!(open.is_empty());
                }
            }
        },
    );
}
