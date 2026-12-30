//! Detect delivery and loan ownership when the original strip disappears.

use super::switching::{close_add, detach_add, full_strip};
use super::*;
use moon_core::config::{WorkspaceMembership, WorkspaceMode};

/// Isolate the profile of each mounted pair.
fn run(name: &str, check: impl FnOnce(&mut Stand) + Send + 'static) {
    super::run(&format!("routing::{name}"), check);
}

/// A held window cannot claim a later strip's declaration.
#[test]
fn declaration_beats_earlier_holder() {
    run("declaration_beats_earlier_holder", |s| {
        let held = detach_add(s);
        order(s, &[BARE]);
        let other = s.visual.update(|w, c| build(&s.backend, OTHER, None, w, c));
        order(s, &[BARE, OTHER]);
        define(
            s,
            OTHER,
            TabKind::Add,
            Some(7),
            CoinRef::Stack,
            CoreRef::All,
        );
        detect(s, THIRD.0, 7);
        s.visual.read(|c| {
            assert!(held.read(c).coins(c).is_empty());
            assert_eq!(other.read(c).add[0].2.read(c).coins(c), [key(THIRD)]);
        });
        close_add(s);
    });
}

/// An ordinary own tab precedes another strip's loan, but follows a declaration.
#[test]
fn own_tab_between_declaration_and_holder() {
    run("own_tab_between_declaration_and_holder", |s| {
        let held = detach_add(s);
        order(s, &[BARE]);
        let other = s.visual.update(|w, c| build(&s.backend, OTHER, None, w, c));
        order(s, &[OTHER, BARE]);
        let own = s.add_tab(7, &[]);
        order(s, &[BARE, OTHER]);
        detect(s, THIRD.0, 7);
        s.visual.read(|c| {
            assert_eq!(own.read(c).coins(c), [key(THIRD)]);
            assert!(held.read(c).coins(c).is_empty());
        });
        order(s, &[OTHER, BARE]);
        define(s, BARE, TabKind::Add, Some(7), CoinRef::Stack, CoreRef::All);
        detect(s, SECOND.0, 7);
        s.visual.read(|c| {
            assert_eq!(other.read(c).add[0].2.read(c).coins(c), [key(THIRD)]);
            assert!(held.read(c).coins(c).is_empty());
            let host = s.backend.read(c).preset_charts[GROUP].named(BARE).unwrap();
            assert_eq!(
                host.read(c).add[0].2.read(c).coins(c),
                [(SECOND.0, THIRD.1.into())]
            );
        });
        close_add(s);
    });
}

/// Split is the default, but cannot turn an already detached shared tab into a Core tab.
#[test]
fn shared_window_in_split_layout() {
    run("shared_window_in_split_layout", |s| {
        event(s, |b, _| b.config.charts_split_by_core = true);
        let held = detach_add(s);
        order(s, &[BARE]);
        detect(s, THIRD.0, 7);
        s.tabs(|t, c| {
            assert!(t.add.is_empty());
            assert_eq!(held.read(c).coins(c), [key(THIRD)]);
        });
        close_add(s);
    });
}

/// A core-specific window stays specific even when ordinary tabs are shared.
#[test]
fn core_window_in_shared_layout() {
    run("core_window_in_shared_layout", |s| {
        define(
            s,
            COPY,
            TabKind::Add,
            Some(7),
            CoinRef::Stack,
            CoreRef::Uid(THIRD.0),
        );
        let copy = view(s, COPY);
        let held = s.visual.update(|_, c| {
            copy.update(c, |t, c| {
                t.detach(Tab::Add(7, ChartBucket::Core(THIRD.0)), None, c);
                t.detached[0].2.clone()
            })
        });
        order(s, &[BARE]);
        detect(s, THIRD.0, 7);
        s.tabs(|t, c| {
            assert!(t.add.is_empty());
            assert_eq!(held.read(c).coins(c), [key(THIRD)]);
        });
        detect(s, SECOND.0, 7);
        s.tabs(|t, c| {
            assert_eq!(held.read(c).coins(c), [key(THIRD)]);
            assert_eq!(t.add[0].2.read(c).coins(c), [(SECOND.0, THIRD.1.into())]);
            assert!(held.update(c, |a, c| a.close_core(THIRD.0, c)));
        });
        // The new own shared tab now outranks the held window, even for its core.
        detect(s, THIRD.0, 7);
        s.tabs(|t, c| {
            assert!(held.read(c).coins(c).is_empty());
            let mut markets = t.add[0].2.read(c).coins(c);
            markets.sort();
            assert_eq!(markets, [(SECOND.0, THIRD.1.into()), key(THIRD)]);
        });
        close_add(s);
    });
}

