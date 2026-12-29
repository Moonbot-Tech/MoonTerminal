//! Saved sets across dock replacement, mode parking and independent windows.

use super::*;
use moon_core::config::presets::DockEngine;

/// The oracle tracks only edits made by the reader, independent of the displayed coin.
#[derive(Clone, Copy, Debug)]
enum Step {
    Stack,
    Fixed,
    Offline,
    SharedOffline,
    Shared,
    Absent,
    Park,
    Detach,
    Repin,
    Edit,
    Close,
    Restart,
}

/// Replace a block and its membership in the same backend event as a preset application.
fn switch(s: &mut Stand, step: Step) {
    event(s, |b, c| {
        let local = &mut b.presets.group_mut(GROUP).live_manual;
        local.engine = (!matches!(step, Step::Absent)).then_some(DockEngine::Editor);
        let mut order = vec![BARE.into()];
        let mut parked = Vec::new();
        if matches!(step, Step::Park) {
            parked.push(COPY.into());
        } else if matches!(step, Step::Absent) {
            local.blocks.entries.remove(COPY);
        } else {
            order.push(COPY.into());
            let coin = match step {
                Step::Fixed | Step::Offline => CoinRef::Fixed(MAIN.1.into()),
                Step::Shared | Step::SharedOffline => CoinRef::Shared,
                _ => CoinRef::Stack,
            };
            let BlockSettings::Chart(mut chart) = entry(TabKind::Custom, Some(SET), coin) else {
                unreachable!()
            };
            chart.tabs[0].core = if matches!(step, Step::Offline | Step::SharedOffline) {
                CoreRef::Uid(999)
            } else {
                CoreRef::All
            };
            local
                .blocks
                .entries
                .entry(COPY.into())
                .or_default()
                .settings = Some(BlockSettings::Chart(chart));
        }
        b.sync_chart_hosts(GROUP, &order, &parked, c);
    });
}

/// Close through the host's release callback, including on simulated app shutdown.
fn close_windows(s: &mut Stand) {
    s.visual.update(|_, c| {
        for (_, w) in s.backend.read(c).detached_chart_windows.clone() {
            w.update(c, |_, w, _| w.remove_window()).unwrap();
        }
    });
    s.visual.run_until_parked();
}

/// Include parked strips when counting physical stacks, even when no pane is visible.
fn check(
    s: &Stand,
    expected: &[(CoreId, String)],
    closed: bool,
    mode: Step,
    detached: bool,
    step: Step,
) {
    s.visual.read(|c| {
        let b = s.backend.read(c);
        let saved: Vec<_> = b
            .chart_specs
            .iter()
            .filter(|spec| spec.custom_coins.is_some())
            .collect();
        assert_eq!(saved.len(), usize::from(!closed), "{mode:?} after {step:?}");
        let mut found = Vec::new();
        for (host, state) in &b.preset_charts[GROUP].by_name {
            let Some(strip) = state.view.as_ref().and_then(|v| v.upgrade()) else {
                continue;
            };
            let t = strip.read(c);
            for (n, _, stack) in t.custom.iter().chain(&t.detached) {
                if *n == SET {
                    found.push((host.as_str(), stack.clone()));
                }
            }
        }
        assert_eq!(
            b.detached_chart_windows.len(),
            usize::from(detached),
            "{step:?}"
        );
        if closed {
            assert!(found.is_empty(), "resurrected after {step:?}");
            return;
        }
        assert_eq!(saved[0].host, COPY);
        assert_eq!(
            saved[0].custom_coins.as_deref(),
            Some(expected),
            "{mode:?} after {step:?}"
        );
        assert_eq!(saved[0].detached.is_some(), detached);
        assert_eq!(found.len(), 1, "{mode:?} after {step:?}");
        let (host, stack) = &found[0];
        assert_eq!(
            *host,
            if matches!(mode, Step::Absent) {
                BARE
            } else {
                COPY
            }
        );
        if matches!(mode, Step::Stack | Step::Absent) {
            assert_eq!(stack.read(c).coins(c), expected, "{mode:?} after {step:?}");
        }
    });
}

