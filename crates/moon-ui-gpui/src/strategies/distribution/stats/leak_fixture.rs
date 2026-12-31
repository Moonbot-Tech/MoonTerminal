//! Seed the reads behind the distribution pane without opening a report database.

use super::*;
use crate::strategies::leak_fixture::Scene;
use rusqlite::types::Value;

impl StrategiesView {
    /// Bind the fixtures to the same selection as the next render. Both readers stay parked.
    pub(in crate::strategies) fn distribution_fixture(&mut self, scene: Scene, suffix: char) {
        let stats = &mut self.dist.stats;
        stats.owner = Some(owner_key(&[1], &BTreeSet::from([format!("RULE_{suffix}")])));
        stats.profit.inflight = true;
        stats.trades.inflight = true;
        stats.coin = (scene != Scene::Distribution).then(|| "XALPHA".into());
        if scene == Scene::Loading {
            return;
        }
        if scene == Scene::Errors {
            stats.profit.error = Some(format!("FOLD_{suffix}"));
            stats.trades.error = Some(format!("READ_{suffix}"));
            return;
        }
        stats.by_profit = true;
        let cents = if suffix == 'A' { 0.25 } else { 0.75 };
        stats.profit.data = Some(Rc::new(fold_coins([(
            "XALPHA".into(),
            7,
            5,
            81. + cents,
            Some(QuoteCurrency::usdt()),
        )])));
        stats.trades.data = Some(Rc::new(ReportTable {
            cols: [
                "closedate",
                "core_name",
                "strategyid",
                "isshort",
                "profitpct",
                "valuation_profit_usdt",
                "sellreason",
            ]
            .map(String::from)
            .into(),
            rows: vec![vec![
                Value::Integer(1_700_000_000),
                Value::Text(format!("PAST_{suffix}")),
                Value::Integer(1),
                Value::Integer(0),
                Value::Real(if scene == Scene::LosingTrade {
                    -91.25
                } else {
                    4.5
                }),
                Value::Real(82. + cents),
                Value::Text(format!("EXIT_{suffix}")),
            ]],
            core_uids: vec![1],
            rec_ids: vec![1],
            epochs: Default::default(),
        }));
    }
}
