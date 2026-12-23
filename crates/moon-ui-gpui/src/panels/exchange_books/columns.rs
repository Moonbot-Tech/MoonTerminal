//! Workspace and raw instrument eligibility for the exchange book columns.

use std::collections::HashSet;

use moon_core::session::CoreId;

use super::access::CoreAccess;
pub(crate) use moon_core::config::layout::VenueKey;

/// The chart supplies the reference instrument.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ChartMarket {
    pub(crate) core: CoreId,
    pub(crate) venue: VenueKey,
    pub(crate) coin: String,
    pub(crate) quote: String,
}

/// A candidate found by the caller, retaining the raw tokens for exact comparison.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Listing {
    Loading,
    Listed {
        market: String,
        coin: String,
        quote: String,
    },
    NotListed,
}

/// Input snapshot in which order is the user's core rank and size is the effective override.
#[derive(Clone, Debug)]
pub(crate) struct CoreFacts {
    pub(crate) core: CoreId,
    pub(crate) name: String,
    pub(crate) order: usize,
    pub(crate) venue: VenueKey,
    pub(crate) connected: bool,
    pub(crate) access: CoreAccess,
    pub(crate) listing: Listing,
    pub(crate) size_usdt: Option<f64>,
}

/// Why a candidate cannot share the chart's price grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Exclusion {
    Workspace,
    Quote,
    Scale,
    Instrument,
}

/// The first eligible core is the default selection. An absent market keeps a placeholder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ColumnSpec {
    pub(crate) venue: VenueKey,
    pub(crate) cores: Vec<CoreId>,
    pub(crate) market: Option<String>,
    /// No listing is known and at least one eligible catalog is still arriving.
    pub(crate) loading: bool,
}

impl ColumnSpec {
    /// A venue whose complete catalogs all lack the coin has no column to show.
    fn live(&self) -> bool {
        self.loading || self.market.is_some()
    }
}

/// The single-core prompt depends on configuration, so outages do not hide existing columns.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum PanelState {
    #[default]
    NoChart,
    Loading,
    Columns,
    AllOff,
    Nowhere,
    OneCore,
    AllAtCharts,
    HiddenByMode,
    NoneFit {
        excluded: Vec<(String, Exclusion)>,
    },
}

impl PanelState {
    /// Keep the call to action and the destination of its click in sync.
    pub(super) fn offers_chooser(&self) -> bool {
        matches!(self, Self::AllOff | Self::HiddenByMode)
    }
}

/// Only an extra numeric prefix denotes a scale difference, in either chart direction.
pub(super) fn different_coin(coin: &str, chart: &str) -> Exclusion {
    let prefix = coin
        .strip_suffix(chart)
        .or_else(|| chart.strip_suffix(coin));
    if prefix.is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())) {
        Exclusion::Scale
    } else {
        Exclusion::Instrument
    }
}

/// Keep unresolved and unlisted venues, rejecting identity matches with different raw contracts.
pub(super) fn eligible_market<'a>(
    chart: &ChartMarket,
    facts: &'a CoreFacts,
) -> Result<Option<&'a str>, Exclusion> {
    if facts.access == CoreAccess::None {
        return Err(Exclusion::Workspace);
    }
    match &facts.listing {
        Listing::Loading | Listing::NotListed => Ok(None),
        Listing::Listed { coin, .. } if coin != &chart.coin => {
            Err(different_coin(coin, &chart.coin))
        }
        Listing::Listed { quote, .. } if quote != &chart.quote => Err(Exclusion::Quote),
        Listing::Listed { market, .. } => Ok(Some(market)),
    }
}

/// Tradable cores own their venues. View-only cores fill just the venues left without a column,
/// so the two kinds never share a picker. `at_charts` are the venues whose book of this coin is
/// already drawn beside a chart of the window.
pub(crate) fn build_columns(
    chart: &ChartMarket,
    cores: &[CoreFacts],
    at_charts: &HashSet<VenueKey>,
) -> (Vec<ColumnSpec>, PanelState) {
    let chart_only = matches!(cores, [only] if only.core == chart.core);
    let mut others: Vec<_> = cores
        .iter()
        .filter(|c| !at_charts.contains(&c.venue))
        .collect();
    others.sort_by_key(|c| c.order);

    let (viewed, own): (Vec<_>, Vec<_>) = others
        .into_iter()
        .partition(|c| c.access == CoreAccess::View);
    let (mut columns, mut excluded) = group_venues(chart, own);
    let (viewed, unfit) = group_venues(chart, viewed);
    excluded.extend(unfit);
    for view in viewed {
        match columns.iter_mut().find(|c| c.venue == view.venue) {
            None => columns.push(view),
            Some(blank) if !blank.live() && view.live() => *blank = view,
            Some(_) => {}
        }
    }

    let state = if columns.iter().any(ColumnSpec::live) {
        PanelState::Columns
    } else if chart_only {
        PanelState::OneCore
    } else if columns.is_empty()
        && beside_other_charts(chart, at_charts)
        && excluded.iter().all(|(_, why)| *why == Exclusion::Workspace)
    {
        // Cores outside this workspace are no exchanges of this window.
        PanelState::AllAtCharts
    } else if !excluded.is_empty() {
        PanelState::NoneFit { excluded }
    } else if !columns.is_empty() {
        PanelState::Nowhere
    } else {
        PanelState::AllAtCharts
    };
    (columns, state)
}

/// Whether a chart on another venue than the main one draws its book of this coin too.
pub(super) fn beside_other_charts(chart: &ChartMarket, at_charts: &HashSet<VenueKey>) -> bool {
    at_charts.iter().any(|venue| *venue != chart.venue)
}

/// Group by first eligible rank, keeping disconnected cores in their original picker slots.
fn group_venues(
    chart: &ChartMarket,
    cores: Vec<&CoreFacts>,
) -> (Vec<ColumnSpec>, Vec<(String, Exclusion)>) {
    let mut columns: Vec<ColumnSpec> = Vec::new();
    let mut excluded = Vec::new();
    for facts in cores {
        let market = match eligible_market(chart, facts) {
            Ok(market) => market,
            Err(reason) => {
                excluded.push((facts.name.clone(), reason));
                continue;
            }
        };
        let loading = matches!(facts.listing, Listing::Loading);
        if let Some(column) = columns.iter_mut().find(|c| c.venue == facts.venue) {
            column.cores.push(facts.core);
            if column.market.is_none() {
                column.market = market.map(str::to_owned);
                column.loading = column.market.is_none() && (column.loading || loading);
            }
        } else {
            columns.push(ColumnSpec {
                venue: facts.venue.clone(),
                cores: vec![facts.core],
                market: market.map(str::to_owned),
                loading,
            });
        }
    }
    (columns, excluded)
}

#[cfg(test)]
mod tests;
