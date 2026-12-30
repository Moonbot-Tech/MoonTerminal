//! Chart ownership across preset changes, parking and default broadcasts.

use super::*;
use crate::chart_tabs::apply_all::{ApplyAll, ApplyMode, KindTargets};
use crate::chart_tabs::common::StackSetting;
use moon_core::config::presets::sections::chart_view::KindView;
use moon_core::config::{ChartTabKind, WorkspaceMode};
use moon_core::market::CandleViewCfg;

/// Run each profile on the visual stack in the isolated child selected by its exact name.
fn run(name: &str, check: impl FnOnce(&mut Stand) + Send + 'static) {
    super::run(&format!("switching::{name}"), check);
}

/// Give a chart an explicit value distinct from the pending default.
fn frame(tf_min: u32) -> CandleViewCfg {
    CandleViewCfg {
        tf_min,
        ..Default::default()
    }
}

/// Apply through the real strip so the other hosts must drain the revision.
fn set_default(s: &mut Stand) {
    s.tabs(|t, c| {
        t.apply_all(
            ApplyAll {
                mode: ApplyMode::SetDefault,
                values: vec![StackSetting::CandleView(frame(60))],
                targets: KindTargets::only(ChartTabKind::Main),
                x_ppm: None,
            },
            c,
        )
    });
}

/// Neither the other mode nor the shared entry can retain a stale override.
#[test]
fn defaults_reach_all_layers_without_shadowing_shared_auto() {
    run(
        "defaults_reach_all_layers_without_shadowing_shared_auto",
        |s| {
            event(s, |b, _| {
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), WorkspaceMode::AutoTrading);
            });
            // Mode entry applies its preset before the user edits individual views.
            event(s, |b, _| {
                let BlockSettings::Chart(mut chart) = entry(TabKind::Main, None, CoinRef::Stack)
                else {
                    unreachable!()
                };
                chart.tabs[0].view = Some(KindView {
                    candle_view: frame(15),
                    ..Default::default()
                });
                let settings = Some(BlockSettings::Chart(chart));
                let g = b.presets.group_mut(GROUP);
                g.live_manual
                    .blocks
                    .entries
                    .entry(BARE.into())
                    .or_default()
                    .settings = settings.clone();
                g.live_auto
                    .blocks
                    .entries
                    .entry(COPY.into())
                    .or_default()
                    .settings = settings.clone();
                b.presets
                    .live_auto
                    .blocks
                    .entries
                    .entry(BARE.into())
                    .or_default()
                    .settings = settings;
            });
            s.visual.read(|c| {
                let p = &s.backend.read(c).presets;
                let local = &p.groups[GROUP].live_auto.blocks;
                assert!(local.entries.contains_key(COPY));
                assert!(!local.entries.contains_key(BARE));
            });
            set_default(s);
            s.visual.read(|c| {
                let p = &s.backend.read(c).presets;
                let g = &p.groups[GROUP];
                assert!(!g.live_auto.blocks.entries.contains_key(BARE));
                for row in [
                    &g.live_manual.blocks.entries[BARE],
                    &g.live_auto.blocks.entries[COPY],
                    &p.live_auto.blocks.entries[BARE],
                ] {
                    let Some(BlockSettings::Chart(chart)) = &row.settings else {
                        unreachable!()
                    };
                    assert_eq!(chart.tabs[0].view.as_ref().unwrap().candle_view.tf_min, 60);
                }
            });
        },
    );
}

/// A parked strip missed the notification, but its old override cannot survive the press.
#[test]
fn parked_strip_drains_default_on_return() {
    run("parked_strip_drains_default_on_return", |s| {
        let copy = view(s, COPY);
        s.visual.update(|_, c| {
            copy.read(c)
                .main
                .clone()
                .update(c, |m, c| m.set_candle_view(Some(frame(15)), c));
            s.backend.update(c, |b, c| {
                b.sync_chart_hosts(GROUP, &[BARE.into()], &[COPY.into()], c)
            });
        });
        s.visual.run_until_parked();
        set_default(s);
        order(s, &[BARE, COPY]);
        s.visual
            .read(|c| assert!(copy.read(c).main.read(c).candle_view().is_none()));
    });
}

