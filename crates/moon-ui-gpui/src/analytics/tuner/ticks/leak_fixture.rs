//! A raw reason, fixed text, money and a public numeric knob in a single replay.

use super::{
    sections::{GridRow, GridSection, RowRole},
    state::{DealRow, NowValue, TapeStatus, TicksData},
};
use crate::analytics::AnalyticsView;
use moon_core::db::tuner::{VarStats, ticks::params::ParamSection};

impl AnalyticsView {
    /// Publish through the real row cache, then show the variant and fixed parameters together.
    pub(in crate::analytics::tuner) fn seed_replay(
        &mut self,
        case: &str,
        suffix: char,
        amount: f64,
        stats: VarStats,
    ) {
        let axis = self.strat_mode.ticks_axis().expect("replay axis");
        let mut deal = crate::test_support::fixtures::deals(1)
            .pop()
            .expect("trade");
        deal.core_name = format!("UNIT_{suffix}");
        deal.sell_reason = format!("EXIT_{suffix}");
        deal.coin = "XALPHA".into();
        deal.profit = Some(amount);
        if case == "ticks-loss" {
            deal.sell_price = 9.875;
        }
        let key = deal.key();
        let row = DealRow {
            deal,
            tape: TapeStatus::Missing,
            address: None,
            verdict: None,
            ticks: None,
            entry_line: None,
            held: None,
        };
        let section = if case == "schema" {
            ParamSection::Schema(if suffix == 'A' {
                "SECTION_A"
            } else {
                "SECTION_B"
            })
        } else {
            ParamSection::StrategySettings
        };
        let values = [
            ("Formula", format!("TEXT_{suffix}")),
            (
                "Comment",
                if suffix == 'A' { "7251" } else { "7252" }.to_owned(),
            ),
            ("OrderSize", (amount + 40.).to_string()),
            ("MaxBalance", (amount + 60.).to_string()),
            ("FilterMin", (amount + 70.).to_string()),
            ("UnknownLimit", (amount + 80.).to_string()),
            ("StopLoss", "6.75".to_string()),
            ("Short", "YES".to_string()),
        ];
        let grid = GridSection {
            section,
            rows: values
                .iter()
                .map(|(key, _)| GridRow {
                    scalar: !matches!(*key, "Formula" | "Comment"),
                    key: key.to_string(),
                    role: RowRole::Fixed,
                })
                .collect(),
        };
        let now = values
            .into_iter()
            .map(|(k, v)| (k.to_string(), NowValue::Same(v)))
            .collect();
        let state = &mut self.ticks[axis];
        state.trade.open = false;
        state.open_sections.insert(section);
        state.publish(
            Ok(TicksData {
                axis,
                rows: vec![row].into(),
                now,
                grid: vec![grid].into(),
                kpi: vec![stats.clone()],
                ..Default::default()
            }),
            false,
        );
        state.only_fit = case == "ticks-empty";
        state.plan.insert(key, (stats.profit, 7.25));
        state.var_stats = Some(stats);
        state
            .variant
            .insert("OrderSize".into(), (amount + 50.).to_string());
        if case == "schema" {
            state.variant.insert("UnknownLimit".into(), "12".into());
        }
        state.sugg_note = Some(format!("NOTE_{suffix}"));
        if case == "confirm" {
            state.write_confirm = Some(super::summary::WriteConfirm {
                write: Default::default(),
                name: format!("RULE_{suffix}"),
                core: format!("UNIT_{suffix}"),
                n: 1,
                holdout_worse: false,
                reason: None,
                warns: Vec::new(),
            });
        }
    }
}
