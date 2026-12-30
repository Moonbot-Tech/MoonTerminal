//! Edits reserve addresses while the real strips continue handling markets.
use super::*;
use crate::persistence::chart_persist::{self, ChartTabSpec};
use moon_core::config::{
    ChartBucket,
    presets::sections::{
        blocks::{BlockEntry, BlockSettings, ChartBlock, ChartTab, CoinRef, CoreRef},
        chart_tabs::TabKind,
    },
};

/// Either installed feed may admit the alert. The ordinary Add route remains independent.
#[test]
fn main_follows_either_detects_copy_in_both_orders() {
    run(
        concat!(
            module_path!(),
            "::main_follows_either_detects_copy_in_both_orders"
        ),
        |t| {
            use moon_core::config::{DetectViewCfg, presets::sections::blocks::DetectsBlock};
            let host = "ChartTabs";
            let feeds = ["Detects", "Detects~copy"];
            let mut blocks = BlocksSection::default();
            blocks.entries.insert(
                host.into(),
                BlockEntry {
                    settings: Some(BlockSettings::Chart(ChartBlock {
                        tabs: vec![ChartTab {
                            id: "main".into(),
                            kind: TabKind::Main,
                            set: None,
                            coin: CoinRef::Stack,
                            core: CoreRef::Active,
                            view: None,
                            main_detects: Some(true),
                        }],
                        shown: Some("main".into()),
                        strip: None,
                    })),
                    ..Default::default()
                },
            );
            copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&[host, feeds[0], feeds[1]]),
                blocks,
            );
            for (core, enabled, expected) in [
                (3, [false, true], true),
                (2, [true, false], true),
                (1, [false, false], false),
            ] {
                let market = "XBETAUSDT";
                t.backend.update(&mut t.cx, |b, c| {
                    for (name, show_add_to_chart) in feeds.into_iter().zip(enabled) {
                        b.edit_block(
                            GROUP,
                            name,
                            |entry| {
                                entry.settings = Some(BlockSettings::Detects(DetectsBlock {
                                    view: Box::new(DetectViewCfg {
                                        show_add_to_chart,
                                        ..Default::default()
                                    }),
                                }))
                            },
                            c,
                        );
                    }
                    assert!(!b.detects_view.shows_add_to_chart(GROUP));
                });
                t.settle();
                t.backend.update(&mut t.cx, |b, c| {
                    let src = fixtures::core_store(1, 1, 0, 0, 1);
                    let mut row = (**src.core(1).unwrap().detects.front().unwrap()).clone();
                    row.market = market.into();
                    row.time_ms = moon_chart::paint::now_unix_ms();
                    row.keep_alert_secs = 60;
                    row.sound_alert = true;
                    row.add_to_chart = 7;
                    row.keep_in_chart_secs = 0;
                    b.session
                        .store_mut()
                        .core_mut(core)
                        .unwrap()
                        .apply(moon_core::feed::FeedMsg::Detects(vec![row]));
                    c.notify();
                });
                t.settle();
                t.backend.read_with(&t.cx, |b, c| {
                    let hosts = &b.preset_charts[GROUP];
                    let strip = hosts.named(host).unwrap();
                    assert!(
                        strip.read(c).add_has_market(7, (core, market.into()), c),
                        "{enabled:?} Add"
                    );
                    assert_eq!(
                        strip.read(c).main_has_market((core, market.into()), c),
                        expected,
                        "{enabled:?}"
                    );
                });
            }
        },
    );
}

/// A detect must reach its real numbered stack while a manual open is carried on Main.
fn arrivals(t: &mut Terminal, number: u32, market: &'static str) {
    t.backend.update(&mut t.cx, |b, c| {
        let source = fixtures::core_store(1, 1, 0, 0, 1);
        let mut row = (**source.core(1).unwrap().detects.front().unwrap()).clone();
        row.market = MARKET.into();
        row.add_to_chart = number;
        row.keep_in_chart_secs = 0;
        b.session
            .store_mut()
            .core_mut(3)
            .unwrap()
            .apply(moon_core::feed::FeedMsg::Detects(vec![row]));
        assert!(b.open_on_main_if_authorized(Some(GROUP), (2, market.into()), false));
        c.notify();
    });
    t.settle();
}

