//! Populate the same snapshots and editor state that the virtual rows read during paint.

use super::{
    AnalyticsView, LoadState, StratMode,
    shared::{SaveDialog, SaveTarget},
};
use crate::analytics::ProfitLoadState;
use gpui::AppContext as _;
use moon_core::db::{
    ProfitUnit, QuoteCurrency, QuoteScope,
    analytics::{GroupStat, HourStat, StrategyBase},
    metrics::Tally,
    tuner::{
        HistBucket, VarStats,
        coin_pick::{CoinPick, CoinSuggestion, PickVerdict},
    },
};
use std::sync::Arc;

impl AnalyticsView {
    /// Keep dimensionless ratios fixed while changing amounts in all table projections.
    pub(in crate::analytics) fn seed_tuner(
        &mut self,
        case: &str,
        suffix: char,
        amount: f64,
        unit: ProfitUnit,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.strat_mode = match case {
            "filter" | "threshold-pct" | "save" | "popover" | "folded" | "copy" => {
                StratMode::Filters
            }
            "coins" | "coins-pct" | "auto" => StratMode::Coins,
            "time" | "time-pct" => StratMode::Time,
            "ticks" | "ticks-loss" | "schema" | "ticks-pct" | "ticks-empty" | "confirm" => {
                StratMode::Ticks
            }
            "sets" | "rename" | "backtest" | "count-pct" | "trades-pct" | "manage" | "cut" => {
                StratMode::Backtest
            }
            _ => panic!("missing Analytics fixture {case}"),
        };
        let profit = if unit == ProfitUnit::Percent {
            7.25
        } else {
            amount
        };
        let group = GroupStat {
            name: format!("RULE_{suffix}"),
            key: "17@1".into(),
            core: format!("NODE_{suffix}"),
            kind: "MoonShot".into(),
            n: 4,
            wins: if suffix == 'A' { 3 } else { 2 },
            pf: if suffix == 'A' { 2.61 } else { 2.63 },
            alive: Some(1),
            cores_n: 1,
            profit,
            avg_order: amount * if suffix == 'A' { 2. } else { 2.5 },
            raw_profit: amount,
            quote: QuoteScope::Single(QuoteCurrency::usdt()),
            best: profit * 2.,
            worst: -profit,
            ..Default::default()
        };
        // The base has already switched to percent. Independent axis reads retain cash.
        let profit = amount;
        let coin = GroupStat {
            profit,
            name: "XALPHA".into(),
            key: "XALPHA".into(),
            ..group.clone()
        };
        self.sel_strategy = Some((group.key.clone(), group.name.clone()));
        self.strategy_data = ProfitLoadState::Ready {
            unit: Some(unit),
            data: Arc::new(StrategyBase {
                strategies: vec![group],
                trades: 4,
                coins: vec![coin.clone()],
                ..Default::default()
            }),
        };
        self.tuner_host_width = 2400.;
        self.strat_active_only = false;
        if case == "threshold-pct" {
            self.strat_conditions.seed_threshold(amount + 300.);
        }
        *self.strat_mode.cols_slot(&mut self.strat_cols) = super::STRAT_COLS_ALL;
        self.side_collapsed = case == "folded";
        self.hist_collapsed = case == "folded";
        self.kpi_collapsed = false;
        self.strat_search = "RULE".into();
        let stats = VarStats {
            n: 4,
            wins: if suffix == 'A' { 3 } else { 2 },
            profit,
            avg: profit / 4.,
            avg_win: profit,
            avg_loss: profit,
            max_dd: profit,
            pf: if suffix == 'A' { 2.71 } else { 2.73 },
            ..Default::default()
        };
        match self.strat_mode {
            StratMode::Filters => {
                self.tuner.stats.apply(Ok(vec![stats]));
                self.tuner.hist.apply(Ok(vec![HistBucket {
                    lo: 1.,
                    hi: 2.,
                    n: 4,
                    wins: 3,
                    wsum: profit,
                    lsum: if suffix == 'A' { 8. } else { 12. },
                }]));
                self.tuner.last_pick = Some(format!("PICK_{suffix}"));
                self.tuner.sugg_cfg_open = case == "popover";
                if matches!(case, "save" | "copy") {
                    if case == "copy" {
                        let input = cx.new(|cx| {
                            moon_ui::MoonInputState::new(window, cx)
                                .default_value(format!("COPY_{suffix}"))
                        });
                        self.tuner.inputs.insert("copy-name".into(), input);
                    }
                    self.tuner.save_dialog = Some(Arc::new(SaveDialog {
                        copy: case == "copy",
                        targets: vec![SaveTarget {
                            sid: 17,
                            core: 1,
                            name: format!("TARGET_{suffix}"),
                        }],
                        changes: vec![("OrderSize".into(), amount.to_string())],
                        olds: vec![Some("11".into())],
                        ..Default::default()
                    }));
                }
            }
            StratMode::Time => {
                self.time_tuner.stats.apply(Ok(vec![stats]));
                self.time_tuner.current_raw[0] = format!("WEEK_{suffix}");
                self.time_tuner.bounds[0][0].0 = format!("EDIT_{suffix}");
                self.time_tuner.profiles.apply(Ok(vec![
                    [HourStat {
                        trades: 4,
                        wins: 3,
                        profit,
                    }; 24],
                ]));
            }
            StratMode::Coins => {
                self.coins.stats.apply(Ok(vec![coin]));
                self.coins.kpi.apply(Ok(vec![stats]));
                self.coins.work.white.insert(format!("LIST_{suffix}"));
                self.coin_lists.rows.apply(Ok(Default::default()));
                self.coins.hide_zero = false;
                self.coins.min_trades = 0;
                if case == "auto" {
                    let mut pick_holdout = Tally::default();
                    pick_holdout.push(amount + 30.);
                    let pick = CoinPick {
                        black: vec![CoinSuggestion {
                            token: "XALPHA".into(),
                            n: 4,
                            profit: -amount,
                        }],
                        white: Vec::new(),
                        train_n: 3,
                        holdout_n: 1,
                        fact_holdout: Tally::default(),
                        manual_holdout: Tally::default(),
                        pick_holdout,
                        verdict: PickVerdict::Useful,
                    };
                    self.coins.adopt_batch_pick(Arc::new(pick), 25);
                }
            }
            StratMode::Ticks | StratMode::Backtest => {
                self.seed_replay(case, suffix, amount, stats);
                if self.strat_mode == StratMode::Backtest {
                    self.seed_sets(case, suffix, amount, window, cx);
                }
            }
        }
        if case == "folded" {
            let stale = self.tuner.stats.data().cloned();
            self.tuner.stats = LoadState::Loading { stale };
        }
    }
}
