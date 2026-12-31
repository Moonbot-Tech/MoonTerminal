//! Controls outside the workspace and placements temporarily hidden by the current view.

use std::collections::{BTreeMap, HashSet};

use super::super::sections::bars::{
    BarId, BarsSection, ControlKey, Item,
    controls::{
        ALL_CORES, BALANCE, GATHER, GEAR, MARKET, OWN_TRADE, STRATEGY, TRADE_MODE, catalog, home,
    },
};

pub use super::super::sections::bars::RowState;

/// These facts follow a face when the editor moves it away from its original row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowFacts {
    pub auto_overview: bool,
    pub detached_charts: bool,
    pub has_size_core: bool,
    pub has_trade_mode: bool,
    pub has_market: bool,
}

/// Disabled hosts return an existing placement. A missing key has no placement to move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spare<'a> {
    RowOff(&'a Item),
    Missing(ControlKey),
}

/// Group titles are localized by the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    OneCore,
    OverviewOnly,
    NoDetachedCharts,
    NoSizeCore,
    CoreData,
    ChartBehindTab,
    DetectsBehindTab,
    PanelBehindTab,
}

/// Both lists borrow the same placements as the workspace, never synthetic duplicates.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Inventory<'a> {
    pub outside: Vec<Spare<'a>>,
    pub unseen: BTreeMap<Reason, Vec<&'a Item>>,
}

/// A chart can supply order values in Overview without exposing its private settings switch.
pub fn unavailable(key: &str, facts: WindowFacts) -> Option<Reason> {
    match key {
        MARKET | TRADE_MODE | GEAR | BALANCE | STRATEGY | OWN_TRADE if facts.auto_overview => {
            Some(Reason::OneCore)
        }
        MARKET if !facts.has_market => Some(Reason::CoreData),
        TRADE_MODE if !facts.has_trade_mode => Some(Reason::CoreData),
        ALL_CORES if !facts.auto_overview => Some(Reason::OverviewOnly),
        GATHER if !facts.detached_charts => Some(Reason::NoDetachedCharts),
        OWN_TRADE if !facts.has_size_core => Some(Reason::NoSizeCore),
        _ => None,
    }
}

/// Classify each place once. A covered tab hides all its members for the same reason.
pub fn list<'a>(
    section: &'a BarsSection,
    facts: WindowFacts,
    state: &dyn Fn(&BarId) -> RowState,
) -> Inventory<'a> {
    let mut result = Inventory::default();
    let mut placed = HashSet::new();
    for (row, items) in &section.0 {
        let covered = match row {
            BarId::Header | BarId::Trading => None,
            BarId::Chart => Some(Reason::ChartBehindTab),
            BarId::Detects => Some(Reason::DetectsBehindTab),
            BarId::Panel(_) => Some(Reason::PanelBehindTab),
        };
        let status = row.state(state);
        for item in items {
            if item.library_id().is_none() && home(item.key()).is_none() {
                continue;
            }
            placed.insert(item.key());
            if item.count() == Some(0) {
                result.outside.push(Spare::RowOff(item));
                continue;
            }
            let reason = match status {
                RowState::Off => {
                    result.outside.push(Spare::RowOff(item));
                    continue;
                }
                RowState::BehindTab => covered,
                RowState::Shown => unavailable(item.key(), facts),
            };
            if let Some(reason) = reason {
                result.unseen.entry(reason).or_default().push(item);
            }
        }
    }
    result.outside.extend(
        catalog()
            .filter(|key| !placed.contains(key))
            .map(Spare::Missing),
    );
    result
}

#[cfg(test)]
mod tests;
