//! What of the strategies store the "Backtest" page lists, where it stands, and what becomes of a
//! choice of it on the other pages.
//!
//! Explicit imports, never `use super::*`: the parent's own imports would bring gpui's `test` along
//! one day, and `#[test]` would expand recursively (CONTRIBUTING.md).

use moon_core::db::analytics::GroupStat;

use super::super::super::COL_BIT_KIND;
use super::super::{SORT_NAME, StratListFilter, VisibleKey, conditions};
use super::{UntradedRows, without_untraded};

/// A row of strategy `id` on core 1.
fn row(id: u32, name: &str) -> GroupStat {
    GroupStat {
        key: format!("{id}@1"),
        name: name.into(),
        kind: "MoonShot".into(),
        alive: Some(2),
        ..GroupStat::default()
    }
}

/// The list as it opens: no filter but the sort, by profit and down.
fn key() -> VisibleKey {
    VisibleKey {
        base: 0,
        untraded: 0,
        search: String::new(),
        kind: None,
        lists: StratListFilter::All,
        active_only: false,
        conditions: Vec::new(),
        percent: false,
        sort: Some(("analytics.col.profit".into(), true)),
        auto: Default::default(),
        ready: Default::default(),
    }
}

/// The names in the order they are drawn.
fn names(rows: &[GroupStat], traded: &[GroupStat], key: &VisibleKey) -> Vec<String> {
    let laid = UntradedRows::of(rows, traded, key);
    laid.drawn()
        .iter()
        .map(|&at| rows[at].name.clone())
        .collect()
}

/// A strategy with a row of its own is not listed twice, and another of the same number on another
/// core is not taken for it.
#[test]
fn a_strategy_that_traded_is_not_listed_again() {
    let mut elsewhere = row(1, "ELSEWHERE");
    elsewhere.key = "1@2".into();
    let rows = [row(1, "TRADED"), row(2, "FRESH"), elsewhere];
    assert_eq!(
        names(&rows, &[row(1, "TRADED")], &key()),
        ["ELSEWHERE", "FRESH"]
    );
}

/// Sorted by a figure they have none of, they stand by name, whichever way the column goes; sorted
/// by what is their own, as asked.
#[test]
fn a_figure_of_trades_does_not_order_them() {
    let mut rows = [row(3, "beta"), row(1, "GAMMA"), row(2, "Alpha")];
    rows[0].bl = 5;
    for desc in [true, false] {
        let by_profit = VisibleKey {
            sort: Some(("analytics.col.profit".into(), desc)),
            ..key()
        };
        assert_eq!(names(&rows, &[], &by_profit), ["Alpha", "beta", "GAMMA"]);
    }
    let by_name = VisibleKey {
        sort: Some((SORT_NAME.into(), true)),
        ..key()
    };
    assert_eq!(names(&rows, &[], &by_name), ["GAMMA", "beta", "Alpha"]);
    let by_list = VisibleKey {
        sort: Some(("analytics.coins.black".into(), true)),
        ..key()
    };
    assert_eq!(names(&rows, &[], &by_list)[0], "beta");
}

/// The list's own filters go for them too. "Enabled only" says how many it keeps out of those the
/// others let through; a numeric condition is about trades and leaves none.
#[test]
fn the_filters_of_the_list_go_for_them() {
    let mut off = row(2, "UNIT OFF");
    off.alive = Some(1);
    let mut listed = row(3, "UNIT LISTED");
    listed.bl = 2;
    let mut other = row(4, "UNIT OTHER");
    other.kind = "MoonHook".into();
    let rows = [row(1, "PLAIN"), off, listed, other];
    let enabled = VisibleKey {
        active_only: true,
        search: "unit".into(),
        ..key()
    };
    let laid = UntradedRows::of(&rows, &[], &enabled);
    assert_eq!((laid.idx.len(), laid.disabled, laid.lines()), (2, 1, 3));
    // Of a store that is read it is known that a strategy has no list, even when none of them does.
    let blacklisted = VisibleKey {
        lists: StratListFilter::Black,
        ..key()
    };
    assert_eq!(names(&rows, &[], &blacklisted), ["UNIT LISTED"]);
    assert!(names(&rows[..1], &[], &blacklisted).is_empty());
    let hooks = VisibleKey {
        kind: Some("MoonHook".into()),
        ..key()
    };
    assert_eq!(names(&rows, &[], &hooks), ["UNIT OTHER"]);
    let mut conditioned = VisibleKey {
        active_only: true,
        ..key()
    };
    conditioned.conditions.push(conditions::Condition {
        id: 0,
        column: 0,
        operator: conditions::Operator::Less,
        number: "5".into(),
    });
    assert_eq!(
        UntradedRows::of(&rows, &[], &conditioned),
        UntradedRows::default()
    );
}