/// Exercise a failure prefix independently, then permute further edits with a reproducible seed.
fn sequence(name: &str, prefix: &'static [Step], mut seed: u32) {
    use Step::*;
    with_cores(
        &format!("{}::{name}", module_path!()),
        move |app, backend| {
            let mut expected = vec![key(THIRD), key(SECOND)];
            backend.update(app, |b, _| {
                let mut spec = ChartTabSpec::new(GROUP.into(), SET, ChartBucket::Shared);
                spec.host = COPY.into();
                spec.custom_coins = Some(expected.clone());
                b.chart_specs.push(spec);
            });
            let mut s = pair(app, backend.clone());
            let mut mode = Stack;
            let mut detached = false;
            let mut closed = false;
            let random = (0..24).map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                [
                    Fixed, Stack, Absent, Offline, Shared, Park, Detach, Repin, Edit, Restart,
                ][(seed >> 16) as usize % 10]
            });
            for step in prefix
                .iter()
                .copied()
                .chain(random)
                .chain([Repin, Absent, Edit, Close, Restart])
            {
                match step {
                    Stack | Fixed | Offline | Shared | SharedOffline | Absent | Park => {
                        if matches!(step, Park) && !matches!(mode, Stack) {
                            continue;
                        }
                        switch(&mut s, step);
                        mode = step;
                    }
                    Restart => {
                        if matches!(mode, Park) {
                            continue;
                        }
                        if detached {
                            event(&mut s, |b, _| b.quitting = true);
                            close_windows(&mut s);
                        }
                        settings::restart(app, s, &backend);
                        backend.update(app, |b, _| {
                            b.quitting = false;
                            b.chart_repin_request.clear();
                        });
                        s = pair(app, backend.clone());
                        if matches!(mode, Absent) {
                            switch(&mut s, Absent);
                        }
                    }
                    Detach if !detached && !matches!(mode, Park) => {
                        let host = view(&s, if matches!(mode, Absent) { BARE } else { COPY });
                        s.visual.update(|_, c| {
                            host.update(c, |t, c| {
                                t.detach(Tab::Custom(SET, ChartBucket::Shared), None, c)
                            })
                        });
                        detached = true;
                    }
                    Repin if detached => {
                        close_windows(&mut s);
                        detached = false;
                    }
                    Edit if matches!(mode, Stack | Absent) => {
                        let host = view(&s, if matches!(mode, Absent) { BARE } else { COPY });
                        s.visual.update(|_, c| {
                            let t = host.read(c);
                            let stack = t
                                .custom
                                .iter()
                                .chain(&t.detached)
                                .find(|s| s.0 == SET)
                                .unwrap()
                                .2
                                .clone();
                            stack.update(c, |p, c| {
                                if expected.contains(&key(FIRST)) {
                                    assert!(p.close_core(FIRST.0, c));
                                    expected.retain(|coin| coin.0 != FIRST.0);
                                } else {
                                    fill(p, &[FIRST], c);
                                    p.pin_all(c);
                                    expected.push(key(FIRST));
                                }
                            })
                        });
                    }
                    Close => {
                        s.draw();
                        crate::chart_tabs::tests::tab_close::middle_click(
                            &mut s.visual,
                            "moon-tab:2",
                        );
                        closed = true;
                    }
                    _ => continue,
                }
                s.visual.run_until_parked();
                check(&s, &expected, closed, mode, detached, step);
            }
            finish(s);
        },
    );
}

/// Counting detached Add tabs as sets gives the first comparison an invalid number.
#[test]
fn first_comparison_after_detaching_add() {
    run("sets::first_comparison_after_detaching_add", |s| {
        s.add_tab(7, &[THIRD]);
        s.tabs(|t, c| t.detach(Tab::Add(7, ChartBucket::Shared), None, c));
        s.tabs(|t, c| {
            assert_eq!(t.detached[0].0, 7);
            t.open_compare_with(key(FIRST), key(SECOND), c);
            assert_eq!(t.active, Tab::Custom(100_000, ChartBucket::Shared));
        });
        close_windows(s);
    });
}