/// Main already displays the clicked market. Neither Report nor timeframe requests need another tab.
#[test]
fn fixed_main_receives_history_activation_and_timeframe() {
    run(
        "fixed_main_receives_history_activation_and_timeframe",
        |s| {
            define(
                s,
                BARE,
                TabKind::Main,
                None,
                CoinRef::Fixed(FIRST.1.into()),
                CoreRef::Uid(FIRST.0),
            );
            s.add_tab(8, &[THIRD]);
            let history = ChartHistoryScope::Report {
                filter: Default::default(),
                exact_coin: FIRST.1.into(),
                focus_record_id: Some(401),
            };
            let before = s.tabs(|t, c| t.main.read(c).active_panel().unwrap().entity_id());
            event(s, |b, _| {
                assert!(b.open_report_on_main_if_authorized(
                    Some(GROUP),
                    key(FIRST),
                    history.clone(),
                    true
                ))
            });
            s.visual.update(|w, c| {
                assert_eq!(
                    c.active_window().map(|h| h.window_id()),
                    Some(w.window_handle().window_id())
                )
            });
            s.tabs(|t, c| {
                assert_eq!(t.active, Tab::Main);
                let p = t.main.read(c).active_panel().unwrap();
                assert_eq!(p.entity_id(), before);
                assert_eq!(p.read(c).installed_history(), &history);
                assert!(t.custom.is_empty());
            });
            event(s, |b, _| {
                b.open_on_main_at(key(FIRST), Some(moon_core::config::auto_figures::TfId::M15))
            });
            s.tabs(|t, c| assert_eq!(t.main.read(c).candle_view().unwrap().tf_min, 15));
            event(s, |b, _| {
                assert!(b.open_report_on_main_if_authorized(
                    Some(GROUP),
                    key(THIRD),
                    history.clone(),
                    true
                ))
            });
            s.tabs(|t, c| {
                let p = t.active_stack().unwrap();
                assert_eq!(
                    p.read(c)
                        .chart_panels()
                        .next()
                        .unwrap()
                        .read(c)
                        .installed_history(),
                    &history
                );
            });
        },
    );
}

/// An explicit live block is not a closed strip awaiting a legacy Add request.
#[test]
fn live_chart_settings_do_not_queue_auto_add() {
    run("live_chart_settings_do_not_queue_auto_add", |s| {
        event(s, |b, _| {
            b.layout
                .workspace_mode_by_group
                .insert(GROUP.into(), WorkspaceMode::AutoTrading);
        });
        define(s, BARE, TabKind::Main, None, CoinRef::Stack, CoreRef::All);
        let Keys::Group(shell) = &s.keys else {
            unreachable!()
        };
        s.visual
            .update(|w, c| shell.update(c, |shell, c| shell.check_pending_add(GROUP, w, c)));
        s.tabs(|t, _| assert!(t.add.is_empty()));
    });
}

/// A removed host must not leave the market supplied by its definition on another strip.
#[test]
fn fixed_main_is_not_handed_over() {
    run("fixed_main_is_not_handed_over", |s| {
        define(
            s,
            COPY,
            TabKind::Main,
            None,
            CoinRef::Fixed(THIRD.1.into()),
            CoreRef::Uid(THIRD.0),
        );
        order(s, &[BARE]);
        assert_eq!(coins(s), [key(FIRST), key(SECOND)]);
        order(s, &[BARE, COPY]);
        assert_eq!(coins(s), [key(FIRST), key(SECOND), key(THIRD)]);
    });
}