/// The anchor goes to the first strategy that stays.
#[test]
fn a_choice_is_left_with_the_strategies_that_traded() {
    let pick = |id: u32| (format!("{id}@1"), format!("UNIT {id}"));
    let traded = [row(1, "UNIT 1"), row(3, "UNIT 3")];
    let left = without_untraded(&Some(pick(2)), &[pick(3), pick(4), pick(1)], &traded);
    assert_eq!(left, Some((Some(pick(3)), vec![pick(1)])));
    assert_eq!(without_untraded(&Some(pick(3)), &[pick(1)], &traded), None);
    assert_eq!(without_untraded(&None, &[], &traded), None);
    let none_left = without_untraded(&Some(pick(2)), &[], &traded);
    assert_eq!(none_left, Some((None, Vec::new())));
}

/// The page over a store written by the terminal's own writer: what is listed, a click on a row, the
/// way to the disabled ones, the other pages and back, and the first trade.
#[test]
fn a_strategy_with_no_trade_is_picked_like_any_other() {
    use crate::test_support::fixtures;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::a_strategy_with_no_trade_is_picked_like_any_other"
        ),
        || fixtures::on_visual_stack(check_page),
    );
}

/// Write the strategies core 1 holds: `(id, name, enabled)`.
fn write_store(of: &[(i64, &str, bool)]) {
    use moon_core::strat_db::{StratDump, StratMsg, sink};
    let strategies = of.iter().map(|&(strategy_id, name, checked)| StratDump {
        strategy_id,
        name: name.into(),
        kind: "MoonShot".into(),
        kind_ordinal: 6,
        folder_path: String::new(),
        is_short: false,
        checked,
        server_ver: 1,
        server_ms: 1_000,
        fields: [("SignalType".to_string(), "MoonShot".into())]
            .into_iter()
            .collect(),
        local_edit: false,
    });
    let (ack, written) = std::sync::mpsc::sync_channel(1);
    assert!(
        sink()
            .expect("the strategies' writer")
            .send(StratMsg::FullSet {
                core_uid: 1,
                core_name: "CORE".into(),
                initial: true,
                strategies: strategies.collect(),
                ack,
            })
    );
    let wait = std::time::Duration::from_secs(10);
    assert_eq!(written.recv_timeout(wait), Ok(true));
}

