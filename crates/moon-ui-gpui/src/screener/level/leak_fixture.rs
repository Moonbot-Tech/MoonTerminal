//! Retained Levels grid with a wire caption in the selector and the cell.

use super::*;
use crate::screener::leak_fixture::Scene;

impl LevelView {
    /// Install a ranked coin without a live market or a history request.
    pub(in crate::screener) fn seed_levels(
        &mut self,
        scene: Scene,
        suffix: char,
        cx: &mut Context<Self>,
    ) {
        self.rank_task = None;
        self.pulse_task = None;
        self.exchanges.clear();
        if scene == Scene::NoExchanges {
            return;
        }
        let venue = moon_core::venue::CoreVenue::identify(255, "", Some(&format!("EX_{suffix}")));
        let key = exchange_key(venue.id);
        self.prefs.exchange = Some(key.clone());
        self.exchanges.push(Exchange {
            id: venue.id,
            key,
            label: crate::controls::venue_label(&venue).into(),
            private: crate::problem_report::covers::private_venue(&venue),
            brand: None,
            providers: Vec::new(),
        });
        if scene == Scene::Scanning {
            self.ranked = false;
            self.progress = Some((1, 2));
            return;
        }
        self.ranked = true;
        if matches!(scene, Scene::NoMatches | Scene::NoPickingRows) {
            if scene == Scene::NoPickingRows {
                self.rows.clear();
            }
            return;
        }
        self.prefs.tf = prefs::CellTf::One(TfId::M5);
        let offer = Offer {
            id: MarketId::new(venue.id, "XALPHA".into()),
            core: 1,
            coin: "XALPHA".into(),
            identity: "XALPHA".into(),
            volume: 50e6,
            range_24h: 4.,
            range_1h: 2.,
            price: Some(106.),
        };
        if scene != Scene::Levels {
            use moon_chart::auto_figures::scan::Sought;
            self.prefs.event = Some(if scene == Scene::NoSqueeze {
                Sought::Squeeze
            } else {
                Sought::Breakout
            });
            if matches!(scene, Scene::NoSqueeze | Scene::NoBreakout) {
                self.rows.clear();
            }
            let near = select::Near {
                judged: scene == Scene::NoEvent,
                ..Default::default()
            };
            self.ranking = Ranking::new(
                vec![offer.clone()],
                [(offer.id, near)].into(),
                self.prefs.sort,
                true,
            );
            return;
        }
        self.ranking = Ranking::new(vec![offer], Default::default(), self.prefs.sort, false);
        self.fill(true, cx);
        self.cells[0].update(cx, |cell, cx| cell.named_levels(suffix, cx));
    }
}
