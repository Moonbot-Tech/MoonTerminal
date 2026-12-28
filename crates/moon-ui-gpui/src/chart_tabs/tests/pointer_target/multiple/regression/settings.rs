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
    run("fixed_custom_preserves_the_saved_set", |s| {
        let n = s.tabs(|t, c| {
            t.coin_selected.push(key(THIRD));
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
                Some(vec![key(THIRD)])
            );
        });
        assert!(coins(s).contains(&key(THIRD)));
    });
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
