//! Read the same account, order and market snapshots as the corresponding panels.

use moon_core::config::presets::library::{CoinPeriod, Figure, ReportMetric, Tile};
use moon_core::config::presets::sections::blocks::TableCores;
use moon_core::config::{LabelWindow, TotalMode, WorkspaceMode};
use moon_core::db::QuoteCurrency;
use moon_core::feed::{ConnStatus, order_math};
use moon_core::session::{CoreId, balances::core_total_mode};

use super::report::ReportKey;
use super::{Gap, Number, Unit};
use crate::Backend;
use crate::panels::assets::balances::selected_balances;
use crate::panels::common::table_scope::narrow_selection;
use crate::panels::report::columns::resolve_market;
use crate::workspace::{EffectiveCoreScope, RetainedCoreScope};

/// A Report key can be scheduled after releasing the backend borrow. Other values are ready now.
#[derive(Debug)]
pub(crate) enum Reading {
    Report(Box<ReportKey>, ReportMetric),
    Live(Live),
}

/// Only two kinds of figures support a sampled line. Connection epochs break stale continuity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Source {
    Orders(Vec<(CoreId, u64)>),
    Market {
        core: CoreId,
        market: String,
        epoch: u64,
    },
}

/// A coin value states which core and market supplied its measurement, including for All.
#[derive(Debug)]
pub(crate) struct Live {
    pub number: Number,
    /// Only these core names may appear beside the measured value.
    pub contributors: Vec<CoreId>,
    /// Number of scoped cores whose measurement supplied the result.
    pub answered: usize,
    /// Expected contributors, including unavailable cores but excluding deliberate opt-outs.
    pub selected: usize,
    pub source: Option<Source>,
}

/// Follow the same order-table publication as Orders without walking any rows on an idle tick.
pub(super) fn order_revisions(b: &Backend, group: &str, tile: &Tile) -> Vec<(CoreId, u64)> {
    if tile.figure != Figure::OpenPnl {
        return Vec::new();
    }
    let store = b.session.store();
    scope(b, group, tile)
        .ids()
        .iter()
        .filter_map(|&id| {
            let core = store.core(id)?;
            (core.orders_confirmed && core.status == ConnStatus::Ready)
                .then_some((id, core.orders_table_rev))
        })
        .collect()
}

/// Keep publication checks and live measurements inside the same workspace boundary.
fn scope(b: &Backend, group: &str, tile: &Tile) -> EffectiveCoreScope {
    let universe = b.effective_workspace_scope(group, RetainedCoreScope::All);
    narrow_selection(b, group, &tile.cores, universe)
}

/// A parked AUTO selection must not narrow a Classic request.
pub(super) fn picked(b: &Backend, group: &str) -> Option<CoreId> {
    (b.workspace_mode(group) == WorkspaceMode::AutoTrading)
        .then(|| b.valid_auto_workspace_core(group))
        .flatten()
}

/// Keep missing explicit members in the denominator unless the rail intentionally narrowed it.
/// Only balance sums follow the owner's total exclusions.
pub(super) fn selected(b: &Backend, group: &str, tile: &Tile, scoped: &[CoreId]) -> usize {
    let expected = match &tile.cores {
        TableCores::Uids(ids) if picked(b, group).is_none() => ids.as_slice(),
        _ => scoped,
    };
    if matches!(tile.figure, Figure::FreeBalance | Figure::TotalBalance) {
        expected
            .iter()
            .filter(|&&id| included_in_total(b, id))
            .count()
    } else {
        expected.len()
    }
}

/// Apply the same balance policy to the denominator and the contributing names.
fn included_in_total(b: &Backend, id: CoreId) -> bool {
    core_total_mode(&b.config.servers, id) != TotalMode::Exclude
}

