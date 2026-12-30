//! Exercise real Add detach, adoption, handoff and restoration through the window picker.

use super::{ChartBucket, Tab, WorkspaceMode};
use crate::chart_tabs::coin_search;
use crate::shell::presets::tests::{
    terminal::Terminal,
    windows::{run, save, secondary, separate},
};
use moon_core::config::presets::{PresetMode, sections::blocks::BlocksSection};

const GROUP: &str = "UNIT_01";
const FIRST: &str = "ChartTabs";
const COPY: &str = "ChartTabs~copy";

/// Detach the same numbered Add on either a bare or a copied strip.
pub(crate) fn detach(t: &mut Terminal, name: &str, number: u32) {
    t.window
        .update(&mut t.cx, |_, w, c| {
            let chart = t.backend.read(c).preset_charts[GROUP].named(name).unwrap();
            let display = crate::window::windowing::window_display_id(w, c);
            chart.update(c, |tabs, c| {
                let bucket = ChartBucket::Shared;
                let stack = tabs.restored_add_stack(number, bucket.clone(), c);
                stack.update(c, |panel, c| {
                    panel.add_coin(1, "XALPHAUSDT", coin_search::MANUAL_COIN_TTL_MS, c)
                });
                tabs.add.push((number, bucket.clone(), stack));
                tabs.detach(Tab::Add(number, bucket), display, c);
            });
        })
        .unwrap();
    t.settle();
}

/// A failed native creation cannot consume a chart seed. It must still be there on retry.
#[test]
fn retrying_a_failed_chart_host_preserves_the_market_and_the_lender() {
    use crate::window::preset_window::tests::FailNextOpen;
    run(
        concat!(
            module_path!(),
            "::retrying_a_failed_chart_host_preserves_the_market_and_the_lender"
        ),
        |t| {
            let id = save(
                t,
                PresetMode::Manual,
                &[FIRST],
                Default::default(),
                Some(vec![]),
            );
            t.choose(&id);
            t.cx.update(|app| app.set_global(FailNextOpen));
            detach(t, FIRST, 7);
            t.cx.executor()
                .advance_clock(std::time::Duration::from_millis(200));
            t.settle();
            let hosts = secondary(t);
            assert_eq!(hosts.len(), 1);
            t.backend.read_with(&t.cx, |b, c| {
                let name = &b.preset_windows.live[&hosts[0].window_id()]
                    .item
                    .window
                    .dock
                    .panel_names()[0];
                assert!(
                    b.preset_charts[GROUP]
                        .named(name)
                        .unwrap()
                        .read(c)
                        .add_has_market(7, (1, "XALPHAUSDT".into()), c)
                );
            });
            assert!(gpui::VisualTestContext::from_window(hosts[0], &t.cx).simulate_close());
            hosts[0]
                .update(&mut t.cx, |_, w, _| w.remove_window())
                .unwrap();
            t.settle();
            t.backend.read_with(&t.cx, |b, c| {
                assert!(
                    b.preset_charts[GROUP]
                        .named(FIRST)
                        .unwrap()
                        .read(c)
                        .add_has_market(7, (1, "XALPHAUSDT".into()), c)
                );
            });
        },
    );
}

/// A disabled dock still reserves its instances. Refusing the 65th must not lend the source tab.
#[test]
fn managed_detach_checks_the_whole_workspace_before_lending() {
    run(
        concat!(
            module_path!(),
            "::managed_detach_checks_the_whole_workspace_before_lending"
        ),
        |t| {
            let names = (0..63)
                .map(|i| format!("Report~r{i:03}"))
                .collect::<Vec<_>>();
            let mut reserved = separate(2, &names.iter().map(String::as_str).collect::<Vec<_>>());
            reserved.enabled = false;
            let mode = PresetMode::Manual;
            let id = save(
                t,
                mode,
                &[FIRST],
                Default::default(),
                Some(vec![reserved.clone()]),
            );
            t.choose(&id);
            let before = t.backend.read_with(&t.cx, |b, _| {
                b.presets.resolved(GROUP, &id, |_| Default::default())
            });
            detach(t, FIRST, 7);
            assert!(secondary(t).is_empty());
            t.backend.read_with(&t.cx, |b, c| {
                let strip = b.preset_charts[GROUP].named(FIRST).unwrap();
                assert!(strip.read(c).add_has_market(7, (1, "XALPHAUSDT".into()), c));
                assert_eq!(
                    b.presets.resolved(GROUP, &id, |_| Default::default()),
                    before
                );
            });
            reserved.dock.retain_panels(|n| n != names[0]);
            let next = save(t, mode, &[FIRST], Default::default(), Some(vec![reserved]));
            t.choose(&next);
            detach(t, FIRST, 8);
            assert_eq!(secondary(t).len(), 1);
        },
    );
}