/// Detach the copy's Add before its owner leaves the dock.
pub(super) fn detach_add(s: &mut Stand) -> Entity<AddChartStack> {
    define(s, COPY, TabKind::Add, Some(7), CoinRef::Stack, CoreRef::All);
    let copy = view(s, COPY);
    s.visual.update(|_, c| {
        copy.update(c, |t, c| {
            t.detach(Tab::Add(7, ChartBucket::Shared), None, c);
            t.detached[0].2.clone()
        })
    })
}

/// Close the independent window through its normal release callback.
pub(super) fn close_add(s: &mut Stand) {
    s.visual.update(|_, c| {
        let w = s.backend.read(c).detached_chart_windows[0].1;
        w.update(c, |_, w, _| w.remove_window()).unwrap();
    });
    s.visual.run_until_parked();
}

/// A different strip can become Main without taking the detached window from its holder.
#[test]
fn held_add_survives_main_change() {
    run("held_add_survives_main_change", |s| {
        let panel = detach_add(s);
        order(s, &[BARE]);
        let other = s.visual.update(|w, c| build(&s.backend, OTHER, None, w, c));
        order(s, &[OTHER, BARE]);
        detect(s, THIRD.0, 7);
        s.visual.read(|c| {
            assert_eq!(panel.read(c).coins(c), [key(THIRD)]);
            assert!(other.read(c).add.is_empty());
        });
        close_add(s);
    });
}

/// A restored window with no declared tab must publish its number before the first detect.
#[test]
fn restored_add_receives_first_detect() {
    with_cores(
        concat!(module_path!(), "::restored_add_receives_first_detect"),
        |app, b| {
            let mut spec = ChartTabSpec::new(GROUP.into(), 7, ChartBucket::Shared);
            spec.host = COPY.into();
            spec.detached = Some(WinGeom {
                x: 10,
                y: 15,
                w: 720,
                h: 540,
                maximized: false,
                fullscreen: false,
                display_uuid: None,
            });
            assert!(chart_persist::save_all(&[spec]));
            let mut s = pair(app, b.clone());
            let copy = view(&s, COPY);
            // Restore after the initial dock notifications, so a later publication
            // cannot accidentally repair an omitted number before the detect.
            s.visual.update(|_, c| {
                b.update(c, |b, _| b.chart_specs = chart_persist::load_all());
                copy.update(c, |t, c| t.restore_detached(None, c));
            });
            s.visual.run_until_parked();
            s.visual.read(|c| {
                assert_eq!(copy.read(c).detached.len(), 1);
                assert!(
                    b.read(c).preset_charts[GROUP].by_name[COPY]
                        .numbers
                        .contains(&(7, ChartBucket::Shared))
                );
            });
            detect(&mut s, THIRD.0, 7);
            s.visual.read(|c| {
                assert_eq!(copy.read(c).detached[0].2.read(c).coins(c), [key(THIRD)]);
            });
            s.tabs(|t, _| assert!(t.add.is_empty()));
            close_add(&mut s);
            finish(s);
        },
    );
}

/// No Main observer exists in a chartless AUTO dock, but its detached Add is still live.
#[test]
fn empty_auto_feeds_detached_add() {
    empty_auto("empty_auto_feeds_detached_add", false, |s, panel| {
        detect(s, THIRD.0, 7);
        s.visual
            .read(|c| assert_eq!(panel.read(c).coins(c), [key(THIRD)]));
    });
}

/// Return to the real Manual dock after an unmatched row followed by a delivered row.
#[test]
fn empty_auto_keeps_unmatched_detect() {
    resume_manual(
        "empty_auto_keeps_unmatched_detect",
        true,
        ChartBucket::Core(THIRD.0),
    );
}

/// When the window matches the ordinary bucket, a later delivery still cannot
/// mark earlier skipped rows as read.
#[test]
fn empty_auto_keeps_unmatched_detect_shared() {
    resume_manual(
        "empty_auto_keeps_unmatched_detect_shared",
        false,
        ChartBucket::Shared,
    );
}

