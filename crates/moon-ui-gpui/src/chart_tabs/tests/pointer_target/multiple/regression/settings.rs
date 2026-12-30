//! Block edits and saved charts through the real strip observers.

use super::*;
use crate::chart_tabs::common::{LayoutPopupHost, StackSetting};
use moon_core::market::CandleViewCfg;

/// Include this submodule in the isolated test runner's exact filter.
fn run(name: &str, check: impl FnOnce(&mut Stand) + Send + 'static) {
    super::run(&format!("settings::{name}"), check);
}

/// A label is chrome only and must not suppress the legacy chart-view section.
#[test]
fn label_only_preserves_legacy_sections() {
    run("label_only_preserves_legacy_sections", |s| {
        use moon_core::config::presets::sections::chart_view::{ChartViews, KindView};
        event(s, |b, c| {
            b.edit_block(GROUP, BARE, |e| e.label = Some("Market".into()), c)
        });
        s.visual.update(|_, c| {
            crate::shell::presets::sections::chart_view::apply_views(
                &s.backend,
                GROUP,
                ChartViews {
                    main: Some(KindView {
                        candle_view: frame(15),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                false,
                c,
            );
        });
        s.tabs(|t, c| assert_eq!(t.main.read(c).candle_view().unwrap().tf_min, 15));
    });
}

/// A fixed Main must neither create a comparison nor lose an external timeframe.
#[test]
fn fixed_main_external_open_is_single_and_reused() {
    run("fixed_main_external_open_is_single_and_reused", |s| {
        define(
            s,
            BARE,
            TabKind::Main,
            None,
            CoinRef::Fixed(FIRST.1.into()),
            CoreRef::Uid(2),
        );
        for _ in 0..2 {
            event(s, |b, _| {
                b.open_on_main_at(key(THIRD), Some(moon_core::config::auto_figures::TfId::M15))
            });
            s.tabs(|t, c| {
                assert_eq!(t.main.read(c).active_target(c), Some(key(FIRST)));
                assert_eq!(t.custom.len(), 1);
                let stack = t.active_stack().unwrap();
                assert_eq!(stack.read(c).coins(c), [key(THIRD)]);
                assert_eq!(stack.read(c).compare_anchor(), None);
                assert_eq!(stack.read(c).candle_view().unwrap().tf_min, 15);
            });
        }
    });
}

/// A rested Shared pane is not allowed to pin its own follow target.
#[test]
fn shared_follows_main_while_rested() {
    run("shared_follows_main_while_rested", |s| {
        define(s, COPY, TabKind::Main, None, CoinRef::Shared, CoreRef::All);
        event(s, |b, _| {
            let h = b.preset_charts.get_mut(GROUP).unwrap();
            h.rested = Some(h.by_name[COPY].panes[0].clone());
            b.open_on_main(key(THIRD), false);
        });
        let copy = view(s, COPY);
        s.visual
            .read(|c| assert_eq!(copy.read(c).main.read(c).active_target(c), Some(key(THIRD))));
        assert_eq!(coins(s).iter().filter(|x| **x == key(FIRST)).count(), 1);
    });
}

/// Removing an editor Add discards only an empty owned slot, never live markets.
#[test]
fn removing_add_retires_only_the_empty_bound_stack() {
    run("removing_add_retires_only_the_empty_bound_stack", |s| {
        for populated in [false, true] {
            define(s, BARE, TabKind::Add, Some(7), CoinRef::Stack, CoreRef::All);
            s.tabs(|t, c| {
                let stack = t.add_stack(7, &ChartBucket::Shared).unwrap();
                if populated {
                    stack.update(c, |a, c| fill(a, &[THIRD], c));
                }
            });
            define(
                s,
                BARE,
                TabKind::Main,
                None,
                CoinRef::Stack,
                CoreRef::Active,
            );
            s.tabs(|t, c| {
                let slot = t.add_stack(7, &ChartBucket::Shared);
                assert_eq!(slot.is_some(), populated);
                if let Some(stack) = slot {
                    assert_eq!(stack.read(c).coins(c), [key(THIRD)]);
                }
            });
        }
    });
}

/// A v1 strip has no bindings until the first edit. Its empty Add can be removed then.
#[test]
fn first_block_retires_only_empty_legacy_adds() {
    run("first_block_retires_only_empty_legacy_adds", |s| {
        s.tabs(|t, c| {
            assert!(t.block.is_none() && t.bindings.is_empty());
            for n in [7, 8] {
                let stack = t.restored_add_stack(n, ChartBucket::Shared, c);
                if n == 8 {
                    stack.update(c, |a, c| fill(a, &[THIRD], c));
                }
                t.add.push((n, ChartBucket::Shared, stack));
            }
        });
        define(
            s,
            BARE,
            TabKind::Main,
            None,
            CoinRef::Stack,
            CoreRef::Active,
        );
        s.tabs(|t, c| {
            assert!(t.add_stack(7, &ChartBucket::Shared).is_none());
            let kept = t.add_stack(8, &ChartBucket::Shared).unwrap();
            assert_eq!(kept.read(c).coins(c), [key(THIRD)]);
        });
    });
}

/// A symbolic target alone does not make an Add an independent live tab.
#[test]
fn removing_an_add_does_not_keep_its_followed_display() {
    run("removing_an_add_does_not_keep_its_followed_display", |s| {
        define(
            s,
            BARE,
            TabKind::Add,
            Some(7),
            CoinRef::Fixed(FIRST.1.into()),
            CoreRef::Uid(FIRST.0),
        );
        let bucket = ChartBucket::Core(FIRST.0);
        s.tabs(|t, c| {
            let displayed = t.add_stack(7, &bucket).unwrap();
            assert_eq!(displayed.read(c).coins(c), [key(FIRST)]);
            assert!(
                t.followed
                    .contains(&(Tab::Add(7, bucket.clone()), key(FIRST)))
            );
        });
        define(
            s,
            BARE,
            TabKind::Main,
            None,
            CoinRef::Stack,
            CoreRef::Active,
        );
        s.tabs(|t, _| assert!(t.add_stack(7, &bucket).is_none()));
    });
}

/// Rebinding the shown tab must select the new set without disposing of the old one.
#[test]
fn rebinding_the_same_shown_tab_selects_its_new_set() {
    run("rebinding_the_same_shown_tab_selects_its_new_set", |s| {
        define(
            s,
            BARE,
            TabKind::Custom,
            Some(SET),
            CoinRef::Stack,
            CoreRef::All,
        );
        s.tabs(|t, c| {
            assert_eq!(t.active, Tab::Custom(SET, ChartBucket::Shared));
            t.active_stack()
                .unwrap()
                .update(c, |a, c| fill(a, &[THIRD], c));
        });
        define(
            s,
            BARE,
            TabKind::Custom,
            Some(SET + 1),
            CoinRef::Stack,
            CoreRef::All,
        );
        s.tabs(|t, c| {
            assert_eq!(t.active, Tab::Custom(SET + 1, ChartBucket::Shared));
            assert_eq!(
                t.add_stack(SET, &ChartBucket::Shared)
                    .unwrap()
                    .read(c)
                    .coins(c),
                [key(THIRD)]
            );
        });
    });
}

/// An unrelated entry change must not select the default over an undeclared open tab.
#[test]
fn editing_does_not_eject_ordinary_tab() {
    run("editing_does_not_eject_ordinary_tab", |s| {
        define(s, BARE, TabKind::Main, None, CoinRef::Stack, CoreRef::All);
        s.add_tab(8, &[THIRD]);
        event(s, |b, c| {
            b.edit_block(
                GROUP,
                BARE,
                |e| {
                    let Some(BlockSettings::Chart(block)) = &mut e.settings else {
                        unreachable!()
                    };
                    block.strip = Some(true);
                },
                c,
            )
        });
        s.tabs(|t, _| assert_eq!(t.active, Tab::Add(8, ChartBucket::Shared)));
    });
}

/// A missing set on another strip still occupies its local number.
#[test]
fn declared_sets_reserve_their_address() {
    run("declared_sets_reserve_their_address", |s| {
        define(
            s,
            COPY,
            TabKind::Custom,
            Some(7),
            CoinRef::Stack,
            CoreRef::All,
        );
        s.tabs(|t, c| assert_eq!(t.issue_custom(c), Some(SET + 1)));
    });
}

/// Restoring a missing owner must not duplicate either its set or its detached window.
#[test]
fn absent_specs_restore_after_restart() {
    with_cores(
        concat!(module_path!(), "::absent_specs_restore_after_restart"),
        |app, backend| {
            let mut set = ChartTabSpec::new(GROUP.into(), SET, ChartBucket::Shared);
            set.host = OTHER.into();
            set.custom_coins = Some(vec![key(THIRD)]);
            let mut detached = ChartTabSpec::new(GROUP.into(), SET + 1, ChartBucket::Shared);
            detached.host = OTHER.into();
            detached.custom_coins = Some(vec![key(MAIN)]);
            detached.detached = Some(WinGeom {
                x: 10,
                y: 15,
                w: 720,
                h: 540,
                maximized: false,
                fullscreen: false,
                display_uuid: None,
            });
            assert!(chart_persist::save_all(&[set, detached]));
            backend.update(app, |b, _| b.chart_specs = chart_persist::load_all());
            let mut s = pair(app, backend.clone());
            let expected = [key(MAIN), key(FIRST), key(SECOND), key(THIRD)];
            assert_eq!(coins(&s), expected);
            let _host = s.visual.update(|w, c| {
                let h = build(&backend, OTHER, None, w, c);
                backend.update(c, |b, c| {
                    b.sync_chart_hosts(GROUP, &[BARE.into(), COPY.into(), OTHER.into()], &[], c)
                });
                h
            });
            s.visual.run_until_parked();
            assert_eq!(coins(&s), expected);
            s.visual.update(|_, cx| {
                let handles = backend.read(cx).detached_chart_windows.clone();
                assert_eq!(handles.len(), 1);
                assert!(
                    backend
                        .read(cx)
                        .chart_specs
                        .iter()
                        .any(|spec| spec.host == OTHER && spec.num == SET)
                );
                for (_, w) in handles {
                    w.update(cx, |_, w, _| w.remove_window()).unwrap();
                }
            });
            s.visual.run_until_parked();
            assert_eq!(coins(&s), expected);
            let owner = view(&s, OTHER);
            s.visual.update(|_, c| {
                let stack = owner.read(c).add_stack(SET, &ChartBucket::Shared).unwrap();
                stack.update(c, |p, c| {
                    fill(p, &[FIRST], c);
                    p.close_core(THIRD.0, c);
                });
            });
            s.visual.run_until_parked();
            s.visual
                .read(|c| assert!(chart_persist::save_all(&backend.read(c).chart_specs)));
            let saved = chart_persist::load_all();
            let sets: Vec<_> = saved.iter().filter(|s| s.num == SET).collect();
            assert_eq!(sets.len(), 1);
            assert_eq!(sets[0].host, OTHER);
            assert_eq!(sets[0].custom_coins, Some(vec![key(FIRST)]));
            drop(owner);
            finish(s);
        },
    );
}

/// A symbolic Main may occupy the old slot only after preserving the old coin.
#[test]
fn fixed_main_relocates_reader_chart() {
    run("fixed_main_relocates_reader_chart", |s| {
        define(
            s,
            COPY,
            TabKind::Main,
            None,
            CoinRef::Fixed(THIRD.1.into()),
            CoreRef::Uid(4),
        );
        assert_eq!(coins(s), [key(FIRST), key(SECOND), key(THIRD)]);
        s.tabs(|t, c| assert_eq!(t.main.read(c).chart_panels().count(), 2));
    });
}

/// Changing an Add definition cannot discard its previous stack.
#[test]
fn fixed_add_relocates_detect_charts() {
    run("fixed_add_relocates_detect_charts", |s| {
        s.add_tab(7, &[THIRD, MAIN]);
        define(
            s,
            BARE,
            TabKind::Add,
            Some(7),
            CoinRef::Fixed("XFIXUSDT".into()),
            CoreRef::All,
        );
        let held = coins(s);
        assert!(
            held.contains(&key(THIRD)) && held.contains(&key(MAIN)),
            "{held:?}"
        );
        assert!(held.iter().any(|coin| coin.1 == "XFIXUSDT"));
    });
}

/// A fixed display over a Custom set is transient even after delayed notifications.
#[test]
fn fixed_custom_preserves_the_saved_set() {
    with_cores(
        concat!(module_path!(), "::fixed_custom_preserves_the_saved_set"),
        |app, backend| {
            let mut stand = pair(app, backend.clone());
            let s = &mut stand;
            let n = s.tabs(|t, c| {
                t.coin_selected.push(key(THIRD));
                t.coin_selected.push(key(SECOND));
                t.open_selected_in_new_tab(c);
                t.custom[0].0
            });
            define(
                s,
                BARE,
                TabKind::Custom,
                Some(n),
                CoinRef::Fixed(MAIN.1.into()),
                CoreRef::Uid(1),
            );
            s.visual.read(|c| {
                let b = s.backend.read(c);
                assert!(chart_persist::save_all(&b.chart_specs));
                let saved = chart_persist::load_all();
                assert_eq!(
                    saved
                        .iter()
                        .find(|spec| spec.num == n)
                        .unwrap()
                        .custom_coins,
                    Some(vec![key(THIRD), key(SECOND)])
                );
            });
            assert!(
                !coins(s).contains(&key(THIRD)),
                "saved charts must not spill into Main"
            );
            define(
                s,
                BARE,
                TabKind::Custom,
                Some(n),
                CoinRef::Stack,
                CoreRef::All,
            );
            s.tabs(|t, c| t.apply_tab_setting(StackSetting::Orderbook(false), c));
            s.tabs(|t, c| assert_eq!(t.custom[0].2.read(c).coins(c), [key(THIRD), key(SECOND)]));
            restart(app, stand, &backend);
            let mut restored = pair(app, backend);
            restored
                .tabs(|t, c| assert_eq!(t.custom[0].2.read(c).coins(c), [key(THIRD), key(SECOND)]));
            finish(restored);
        },
    );
}

/// Recreate all chart hosts from the persisted records, keeping only the preset journal.
pub(super) fn restart(app: &mut gpui::TestAppContext, stand: Stand, backend: &Entity<Backend>) {
    stand
        .visual
        .read(|c| assert!(chart_persist::save_all(&backend.read(c).chart_specs)));
    finish(stand);
    backend.update(app, |b, _| {
        b.preset_charts.clear();
        // The pair fixture builds a fresh dock and supplies its panels directly.
        b.dock_states.clear();
        b.chart_specs = chart_persist::load_all();
    });
}

/// An absent block must not bring a closed borrowed set back at launch.
#[test]
fn closing_borrowed_set_removes_original() {
    with_cores(
        concat!(module_path!(), "::closing_borrowed_set_removes_original"),
        |app, backend| {
            let mut set = ChartTabSpec::new(GROUP.into(), SET, ChartBucket::Shared);
            set.host = OTHER.into();
            set.custom_coins = Some(vec![key(THIRD)]);
            backend.update(app, |b, _| b.chart_specs.push(set));
            let mut s = pair(app, backend.clone());
            s.tabs(|t, _| assert_eq!(t.custom[0].0, SET));
            crate::chart_tabs::tests::tab_close::middle_click(&mut s.visual, "moon-tab:2");
            s.tabs(|t, _| assert!(t.custom.is_empty()));
            restart(app, s, &backend);
            backend.read_with(app, |b, _| {
                assert!(!b.chart_specs.iter().any(|spec| spec.num == SET));
            });
            let mut restored = pair(app, backend);
            restored.tabs(|t, c| {
                assert!(t.custom.is_empty());
                assert!(!t.backend.read(c).chart_specs.iter().any(|s| s.num == SET));
            });
            finish(restored);
        },
    );
}

/// The detached observer must see restored contents before it can persist another setting.
#[test]
fn detached_fixed_set_resumes_its_saved_coins() {
    run("detached_fixed_set_resumes_its_saved_coins", |s| {
        let n = s.tabs(|t, c| t.ordinary_tab(vec![key(THIRD), key(SECOND)], c).unwrap().0);
        define(
            s,
            BARE,
            TabKind::Custom,
            Some(n),
            CoinRef::Fixed(MAIN.1.into()),
            CoreRef::Uid(MAIN.0),
        );
        s.tabs(|t, c| t.detach(Tab::Custom(n, ChartBucket::Shared), None, c));
        event(s, |b, c| {
            b.edit_block(GROUP, BARE, |e| e.settings = None, c)
        });
        s.tabs(|t, c| t.detached[0].2.update(c, |p, c| p.set_scale(Some(0.2), c)));
        s.visual.update(|_, c| {
            let b = s.backend.read(c);
            let spec = b.chart_specs.iter().find(|s| s.num == n).unwrap();
            assert_eq!(spec.custom_coins, Some(vec![key(THIRD), key(SECOND)]));
            let handles = b.detached_chart_windows.clone();
            for (_, w) in handles {
                w.update(c, |_, w, _| w.remove_window()).unwrap();
            }
        });
    });
}

/// A symbolic set must not displace its saved membership into a new tab on every boot.
#[test]
fn symbolic_custom_is_stable_across_three_restarts() {
    with_cores(
        concat!(
            module_path!(),
            "::symbolic_custom_is_stable_across_three_restarts"
        ),
        |app, backend| {
            backend.update(app, |b, c| {
                let mut set = ChartTabSpec::new(GROUP.into(), SET, ChartBucket::Shared);
                set.custom_coins = Some(vec![key(THIRD)]);
                b.chart_specs.push(set);
                b.presets_writable = true;
                for host in [BARE, COPY] {
                    b.edit_block(
                        GROUP,
                        host,
                        |e| {
                            e.settings = Some(entry(
                                TabKind::Custom,
                                Some(SET),
                                CoinRef::Fixed(MAIN.1.into()),
                            ))
                        },
                        c,
                    );
                }
            });
            for _ in 0..3 {
                let mut s = pair(app, backend.clone());
                s.tabs(|t, c| {
                    assert_eq!(t.custom.len(), 1);
                    assert_eq!(t.custom[0].2.read(c).coins(c), [key((SECOND.0, MAIN.1))]);
                    assert_eq!(
                        t.backend
                            .read(c)
                            .chart_specs
                            .iter()
                            .filter(|s| s.custom_coins.is_some())
                            .count(),
                        1
                    );
                });
                assert!(!coins(&s).contains(&key(THIRD)));
                restart(app, s, &backend);
            }
        },
    );
}

/// Distinct values make a reset to the shipped timeframe observable.
fn frame(tf_min: u32) -> CandleViewCfg {
    CandleViewCfg {
        tf_min,
        ..Default::default()
    }
}

/// A first edit of a switch must retain a restored timeframe.
#[test]
fn first_switch_keeps_the_restored_view() {
    run("first_switch_keeps_the_restored_view", |s| {
        s.tabs(|t, c| {
            t.main
                .update(c, |m, c| m.set_candle_view(Some(frame(15)), c))
        });
        define(s, BARE, TabKind::Main, None, CoinRef::Stack, CoreRef::All);
        s.tabs(|t, c| t.apply_tab_setting(StackSetting::Orderbook(false), c));
        s.tabs(|t, c| {
            assert_eq!(t.main.read(c).candle_view().unwrap().tf_min, 15);
            assert_eq!(t.main.read(c).orderbook_enabled(), Some(false));
        });
    });
}

/// The next definition replay must not reintroduce a default that has just been cleared.
#[test]
fn both_default_presses_clear_block_views() {
    use crate::chart_tabs::apply_all::{ApplyAll, ApplyMode, KindTargets};
    use crate::chart_tabs::common::GlobalSlot;
    run("both_default_presses_clear_block_views", |s| {
        define(s, BARE, TabKind::Main, None, CoinRef::Stack, CoreRef::All);
        for mode in [
            ApplyMode::SetDefault,
            ApplyMode::ResetDefault(vec![GlobalSlot::CandleView]),
        ] {
            s.tabs(|t, c| t.apply_tab_setting(StackSetting::CandleView(frame(15)), c));
            s.tabs(|t, c| {
                t.apply_all(
                    ApplyAll {
                        mode,
                        values: vec![StackSetting::CandleView(frame(60))],
                        targets: KindTargets::only(moon_core::config::ChartTabKind::Main),
                        x_ppm: None,
                    },
                    c,
                )
            });
            s.tabs(|t, c| {
                let b = t.backend.read(c);
                let Some(BlockSettings::Chart(block)) = &b.block(GROUP, BARE).unwrap().settings
                else {
                    unreachable!()
                };
                let expected = b
                    .layout
                    .candle_view_for(moon_core::config::ChartTabKind::Main);
                assert_eq!(
                    block.tabs[0].view.as_ref().unwrap().candle_view.tf_min,
                    expected.tf_min
                );
            });
        }
    });
}

/// A no-Main block must render its shortcut while the last actual tab is detached.
#[test]
fn detaching_the_only_add_leaves_a_shortcut() {
    run("detaching_the_only_add_leaves_a_shortcut", |s| {
        define(s, BARE, TabKind::Add, Some(5), CoinRef::Stack, CoreRef::All);
        s.tabs(|t, c| t.detach(Tab::Add(5, ChartBucket::Shared), None, c));
        s.draw();
        s.tabs(|t, _| assert!(t.add.is_empty() && t.detached.len() == 1));
        s.visual.update(|_, cx| {
            let w = s.backend.read(cx).detached_chart_windows[0].1;
            w.update(cx, |_, w, _| w.remove_window()).unwrap();
        });
        s.visual.run_until_parked();
    });
}

/// A live close followed by a rebuild must leave detects for Add 2 on the surviving stack.
#[test]
fn closing_first_implicit_add_keeps_the_second_address() {
    run("closing_first_implicit_add_keeps_the_second_address", |s| {
        event(s, |b, c| {
            let BlockSettings::Chart(mut chart) = entry(TabKind::Main, None, CoinRef::Stack) else {
                unreachable!()
            };
            for id in ["first", "second"] {
                chart.tabs.push(ChartTab {
                    id: id.into(),
                    kind: TabKind::Add,
                    core: CoreRef::All,
                    ..chart.tabs[0].clone()
                });
            }
            b.edit_block(
                GROUP,
                BARE,
                |e| e.settings = Some(BlockSettings::Chart(chart)),
                c,
            );
        });
        let second = Tab::Add(2, ChartBucket::Shared);
        let stack = s.tabs(|t, c| {
            assert_eq!(t.definition(&second).unwrap().id, "second");
            let stack = t.add_stack(2, &ChartBucket::Shared).unwrap();
            t.close_tab(&Tab::Add(1, ChartBucket::Shared), c);
            stack
        });
        event(s, |b, c| {
            b.edit_block(
                GROUP,
                BARE,
                |e| {
                    let Some(BlockSettings::Chart(chart)) = &mut e.settings else {
                        unreachable!()
                    };
                    chart.strip = Some(true);
                },
                c,
            );
        });
        s.tabs(|t, _| {
            assert_eq!(
                t.definition(&second).map(|tab| tab.id.as_str()),
                Some("second")
            );
            assert_eq!(t.add_stack(2, &ChartBucket::Shared), Some(stack.clone()));
            assert!(t.add_stack(1, &ChartBucket::Shared).is_none());
        });
        detect(s, 3, 2);
        s.visual
            .read(|c| assert_eq!(stack.read(c).coins(c), [(3, THIRD.1.into())]));
    });
}

/// Editing while detached must not make the repinned Add impossible to close.
#[test]
fn repinned_tab_can_be_forgotten() {
    run("repinned_tab_can_be_forgotten", |s| {
        define(s, BARE, TabKind::Add, Some(5), CoinRef::Stack, CoreRef::All);
        s.add_tab(6, &[THIRD]);
        let key = Tab::Add(5, ChartBucket::Shared);
        s.tabs(|t, c| t.detach(key.clone(), None, c));
        event(s, |b, c| {
            b.edit_block(
                GROUP,
                BARE,
                |e| {
                    let Some(BlockSettings::Chart(block)) = &mut e.settings else {
                        unreachable!()
                    };
                    block.strip = Some(true);
                },
                c,
            )
        });
        s.visual.update(|_, cx| {
            let w = s.backend.read(cx).detached_chart_windows[0].1;
            w.update(cx, |_, w, _| w.remove_window()).unwrap();
        });
        s.visual.run_until_parked();
        s.tabs(|t, c| {
            assert!(t.add_stack(5, &ChartBucket::Shared).is_some());
            t.forget_tab(&key, c);
            assert!(t.block.as_ref().unwrap().tabs.is_empty());
        });
    });
}