/// Remove the two panels so a pending transfer is the only owner of the window.
fn chartless(s: &mut Stand) -> Entity<AddChartStack> {
    let held = detach_add(s);
    event(s, |b, c| {
        b.layout
            .workspace_mode_by_group
            .insert(GROUP.into(), WorkspaceMode::AutoTrading);
        b.presets.live_auto.engine = Some(moon_core::config::presets::DockEngine::Editor);
        b.sync_chart_hosts(GROUP, &[], &[], c);
    });
    s.visual.read(|c| {
        assert!(
            s.backend.read(c).preset_charts[GROUP]
                .detached_watch
                .is_some()
        )
    });
    held
}

/// A hidden core's ring stays unread until that core is displayed again.
#[test]
fn hidden_core_keeps_its_rows() {
    run("hidden_core_keeps_its_rows", |s| {
        let held = chartless(s);
        event(s, |b, _| {
            b.config
                .servers
                .iter_mut()
                .find(|sv| sv.id == THIRD.0)
                .unwrap()
                .workspace_membership = WorkspaceMembership::ClassicOnly;
        });
        detect(s, THIRD.0, 7);
        s.visual.read(|c| assert!(held.read(c).coins(c).is_empty()));
        event(s, |b, _| {
            b.config
                .servers
                .iter_mut()
                .find(|sv| sv.id == THIRD.0)
                .unwrap()
                .workspace_membership = WorkspaceMembership::Both;
        });
        s.visual
            .read(|c| assert_eq!(held.read(c).coins(c), [key(THIRD)]));
        close_add(s);
    });
}

/// Put a row in the ring before publishing its revision. An unrelated backend
/// notification cannot cause the windows-only consumer to inspect that row.
#[test]
fn chartless_waits_for_detect_revision() {
    run("chartless_waits_for_detect_revision", |s| {
        let held = chartless(s);
        event(s, |b, _| {
            let src = fixtures::core_store(1, 1, 0, 0, 1);
            let mut row = (**src.core(1).unwrap().detects.front().unwrap()).clone();
            row.add_to_chart = 7;
            row.market = THIRD.1.into();
            row.keep_in_chart_secs = 0;
            let data = b.session.store_mut().core_mut(THIRD.0).unwrap();
            let rev = data.detects_rev;
            data.apply(moon_core::feed::FeedMsg::Detects(vec![row]));
            data.detects_rev = rev;
        });
        s.visual.read(|c| assert!(held.read(c).coins(c).is_empty()));
        event(s, |b, _| {
            b.session.store_mut().core_mut(THIRD.0).unwrap().detects_rev += 1
        });
        s.visual
            .read(|c| assert_eq!(held.read(c).coins(c), [key(THIRD)]));
        close_add(s);
    });
}

/// Closing a window in transit must release its backend observer immediately.
#[test]
fn chartless_releases_last_watch() {
    run("chartless_releases_last_watch", |s| {
        let _held = chartless(s);
        close_add(s);
        s.visual.read(|c| {
            assert!(
                s.backend.read(c).preset_charts[GROUP]
                    .detached_watch
                    .is_none()
            )
        });
    });
}

/// A detached chart never keeps a market that its core has stopped serving.
#[test]
fn chartless_market_switch() {
    run("chartless_market_switch", |s| {
        let held = chartless(s);
        detect(s, THIRD.0, 7);
        s.visual
            .read(|c| assert_eq!(held.read(c).coins(c), [key(THIRD)]));
        event(s, |b, _| b.note_market_switches(vec![THIRD.0]));
        s.visual.read(|c| assert!(held.read(c).coins(c).is_empty()));
        close_add(s);
    });
}

/// A borrowed address can be occupied by a new fixed definition without mutating the loan.
#[test]
fn borrower_declares_its_own_add() {
    loan_modes("routing::borrower_declares_its_own_add", |s| {
        define(s, COPY, TabKind::Add, Some(7), CoinRef::Stack, CoreRef::All);
        let copy = view(s, COPY);
        let loan = s.visual.read(|c| copy.read(c).add[0].2.clone());
        order(s, &[BARE]);
        detect(s, THIRD.0, 7);
        define(
            s,
            BARE,
            TabKind::Add,
            Some(7),
            CoinRef::Fixed(MAIN.1.into()),
            CoreRef::All,
        );
        s.tabs(|t, c| {
            let own = t.bound_stack(7, &ChartBucket::Shared, c).unwrap();
            assert_ne!(own, loan);
            assert_eq!(own.read(c).origin_host, BARE);
            assert_eq!(loan.read(c).coins(c), [key(THIRD)]);
        });
        order(s, &[BARE, COPY]);
        s.visual.read(|c| {
            assert_eq!(copy.read(c).add[0].2, loan);
            assert_eq!(loan.read(c).coins(c), [key(THIRD)]);
        });
    });
}