/// Close the delivered chart to make an accidental replay visible after the switch.
fn resume_manual(name: &str, split: bool, expected: ChartBucket) {
    empty_auto(name, split, move |s, panel| {
        detect(s, THIRD.0, 5);
        detect(s, THIRD.0, 7);
        s.visual
            .read(|c| assert_eq!(panel.read(c).coins(c), [key(THIRD)]));
        s.visual.update(|_, c| {
            assert!(panel.update(c, |a, c| a.close_core(THIRD.0, c)));
        });
        event(s, |b, c| {
            assert!(b.set_workspace_mode(GROUP, WorkspaceMode::Classic, c))
        });
        s.draw();
        event(s, |_, _| {});
        s.tabs(|t, c| {
            let matches: Vec<_> = t.add.iter().filter(|(n, _, _)| *n == 5).collect();
            assert_eq!(matches.len(), 1);
            assert_eq!(matches[0].1, expected);
            assert_eq!(matches[0].2.read(c).coins(c), [key(THIRD)]);
            assert!(panel.read(c).coins(c).is_empty());
            assert!(t.add.iter().all(|(n, _, _)| *n != 7));
        });
    });
}

/// Start with one detached shared tab and switch to a real empty editor preset.
fn empty_auto(
    name: &str,
    split: bool,
    check: impl FnOnce(&mut Stand, Entity<AddChartStack>) + Send + 'static,
) {
    use moon_core::config::{
        paths,
        presets::{DockEngine, PresetMode, PresetTopology, Sections, user},
    };
    with_cores(&format!("{}::{name}", module_path!()), move |app, b| {
        app.update(|c| crate::persistence::dock_persist::register_panels(c, b.clone(), 0.));
        b.update(app, |b, _| {
            *b.session.store_mut() = fixtures::core_store(4, 1, 0, 0, 0);
            b.presets.group_mut(GROUP);
            b.presets_writable = true;
            b.config.charts_split_by_core = split;
        });
        let mut s = Stand::group(app, b.clone());
        s.register_group();
        let panel = s.add_tab(7, &[]);
        s.tabs(|t, c| t.detach(Tab::Add(7, ChartBucket::Shared), None, c));
        event(&mut s, |b, c| {
            assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c))
        });
        s.draw();
        let tree = PresetTopology {
            engine: Some(DockEngine::Editor),
            ..Default::default()
        };
        let preset = user::snapshot(
            "Empty",
            PresetMode::Auto,
            Sections::from([("auto_dock".into(), serde_json::json!(tree))]),
        )
        .unwrap();
        let id = b.update(app, |b, _| {
            b.presets
                .add_user(&paths::user_presets_dir(), preset, &[], false)
                .unwrap()
        });
        let Keys::Group(shell) = &s.keys else {
            unreachable!()
        };
        s.visual.update(|w, c| {
            shell.update(c, |shell, c| {
                assert!(shell.switch_preset(PresetMode::Auto, &id, w, c))
            })
        });
        s.draw();
        s.visual.read(|c| {
            assert!(b.read(c).main_host(GROUP).is_none());
            assert_eq!(b.read(c).detached_chart_windows.len(), 1);
        });
        check(&mut s, panel);
        close_add(&mut s);
        s.visual.read(|c| {
            assert!(
                b.read(c)
                    .chart_specs
                    .iter()
                    .all(|spec| spec.detached.is_none())
            )
        });
        finish(s);
    });
}