/// Resolve money only after narrowing to the displayed cores. A historical Report also
/// knows about configured cores that have no session, so it resolves its own universe.
pub(crate) fn resolve(b: &Backend, group: &str, tile: &Tile, now: i64) -> Result<Reading, Gap> {
    if let Figure::Report { metric, period } = &tile.figure {
        let key = ReportKey::resolve(b, group, &tile.cores, *period, now)?;
        return Ok(Reading::Report(Box::new(key), *metric));
    }
    let scope = scope(b, group, tile);
    let ids = scope.ids();
    if ids.is_empty() {
        return Err(Gap::NoCore);
    }

    let store = b.session.store();
    let ready = || {
        ids.iter().copied().filter(|&id| {
            store
                .core(id)
                .is_some_and(|core| core.status == ConnStatus::Ready)
        })
    };
    let mut contributors: Vec<_> = ready().collect();
    let count = contributors.len();
    if count == 0 {
        return Err(Gap::Offline);
    }
    let selected = selected(b, group, tile, ids);
    let mut source = None;
    let number = match &tile.figure {
        Figure::ConnectedCores => Number::new(count as f64, Unit::Count)?,
        Figure::ExchangePing => {
            let mut sum = 0.;
            contributors.retain(|&id| {
                let Some(ms) = store
                    .core(id)
                    .and_then(|core| core.live_sys().order_api_latency_ms)
                else {
                    return false;
                };
                sum += f64::from(ms);
                true
            });
            if contributors.is_empty() {
                return Err(Gap::NoPing);
            }
            Number::new(sum / contributors.len() as f64, Unit::Milliseconds)?
        }
        Figure::FreeBalance | Figure::TotalBalance => {
            contributors.retain(|&id| included_in_total(b, id));
            balance(b, ids, matches!(tile.figure, Figure::FreeBalance))?
        }
        Figure::OpenOrders | Figure::OpenPnl => {
            let pnl = matches!(tile.figure, Figure::OpenPnl);
            let live = orders(b, contributors, selected, pnl)?;
            return Ok(Reading::Live(live));
        }
        Figure::CoinChange { coin, period } => {
            let active = b.active_trade_core(group);
            let (id, market) = coin_market(ready(), active, |id| resolve_market(b, id, coin))?;
            let window = match period {
                CoinPeriod::Hour1 => LabelWindow::H1,
                CoinPeriod::Hours3 => LabelWindow::H3,
                CoinPeriod::Hours24 => LabelWindow::H24,
            };
            let change = b
                .session
                .market_source()
                .signed_price_change(id, &market, window)
                .ok_or(Gap::NoHistory)?;
            let epoch = store.core(id).ok_or(Gap::Offline)?.conn_epoch;
            contributors = vec![id];
            source = Some(Source::Market {
                core: id,
                market,
                epoch,
            });
            Number::new(change, Unit::Percent)?
        }
        Figure::Report { .. } => unreachable!("Report keys are resolved before live measurements"),
    };
    Ok(Reading::Live(Live {
        number,
        source,
        answered: contributors.len(),
        contributors,
        selected,
    }))
}

/// An incomplete account sum needs the explanation in place of the unavailable amount.
fn balance(b: &Backend, ids: &[CoreId], free: bool) -> Result<Number, Gap> {
    let accounts = selected_balances(b, ids).ok_or(Gap::NoCore)?;
    if accounts.unpriced != 0 {
        return Err(Gap::Unpriced);
    }
    if accounts.awaiting != 0 {
        return Err(Gap::Awaiting);
    }
    if accounts.stale != 0 {
        return Err(Gap::Stale);
    }
    let value = if free { accounts.free } else { accounts.total };
    Number::new(
        value.ok_or(Gap::Excluded)?,
        Unit::Money(QuoteCurrency::usdt()),
    )
}

/// Count the Orders panel's default real rows. Unfilled orders count, but have no position
/// to mark. Preserve native quote units and never add amounts in different currencies.
fn orders(
    b: &Backend,
    mut contributors: Vec<CoreId>,
    selected: usize,
    pnl: bool,
) -> Result<Live, Gap> {
    let store = b.session.store();
    let mut epochs = Vec::new();
    let mut count = 0usize;
    let mut currency = None;
    let mut total = 0.;
    contributors.retain(|&id| store.core(id).is_some_and(|core| core.orders_confirmed));
    let answered = contributors.len();
    for &id in &contributors {
        let core = store.core(id).ok_or(Gap::Awaiting)?;
        if pnl {
            epochs.push((id, core.conn_epoch));
        }
        for order in core.orders.iter().filter(|row| !row.emulator) {
            count += 1;
            if !pnl || (!order.filled && order.fill_pct == 0.) {
                continue;
            }
            let quote = QuoteCurrency::from_ticker(&order.quote).ok_or(Gap::Unpriced)?;
            if *currency.get_or_insert(quote) != quote {
                return Err(Gap::Unpriced);
            }
            total += order_math::order_pnl(order).ok_or(Gap::Unpriced)?;
        }
    }
    if answered == 0 {
        return Err(Gap::Awaiting);
    }
    if pnl {
        // Renaming a core changes panel order, not the set of sampled positions.
        epochs.sort_unstable();
        let absent = if answered < selected {
            Gap::PartialOrders { answered, selected }
        } else {
            Gap::NoOrders
        };
        Ok(Live {
            contributors,
            answered,
            selected,
            number: Number::new(total, Unit::Money(currency.ok_or(absent)?))?,
            source: Some(Source::Orders(epochs)),
        })
    } else {
        Ok(Live {
            contributors,
            answered,
            selected,
            number: Number::new(count as f64, Unit::Count)?,
            source: None,
        })
    }
}

/// Pick one market in scope, never an average of quotes on different exchanges. Missing
/// history on that market cannot silently replace the chosen venue with a different one.
fn coin_market(
    ready: impl Iterator<Item = CoreId> + Clone,
    active: Option<CoreId>,
    mut market: impl FnMut(CoreId) -> Option<String>,
) -> Result<(CoreId, String), Gap> {
    let first = active.filter(|&active| ready.clone().any(|id| id == active));
    first
        .into_iter()
        .chain(ready.filter(|&id| Some(id) != first))
        .find_map(|id| market(id).map(|name| (id, name)))
        .ok_or(Gap::NoMarket)
}

#[cfg(test)]
mod tests;