/// An editor-marked AUTO strip permits detach and retains its real market on the new host.
#[test]
fn editor_auto_can_detach_an_add_chart() {
    run(
        concat!(module_path!(), "::editor_auto_can_detach_an_add_chart"),
        |t| {
            t.backend.update(&mut t.cx, |b, c| {
                b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c);
                b.select_auto_workspace_core(GROUP, Some(1), c);
            });
            t.settle();
            let id = save(
                t,
                PresetMode::Auto,
                &[FIRST],
                BlocksSection::default(),
                Some(Vec::new()),
            );
            t.choose(&id);
            detach(t, FIRST, 7);
            let others = secondary(t);
            assert_eq!(others.len(), 1);
            let mut visual = gpui::VisualTestContext::from_window(others[0], &t.cx);
            visual.update(|w, _| w.refresh());
            visual.simulate_frame();
            t.backend.read_with(&t.cx, |b, c| {
                let active = crate::chart_tabs::active::active_chart(b, others[0].window_id(), c)
                    .expect("detached Add");
                assert_eq!(active.market, (1, "XALPHAUSDT".to_owned()));
                assert_ne!(active.host, FIRST);
                let strip = b.preset_charts[GROUP].named(FIRST).unwrap();
                assert!(strip.read(c).add_stack(7, &ChartBucket::Shared).is_none());
            });
            assert!(gpui::VisualTestContext::from_window(others[0], &t.cx).simulate_close());
            others[0]
                .update(&mut t.cx, |_, w, _| w.remove_window())
                .unwrap();
            t.settle();
            assert!(secondary(t).is_empty());
            t.backend.read_with(&t.cx, |b, c| {
                let strip = b.preset_charts[GROUP].named(FIRST).unwrap();
                let returned = strip
                    .read(c)
                    .add_stack(7, &ChartBucket::Shared)
                    .expect("repinned Add");
                assert_eq!(returned.read(c).coins(c), vec![(1, "XALPHAUSDT".into())]);
            });
        },
    );
}

/// Both chart files lose their native markers during the managed session, then regain them.
/// The retained strip and the stack must agree on each origin, including the copied host.
#[test]
fn chart_windows_survive_a_managed_desktop_without_duplicate_markers() {
    run(
        concat!(
            module_path!(),
            "::chart_windows_survive_a_managed_desktop_without_duplicate_markers"
        ),
        |t| {
            let original = save(
                t,
                PresetMode::Manual,
                &[FIRST, COPY],
                BlocksSection::default(),
                None,
            );
            t.choose(&original);
            detach(t, FIRST, 7);
            detach(t, COPY, 8);
            let markers = |t: &Terminal| {
                t.backend.read_with(&t.cx, |b, _| {
                    b.chart_specs
                        .iter()
                        .filter_map(|s| Some((s.host.clone(), s.num, s.detached?)))
                        .collect::<Vec<_>>()
                })
            };
            let saved = markers(t);
            assert_eq!(saved.len(), 2);
            let next = save(
                t,
                PresetMode::Manual,
                &[FIRST],
                BlocksSection::default(),
                Some(vec![separate(71, &["News"])]),
            );
            t.choose(&next);
            assert!(markers(t).is_empty());
            assert_eq!(secondary(t).len(), 1);
            t.choose(&original);
            assert_eq!(markers(t), saved);
            assert_eq!(secondary(t).len(), 2);
            t.backend.read_with(&t.cx, |b, c| {
                for (host, n) in [(FIRST, 7), (COPY, 8)] {
                    let view = b.preset_charts[GROUP].named(host).unwrap();
                    let tabs = view.read(c);
                    let held = tabs
                        .detached
                        .iter()
                        .find(|(num, _, _)| *num == n)
                        .expect("original strip");
                    assert_eq!(held.2.read(c).coins(c), vec![(1, "XALPHAUSDT".into())]);
                }
            });
        },
    );
}