/// A close without a receiving strip must reach disk before a new dock is built.
#[test]
fn empty_auto_saves_detached_close() {
    with_cores(
        concat!(module_path!(), "::empty_auto_saves_detached_close"),
        |app, b| {
            let mut s = pair(app, b.clone());
            let panel = detach_add(&mut s);
            // The copy is removed, so this window belongs only to a pending transfer.
            event(&mut s, |b, c| {
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), WorkspaceMode::AutoTrading);
                b.presets.live_auto.engine = Some(moon_core::config::presets::DockEngine::Editor);
                b.sync_chart_hosts(GROUP, &[], &[], c);
            });
            s.visual
                .read(|c| assert!(b.read(c).main_host(GROUP).is_none()));
            close_add(&mut s);
            drop(panel);
            settings::restart(app, s, &b);
            b.update(app, |b, _| {
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), WorkspaceMode::Classic);
                b.chart_repin_request.clear();
            });
            let restored = pair(app, b.clone());
            restored.visual.read(|c| {
                assert!(b.read(c).detached_chart_windows.is_empty());
                assert!(
                    b.read(c)
                        .chart_specs
                        .iter()
                        .any(|spec| spec.host == COPY && spec.num == 7 && spec.detached.is_none())
                );
            });
            finish(restored);
        },
    );
}

/// Detect ingestion must find the original detached entity after an absent preset.
#[test]
fn returning_copy_takes_its_detached_add() {
    run("returning_copy_takes_its_detached_add", |s| {
        define(s, COPY, TabKind::Add, Some(7), CoinRef::Stack, CoreRef::All);
        let copy = view(s, COPY);
        let panel = s.visual.update(|_, c| {
            copy.update(c, |t, c| {
                t.detach(Tab::Add(7, ChartBucket::Shared), None, c);
                t.detached[0].2.clone()
            })
        });
        order(s, &[BARE]);
        order(s, &[BARE, COPY]);
        detect(s, THIRD.0, 7);
        s.visual.update(|_, c| {
            let t = copy.read(c);
            assert!(t.add.is_empty());
            assert_eq!(t.detached.len(), 1);
            assert_eq!(t.detached[0].2, panel);
            assert_eq!(panel.read(c).coins(c), [key(THIRD)]);
            let handles = s.backend.read(c).detached_chart_windows.clone();
            for (_, w) in handles {
                w.update(c, |_, w, _| w.remove_window()).unwrap();
            }
        });
        s.visual.run_until_parked();
    });
}

/// Equal Add numbers in a retained window and the live strip must save separate scales.
#[test]
fn held_add_keeps_its_own_settings() {
    run("held_add_keeps_its_own_settings", |s| {
        define(s, COPY, TabKind::Add, Some(7), CoinRef::Stack, CoreRef::All);
        let copy = view(s, COPY);
        s.visual.update(|_, c| {
            copy.update(c, |t, c| {
                t.active = Tab::Add(7, ChartBucket::Shared);
                t.pick_active_scale(Some(0.2), c);
                t.detach(t.active.clone(), None, c);
            })
        });
        order(s, &[BARE]);
        s.add_tab(7, &[FIRST]);
        s.tabs(|t, c| {
            t.pick_active_scale(Some(0.4), c);
            assert!(chart_persist::save_all(&t.backend.read(c).chart_specs));
        });
        let rows = chart_persist::load_all();
        for (host, scale, detached) in [(BARE, 0.4, false), (COPY, 0.2, true)] {
            let row = rows
                .iter()
                .find(|r| r.matches(GROUP, host, 7, &ChartBucket::Shared))
                .unwrap();
            assert_eq!(row.scale, Some(scale), "{host}");
            assert_eq!(row.detached.is_some(), detached);
        }
        order(s, &[BARE, COPY]);
        s.visual.update(|_, c| {
            let w = s.backend.read(c).detached_chart_windows[0].1;
            w.update(c, |_, w, _| w.remove_window()).unwrap();
        });
    });
}

