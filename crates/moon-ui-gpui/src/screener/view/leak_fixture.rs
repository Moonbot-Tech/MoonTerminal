//! Select the same published market separately and folded across two accounts.

use super::*;
use crate::screener::{leak_fixture::Scene, prepared::Prepared};
use moon_core::market::{ScreenerRow, SharedScreenerRow};

impl ScreenerView {
    /// Vary the query and account amounts independently of the visible market facts.
    pub(in crate::screener) fn seed_coins(
        &mut self,
        scene: Scene,
        suffix: char,
        cx: &mut Context<Self>,
    ) {
        self.prepare_task = None;
        self.scope_prime = None;
        self.scope_marker = None;
        self.sessions_total = 2;
        self.picked_cores_away = false;
        self.has_displayed_rows = true;
        self.visible_cols = [
            "market",
            "exchange",
            "core",
            "ask",
            "pnl",
            "session_profit",
            "pos",
            "orders",
            "lev",
        ]
        .map(String::from)
        .into();
        self.companion.fits = true;
        if !matches!(scene, Scene::Single | Scene::Grouped | Scene::PerCore) {
            self.sessions_total = if scene == Scene::NoSessions { 0 } else { 2 };
            self.has_displayed_rows = scene != Scene::NoPublication;
            self.picked_cores_away = scene == Scene::Away;
            self.listed_waiting = scene == Scene::Collecting;
            if scene == Scene::Hidden {
                self.scope_marker = Some(ScopeMarker::new(
                    Some(moon_core::config::WorkspaceMode::Classic),
                    0,
                    2,
                ));
            }
            if scene == Scene::Preparing {
                self.scope_prime = Some((Vec::new(), Task::ready(())));
            }
            self.filter_matches.without_volume =
                matches!(scene, Scene::LowVolume | Scene::LowVenueVolume);
            self.floors = if matches!(scene, Scene::DifferentFloors | Scene::LowVenueVolume) {
                Spread::Differ(500.)
            } else {
                Spread::Same(500.)
            };
            self.coin_input
                .update(cx, |input, cx| input.sync_value(format!("QZ{suffix}"), cx));
            self.sync_preview(cx);
            return;
        }
        let venue = if scene == Scene::Single {
            CoreVenue::identify(3, "", None)
        } else {
            CoreVenue::identify(255, "", Some(&format!("EX_{suffix}")))
        };
        let market = Arc::new(ScreenerRow {
            provider: 1,
            market: "XALPHAUSDT".into(),
            coin: "XALPHA".into(),
            identity: "XALPHA".into(),
            ask: 54.25,
            vol_24h: 50e6,
            ..Default::default()
        });
        let cents = if suffix == 'A' { 0.21 } else { 0.22 };
        let row = |core| {
            Entry::single(
                SharedScreenerRow {
                    core,
                    market_data: market.clone(),
                    core_pnl: 71. + cents,
                    session: Some(72. + cents),
                    pos_size: 73. + cents,
                    orders: 13,
                    leverage_x: 7,
                    isolated: Some(true),
                },
                format!("C{core}_{suffix}").into(),
                entry_venue(&venue),
            )
        };
        let entries = if scene == Scene::Single {
            vec![row(1)]
        } else {
            vec![row(1), row(2)]
        };
        self.prepared = Arc::new(Prepared::new(entries, "ask", false));
        let n = self.prepared.cores.len();
        let grouped = scene == Scene::Grouped;
        let selection = self.prepared.select(
            &[Some(0), Some(1)][..n],
            &CoinQuery::new(""),
            &[0.; 2][..n],
            "ask",
            false,
            grouped,
        );
        self.grouped_scope = grouped;
        self.rows_per_core = scene == Scene::PerCore;
        self.rows = Rc::new(selection.rows);
        self.shown = selection.shown;
        self.total = selection.total;
        self.cores_shown = selection.cores_shown;
        self.sync_preview(cx);
    }
}
