//! Ownership regressions during changes to a live chart dock.

use super::*;
use crate::backend::ChartHistoryScope;
use crate::persistence::chart_persist::{self, ChartTabSpec, WinGeom};
mod loans;
mod paint;
mod routing;
mod sets;
mod settings;
mod switching;
mod trading;

const OTHER: &str = "ChartTabs~more";
const SET: u32 = 100_006;

/// Exercise a real pair in an isolated profile, including deferred releases.
fn run(name: &str, check: impl FnOnce(&mut Stand) + Send + 'static) {
    with_cores(&format!("{}::{name}", module_path!()), |app, b| {
        let mut stand = pair(app, b);
        check(&mut stand);
        finish(stand);
    });
}

/// Exercise loans in two independent groups of synthetic cores with both routing policies.
fn loan_modes(name: &str, check: fn(&mut Stand)) {
    with_cores(&format!("{}::{name}", module_path!()), move |app, b| {
        for (split, backend) in [
            (false, b),
            (true, app.update(|cx| fixtures::backend_with_cores(4, cx))),
        ] {
            let mut s = pair(app, backend);
            editor_split(&mut s, split);
            check(&mut s);
            finish(s);
        }
    });
}

/// Set the engine explicitly since the pair fixture also exercises ordinary windows.
fn editor_split(s: &mut Stand, split: bool) {
    event(s, |b, _| {
        b.config.charts_split_by_core = split;
        b.presets.group_mut(GROUP).live_manual.engine =
            Some(moon_core::config::presets::DockEngine::Editor);
    });
}

/// Retire the synthetic group and let the delayed order-book gates release their stacks.
fn finish(mut stand: Stand) {
    stand.visual.update(|_, cx| {
        stand.backend.update(cx, |b, _| {
            b.group_windows.remove(GROUP);
        })
    });
    stand.visual.run_until_parked();
    stand
        .visual
        .executor()
        .advance_clock(Duration::from_secs(6));
    stand.visual.run_until_parked();
    stand.close();
}

/// Run one backend event and drain both strips' observers.
fn event(stand: &mut Stand, edit: impl FnOnce(&mut Backend, &mut gpui::Context<Backend>)) {
    stand.visual.update(|_, cx| {
        stand.backend.update(cx, |b, c| {
            edit(b, c);
            c.notify();
        })
    });
    stand.visual.run_until_parked();
}

/// Read the live strip by its dock address.
fn view(stand: &Stand, name: &str) -> Entity<ChartTabs> {
    stand.visual.read(|cx| {
        stand.backend.read(cx).preset_charts[GROUP]
            .named(name)
            .unwrap()
    })
}

/// Change a single tab without changing the address of the block.
fn define(
    stand: &mut Stand,
    name: &str,
    kind: TabKind,
    n: Option<u32>,
    coin: CoinRef,
    core: CoreRef,
) {
    event(stand, |b, c| {
        let BlockSettings::Chart(mut block) = entry(kind, n, coin) else {
            unreachable!()
        };
        block.tabs[0].core = core;
        b.edit_block(
            GROUP,
            name,
            |e| e.settings = Some(BlockSettings::Chart(block)),
            c,
        );
    });
}