/// The numbered stack did not exist before the injected event.
fn present(t: &mut Terminal, number: u32, market: &str) {
    t.with_shell(|s, _, c| {
        let b = s.backend.read(c);
        let hosts = &b.preset_charts[GROUP];
        assert!(
            hosts
                .live()
                .any(|(_, h)| h.numbers.iter().any(|(n, _)| *n == number))
        );
        assert!(hosts.merged(false).contains(&(2, market.into())));
        assert_eq!(b.main_chart_target_ref(GROUP), Some((2, market)));
    });
}

/// Run both closing paths over real chart hosts, with a different stack number on each pass.
#[test]
fn detects_and_opened_coins_stay_live_across_cancel_and_done() {
    run(
        concat!(
            module_path!(),
            "::detects_and_opened_coins_stay_live_across_cancel_and_done"
        ),
        |t| {
            copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["ChartTabs", "Orders"]),
                BlocksSection::default(),
            );
            for (number, market, done) in [(7, "XBETAUSDT", false), (9, MARKET, true)] {
                act(t, |s, w, c| open(s, Entry::Current, w, c));
                edit(t, EditOp::Add(BlockKind::Log));
                t.with_shell(|s, _, c| {
                    let hosts = &s.backend.read(c).preset_charts[GROUP];
                    assert!(
                        !hosts
                            .live()
                            .any(|(_, h)| h.numbers.iter().any(|(n, _)| *n == number))
                    );
                });
                arrivals(t, number, market);
                present(t, number, market);
                if done {
                    t.with_shell(save)
                } else {
                    t.with_shell(cancel)
                }
                drain(t);
                present(t, number, market);
                t.with_shell(|s, _, c| {
                    assert!(s.editing.is_none());
                    assert_eq!(
                        s.preset_pixels(c)
                            .0
                            .panel_names()
                            .contains(&"Log".to_owned()),
                        done
                    );
                });
            }
        },
    );
}

/// A detached panel owns its return slot without occupying the scene. The legacy Add strip
/// must retain its live stack address even when that number differs from its ordinal.
#[test]
fn legacy_entry_keeps_the_detached_slot_and_the_real_add_number() {
    run(
        concat!(
            module_path!(),
            "::legacy_entry_keeps_the_detached_slot_and_the_real_add_number"
        ),
        |t| {
            let mut window = copies::row(&["ChartTabs", "Orders"]);
            window.engine = None;
            let id = copies::choose(t, PresetMode::Manual, &window, BlocksSection::default());
            arrivals(t, 7, "XBETAUSDT");
            present(t, 7, "XBETAUSDT");
            t.backend.update(&mut t.cx, |b, _| {
                b.detached.push(crate::window::detached::DetachedSpec::new(
                    GROUP.into(),
                    "ExchangeBooks".into(),
                ));
            });
            let before = live(t);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            let stored = load(t);
            let draft = &stored
                .drafts
                .get(&id, PresetMode::Manual)
                .expect("record")
                .record
                .draft;
            let wire = json!(draft);
            assert_eq!(wire.pointer("/numbers/ChartTabs/add"), Some(&json!(7)));
            assert_eq!(wire.get("detached"), Some(&json!(["ExchangeBooks"])));
            let home: moon_core::config::presets::PresetTopology =
                serde_json::from_value(draft.start()["manual_dock"].clone()).expect("return slot");
            assert!(home.panel_names().contains(&"ExchangeBooks".into()));
            assert!(
                !draft
                    .view()
                    .dock
                    .panel_names()
                    .contains(&"ExchangeBooks".into())
            );
            assert_eq!(live(t), before);
            act(t, cancel);
            assert_eq!(live(t), before);
        },
    );
}