/// Returning a detached projection must not recursively lease its lender.
#[test]
fn detached_return() {
    use Step::*;
    sequence(
        "detached_return",
        &[Fixed, Detach, Absent, Fixed, Stack, Repin],
        90,
    );
}

/// A restored empty projection must not replace the record before the core connects.
#[test]
fn offline_restart() {
    use Step::*;
    sequence(
        "offline_restart",
        &[
            Offline,
            Restart,
            Stack,
            Edit,
            Detach,
            Offline,
            Restart,
            Stack,
            SharedOffline,
            Restart,
            Stack,
            Repin,
            SharedOffline,
            Restart,
            Stack,
        ],
        98,
    );
}

/// A strip put aside by the mode switch keeps the only writable stack.
#[test]
fn parked_owner() {
    use Step::*;
    sequence(
        "parked_owner",
        &[Stack, Park, Stack, Edit, Detach, Park, Repin, Stack],
        99,
    );
}

/// A borrowed strip edits the same entity, even when detached before the owner returns.
#[test]
fn lent_window() {
    use Step::*;
    sequence(
        "lent_window",
        &[Absent, Edit, Detach, Stack, Repin, Edit, Restart],
        92,
    );
}

/// Saved coins need no displaced stack even when neither block has a free Main.
#[test]
fn symbolic_round_trips() {
    with_cores(
        concat!(module_path!(), "::symbolic_round_trips"),
        |app, b| {
            let mut s = pair(app, b.clone());
            let n = s.tabs(|t, c| t.ordinary_tab(vec![key(THIRD)], c).unwrap().0);
            define(
                &mut s,
                COPY,
                TabKind::Custom,
                Some(SET),
                CoinRef::Stack,
                CoreRef::All,
            );
            for _ in 0..3 {
                for coin in [CoinRef::Fixed(MAIN.1.into()), CoinRef::Stack] {
                    define(&mut s, BARE, TabKind::Custom, Some(n), coin, CoreRef::All);
                    s.visual.read(|c| {
                        assert_eq!(
                            b.read(c)
                                .chart_specs
                                .iter()
                                .filter(|s| s.custom_coins.is_some())
                                .count(),
                            1
                        )
                    });
                }
            }
            settings::restart(app, s, &b);
            let mut s = pair(app, b);
            s.tabs(|t, c| {
                assert_eq!(t.custom.len(), 1);
                assert_eq!(t.custom[0].2.read(c).coins(c), [key(THIRD)]);
            });
            finish(s);
        },
    );
}

/// A symbolic tab without a saved set cannot seed or merge into the receiving strip.
#[test]
fn missing_symbolic_is_not_lent() {
    run("sets::missing_symbolic_is_not_lent", |s| {
        switch(s, Step::Fixed);
        order(s, &[BARE]);
        s.tabs(|t, _| assert!(t.custom.is_empty()));
    });
}

/// A placeholder sharing a number with a real set has no membership to contribute.
#[test]
fn same_number_symbolic_is_not_merged() {
    run("sets::same_number_symbolic_is_not_merged", |s| {
        let n = s.tabs(|t, c| t.ordinary_tab(vec![key(THIRD)], c).unwrap().0);
        define(
            s,
            COPY,
            TabKind::Custom,
            Some(n),
            CoinRef::Fixed(MAIN.1.into()),
            CoreRef::All,
        );
        order(s, &[BARE]);
        s.tabs(|t, c| assert_eq!(t.custom[0].2.read(c).coins(c), [key(THIRD)]));
    });
}