/// Follow a chart by its original address, including after the borrowing mode goes away.
fn into_mode(t: &mut Terminal, mode: WorkspaceMode) {
    t.backend.update(&mut t.cx, |b, c| {
        assert!(b.set_workspace_mode(GROUP, mode, c));
        if mode == WorkspaceMode::AutoTrading {
            b.select_auto_workspace_core(GROUP, Some(1), c);
        }
    });
    t.settle();
}

/// There is one parking place for the trader's chart through the first and all later owners.
#[test]
fn a_chart_parked_in_auto_returns_once_in_manual() {
    run(
        concat!(
            module_path!(),
            "::a_chart_parked_in_auto_returns_once_in_manual"
        ),
        |t| {
            let plain = save(t, PresetMode::Manual, &[FIRST], Default::default(), None);
            t.choose(&plain);
            detach(t, FIRST, 7);
            let markers = |t: &Terminal| {
                t.backend.read_with(&t.cx, |b, _| {
                    b.chart_specs
                        .iter()
                        .filter(|s| s.group == GROUP && s.host == FIRST && s.num == 7)
                        .filter_map(|s| s.detached)
                        .collect::<Vec<_>>()
                })
            };
            let saved = markers(t);
            assert_eq!(saved.len(), 1);
            into_mode(t, WorkspaceMode::AutoTrading);
            let auto = save(
                t,
                PresetMode::Auto,
                &[FIRST],
                Default::default(),
                Some(vec![separate(10, &["News"])]),
            );
            t.choose(&auto);
            for repeat in 0..3 {
                assert!(markers(t).is_empty());
                assert_eq!(secondary(t).len(), 1);
                into_mode(t, WorkspaceMode::Classic);
                assert_eq!(markers(t), saved);
                assert_eq!(secondary(t).len(), 1);
                t.backend.read_with(&t.cx, |b, c| {
                    assert_eq!(b.detached_chart_windows.len(), 1);
                    let lender = b.preset_charts[GROUP].named(FIRST).unwrap();
                    let tabs = lender.read(c);
                    assert!(tabs.add_stack(7, &ChartBucket::Shared).is_none());
                    assert_eq!(tabs.detached.iter().filter(|(n, _, _)| *n == 7).count(), 1);
                    assert_eq!(
                        tabs.detached
                            .iter()
                            .find(|(n, _, _)| *n == 7)
                            .unwrap()
                            .2
                            .read(c)
                            .coins(c),
                        vec![(1, "XALPHAUSDT".into())]
                    );
                });
                if repeat < 2 {
                    into_mode(t, WorkspaceMode::AutoTrading);
                }
            }
        },
    );
}

/// A MANUAL claim may release the parked chart into a plain AUTO desktop.
#[test]
fn a_chart_parked_in_manual_returns_once_in_auto() {
    run(
        concat!(
            module_path!(),
            "::a_chart_parked_in_manual_returns_once_in_auto"
        ),
        |t| {
            let plain = save(t, PresetMode::Manual, &[FIRST], Default::default(), None);
            t.choose(&plain);
            detach(t, FIRST, 7);
            let managed = save(
                t,
                PresetMode::Manual,
                &[FIRST],
                Default::default(),
                Some(vec![]),
            );
            t.choose(&managed);
            assert!(secondary(t).is_empty());
            into_mode(t, WorkspaceMode::AutoTrading);
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(
                    b.chart_specs
                        .iter()
                        .filter(|s| s.group == GROUP && s.num == 7 && s.detached.is_some())
                        .count(),
                    1
                );
                assert_eq!(b.detached_chart_windows.len(), 1);
            });
            assert_eq!(secondary(t).len(), 1);
        },
    );
}