/// Rebuild a panel inside the same window update that dropped the old handle.
fn build(
    b: &Entity<Backend>,
    name: &str,
    focus: Option<(CoreId, String)>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> Entity<ChartTabs> {
    cx.new(|c| {
        ChartTabs::for_block(
            b.clone(),
            BlockCx {
                preview: None,
                group: GROUP.into(),
                name: name.into(),
            },
            focus,
            0.,
            Default::default(),
            window,
            c,
        )
    })
}

/// Count actual charts, since a window's merged market list hides duplicates.
fn coins(stand: &Stand) -> Vec<(CoreId, String)> {
    stand.visual.read(|cx| {
        let hosts = &stand.backend.read(cx).preset_charts[GROUP];
        let mut coins = Vec::new();
        for (name, _) in hosts.live() {
            let view = hosts.named(name).unwrap();
            let tabs = view.read(cx);
            coins.extend(
                tabs.main
                    .read(cx)
                    .chart_panels()
                    .filter_map(|p| p.read(cx).active_target()),
            );
            for (_, _, s) in tabs.add.iter().chain(&tabs.custom).chain(&tabs.detached) {
                coins.extend(s.read(cx).coins(cx));
            }
        }
        coins.sort();
        coins
    })
}

/// The old weak handle can be dead, pruned or replaced before on_release.
fn rebuilt(stand: &mut Stand, name: &str) {
    let old = stand
        .visual
        .update(|w, c| build(&stand.backend, OTHER, Some(key(THIRD)), w, c));
    order(stand, &[BARE, COPY, OTHER]);
    let _next = stand.visual.update(|w, c| {
        drop(old);
        let new = build(&stand.backend, name, None, w, c);
        stand.backend.update(c, |b, c| {
            b.sync_chart_hosts(GROUP, &[BARE.into(), COPY.into(), name.into()], &[], c)
        });
        new
    });
    stand.visual.run_until_parked();
    assert_eq!(coins(stand), [key(FIRST), key(SECOND), key(THIRD)]);
}

/// Reusing a name must not let the old release remove the new strip.
#[test]
fn same_name_rebuild() {
    run("same_name_rebuild", |s| rebuilt(s, OTHER));
}

/// Pruning dead handles must not discard the released charts.
#[test]
fn different_name_rebuild() {
    run("different_name_rebuild", |s| rebuilt(s, "ChartTabs~next"));
}

/// Dock order can precede construction of the replacement.
#[test]
fn unchanged_order_drains_waiting() {
    run("unchanged_order_drains_waiting", |s| {
        order(s, &[OTHER]);
        let _host = s.visual.update(|w, c| build(&s.backend, OTHER, None, w, c));
        order(s, &[OTHER]);
        assert_eq!(coins(s), [key(FIRST), key(SECOND)]);
    });
}

/// Inject a real sequenced detect through the same ring used by both strips.
fn detect(s: &mut Stand, core: CoreId, number: u32) {
    event(s, |b, _| {
        let src = fixtures::core_store(1, 1, 0, 0, 1);
        let mut row = (**src.core(1).unwrap().detects.front().unwrap()).clone();
        row.market = THIRD.1.into();
        row.add_to_chart = number;
        row.keep_in_chart_secs = 0;
        b.session
            .store_mut()
            .core_mut(core)
            .unwrap()
            .apply(moon_core::feed::FeedMsg::Detects(vec![row]));
    });
}

/// Test both the second eligible owner and fallback to Main with no eligible numbered tab.
#[test]
fn numbered_owner_must_accept_the_core() {
    run("numbered_owner_must_accept_the_core", |s| {
        define(
            s,
            BARE,
            TabKind::Add,
            Some(1),
            CoinRef::Stack,
            CoreRef::Uid(2),
        );
        define(
            s,
            COPY,
            TabKind::Add,
            Some(1),
            CoinRef::Stack,
            CoreRef::Uid(3),
        );
        detect(s, 3, 1);
        let copy = view(s, COPY);
        s.visual.read(|c| {
            assert_eq!(
                copy.read(c).add[0].2.read(c).coins(c),
                [(3, THIRD.1.into())]
            )
        });
        assert_eq!(coins(s).iter().filter(|x| x.1 == THIRD.1).count(), 1);
        order(s, &[BARE]);
        detect(s, 4, 1);
        assert!(coins(s).contains(&key(THIRD)));
        let first = view(s, BARE);
        s.visual.read(|c| {
            assert!(
                first
                    .read(c)
                    .add_stack(1, &ChartBucket::Core(2))
                    .unwrap()
                    .read(c)
                    .coins(c)
                    .is_empty()
            )
        });
    });
}

/// Joining a running feed must not replay old Add 7 events into the newly declared owner.
#[test]
fn joining_strip_inherits_feed_cursor() {
    run("joining_strip_inherits_feed_cursor", |s| {
        detect(s, 4, 7);
        s.tabs(|t, _| t.add.clear());
        define(
            s,
            OTHER,
            TabKind::Add,
            Some(7),
            CoinRef::Stack,
            CoreRef::Uid(4),
        );
        let _host = s.visual.update(|w, c| build(&s.backend, OTHER, None, w, c));
        order(s, &[BARE, COPY, OTHER]);
        assert!(!coins(s).contains(&key(THIRD)));
        detect(s, 4, 7);
        assert_eq!(coins(s).iter().filter(|x| **x == key(THIRD)).count(), 1);
    });
}

/// A parked strip returning after another host consumed the ring may not open a second copy.
#[test]
fn returning_strip_inherits_feed_cursor() {
    run("returning_strip_inherits_feed_cursor", |s| {
        define(
            s,
            COPY,
            TabKind::Add,
            Some(7),
            CoinRef::Stack,
            CoreRef::Uid(4),
        );
        order(s, &[BARE]);
        detect(s, 4, 7);
        // Return the declared owner first, ahead of the temporary receiver of Add 7.
        order(s, &[COPY, BARE]);
        assert_eq!(coins(s).iter().filter(|x| **x == key(THIRD)).count(), 1);
    });
}

/// Close-all from another window cannot close a chart reopened on a parked strip.
#[test]
fn parked_close_is_not_replayed() {
    run("parked_close_is_not_replayed", |s| {
        let copy = view(s, COPY);
        order(s, &[BARE]);
        event(s, |b, _| b.close_all_charts_rev += 1);
        s.visual.update(|_, cx| {
            copy.update(cx, |t, c| {
                t.main.update(c, |m, c| {
                    m.open_or_focus(4, THIRD.1.into(), ChartHistoryScope::Default, c)
                })
            })
        });
        order(s, &[BARE, COPY]);
        assert_eq!(coins(s), [key(THIRD)]);
    });
}

/// Only a multi-host window gates its trading target on visibility.
#[test]
fn one_hidden_host_keeps_the_legacy_target() {
    run("one_hidden_host_keeps_the_legacy_target", |s| {
        let first = view(s, BARE);
        s.visual
            .update(|w, c| first.update(c, |t, c| moon_ui::Panel::set_active(t, false, w, c)));
        s.visual.read(|c| {
            assert_eq!(
                s.backend.read(c).window_target(GROUP),
                WindowTarget::Market(key(SECOND))
            )
        });
        order(s, &[BARE]);
        s.visual.read(|c| {
            assert_eq!(
                s.backend.read(c).window_target(GROUP),
                WindowTarget::Market(key(FIRST))
            )
        });
    });
}

/// Tiling a single legacy strip must not introduce the editor's active-chart accent.
#[test]
fn legacy_tiled_strip_has_no_accent() {
    run("legacy_tiled_strip_has_no_accent", |s| {
        order(s, &[BARE]);
        s.add_tab(7, &[FIRST, THIRD]);
        for editor in [false, true] {
            event(s, |b, _| {
                b.presets.group_mut(GROUP).live_manual.engine =
                    editor.then_some(moon_core::config::presets::DockEngine::Editor);
                let hosts = b.preset_charts.get_mut(GROUP).unwrap();
                hosts.rested = Some(hosts.by_name[BARE].panes[0].clone());
            });
            s.visual.read(|c| {
                let b = s.backend.read(c);
                let pane = &b.preset_charts[GROUP].by_name[BARE].panes[0];
                assert_eq!(
                    crate::chart_tabs::active::marked(
                        b,
                        b.group_windows[GROUP].window_id(),
                        pane.pane.entity_id()
                    ),
                    editor
                );
            });
        }
    });
}

/// After closing the third pane, Main is tiled. The pointer must not override its selection.
#[test]
fn escape_on_one_strip_uses_selection() {
    run("escape_on_one_strip_uses_selection", |s| {
        order(s, &[BARE]);
        s.tabs(|t, c| {
            t.main.update(c, |m, c| {
                m.open_or_focus(4, THIRD.1.into(), ChartHistoryScope::Default, c);
                assert!(m.close_active(c));
            })
        });
        let active = s.current().unwrap();
        let other = if active == key(FIRST) {
            key(SECOND)
        } else {
            key(FIRST)
        };
        event(s, |b, _| {
            let h = b.preset_charts.get_mut(GROUP).unwrap();
            h.rested = Some(
                h.by_name[BARE]
                    .panes
                    .iter()
                    .find(|p| p.market == other)
                    .unwrap()
                    .clone(),
            );
        });
        s.press(HotkeyAction::CloseActiveChart, HotkeyPress::POINTER);
        s.visual.run_until_parked();
        assert_eq!(coins(s), [other]);
    });
}

/// Equal numbers from different owners keep separate coins, settings and sets.
#[test]
fn handover_separates_equal_add_and_preserves_sets() {
    loan_modes("handover_separates_equal_add_and_preserves_sets", |s| {
        s.add_tab(7, &[MAIN]);
        let copy = view(s, COPY);
        s.visual.update(|_, c| {
            copy.update(c, |t, c| {
                for n in [7, 8] {
                    let stack = t.restored_add_stack(n, ChartBucket::Shared, c);
                    stack.update(c, |p, c| {
                        fill(p, &[THIRD], c);
                        p.set_scale(Some(0.2), c);
                    });
                    t.add.push((n, ChartBucket::Shared, stack));
                    t.upsert_spec(c, n, &ChartBucket::Shared, |spec| spec.scale = Some(0.2));
                }
                t.coin_selected.push(key(SECOND));
                t.open_selected_in_new_tab(c);
                t.pick_active_scale(Some(0.4), c);
            })
        });
        order(s, &[BARE]);
        s.tabs(|t, c| {
            let own = t
                .add_stack(7, &ChartBucket::Shared)
                .unwrap()
                .read(c)
                .coins(c);
            assert_eq!(own, [key(MAIN)]);
            assert_eq!(
                t.add_stack(8, &ChartBucket::Shared)
                    .unwrap()
                    .read(c)
                    .scale(),
                Some(0.2)
            );
            assert_eq!(t.custom[0].2.read(c).scale(), Some(0.4));
            assert_eq!(t.custom[0].2.read(c).coins(c), [key(SECOND)]);
            assert!(
                t.backend
                    .read(c)
                    .chart_specs
                    .iter()
                    .any(|spec| spec.host == COPY
                        && spec.custom_coins.is_some()
                        && spec.scale == Some(0.4))
            );
        });
        order(s, &[BARE, COPY]);
        s.visual.read(|c| {
            let tabs = copy.read(c);
            assert_eq!(tabs.custom[0].2.read(c).coins(c), [key(SECOND)]);
            for n in [7, 8] {
                let returned = tabs.add_stack(n, &ChartBucket::Shared).unwrap();
                assert_eq!(returned.read(c).coins(c), [key(THIRD)]);
                assert_eq!(returned.read(c).scale(), Some(0.2));
            }
        });
        s.tabs(|t, c| {
            assert!(t.custom.is_empty());
            assert_eq!(t.add[0].2.read(c).coins(c), [key(MAIN)]);
        });
    });
}
