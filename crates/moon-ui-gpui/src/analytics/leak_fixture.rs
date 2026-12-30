//! Settled Analytics pages without starting readers, timers or a strategy write.

use super::*;
use moon_core::db::analytics::{
    CellTotals, CoreSeries, DayPoint, GroupStat, PeriodStats, TopTrade, UndatedCloses,
};
use moon_core::db::{FailCode, FailKind, QuoteBreakdown, QuoteCurrency, QuoteTotal};

/// Exercise the registered window, including repeated paint of retained models.
pub(crate) fn window(
    backend: Entity<Backend>,
    case: &str,
    suffix: char,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    backend.update(cx, |b, _| {
        b.analytics_window = Some(window.window_handle().downcast().expect("Analytics root"));
        b.layout.analytics_backtest_sets_folded = case == "sets";
    });
    let view = cx.new(|cx| {
        let mut view = AnalyticsView::from_preferences(backend, window, cx);
        let core = format!("CORE_{suffix}");
        let amount = match suffix {
            'A' => 41.25,
            'L' => 123_456.78,
            _ => 42.25,
        };
        let percent = case.ends_with("-pct");
        let profit = if percent { amount - 34. } else { amount };
        let unit = if percent {
            ProfitUnit::Percent
        } else {
            ProfitUnit::Quote(QuoteCurrency::usdt())
        };
        view.cores = vec![(1, core.clone())];
        view.sel_cores.insert(1);
        view.strategy_mask = format!("MASK_{suffix}");
        view.strategy_mask_input.update(cx, |field, cx| {
            field.sync_value(view.strategy_mask.clone(), cx)
        });
        view.tab = Tab::Summary;
        let failure = || ReadFail::Failed {
            kind: if case == "busy" {
                FailKind::Busy
            } else {
                FailKind::Other
            },
            msg: format!("DRIVER_{suffix}").into(),
            path: format!("FILE_{suffix}").into(),
            operation: "read",
            code: FailCode::Os(5),
        };
        let totals = || QuoteBreakdown {
            orders: 2,
            unknown_orders: 1,
            totals: vec![QuoteTotal {
                currency: QuoteCurrency::usdt(),
                profit: amount,
                orders: 1,
            }],
            ..Default::default()
        };
        match case {
            "loading" => view.data = ProfitLoadState::Loading,
            "empty" => {
                view.data = ProfitLoadState::Ready {
                    unit: None,
                    data: Arc::default(),
                }
            }
            "unavailable" => view.data = ProfitLoadState::NotReady,
            "error" | "busy" => {
                view.data = ProfitLoadState::Failed(failure());
                view.undated_error = Some(failure());
                view.write_error = Some(format!("WRITE_{suffix}"));
            }
            "split" => view.data = ProfitLoadState::Split(totals()),
            "summary" | "summary-pct" | "fold" | "hover" | "undated" | "new-loss" => {
                view.compare_prev = true;
                view.data_range = (86400, 259200);
                if case == "hover" {
                    view.hover_profit_bucket = Some(0);
                }
                if case == "undated" {
                    view.undated = Some(UndatedCloses { totals: totals() });
                    view.undated_expanded = true;
                }
                if percent {
                    view.summary_ui.lines = summary::CoreLines::Selected;
                    view.summary_ui.picked.insert(1);
                    view.summary_ui.trades = summary::state::TradeSide::Worst;
                }
                let mut summary = summary_data(core, suffix, profit, case == "fold");
                if case == "new-loss" {
                    summary.prev.as_mut().expect("baseline").max_dd = 0.;
                }
                view.data = ProfitLoadState::Ready {
                    unit: Some(unit),
                    data: Arc::new(summary),
                };
            }
            "day" | "month" | "year" | "month-pct" | "previous-error" => {
                view.tab = Tab::Calendar;
                view.cal_mode = match case {
                    "day" => calendar::CalMode::Day,
                    "year" => calendar::CalMode::Year,
                    _ => calendar::CalMode::Month,
                };
                view.cal_ym = calendar::now_ym(view.bound_zone());
                view.cal_day =
                    calendar::month_start(view.cal_ym.0, view.cal_ym.1, view.bound_zone());
                let cell = DayCell {
                    start: view.cal_day,
                    totals: CellTotals {
                        profit,
                        trades: 4,
                        wins: if suffix == 'A' { 3 } else { 2 },
                        fee_trades: 4,
                        duration_secs: 120,
                        fee: (!percent).then_some(amount + 10.),
                        funding: (!percent).then_some(amount + 20.),
                        volume: (!percent).then_some(amount + 30.),
                    },
                };
                view.cal_days = ProfitLoadState::Ready {
                    unit: Some(unit),
                    data: Arc::new(vec![cell]),
                };
                view.cal_prev = if case == "previous-error" {
                    LoadState::Failed(failure())
                } else {
                    LoadState::Ready(Arc::new(None))
                };
            }
            _ => {
                view.tab = Tab::Strategies;
                view.seed_tuner(case, suffix, amount, unit, window, cx);
            }
        }
        view
    });
    if case == "trades-pct" {
        AnalyticsView::trade_picture(view, cx)
    } else {
        view.into()
    }
}

/// Vary the result, its comparison and the plotted series while keeping public counts stable.
fn summary_data(core: String, suffix: char, profit: f64, fold: bool) -> Summary {
    let trade = TopTrade {
        closedate: 172800,
        coin: "XALPHA".into(),
        strategy: format!("RULE_{suffix}"),
        strategy_id: "17".into(),
        strategy_is_id: false,
        strategy_alive: Some(1),
        core_name: core.clone(),
        profit,
        is_short: false,
    };
    let cur = PeriodStats {
        n: 4,
        wins: if suffix == 'A' { 3 } else { 2 },
        losses: if suffix == 'A' { 1 } else { 2 },
        profit,
        avg: profit / 4.,
        pf: if suffix == 'A' { 2.37 } else { 2.49 },
        max_dd: profit / if suffix == 'A' { 1.31 } else { 1.32 },
        ..Default::default()
    };
    Summary {
        from: 86400,
        to: 259200,
        bucket_secs: 86400,
        prev: Some(PeriodStats {
            profit: profit / 2.,
            pf: if suffix == 'A' { 1.15 } else { 1.16 },
            wins: 1,
            losses: 3,
            ..cur.clone()
        }),
        cur,
        best: vec![trade.clone()],
        worst: vec![trade],
        strategies: vec![GroupStat {
            name: format!("LEAD_{suffix}"),
            key: "17@1".into(),
            n: 4,
            wins: if suffix == 'A' { 3 } else { 2 },
            profit: profit * if suffix == 'A' { 0.72 } else { 0.73 },
            ..Default::default()
        }],
        coins: vec![GroupStat {
            name: "XALPHA".into(),
            n: 4,
            profit: -profit,
            worst: -profit,
            ..Default::default()
        }],
        days: vec![
            DayPoint {
                start: 86400,
                profit: profit * 2.,
                trades: 3,
            },
            DayPoint {
                start: 172800,
                profit: -profit,
                trades: 1,
            },
        ],
        core_days: (1..=if fold { 15 } else { 1 })
            .map(|uid| CoreSeries {
                uid,
                name: format!("{core}_{uid}"),
                trades: 4,
                wins: if suffix == 'A' { 3 } else { 2 },
                win_sum: if suffix == 'A' { 2.52 } else { 2.54 },
                loss_sum: 1.,
                total: profit,
                per_bucket: vec![profit * 2., -profit],
                per_bucket_trades: vec![3, 1],
            })
            .collect(),
        ..Default::default()
    }
}