/// A managed detachment is local to P. The real stack is docked in Q and lent again in P.
#[test]
fn a_return_to_the_same_preset_holds_the_original_chart_again() {
    run(
        concat!(
            module_path!(),
            "::a_return_to_the_same_preset_holds_the_original_chart_again"
        ),
        |t| {
            let p = save(
                t,
                PresetMode::Manual,
                &[FIRST],
                Default::default(),
                Some(vec![]),
            );
            let q = save(t, PresetMode::Manual, &[FIRST], Default::default(), None);
            t.choose(&p);
            detach(t, FIRST, 7);
            for _ in 0..2 {
                t.choose(&q);
                assert!(secondary(t).is_empty());
                t.backend.read_with(&t.cx, |b, c| {
                    let strip = b.preset_charts[GROUP].named(FIRST).unwrap();
                    let stack = strip
                        .read(c)
                        .add_stack(7, &ChartBucket::Shared)
                        .expect("tab restored in Q");
                    assert_eq!(stack.read(c).coins(c), vec![(1, "XALPHAUSDT".into())]);
                });
                t.choose(&p);
                let hosts = secondary(t);
                assert_eq!(hosts.len(), 1);
                let mut view = gpui::VisualTestContext::from_window(hosts[0], &t.cx);
                view.update(|w, _| w.refresh());
                view.simulate_frame();
                t.backend.read_with(&t.cx, |b, c| {
                    let lender = b.preset_charts[GROUP].named(FIRST).unwrap();
                    assert!(lender.read(c).add_stack(7, &ChartBucket::Shared).is_none());
                    assert_eq!(
                        lender
                            .read(c)
                            .detached
                            .iter()
                            .filter(|(n, _, _)| *n == 7)
                            .count(),
                        1
                    );
                    let active =
                        crate::chart_tabs::active::active_chart(b, hosts[0].window_id(), c)
                            .expect("reopened Add");
                    assert_eq!(active.market, (1, "XALPHAUSDT".into()));
                });
            }
            let host = secondary(t)[0];
            assert!(gpui::VisualTestContext::from_window(host, &t.cx).simulate_close());
            host.update(&mut t.cx, |_, w, _| w.remove_window()).unwrap();
            t.settle();
            t.backend.read_with(&t.cx, |b, c| {
                let strip = b.preset_charts[GROUP].named(FIRST).unwrap();
                assert!(strip.read(c).add_stack(7, &ChartBucket::Shared).is_some());
            });
        },
    );
}

/// A closed temporary strip leaves neither a private block entry nor a second chart file row.
#[test]
fn returning_a_managed_chart_reclaims_its_temporary_address() {
    run(
        concat!(
            module_path!(),
            "::returning_a_managed_chart_reclaims_its_temporary_address"
        ),
        |t| {
            let p = save(
                t,
                PresetMode::Manual,
                &[FIRST],
                Default::default(),
                Some(vec![]),
            );
            t.choose(&p);
            for num in 7..10 {
                detach(t, FIRST, num);
                let host = secondary(t)[0];
                let key = t.backend.read_with(&t.cx, |b, _| {
                    b.preset_windows.live[&host.window_id()]
                        .item
                        .window
                        .dock
                        .panel_names()[0]
                        .clone()
                });
                assert_ne!(key, FIRST);
                assert!(gpui::VisualTestContext::from_window(host, &t.cx).simulate_close());
                host.update(&mut t.cx, |_, w, _| w.remove_window()).unwrap();
                t.settle();
                t.backend.read_with(&t.cx, |b, c| {
                    assert!(
                        b.preset_charts[GROUP]
                            .named(FIRST)
                            .unwrap()
                            .read(c)
                            .add_stack(num, &ChartBucket::Shared)
                            .is_some()
                    );
                    assert!(
                        !b.presets.groups[GROUP]
                            .live_manual
                            .blocks
                            .entries
                            .contains_key(&key)
                    );
                    assert!(
                        !b.chart_specs
                            .iter()
                            .any(|s| s.group == GROUP && s.host == key)
                    );
                    let fields = b.presets.groups[GROUP].memory.get(&p);
                    assert!(
                        fields
                            .and_then(|m| m.get("blocks"))
                            .is_none_or(|v| !v.to_string().contains(&key))
                    );
                });
            }
        },
    );
}

