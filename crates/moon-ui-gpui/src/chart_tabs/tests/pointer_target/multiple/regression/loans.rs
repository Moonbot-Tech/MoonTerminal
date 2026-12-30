//! Preservation of chart identities outside the dock, including collisions and market changes.

use super::*;
use crate::chart_tabs::apply_all::{ApplyAll, ApplyMode, KindTargets};
use crate::chart_tabs::common::StackSetting;
use moon_core::market::CandleViewCfg;
use moon_core::session::take_sent_core_commands;

/// Declare a shared Add and give it a chart that cannot expire during the test.
fn populated(s: &mut Stand, name: &str, coin: (CoreId, &str)) -> Entity<AddChartStack> {
    define(s, name, TabKind::Add, Some(7), CoinRef::Stack, CoreRef::All);
    let owner = view(s, name);
    s.visual.update(|_, c| {
        let stack = owner.read(c).add_stack(7, &ChartBucket::Shared).unwrap();
        stack.update(c, |a, c| fill(a, &[coin], c));
        stack
    })
}

/// Remove the owner while a declaration reserves the same address.
fn park(s: &mut Stand) -> Entity<AddChartStack> {
    let loan = populated(s, COPY, THIRD);
    define(s, BARE, TabKind::Add, Some(7), CoinRef::Stack, CoreRef::All);
    order(s, &[BARE]);
    s.tabs(|t, _| assert_ne!(t.add_stack(7, &ChartBucket::Shared), Some(loan.clone())));
    loan
}

/// A legacy strip can display the loan without offering it as its own Add in the editor.
#[test]
fn borrowed_add_is_absent_from_editor_membership() {
    loan_modes(
        "loans::borrowed_add_is_absent_from_editor_membership",
        |s| {
            let loan = populated(s, COPY, THIRD);
            order(s, &[BARE]);
            s.tabs(|t, c| {
                assert!(t.block.is_none());
                assert_eq!(t.add_stack(7, &ChartBucket::Shared), Some(loan.clone()));
                assert!(!t.preset_kinds(c).contains(&TabKind::Add));
                assert!(!t.preset_numbers(c).contains_key("add"));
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
                assert_eq!(t.add_stack(7, &ChartBucket::Shared), Some(loan.clone()));
                assert_eq!(loan.read(c).coins(c), [key(THIRD)]);
            });
        },
    );
}

/// Both all-core tabs survive the intermediate layout, including the second lender's coins.
#[test]
fn two_loans_one_address() {
    loan_modes("loans::two_loans_one_address", |s| {
        let other = s.visual.update(|w, c| build(&s.backend, OTHER, None, w, c));
        order(s, &[BARE, COPY, OTHER]);
        let first = populated(s, COPY, THIRD);
        let second = populated(s, OTHER, MAIN);
        order(s, &[BARE]);
        s.tabs(|t, c| {
            assert_eq!(t.add.len(), 1);
            assert_eq!(t.add[0].2.read(c).coins(c), [key(THIRD)]);
        });
        order(s, &[BARE, COPY, OTHER]);
        let copy = view(s, COPY);
        s.visual.read(|c| {
            for (host, stack, coin) in [(copy, first, THIRD), (other, second, MAIN)] {
                assert_eq!(
                    host.read(c).add_stack(7, &ChartBucket::Shared),
                    Some(stack.clone())
                );
                assert_eq!(stack.read(c).coins(c), [key(coin)]);
            }
        });
    });
}

/// Repinning into another strip's undeclared tab must preserve both addresses.
#[test]
fn repin_keeps_foreign_loan() {
    loan_modes("loans::repin_keeps_foreign_loan", |s| {
        let own = s.add_tab(7, &[MAIN]);
        let held = switching::detach_add(s);
        s.visual
            .update(|_, c| held.update(c, |a, c| fill(a, &[THIRD], c)));
        order(s, &[BARE]);
        switching::close_add(s);
        order(s, &[BARE, COPY]);
        let copy = view(s, COPY);
        s.visual.read(|c| {
            assert_eq!(own.read(c).coins(c), [key(MAIN)]);
            assert_eq!(
                copy.read(c).add_stack(7, &ChartBucket::Shared),
                Some(held.clone())
            );
            assert_eq!(held.read(c).coins(c), [key(THIRD)]);
        });
    });
}