/// A fixed Add with an imported set number must not reuse a real set or a reserved Add.
#[test]
fn add_address_cannot_alias_a_saved_set() {
    run("add_address_cannot_alias_a_saved_set", |s| {
        let n = s.tabs(|t, c| t.ordinary_tab(vec![key(THIRD)], c).unwrap().0);
        let BlockSettings::Chart(mut block) =
            entry(TabKind::Add, Some(n), CoinRef::Fixed(MAIN.1.into()))
        else {
            unreachable!()
        };
        block.tabs[0].core = CoreRef::All;
        block.tabs.push(ChartTab {
            id: "reserved".into(),
            set: Some(1),
            coin: CoinRef::Stack,
            ..block.tabs[0].clone()
        });
        event(s, |b, c| {
            b.edit_block(
                GROUP,
                BARE,
                |e| e.settings = Some(BlockSettings::Chart(block)),
                c,
            )
        });
        s.tabs(|t, c| {
            assert_eq!(
                t.add_stack(n, &ChartBucket::Shared)
                    .unwrap()
                    .read(c)
                    .coins(c),
                [key(THIRD)]
            );
            assert_eq!(t.active, Tab::Add(2, ChartBucket::Shared));
            assert!(
                t.add_stack(1, &ChartBucket::Shared)
                    .unwrap()
                    .read(c)
                    .coins(c)
                    .is_empty()
            );
            assert_eq!(t.active_stack().unwrap().read(c).coins(c)[0].1, MAIN.1);
        });
    });
}

/// An ordinal colliding with an explicit set must not show a fixed coin on the saved stack.
#[test]
fn custom_ordinal_cannot_alias_explicit_set() {
    run("custom_ordinal_cannot_alias_explicit_set", |s| {
        let BlockSettings::Chart(mut block) = entry(
            TabKind::Custom,
            Some(100_001),
            CoinRef::Fixed(FIRST.1.into()),
        ) else {
            unreachable!()
        };
        block.tabs.push(ChartTab {
            id: "next".into(),
            set: None,
            coin: CoinRef::Fixed(THIRD.1.into()),
            ..block.tabs[0].clone()
        });
        event(s, |b, c| {
            b.edit_block(
                GROUP,
                BARE,
                |e| e.settings = Some(BlockSettings::Chart(block)),
                c,
            )
        });
        s.tabs(|t, c| {
            let tabs: Vec<_> = t
                .custom
                .iter()
                .map(|(n, _, stack)| (*n, stack.read(c).coins(c)))
                .collect();
            assert_eq!(tabs.len(), 2);
            assert_eq!(tabs[0].0, 100_001);
            assert_ne!(tabs[0].0, tabs[1].0);
            assert_eq!(tabs[0].1, [(SECOND.0, FIRST.1.to_owned())]);
            assert_eq!(tabs[1].1, [(SECOND.0, THIRD.1.to_owned())]);
        });
    });
}

/// A temporary lender must return the actual Add stack, including its live detects.
#[test]
fn borrowed_add_returns_to_copy() {
    loan_modes("switching::borrowed_add_returns_to_copy", |s| {
        define(s, COPY, TabKind::Add, Some(7), CoinRef::Stack, CoreRef::All);
        let copy = view(s, COPY);
        let stack = s.visual.read(|c| copy.read(c).add[0].2.clone());
        order(s, &[BARE]);
        detect(s, THIRD.0, 7);
        s.tabs(|t, c| {
            assert_eq!(t.add_stack(7, &ChartBucket::Shared), Some(stack.clone()));
            assert_eq!(t.add.len(), 1);
            assert_eq!(stack.read(c).coins(c), [key(THIRD)]);
        });
        order(s, &[BARE, COPY]);
        s.tabs(|t, _| assert!(t.add.is_empty()));
        s.visual.read(|c| {
            let t = copy.read(c);
            assert_eq!(t.add.len(), 1);
            assert_eq!(t.add[0].2, stack);
            assert_eq!(stack.read(c).coins(c), [key(THIRD)]);
        });
    });
}