/// Edits belong to the borrowed set across both a direct close and a round trip via another preset.
#[test]
fn detached_custom_changes_return_to_the_original_live_set_and_file() {
    run(
        concat!(
            module_path!(),
            "::detached_custom_changes_return_to_the_original_live_set_and_file"
        ),
        |t| {
            let p = save(
                t,
                PresetMode::Manual,
                &[FIRST],
                Default::default(),
                Some(vec![]),
            );
            let q = save(t, PresetMode::Manual, &[FIRST], Default::default(), None);
            t.choose(&p);
            let (num, bucket, lender) = t
                .window
                .update(&mut t.cx, |_, w, c| {
                    let display = crate::window::windowing::window_display_id(w, c);
                    let strip = t.backend.read(c).preset_charts[GROUP].named(FIRST).unwrap();
                    strip.update(c, |tabs, c| {
                        let set = tabs
                            .ordinary_tab(vec![(1, "XALPHAUSDT".into())], c)
                            .unwrap();
                        tabs.detach(Tab::Custom(set.0, set.1.clone()), display, c);
                        set
                    })
                })
                .unwrap();
            t.settle();
            let change = |t: &mut Terminal, core, market: &str| {
                let host = secondary(t)[0];
                let strip = t.backend.read_with(&t.cx, |b, _| {
                    let name = &b.preset_windows.live[&host.window_id()]
                        .item
                        .window
                        .dock
                        .panel_names()[0];
                    b.preset_charts[GROUP].named(name).unwrap()
                });
                strip.update(&mut t.cx, |tabs, c| {
                    let set = tabs.add_stack(num, &bucket).unwrap();
                    set.update(c, |s, c| {
                        s.close_all_panes(c);
                        s.add_coin(core, market, coin_search::MANUAL_COIN_TTL_MS, c);
                        s.pin_all(c);
                        c.notify();
                    });
                    tabs.rename_active_custom("Basket".into(), c);
                });
                t.settle();
                host
            };
            let returned = |t: &Terminal, core, market: &str| {
                t.backend.read_with(&t.cx, |b, c| {
                    let expected = vec![(core, market.to_owned())];
                    let owner = b.preset_charts[GROUP].named(FIRST).unwrap();
                    assert_eq!(
                        owner
                            .read(c)
                            .custom
                            .iter()
                            .filter(|(n, key, _)| *n == num && key == &bucket)
                            .count(),
                        1,
                        "the secondary copy must not return as an extra Custom tab"
                    );
                    let stack = owner.read(c).add_stack(num, &bucket).unwrap();
                    assert_eq!(lender.entity_id(), stack.entity_id());
                    assert_eq!(stack.read(c).coins(c), expected);
                    let spec = b
                        .chart_specs
                        .iter()
                        .find(|s| s.matches(GROUP, FIRST, num, &bucket))
                        .unwrap();
                    assert_eq!(spec.custom_coins.as_ref(), Some(&expected));
                    assert_eq!(spec.custom_label.as_deref(), Some("Basket"));
                });
            };
            change(t, 2, "XBETAUSDT");
            let retired = t.backend.read_with(&t.cx, |b, c| {
                let host = b.preset_windows.live.values().next().unwrap();
                let name = &host.item.window.dock.panel_names()[0];
                let view = b.preset_charts[GROUP].named(name).unwrap();
                view.read(c).add_stack(num, &bucket).unwrap().downgrade()
            });
            t.choose(&q);
            returned(t, 2, "XBETAUSDT");
            assert!(
                retired.upgrade().is_none(),
                "retired stack still claims its set"
            );
            lender.update(&mut t.cx, |s, c| {
                s.close_all_panes(c);
                s.add_coin(1, "XALPHAUSDT", coin_search::MANUAL_COIN_TTL_MS, c);
                s.pin_all(c);
                c.notify();
            });
            t.settle();
            t.choose(&p);
            t.backend.read_with(&t.cx, |b, c| {
                let host = b.preset_windows.live.values().next().unwrap();
                let name = &host.item.window.dock.panel_names()[0];
                let strip = b.preset_charts[GROUP].named(name).unwrap();
                let declared = crate::chart_tabs::blocks::chart(b, GROUP, name)
                    .expect("restored detached chart settings");
                assert!(crate::chart_tabs::blocks::numbered(declared).any(|(_, n)| n == num));
                let set = strip
                    .read(c)
                    .add_stack(num, &bucket)
                    .expect("reopened Custom");
                assert_eq!(set.read(c).coins(c), [(1, "XALPHAUSDT".into())]);
            });
            let child = change(t, 3, "XALPHAUSDT");
            assert!(gpui::VisualTestContext::from_window(child, &t.cx).simulate_close());
            child
                .update(&mut t.cx, |_, w, _| w.remove_window())
                .unwrap();
            t.settle();
            returned(t, 3, "XALPHAUSDT");
        },
    );
}