/// A detached Add must not move the group's first comparison below the custom range.
#[test]
fn detached_add_keeps_custom_number_range() {
    super::run("loans::detached_add_keeps_custom_number_range", |s| {
        let add = s.add_tab(7, &[FIRST]);
        s.tabs(|t, c| t.detach(Tab::Add(7, ChartBucket::Shared), None, c));
        s.tabs(|t, c| {
            assert!(t.detached.iter().any(|(n, _, a)| *n == 7 && *a == add));
            t.toggle_coin_selected(SECOND.0, SECOND.1.into(), c);
            t.open_selected_in_new_tab(c);
            let (n, _, comparison) = t.custom.last().unwrap();
            assert_eq!(*n, crate::chart_tabs::CUSTOM_NUM_BASE);
            assert_eq!(comparison.read(c).coins(c), [key(SECOND)]);
            assert_eq!(add.read(c).coins(c), [key(FIRST)]);
        });
        switching::close_add(s);
    });
}

/// A different definition can release an address without changing dock order.
#[test]
fn third_layout_reoffers_loan() {
    loan_modes("loans::third_layout_reoffers_loan", |s| {
        let loan = park(s);
        for coin in [
            CoinRef::Stack,
            CoinRef::Fixed(FIRST.1.into()),
            CoinRef::Shared,
        ] {
            if coin != CoinRef::Stack {
                event(s, |b, _| {
                    b.set_active_trade_core(GROUP, FIRST.0);
                    b.initialize_main_chart_target(GROUP, Some(key(FIRST)));
                });
                define(s, BARE, TabKind::Add, Some(7), coin.clone(), CoreRef::All);
                s.tabs(|t, c| {
                    let own = t.add_stack(7, &ChartBucket::Shared).unwrap();
                    assert_ne!(own, loan);
                    assert_eq!(own.read(c).coins(c).len(), 1, "{coin:?}");
                    assert!(
                        t.followed
                            .iter()
                            .any(|(key, _)| *key == Tab::Add(7, ChartBucket::Shared))
                    );
                });
            }
            define(s, BARE, TabKind::Main, None, CoinRef::Stack, CoreRef::All);
            s.tabs(|t, c| {
                assert_eq!(
                    t.add_stack(7, &ChartBucket::Shared),
                    Some(loan.clone()),
                    "{coin:?}"
                );
                assert_eq!(loan.read(c).coins(c), [key(THIRD)]);
            });
        }
    });
}

/// A former declaration keeps a real user chart until it moves to a window or expires.
fn former_tab(s: &mut Stand) -> (Entity<AddChartStack>, Entity<AddChartStack>) {
    let loan = park(s);
    let own = s.tabs(|t, c| {
        let own = t.add_stack(7, &ChartBucket::Shared).unwrap();
        own.update(c, |a, c| fill(a, &[FIRST], c));
        own
    });
    define(s, BARE, TabKind::Main, None, CoinRef::Stack, CoreRef::All);
    s.tabs(|t, c| {
        assert_eq!(t.add_stack(7, &ChartBucket::Shared), Some(own.clone()));
        assert_eq!(own.read(c).coins(c), [key(FIRST)]);
    });
    (own, loan)
}

/// A detached stack and the replacement on the strip have distinct owners.
#[test]
fn detaching_former_tab_reoffers_loan() {
    loan_modes("loans::detaching_former_tab_reoffers_loan", |s| {
        let (own, loan) = former_tab(s);
        s.tabs(|t, c| t.detach(Tab::Add(7, ChartBucket::Shared), None, c));
        s.tabs(|t, c| {
            assert!(t.detached.iter().any(|(_, _, stack)| *stack == own));
            assert_eq!(own.read(c).coins(c), [key(FIRST)]);
            assert_eq!(t.add_stack(7, &ChartBucket::Shared), Some(loan.clone()));
            assert_eq!(loan.read(c).coins(c), [key(THIRD)]);
        });
        detect(s, SECOND.0, 7);
        s.visual.read(|c| {
            let received = (SECOND.0, THIRD.1.to_owned());
            assert!(own.read(c).coins(c).contains(&received));
            assert_eq!(loan.read(c).coins(c), [key(THIRD)]);
        });
        switching::close_add(s);
    });
}

/// Drive the same panel notification as TTL pruning with no tab click or layout change.
#[test]
fn emptied_former_tab_reoffers_loan() {
    loan_modes("loans::emptied_former_tab_reoffers_loan", |s| {
        let (own, loan) = former_tab(s);
        s.tabs(|_, c| {
            let panel = own.read(c).chart_panels().next().unwrap().clone();
            panel.update(c, |p, c| p.close_all_panes(c));
        });
        s.tabs(|t, c| {
            assert!(own.read(c).coins(c).is_empty());
            assert_eq!(t.add_stack(7, &ChartBucket::Shared), Some(loan.clone()));
            assert_eq!(loan.read(c).coins(c), [key(THIRD)]);
        });
    });
}

/// Closing the declaring tab frees the same address without another preset switch.
#[test]
fn closing_tab_reoffers_loan() {
    loan_modes("loans::closing_tab_reoffers_loan", |s| {
        let loan = park(s);
        s.tabs(|t, c| t.close_tab(&Tab::Add(7, ChartBucket::Shared), c));
        s.tabs(|t, c| {
            assert_eq!(t.add_stack(7, &ChartBucket::Shared), Some(loan.clone()));
            assert_eq!(loan.read(c).coins(c), [key(THIRD)]);
        });
    });
}