/// A lent stack stays visible after Done even though the draft does not declare it.
#[test]
fn new_add_skips_the_lent_stack_and_keeps_its_coins_on_done() {
    use crate::shell::editor::pane::chart::{Action, edit};

    run(
        concat!(
            module_path!(),
            "::new_add_skips_the_lent_stack_and_keeps_its_coins_on_done"
        ),
        |t| {
            let host = "ChartTabs";
            let lender = "ChartTabs~copy";
            let mut blocks: BlocksSection = serde_json::from_value(json!({"entries": {
                "ChartTabs": {"settings": {"kind":"chart","tabs":[
                    {"id":"main","kind":"main","coin":"stack","core":"active"},
                    {"id":"one","kind":"add","coin":"stack","core":"all","set":1}
                ]}},
                "ChartTabs~copy": {"settings": {"kind":"chart","tabs":[
                    {"id":"loan","kind":"add","coin":"stack","core":"all","set":2}
                ]}}
            }}))
            .unwrap();
            copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&[host, lender]),
                blocks.clone(),
            );
            arrivals(t, 2, "XBETAUSDT");
            let has_coin = |t: &Terminal, name: &str| {
                t.backend.read_with(&t.cx, |b, c| {
                    b.preset_charts[GROUP]
                        .named(name)
                        .unwrap()
                        .read(c)
                        .add_has_market(2, (3, MARKET.into()), c)
                })
            };
            assert!(has_coin(t, lender));
            blocks.entries.remove(lender);
            copies::choose(t, PresetMode::Manual, &copies::row(&[host]), blocks);
            assert!(
                has_coin(t, host),
                "the first strip must be displaying the loan"
            );
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            act(t, |s, _, cx| {
                s.editing.as_ref().unwrap().update(cx, |e, cx| {
                    edit(e, host, Action::New(TabKind::Add), cx);
                });
            });
            t.with_shell(save);
            drain(t);
            assert!(has_coin(t, host), "Done displaced the lent chart");
            t.with_shell(|s, _, c| {
                assert!(s.editing.is_none());
                let strip = s.backend.read(c).preset_charts[GROUP].named(host).unwrap();
                let numbers = strip.read(c).preset_numbers(c);
                assert_eq!(numbers["one"], 1);
                assert_eq!(numbers["add1"], 3);
            });
        },
    );
}

/// Neither a live detect nor a detached stack may disappear behind a newly declared Add.
#[test]
fn new_add_reuses_the_first_gap_outside_live_and_detached_tabs() {
    use crate::shell::editor::pane::chart::{Action, edit};

    run(
        concat!(
            module_path!(),
            "::new_add_reuses_the_first_gap_outside_live_and_detached_tabs"
        ),
        |t| {
            let host = "ChartTabs";
            let blocks = serde_json::from_value(json!({"entries": {
                "ChartTabs": {"settings": {"kind":"chart","tabs":[
                    {"id":"main","kind":"main","coin":"stack","core":"active"},
                    {"id":"four","kind":"add","coin":"stack","core":"active","set":4}
                ]}}
            }}))
            .unwrap();
            copies::choose(t, PresetMode::Manual, &copies::row(&[host]), blocks);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            arrivals(t, 1, "XBETAUSDT");
            t.backend.update(&mut t.cx, |b, _| {
                let mut spec = ChartTabSpec::new(GROUP.into(), 2, ChartBucket::Core(2));
                spec.detached = Some(chart_persist::WinGeom {
                    x: 10,
                    y: 15,
                    w: 720,
                    h: 540,
                    maximized: false,
                    fullscreen: false,
                    display_uuid: None,
                });
                b.chart_specs.push(spec.clone());
                spec.host = "ChartTabs~other".into();
                spec.num = 3;
                b.chart_specs.push(spec);
            });
            act(t, |s, _, cx| {
                s.editing.as_ref().unwrap().update(cx, |e, cx| {
                    edit(e, host, Action::New(TabKind::Add), cx);
                    let Some(BlockSettings::Chart(chart)) =
                        &e.record.draft.view().blocks.entries[host].settings
                    else {
                        unreachable!()
                    };
                    assert_eq!(
                        chart.tabs.iter().map(|t| t.set).collect::<Vec<_>>(),
                        [None, Some(3), Some(4)]
                    );
                });
            });
            act(t, cancel);
        },
    );
}