/// A Custom set stays registered with the strip even as its native host is parked.
#[test]
fn a_parked_custom_set_reopens_its_existing_stack() {
    run(
        concat!(
            module_path!(),
            "::a_parked_custom_set_reopens_its_existing_stack"
        ),
        |t| {
            let plain = save(t, PresetMode::Manual, &[FIRST], Default::default(), None);
            t.choose(&plain);
            let (num, stack) = t
                .window
                .update(&mut t.cx, |_, w, c| {
                    let display = crate::window::windowing::window_display_id(w, c);
                    let strip = t.backend.read(c).preset_charts[GROUP].named(FIRST).unwrap();
                    strip.update(c, |tabs, c| {
                        let (num, bucket, stack) = tabs
                            .ordinary_tab(vec![(1, "XALPHAUSDT".into())], c)
                            .unwrap();
                        tabs.detach(Tab::Custom(num, bucket), display, c);
                        (num, stack.entity_id())
                    })
                })
                .unwrap();
            t.settle();
            assert_eq!(secondary(t).len(), 1);
            let managed = save(
                t,
                PresetMode::Manual,
                &[FIRST],
                Default::default(),
                Some(vec![]),
            );
            t.choose(&managed);
            assert!(secondary(t).is_empty());
            t.choose(&plain);
            let windows = secondary(t);
            assert_eq!(windows.len(), 1);
            // Let the strip's five-second unsubscribe timer fire after the native window
            // has returned. It may release its old handle but cannot retire the reopened stack.
            t.cx.executor()
                .advance_clock(std::time::Duration::from_secs(5));
            t.settle();
            assert_eq!(secondary(t), windows);
            t.backend.read_with(&t.cx, |b, c| {
                let reopened = &b.preset_windows.charts[&windows[0].window_id()];
                assert_eq!(reopened.address.num, num);
                assert_eq!(reopened.panel.entity_id(), stack);
                assert_eq!(reopened.coins(c), [(1, "XALPHAUSDT".into())]);
                let strip = b.preset_charts[GROUP].named(FIRST).unwrap();
                assert!(strip.read(c).custom.iter().all(|(n, _, _)| *n != num));
            });
        },
    );
}

/// A layout with no owned desktop leaves a trader's native chart alone in either mode.
#[test]
fn an_unmanaged_auto_chart_keeps_one_native_handle_across_modes() {
    run(
        concat!(
            module_path!(),
            "::an_unmanaged_auto_chart_keeps_one_native_handle_across_modes"
        ),
        |t| {
            let manual = save(t, PresetMode::Manual, &[FIRST], Default::default(), None);
            t.choose(&manual);
            into_mode(t, WorkspaceMode::AutoTrading);
            let plain = save(t, PresetMode::Auto, &[FIRST], Default::default(), None);
            t.choose(&plain);
            detach(t, FIRST, 7);
            let first = secondary(t);
            assert_eq!(first.len(), 1);
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(
                    b.detached_chart_windows[0].1.window_id(),
                    first[0].window_id()
                );
                assert!(b.chart_specs.iter().any(|s| s.group == GROUP
                    && s.host == FIRST
                    && s.num == 7
                    && s.detached.is_some()));
            });
            into_mode(t, WorkspaceMode::Classic);
            assert_eq!(secondary(t), first);
            into_mode(t, WorkspaceMode::AutoTrading);
            assert_eq!(secondary(t), first);
        },
    );
}