/// A different strip can borrow the stack while its previous borrower remains parked.
#[test]
fn other_strip_reoffers_loan() {
    loan_modes("loans::other_strip_reoffers_loan", |s| {
        let loan = park(s);
        let other = s.visual.update(|w, c| build(&s.backend, OTHER, None, w, c));
        // The conflicting definition stays parked with its strip.
        event(s, |b, c| {
            b.sync_chart_hosts(GROUP, &[OTHER.into()], &[BARE.into()], c)
        });
        s.visual.read(|c| {
            assert_eq!(
                other.read(c).add_stack(7, &ChartBucket::Shared),
                Some(loan.clone())
            );
            assert_eq!(loan.read(c).coins(c), [key(THIRD)]);
        });
    });
}

/// A docked loan on the first strip cannot steal a detect from a later own tab.
#[test]
fn docked_loan_ranks_after_own_tab() {
    loan_modes("loans::docked_loan_ranks_after_own_tab", |s| {
        let loan = populated(s, COPY, MAIN);
        order(s, &[BARE]);
        let other = s.visual.update(|w, c| build(&s.backend, OTHER, None, w, c));
        order(s, &[OTHER, BARE]);
        let own = s.tabs(|t, c| {
            let bucket = if t.backend.read(c).config.charts_split_by_core {
                ChartBucket::Core(THIRD.0)
            } else {
                ChartBucket::Shared
            };
            let own = t.restored_add_stack(7, bucket.clone(), c);
            t.watch_regular_stack_target(&own, c);
            t.add.push((7, bucket, own.clone()));
            t.publish_host(true, c);
            own
        });
        order(s, &[BARE, OTHER]);
        detect(s, THIRD.0, 7);
        s.visual.read(|c| {
            assert_eq!(other.read(c).add.len(), 1);
            assert_eq!(own.read(c).coins(c), [key(THIRD)]);
            assert_eq!(loan.read(c).coins(c), [key(MAIN)]);
        });
    });
}

/// Press a real market key with the returned Add selected and no pointer target.
fn check_return(s: &mut Stand, loan: Entity<AddChartStack>) {
    order(s, &[COPY]);
    s.show(Tab::Add(7, ChartBucket::Shared));
    s.point_off_charts();
    take_sent_core_commands();
    let (aimed, _) = s.press(HotkeyAction::CancelBuy, HotkeyPress::POINTER);
    let sent = take_sent_core_commands();
    assert!(sent.is_empty(), "{sent:?}");
    assert!(aimed.is_empty(), "{aimed:?}");
    s.tabs(|t, c| {
        assert_eq!(t.active, Tab::Add(7, ChartBucket::Shared));
        assert_eq!(t.active_stack(), Some(loan.clone()));
        assert!(loan.read(c).coins(c).is_empty());
    });
}

/// A market switch while the loan is parked invalidates its old trading target.
#[test]
fn parked_loan_forgets_switched_market() {
    loan_modes("loans::parked_loan_forgets_switched_market", |s| {
        let loan = park(s);
        event(s, |b, _| b.note_market_switches(vec![THIRD.0]));
        check_return(s, loan);
    });
}

/// A definition and a market change in the same notification cannot strand the old coin.
#[test]
fn parking_during_market_switch_closes_loan() {
    loan_modes("loans::parking_during_market_switch_closes_loan", |s| {
        let loan = populated(s, COPY, THIRD);
        order(s, &[BARE]);
        s.tabs(|t, _| assert_eq!(t.add_stack(7, &ChartBucket::Shared), Some(loan.clone())));
        event(s, |b, c| {
            b.note_market_switches(vec![THIRD.0]);
            let BlockSettings::Chart(mut chart) = entry(TabKind::Add, Some(7), CoinRef::Stack)
            else {
                unreachable!()
            };
            chart.tabs[0].core = CoreRef::All;
            b.edit_block(
                GROUP,
                BARE,
                |e| e.settings = Some(BlockSettings::Chart(chart)),
                c,
            );
        });
        s.tabs(|t, _| assert_ne!(t.add_stack(7, &ChartBucket::Shared), Some(loan.clone())));
        check_return(s, loan);
    });
}

/// A docked tab can wait without any detached window or live strip.
#[test]
fn waiting_add_forgets_switched_market() {
    loan_modes("loans::waiting_add_forgets_switched_market", |s| {
        let loan = populated(s, COPY, THIRD);
        order(s, &[]);
        event(s, |b, _| b.note_market_switches(vec![THIRD.0]));
        check_return(s, loan);
    });
}