/// A manual strip omitted by AUTO keeps its runtime-only set for the return trip.
#[test]
fn new_add_skips_only_its_own_parked_strip() {
    use crate::chart_tabs::blocks::free_add;

    run(
        concat!(module_path!(), "::new_add_skips_only_its_own_parked_strip"),
        |t| {
            let host = "ChartTabs";
            copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&[host]),
                BlocksSection::default(),
            );
            arrivals(t, 1, "XBETAUSDT");
            t.backend.update(&mut t.cx, |b, c| {
                assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c));
            });
            t.settle();
            copies::choose(
                t,
                PresetMode::Auto,
                &copies::row(&["Orders"]),
                BlocksSection::default(),
            );
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            t.backend.read_with(&t.cx, |b, c| {
                let hosts = &b.preset_charts[GROUP];
                assert!(hosts.named(host).is_none());
                assert!(hosts.parked.iter().any(|name| name == host));
                let parked = hosts.by_name[host]
                    .view
                    .as_ref()
                    .unwrap()
                    .upgrade()
                    .unwrap();
                assert!(parked.read(c).add_has_market(1, (3, MARKET.into()), c));
                let empty = ChartBlock {
                    tabs: Vec::new(),
                    shown: None,
                    strip: None,
                };
                assert_eq!(free_add(b, GROUP, "ChartTabs~copy", &empty, c), Some(1));
                assert_eq!(free_add(b, GROUP, host, &empty, c), Some(2));
            });
            act(t, cancel);
        },
    );
}

/// A stale picker selection must not preview a set that a retained owner will keep on Done.
#[test]
fn comparison_stays_taken_until_its_owning_strip_leaves() {
    run(
        concat!(
            module_path!(),
            "::comparison_stays_taken_until_its_owning_strip_leaves"
        ),
        |t| {
            let other = "ChartTabs~copy";
            copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["ChartTabs", other]),
                BlocksSection::default(),
            );
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            let mut spec = ChartTabSpec::new(GROUP.into(), 100003, ChartBucket::Shared);
            spec.custom_coins = Some(vec![(1, MARKET.into())]);
            t.backend.update(&mut t.cx, |b, _| b.chart_specs.push(spec));
            let claim = || EditOp::SetBlock {
                name: other.into(),
                entry: Box::new(BlockEntry {
                    settings: Some(BlockSettings::Chart(ChartBlock {
                        tabs: vec![ChartTab {
                            id: "markets".into(),
                            kind: TabKind::Custom,
                            set: Some(4),
                            coin: CoinRef::Stack,
                            core: CoreRef::Active,
                            view: None,
                            main_detects: None,
                        }],
                        shown: Some("markets".into()),
                        strip: None,
                    })),
                    ..Default::default()
                }),
            };
            act(t, |s, _, cx| {
                let editor = s.editing.as_ref().unwrap().clone();
                editor.update(cx, |e, cx| {
                    assert_eq!(e.apply(claim(), cx), Err(Refusal::Invalid));
                    e.apply(EditOp::Remove("ChartTabs".into()), cx)
                        .expect("retire owner");
                    e.apply(claim(), cx).expect("borrow from absent owner");
                });
            });
            act(t, cancel);
        },
    );
}