/// Binding before handover must not lose the preset's selected set or its timeframe.
#[test]
fn rebuilt_strip_selects_returned_set_view() {
    run("rebuilt_strip_selects_returned_set_view", |s| {
        let owner = s.visual.update(|w, c| build(&s.backend, OTHER, None, w, c));
        order(s, &[BARE, COPY, OTHER]);
        let n = s
            .visual
            .update(|_, c| owner.update(c, |t, c| t.ordinary_tab(vec![key(THIRD)], c).unwrap().0));
        order(s, &[BARE, COPY]);
        drop(owner);
        let BlockSettings::Chart(mut block) = entry(TabKind::Custom, Some(n), CoinRef::Stack)
        else {
            unreachable!()
        };
        block.tabs[0].view = Some(KindView {
            candle_view: frame(15),
            ..Default::default()
        });
        block.tabs.insert(
            0,
            ChartTab {
                id: "main".into(),
                kind: TabKind::Main,
                set: None,
                view: None,
                ..block.tabs[0].clone()
            },
        );
        event(s, |b, c| {
            b.edit_block(
                GROUP,
                OTHER,
                |e| e.settings = Some(BlockSettings::Chart(block)),
                c,
            )
        });
        let rebuilt = s.visual.update(|w, c| build(&s.backend, OTHER, None, w, c));
        order(s, &[BARE, COPY, OTHER]);
        s.visual.read(|c| {
            let tabs = rebuilt.read(c);
            assert_eq!(tabs.active, Tab::Custom(n, ChartBucket::Shared));
            let stack = tabs.active_stack().unwrap();
            assert_eq!(stack.read(c).coins(c), [key(THIRD)]);
            assert_eq!(stack.read(c).candle_view().unwrap().tf_min, 15);
        });
    });
}

/// Fill every saved slot so a new Main can exist only while its coin is open.
pub(super) fn full_strip() -> BlockSettings {
    let BlockSettings::Chart(mut block) = entry(TabKind::Add, Some(1), CoinRef::Stack) else {
        unreachable!()
    };
    for n in 2..=16 {
        block.tabs.push(ChartTab {
            id: format!("add{n}"),
            set: Some(n),
            ..block.tabs[0].clone()
        });
    }
    BlockSettings::Chart(block)
}

/// Closing the last chart drops only the overflow Main and reveals a real tab immediately.
#[test]
fn runtime_main_ends_on_last_close() {
    run("runtime_main_ends_on_last_close", |s| {
        order(s, &[BARE]);
        s.tabs(|t, c| t.main.update(c, |m, c| m.close_all(c)));
        event(s, |b, c| {
            b.edit_block(GROUP, BARE, |e| e.settings = Some(full_strip()), c)
        });
        event(s, |b, _| b.open_on_main(key(THIRD), false));
        s.tabs(|t, c| {
            assert!(t.runtime_main);
            assert_eq!(t.active, Tab::Main);
            assert!(t.main.update(c, |m, c| m.close_active(c)));
        });
        s.tabs(|t, _| {
            assert!(!t.includes_tab(&Tab::Main));
            assert!(t.active_stack().is_some());
            assert_eq!(t.add.len(), 16);
        });
    });
}

/// A reopened Main coin stays reachable through a preset with no free saved slot.
#[test]
fn runtime_main_follows_restored_coin() {
    with_cores(
        concat!(module_path!(), "::runtime_main_follows_restored_coin"),
        |app, b| {
            let mut s = pair(app, b.clone());
            order(&mut s, &[BARE]);
            event(&mut s, |b, c| {
                b.edit_block(GROUP, BARE, |e| e.settings = Some(full_strip()), c)
            });
            event(&mut s, |b, _| b.open_on_main(key(FIRST), false));
            event(&mut s, |b, c| {
                b.edit_block(GROUP, BARE, |e| e.settings = None, c)
            });
            event(&mut s, |b, c| {
                b.edit_block(GROUP, BARE, |e| e.settings = Some(full_strip()), c)
            });
            s.tabs(|t, _| assert!(t.includes_tab(&Tab::Main)));
            settings::restart(app, s, &b);
            let mut s = pair(app, b);
            s.tabs(|t, c| {
                assert!(t.includes_tab(&Tab::Main));
                assert_eq!(t.main.read(c).active_target(c), Some(key(FIRST)));
                assert_eq!(t.block.as_ref().unwrap().tabs.len(), 16);
            });
            finish(s);
        },
    );
}

