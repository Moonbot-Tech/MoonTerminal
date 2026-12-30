//! Exercise both set selectors, the inline name editor and the independent management grid.

use super::{
    AnalyticsView, TicksAxis,
    sets::Chosen,
    sets_panel::Naming,
    state::{Column, Counted, Listed, tests::tape},
};
use moon_core::db::{backtest_sets::SetHead, tuner::ticks::tapes::TapeList};

impl AnalyticsView {
    /// Seed the published heads directly to avoid starting any tape operations.
    pub(in crate::analytics::tuner) fn seed_sets(
        &mut self,
        case: &str,
        suffix: char,
        amount: f64,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let tapes = &mut self.ticks[TicksAxis::Backtest].tapes;
        if matches!(case, "backtest" | "trades-pct" | "count-pct") {
            let venue = format!("EX_{suffix}");
            let mut list = TapeList::unmarked(vec![tape(&venue, "XALPHA", 300_000)]);
            if case == "trades-pct" {
                let mut deal = crate::test_support::fixtures::deals(1)
                    .pop()
                    .expect("trade");
                deal.fact_pnl = amount;
                deal.buy_ms = 310_000;
                deal.close_ms = 320_000;
                list.deals.deals = vec![deal];
                list.tapes[0].marks = vec![0];
                tapes.pane.chosen = Some((venue.as_str().into(), "XALPHAUSDT".into()));
            }
            tapes.scope.insert(venue.into());
            tapes
                .listed
                .apply(Ok(Listed::new(list).over((None, 360_000))));
        }
        if case == "count-pct" {
            tapes.counted = Some(Counted {
                settings: 1,
                asked: 1,
                period: (0, 360_000),
                seen: Default::default(),
                now: Column {
                    stats: moon_core::db::tuner::VarStats {
                        profit: amount,
                        n: 1,
                        wins: 1,
                        ..Default::default()
                    },
                    worst: Some(amount),
                    open: 1,
                    open_profit: amount + 10.,
                    ..Default::default()
                },
                v1: None,
                remarks: Vec::new(),
            });
        }
        let sets = &mut tapes.sets;
        sets.heads.push(SetHead {
            id: 4,
            name: format!("SET_{suffix}"),
            rule: None,
        });
        sets.chosen = Chosen::Set(4);
        sets.said = Some((format!("FAIL_{suffix}"), true));
        if case == "rename" {
            sets.naming = Some(Naming::of(4));
        }
        if matches!(case, "manage" | "cut") {
            tapes.manage.show_table();
        }
        if case == "cut" {
            self.open_cut(4, None, window, cx);
        }
    }
}