/// Rebuild the owner with a definition already bound before the deferred return.
fn return_to_fixed(s: &mut Stand, kind: TabKind) {
    let owner = s.visual.update(|w, c| build(&s.backend, OTHER, None, w, c));
    order(s, &[BARE, COPY, OTHER]);
    let custom = kind == TabKind::Custom;
    let n = if custom {
        s.visual.update(|_, c| {
            owner.update(c, |t, c| {
                t.ordinary_tab(vec![key(THIRD), key(SECOND)], c).unwrap().0
            })
        })
    } else {
        7
    };
    let fixed = || {
        let BlockSettings::Chart(mut chart) = entry(kind, Some(n), CoinRef::Fixed(MAIN.1.into()))
        else {
            unreachable!()
        };
        chart.tabs[0].core = CoreRef::All;
        BlockSettings::Chart(chart)
    };
    event(s, |b, c| {
        b.edit_block(GROUP, OTHER, |e| e.settings = Some(fixed()), c)
    });
    let tab = if custom {
        Tab::Custom(n, ChartBucket::Shared)
    } else {
        Tab::Add(n, ChartBucket::Shared)
    };
    let panel = s.visual.update(|_, c| {
        owner.update(c, |t, c| {
            t.detach(tab, None, c);
            t.detached[0].2.clone()
        })
    });
    event(s, |b, c| {
        b.edit_block(GROUP, OTHER, |e| e.settings = None, c);
        b.sync_chart_hosts(GROUP, &[BARE.into(), COPY.into()], &[], c);
    });
    drop(owner);
    if !custom {
        detect(s, THIRD.0, n);
    }
    assert!(
        s.visual
            .read(|c| panel.read(c).coins(c).contains(&key(THIRD)))
    );
    event(s, |b, c| {
        b.edit_block(GROUP, OTHER, |e| e.settings = Some(fixed()), c)
    });
    let next = s.visual.update(|w, c| build(&s.backend, OTHER, None, w, c));
    order(s, &[BARE, COPY, OTHER]);
    s.visual.read(|c| {
        assert_eq!(next.read(c).detached[0].2, panel);
        assert_eq!(
            panel
                .read(c)
                .coins(c)
                .iter()
                .map(|m| m.1.as_str())
                .collect::<Vec<_>>(),
            [MAIN.1]
        );
    });
    let count = coins(s).iter().filter(|v| **v == key(THIRD)).count();
    assert_eq!(
        count,
        usize::from(!custom),
        "only a detect needs another home"
    );
    close_windows(s);
}

/// An Add may have received a detect in the window while its owning preset was absent.
#[test]
fn detached_add_can_relocate_after_return() {
    run("sets::detached_add_can_relocate_after_return", |s| {
        return_to_fixed(s, TabKind::Add)
    });
}

/// Saved membership must survive the round trip without displacing coins or leasing Main twice.
#[test]
fn detached_set_returns_to_rebuilt_fixed() {
    run("sets::detached_set_returns_to_rebuilt_fixed", |s| {
        return_to_fixed(s, TabKind::Custom)
    });
}

/// A freshly built strip must observe the old detached entity after it is pinned back.
#[test]
fn rebuilt_owner_observes_repin() {
    run("sets::rebuilt_owner_observes_repin", |s| {
        let old = s.visual.update(|w, c| build(&s.backend, OTHER, None, w, c));
        order(s, &[BARE, COPY, OTHER]);
        let (n, _, stack) = s.visual.update(|_, c| {
            old.update(c, |t, c| {
                let tab = t.ordinary_tab(vec![key(THIRD)], c).unwrap();
                t.detach(Tab::Custom(tab.0, ChartBucket::Shared), None, c);
                tab
            })
        });
        order(s, &[BARE, COPY]);
        drop(old);
        let next = s.visual.update(|w, c| build(&s.backend, OTHER, None, w, c));
        order(s, &[BARE, COPY, OTHER]);
        close_windows(s);
        s.visual.update(|_, c| {
            assert_eq!(
                next.read(c).add_stack(n, &ChartBucket::Shared),
                Some(stack.clone())
            );
            stack.update(c, |p, c| fill(p, &[FIRST], c));
        });
        s.visual.run_until_parked();
        s.visual.read(|c| {
            let spec = s
                .backend
                .read(c)
                .chart_specs
                .iter()
                .find(|row| row.num == n)
                .unwrap();
            assert_eq!(spec.custom_coins, Some(vec![key(THIRD), key(FIRST)]));
        });
    });
}