/// Opening a coin on a full strip must leave every declared tab readable on restart.
#[test]
fn full_block_opens_without_persisting_extra_main() {
    run("full_block_opens_without_persisting_extra_main", |s| {
        use moon_core::config::presets::{PresetMode, codec};
        order(s, &[BARE]);
        let BlockSettings::Chart(mut block) = entry(TabKind::Add, Some(1), CoinRef::Stack) else {
            unreachable!()
        };
        for n in 2..=16 {
            block.tabs.push(ChartTab {
                id: format!("add{n}"),
                set: Some(n),
                ..block.tabs[0].clone()
            });
        }
        event(s, |b, c| {
            b.edit_block(
                GROUP,
                BARE,
                |e| e.settings = Some(BlockSettings::Chart(block.clone())),
                c,
            )
        });
        event(s, |b, _| b.open_on_main(key(THIRD), false));
        s.tabs(|t, c| {
            assert_eq!(t.screen_target(c), WindowTarget::Market(key(THIRD)));
            let b = t.backend.read(c);
            let stored = &b.presets.groups[GROUP].live_manual.blocks;
            codec("blocks")
                .unwrap()
                .validate(&serde_json::json!(stored), PresetMode::Manual)
                .unwrap();
            assert_eq!(
                crate::chart_tabs::blocks::chart(b, GROUP, BARE),
                Some(&block)
            );
        });
    });
}

/// Neither a saved Custom nor a core-bound Add can become an overflow bin.
#[test]
fn displacement_respects_set_and_add_ownership() {
    run("displacement_respects_set_and_add_ownership", |s| {
        let n = s.tabs(|t, c| t.ordinary_tab(vec![key(MAIN)], c).unwrap().0);
        define(
            s,
            BARE,
            TabKind::Custom,
            Some(n),
            CoinRef::Stack,
            CoreRef::All,
        );
        define(
            s,
            COPY,
            TabKind::Add,
            Some(7),
            CoinRef::Stack,
            CoreRef::Uid(SECOND.0),
        );
        s.add_tab(8, &[THIRD]);
        event(s, |b, c| {
            b.edit_block(
                GROUP,
                BARE,
                |e| {
                    let Some(BlockSettings::Chart(block)) = &mut e.settings else {
                        unreachable!()
                    };
                    block.tabs.push(ChartTab {
                        id: "extra".into(),
                        kind: TabKind::Add,
                        set: Some(8),
                        coin: CoinRef::Fixed(FIRST.1.into()),
                        core: CoreRef::All,
                        view: None,
                        main_detects: None,
                    });
                },
                c,
            )
        });
        s.tabs(|t, c| {
            assert_eq!(t.custom[0].2.read(c).coins(c), [key(MAIN)]);
            assert_eq!(t.custom[1].2.read(c).coins(c), [key(THIRD)]);
        });
        let copy = view(s, COPY);
        s.visual
            .read(|c| assert!(copy.read(c).add[0].2.read(c).coins(c).is_empty()));
    });
}

/// A stale high address in chart storage cannot make a replacement discard an open market.
#[test]
fn exhausted_high_water_reuses_free_set_address() {
    run("exhausted_high_water_reuses_free_set_address", |s| {
        order(s, &[BARE]);
        event(s, |b, _| {
            b.chart_specs.push(ChartTabSpec::new(
                GROUP.into(),
                u32::MAX,
                ChartBucket::Shared,
            ))
        });
        define(
            s,
            BARE,
            TabKind::Main,
            None,
            CoinRef::Fixed(THIRD.1.into()),
            CoreRef::Uid(THIRD.0),
        );
        let held = coins(s);
        assert!(
            held.contains(&key(FIRST)) && held.contains(&key(SECOND)) && held.contains(&key(THIRD)),
            "{held:?}"
        );
    });
}
