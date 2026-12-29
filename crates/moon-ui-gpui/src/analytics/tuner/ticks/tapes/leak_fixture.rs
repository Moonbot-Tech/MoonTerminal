//! Exercise both set selectors, the inline name editor and the independent management grid.

use super::{
    AnalyticsView, TicksAxis,
    sets::Chosen,
    sets_panel::Naming,
    state::{Listed, tests::tape},
};
use moon_core::db::{backtest_sets::SetHead, tuner::ticks::tapes::TapeList};

impl AnalyticsView {
    /// Seed the published heads directly to avoid starting any tape operations.
    pub(in crate::analytics::tuner) fn seed_sets(
        &mut self,
        case: &str,
        suffix: char,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let tapes = &mut self.ticks[TicksAxis::Backtest].tapes;
        if case == "backtest" {
            let venue = format!("EX_{suffix}");
            let list = TapeList::unmarked(vec![tape(&venue, "XALPHA", 300_000)]);
            tapes.scope.insert(venue.into());
            tapes
                .listed
                .apply(Ok(Listed::new(list).over((None, 360_000))));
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