/// A legacy window cannot load or overwrite a previous editor layout's private settings.
#[test]
fn ordinary_layout_owns_new_add() {
    loan_modes("loans::ordinary_layout_owns_new_add", |s| {
        order(s, &[BARE]);
        let bucket = s.visual.read(|c| {
            if s.backend.read(c).config.charts_split_by_core {
                ChartBucket::Core(THIRD.0)
            } else {
                ChartBucket::Shared
            }
        });
        event(s, |b, _| {
            b.presets.group_mut(GROUP).live_manual.engine = None;
            let mut spec = ChartTabSpec::new(GROUP.into(), 7, bucket.clone());
            spec.host = OTHER.into();
            spec.scale = Some(0.2);
            b.chart_specs.push(spec);
        });
        detect(s, THIRD.0, 7);
        s.show(Tab::Add(7, bucket.clone()));
        s.tabs(|t, c| {
            let stack = t.add_stack(7, &bucket).unwrap();
            assert_eq!(stack.read(c).origin_host, BARE);
            assert_eq!(stack.read(c).scale(), None);
            t.pick_active_scale(Some(0.4), c);
            for (host, value) in [(OTHER, 0.2), (BARE, 0.4)] {
                assert!(
                    t.backend
                        .read(c)
                        .chart_specs
                        .iter()
                        .any(|r| r.matches(GROUP, host, 7, &bucket) && r.scale == Some(value))
                );
            }
        });
    });
}

/// Exercise an apply press against the tab kind that includes a parked Add.
fn apply(s: &mut Stand, loan: &Entity<AddChartStack>, mode: ApplyMode) {
    s.tabs(|t, c| {
        t.apply_all(
            ApplyAll {
                values: vec![StackSetting::CandleView(CandleViewCfg {
                    tf_min: 30,
                    ..Default::default()
                })],
                targets: KindTargets::only(loan.read(c).default_kind()),
                mode,
                x_ppm: None,
            },
            c,
        )
    });
}

/// The parked stack and its own record receive the new override.
#[test]
fn apply_to_parked_loan() {
    loan_modes("loans::apply_to_parked_loan", |s| {
        let loan = park(s);
        apply(s, &loan, ApplyMode::Tabs);
        s.visual.read(|c| {
            assert_eq!(loan.read(c).candle_view().unwrap().tf_min, 30);
            assert!(s.backend.read(c).chart_specs.iter().any(|r| r.host == COPY
                && r.num == 7
                && r.candle_view.is_some_and(|v| v.tf_min == 30)));
        });
    });
}

/// Clearing overrides must also change the in-memory stack returned to its owner.
#[test]
fn clear_parked_loan_default() {
    loan_modes("loans::clear_parked_loan_default", |s| {
        let loan = park(s);
        s.visual.update(|_, c| {
            loan.update(c, |a, c| {
                a.set_candle_view(
                    Some(CandleViewCfg {
                        tf_min: 15,
                        ..Default::default()
                    }),
                    c,
                )
            })
        });
        apply(s, &loan, ApplyMode::SetDefault);
        s.visual
            .read(|c| assert!(loan.read(c).candle_view().is_none()));
        order(s, &[BARE, COPY]);
        s.visual
            .read(|c| assert!(loan.read(c).candle_view().is_none()));
    });
}

/// A switch that predates the last window cannot erase coins opened after that switch.
#[test]
fn last_close_with_empty_dock() {
    loan_modes("loans::last_close_with_empty_dock", |s| {
        event(s, |b, _| b.note_market_switches(vec![THIRD.0]));
        let panel = switching::detach_add(s);
        let window = s.visual.update(|_, c| {
            panel.update(c, |stack, c| fill(stack, &[THIRD], c));
            s.backend.update(c, |b, c| {
                b.sync_chart_hosts(GROUP, &[], &[], c);
                let (_, window) = b.detached_chart_windows.pop().unwrap();
                b.chart_repin_request
                    .push((GROUP.into(), COPY.into(), 7, ChartBucket::Shared));
                window
            })
        });
        s.visual.run_until_parked();
        s.visual.update(|_, c| {
            window.update(c, |_, w, _| w.remove_window()).unwrap();
        });
        s.visual.read(|c| {
            let b = s.backend.read(c);
            assert!(b.chart_repin_request.is_empty());
            assert!(!panel.read(c).detached);
            assert_eq!(panel.read(c).coins(c), [key(THIRD)]);
            assert!(
                b.chart_specs
                    .iter()
                    .any(|r| r.host == COPY && r.num == 7 && r.detached.is_none()),
                "{:?}",
                b.chart_specs
                    .iter()
                    .map(|r| (&r.host, r.num, r.detached.is_some()))
                    .collect::<Vec<_>>()
            );
        });
    });
}