/// Copy a non-ordinal comparison, preserving its actual source and current coins only on Done.
#[test]
fn copy_set_reserves_undo_addresses_and_writes_the_latest_coins_once() {
    run(
        concat!(
            module_path!(),
            "::copy_set_reserves_undo_addresses_and_writes_the_latest_coins_once"
        ),
        |t| {
            let mut spec = ChartTabSpec::new(GROUP.into(), 100003, ChartBucket::Shared);
            spec.custom_coins = Some(vec![(1, MARKET.into())]);
            t.backend.update(&mut t.cx, |b, _| b.chart_specs.push(spec));
            let tab = |id: &str, kind, set| ChartTab {
                id: id.into(),
                kind,
                set,
                coin: CoinRef::Stack,
                core: CoreRef::Active,
                view: None,
                main_detects: None,
            };
            let mut blocks = BlocksSection::default();
            blocks.entries.insert(
                "ChartTabs".into(),
                BlockEntry {
                    settings: Some(BlockSettings::Chart(ChartBlock {
                        tabs: vec![
                            tab("main", TabKind::Main, None),
                            tab("markets", TabKind::Custom, Some(100003)),
                        ],
                        shown: Some("main".into()),
                        strip: None,
                    })),
                    ..Default::default()
                },
            );
            copies::choose(t, PresetMode::Manual, &copies::row(&["ChartTabs"]), blocks);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            let host = act(t, |s, _, c| {
                let editor = s.editing.as_ref().expect("editor").clone();
                editor.update(c, |e, c| {
                    let landing = e
                        .record
                        .draft
                        .apply_with_sets(EditOp::Duplicate("ChartTabs".into()), e.area, |_| {
                            Some(100007)
                        })
                        .expect("copy");
                    assert!(e.record.draft.undo());
                    remember(e, c);
                    landing.name
                })
            });
            let saved = load(t);
            assert!(saved.drafts.sets(GROUP).any(|n| n == 100007));
            assert!(!saved.drafts.sets(PEER).any(|n| n == 100007));
            assert!(!paths::chart_hosts_path().exists());
            fs::create_dir(paths::preset_commit_path()).expect("stage busy");
            t.with_shell(|s, w, c| {
                let editor = s.editing.as_ref().unwrap().clone();
                editor.update(c, |e, c| {
                    assert!(e.record.draft.redo());
                    remember(e, c);
                });
                save(s, w, c);
            });
            drain(t);
            fs::remove_dir(paths::preset_commit_path()).expect("retry available");
            t.with_shell(|s, w, c| {
                assert!(s.picker.retry.is_some());
                s.backend.update(c, |b, _| {
                    assert!(!b.chart_specs.iter().any(|s| s.num == 100007));
                    b.chart_specs
                        .push(ChartTabSpec::new(GROUP.into(), 17, ChartBucket::Shared));
                    b.chart_specs_dirty = false;
                    b.chart_specs
                        .iter_mut()
                        .find(|s| s.num == 100003)
                        .unwrap()
                        .custom_coins = Some(vec![(2, "XBETAUSDT".into())]);
                });
                save(s, w, c);
            });
            drain(t);
            let specs = chart_persist::load_all();
            assert!(specs.iter().any(|s| s.group == GROUP && s.num == 17));
            let copied = specs.iter().filter(|s| s.num == 100007).collect::<Vec<_>>();
            assert_eq!(copied.len(), 1);
            assert_eq!(copied[0].host, host);
            assert_eq!(copied[0].custom_coins, Some(vec![(2, "XBETAUSDT".into())]));
            t.with_shell(|s, _, c| {
                assert!(s.editing.is_none());
                assert!(s.backend.read(c).chart_specs_dirty);
                assert_eq!(
                    s.backend
                        .read(c)
                        .chart_specs
                        .iter()
                        .filter(|s| s.num == 100007)
                        .count(),
                    1
                );
            });
            // Inactive comparisons deliberately retain their stack until the order-book timer fires.
            t.cx.executor()
                .advance_clock(std::time::Duration::from_secs(6));
            t.cx.run_until_parked();
        },
    );
}