fn check_page() {
    use super::super::super::{StratMode, TicksAxis};
    use crate::analytics::{AnalyticsView, ProfitLoadState, Tab};
    use crate::test_support::fixtures;
    use gpui::{AppContext as _, Modifiers, VisualTestContext, px, size};
    use moon_core::db::analytics::StrategyBase;
    use std::sync::Arc;

    let _locale = crate::test_locale::force("en");
    write_store(&[
        (17, "TRADED", true),
        (18, "FRESH", true),
        (19, "OFF", false),
    ]);
    let mut app = fixtures::visual_app();
    app.update(moon_ui::init);
    let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
    let report = |rows: Vec<GroupStat>| ProfitLoadState::Ready {
        unit: None,
        data: Arc::new(StrategyBase {
            strategies: rows,
            ..StrategyBase::default()
        }),
    };
    let mut built = None;
    let window = app.open_window(size(px(1800.0), px(1000.0)), |window, cx| {
        let page = cx.new(|cx| {
            let mut page = AnalyticsView::from_preferences(backend, window, cx);
            page.tab = Tab::Strategies;
            page.strat_mode = StratMode::Backtest;
            page.strat_cols.backtest = Some(COL_BIT_KIND | (1 << 2) | (1 << 3));
            let mut traded = row(17, "TRADED");
            traded.n = 4;
            page.strategy_data = report(vec![traded]);
            // The report is as good as just read: there is no file to read it from again.
            page.strategy_dirty = false;
            page.last_cores_at = Some(std::time::Instant::now());
            page
        });
        built = Some(page.clone());
        moon_ui::Root::new(page, window, cx)
    });
    let page = built.expect("the page");
    let mut visual = VisualTestContext::from_window(window.into(), &app);
    let draw = |visual: &mut VisualTestContext| {
        for _ in 0..2 {
            visual.run_until_parked();
            visual.update(|window, app| {
                window.refresh();
                let _ = window.draw(app);
            });
        }
    };
    let listed = |visual: &mut VisualTestContext| {
        visual.update(|_, app| {
            let rows = page.read(app).drawn_rows().into_iter();
            rows.map(|(key, _)| key).collect::<Vec<_>>()
        })
    };
    let chosen = |visual: &mut VisualTestContext| {
        visual.update(|_, app| {
            let page = page.read(app);
            let picks = page.sel_strategy.iter().chain(&page.sel_extra);
            picks.map(|(key, _)| key.clone()).collect::<Vec<_>>()
        })
    };
    let click = |visual: &mut VisualTestContext, on: &'static str, with: Modifiers| {
        let at = visual
            .debug_bounds(on)
            .unwrap_or_else(|| panic!("{on} is not drawn"));
        visual.simulate_click(at.center(), with);
        draw(visual);
    };

    draw(&mut visual);
    assert_eq!(listed(&mut visual), ["17@1", "18@1"]);
    // Neither the footer nor the counter knows of the second row.
    visual.update(|_, app| {
        let visible = page.read(app).strat_visible.as_ref().expect("a list");
        assert_eq!((visible.totals.rows, visible.pool.total), (1, 1));
    });

    click(&mut visual, "an-strat-row-18@1", Modifiers::none());
    assert_eq!(chosen(&mut visual), ["18@1"]);
    // The page has read it for the parameters and the runs.
    visual.update(|_, app| {
        let read = page.read(app).ticks[TicksAxis::Backtest].data.data();
        let read = read.expect("the strategy's values");
        assert!(read.own.contains_key(&(18, 1)) && read.kinds == ["MoonShot"]);
    });
    click(&mut visual, "an-strat-row-17@1", Modifiers::secondary_key());
    assert_eq!(chosen(&mut visual), ["18@1", "17@1"]);

    // A strategy made for a trial is off: the list says so and leads to it.
    click(&mut visual, "an-strat-untraded-disabled", Modifiers::none());
    assert_eq!(listed(&mut visual), ["17@1", "18@1", "19@1"]);

    // The other pages have the report's rows alone, in the list and in the choice.
    let turn = |visual: &mut VisualTestContext, mode| {
        visual.update(|_, app| page.update(app, |page, cx| page.set_strat_mode(mode, cx)));
        draw(visual);
    };
    turn(&mut visual, StratMode::Filters);
    assert_eq!(listed(&mut visual), ["17@1"]);
    assert_eq!(chosen(&mut visual), ["17@1"]);
    // An edit made there over what is left of the choice lives through a look at the page.
    let edit = |visual: &mut VisualTestContext| {
        visual.update(|_, app| {
            let page = page.read(app);
            let filters = page.tuner.staged_ignore.get("IgnoreFilters").copied();
            (filters, page.time_tuner.ignore_staged)
        })
    };
    visual.update(|_, app| {
        page.update(app, |page, _| {
            page.tuner.staged_ignore.insert("IgnoreFilters", true);
            page.time_tuner.ignore_staged = Some(true);
        });
    });
    turn(&mut visual, StratMode::Backtest);
    assert_eq!(chosen(&mut visual), ["18@1", "17@1"]);
    turn(&mut visual, StratMode::Filters);
    assert_eq!(chosen(&mut visual), ["17@1"]);
    assert_eq!(edit(&mut visual), (Some(true), Some(true)));
    // It is not over the choice of another page.
    turn(&mut visual, StratMode::Backtest);
    click(&mut visual, "an-strat-row-17@1", Modifiers::secondary_key());
    turn(&mut visual, StratMode::Filters);
    assert_eq!(chosen(&mut visual).len(), 0);
    assert_eq!(edit(&mut visual), (None, None));
    turn(&mut visual, StratMode::Backtest);
    click(&mut visual, "an-strat-row-17@1", Modifiers::secondary_key());
    // While the report is being read nobody is left out; it is done before the page reads its own.
    let settled = visual.update(|_, app| {
        page.update(app, |page, cx| {
            let report = std::mem::take(&mut page.strategy_data);
            page.set_strat_mode(StratMode::Coins, cx);
            let before = page.sel_extra.len();
            page.strategy_data = report;
            page.reload_axis_after_report(StratMode::Coins, false, cx);
            (before, page.sel_extra.len(), page.sel_strategy.clone())
        })
    });
    assert_eq!((settled.0, settled.1), (1, 0));
    assert_eq!(settled.2.map(|(key, _)| key).as_deref(), Some("17@1"));
    turn(&mut visual, StratMode::Backtest);
    assert_eq!(chosen(&mut visual), ["18@1", "17@1"]);
    // Something picked there is the choice from then on.
    turn(&mut visual, StratMode::Time);
    click(&mut visual, "an-strat-row-17@1", Modifiers::none());
    turn(&mut visual, StratMode::Backtest);
    assert!(chosen(&mut visual).is_empty());

    // The store moves, and with it the list; then the new strategy trades.
    click(&mut visual, "an-strat-row-18@1", Modifiers::none());
    write_store(&[(17, "TRADED", true), (18, "FRESH", true), (20, "NEW", true)]);
    draw(&mut visual);
    assert_eq!(listed(&mut visual), ["17@1", "18@1", "20@1"]);
    visual.update(|_, app| {
        page.update(app, |page, cx| {
            page.strategy_data = report(vec![row(18, "FRESH"), row(17, "TRADED")]);
            page.strat_visible = None;
            cx.notify();
        });
    });
    draw(&mut visual);
    assert_eq!(listed(&mut visual), ["17@1", "18@1", "20@1"]);
    assert_eq!(chosen(&mut visual), ["18@1"]);
}
