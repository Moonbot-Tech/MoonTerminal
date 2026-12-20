//! Workspace and raw instrument eligibility for the exchange book columns.

#![cfg_attr(not(test), allow(dead_code))] // Consumed by the panel adapter in the next batch.

use moon_core::session::CoreId;

/// Spot and futures on the same exchange have independent order books.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct VenueKey {
    pub(crate) exchange: String,
    pub(crate) spot: bool,
}

/// The chart supplies the reference instrument and already shows its own venue.
#[derive(Clone, Debug)]
pub(crate) struct ChartMarket {
    pub(crate) core: CoreId,
    pub(crate) venue: VenueKey,
    pub(crate) coin: String,
    pub(crate) quote: String,
}

/// A candidate found by the caller, retaining the raw tokens for exact comparison.
#[derive(Clone, Debug)]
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
    pub(crate) workspace_allowed: bool,
    pub(crate) listing: Listing,
    pub(crate) size_usdt: Option<f64>,
}

/// Why a candidate cannot share the chart's price grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Exclusion {
    Workspace,
    Quote,
    Scale,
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

/// The single-core prompt depends on configuration, so outages do not hide existing columns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PanelState {
    Columns,
    OneCore,
    AllOnChartMarket,
    NoneFit { excluded: Vec<(String, Exclusion)> },
}

/// Keep unresolved and unlisted venues, rejecting identity matches with different raw contracts.
fn eligible_market<'a>(
    chart: &ChartMarket,
    facts: &'a CoreFacts,
) -> Result<Option<&'a str>, Exclusion> {
    if !facts.workspace_allowed {
        return Err(Exclusion::Workspace);
    }
    match &facts.listing {
        Listing::Loading | Listing::NotListed => Ok(None),
        Listing::Listed { coin, .. } if coin != &chart.coin => Err(Exclusion::Scale),
        Listing::Listed { quote, .. } if quote != &chart.quote => Err(Exclusion::Quote),
        Listing::Listed { market, .. } => Ok(Some(market)),
    }
}

/// Group by first eligible rank, keeping disconnected cores in their original picker slots.
pub(crate) fn build_columns(
    chart: &ChartMarket,
    cores: &[CoreFacts],
) -> (Vec<ColumnSpec>, PanelState) {
    let chart_only = matches!(cores, [only] if only.core == chart.core);
    let mut others: Vec<_> = cores
        .iter()
        .filter(|c| c.core != chart.core && c.venue != chart.venue)
        .collect();
    others.sort_by_key(|c| c.order);

    let mut columns: Vec<ColumnSpec> = Vec::new();
    let mut excluded = Vec::new();
    for facts in others {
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

    let state = if chart_only {
        PanelState::OneCore
    } else if !columns.is_empty() {
        PanelState::Columns
    } else if excluded.is_empty() {
        PanelState::AllOnChartMarket
    } else {
        PanelState::NoneFit { excluded }
    };
    (columns, state)
}

#[cfg(test)]
mod tests;