/// A new owner definition can already contain a higher number when a loan comes home.
#[test]
fn returned_add_is_sorted() {
    loan_modes("routing::returned_add_is_sorted", |s| {
        define(s, COPY, TabKind::Add, Some(7), CoinRef::Stack, CoreRef::All);
        let copy = view(s, COPY);
        order(s, &[BARE]);
        define(s, COPY, TabKind::Add, Some(9), CoinRef::Stack, CoreRef::All);
        // A reconstructed owner binds its new definition before deferred handover.
        s.visual.update(|_, c| {
            copy.update(c, |t, c| {
                t.sync_block(c);
                assert_eq!(t.add[0].0, 9);
            })
        });
        order(s, &[BARE, COPY]);
        s.visual.read(|c| {
            assert_eq!(
                copy.read(c).add.iter().map(|a| a.0).collect::<Vec<_>>(),
                [7, 9]
            )
        });
    });
}

/// The previous preset's symbolic chart is not a user open requiring overflow.
#[test]
fn fixed_main_does_not_create_overflow() {
    run("fixed_main_does_not_create_overflow", |s| {
        order(s, &[BARE]);
        s.tabs(|t, c| t.main.update(c, |m, c| m.close_all(c)));
        define(
            s,
            BARE,
            TabKind::Main,
            None,
            CoinRef::Fixed(THIRD.1.into()),
            CoreRef::Uid(THIRD.0),
        );
        s.tabs(|t, c| assert_eq!(t.main.read(c).active_target(c), Some(key(THIRD))));
        event(s, |b, c| {
            b.edit_block(GROUP, BARE, |e| e.settings = Some(full_strip()), c)
        });
        s.tabs(|t, _| assert!(!t.includes_tab(&Tab::Main)));
    });
}

/// A profile reopened without the owner recovers the single loan and returns later edits.
#[test]
fn loan_scale_survives_restart() {
    restart_loan("loan_scale_survives_restart", false);
}

/// Split cores still share an all-core tab of an absent owner.
#[test]
fn loan_scale_survives_restart_split() {
    restart_loan("loan_scale_survives_restart_split", true);
}

/// Save a borrowed scale and return the restored entity after changing it again.
fn restart_loan(name: &str, split: bool) {
    with_cores(&format!("{}::{name}", module_path!()), move |app, b| {
        let mut s = pair(app, b.clone());
        editor_split(&mut s, split);
        let owner = s.visual.update(|w, c| build(&b, OTHER, None, w, c));
        order(&mut s, &[BARE, COPY, OTHER]);
        define(
            &mut s,
            OTHER,
            TabKind::Add,
            Some(7),
            CoinRef::Stack,
            CoreRef::All,
        );
        order(&mut s, &[BARE, COPY]);
        drop(owner);
        detect(&mut s, THIRD.0, 7);
        s.show(Tab::Add(7, ChartBucket::Shared));
        s.tabs(|t, c| t.pick_active_scale(Some(0.2), c));
        settings::restart(app, s, &b);
        let mut s = pair(app, b.clone());
        editor_split(&mut s, split);
        detect(&mut s, THIRD.0, 7);
        let loan = s.tabs(|t, c| {
            let panel = t.add_stack(7, &ChartBucket::Shared).unwrap();
            assert_eq!(panel.read(c).scale(), Some(0.2));
            assert_eq!(panel.read(c).origin_host, OTHER);
            panel
        });
        s.show(Tab::Add(7, ChartBucket::Shared));
        s.tabs(|t, c| t.pick_active_scale(Some(0.4), c));
        let owner = s.visual.update(|w, c| build(&b, OTHER, None, w, c));
        order(&mut s, &[BARE, COPY, OTHER]);
        s.visual.read(|c| {
            assert_eq!(owner.read(c).add[0].2, loan);
            assert_eq!(loan.read(c).scale(), Some(0.4));
            assert!(
                b.read(c)
                    .chart_specs
                    .iter()
                    .any(|spec| spec.host == OTHER && spec.num == 7 && spec.scale == Some(0.4))
            );
        });
        finish(s);
    });
}
