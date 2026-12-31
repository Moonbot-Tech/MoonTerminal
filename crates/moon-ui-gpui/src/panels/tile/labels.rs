//! Figure names and scope captions shared by the picker, cards, dock tabs and inspector.

use moon_core::config::presets::{
    library::{CoinPeriod, Figure, ReportMetric, Tile, TilePeriod, clean_caption},
    sections::blocks::TableCores,
};
use rust_i18n::t;

use super::{
    Gap,
    live::{Reading, picked, selected},
};
use crate::{Backend, display_text::flatten_lines};

/// A custom title replaces the metric name on every linked placement.
pub(crate) fn title(tile: &Tile) -> String {
    tile.title
        .as_deref()
        .and_then(clean_caption)
        .as_deref()
        .map(flatten_lines)
        .unwrap_or_else(|| figure(&tile.figure))
}

/// Keep these choices in the same words as the corresponding Report and toolbar controls.
pub(crate) fn figure(value: &Figure) -> String {
    match value {
        Figure::Report { metric, .. } => match metric {
            ReportMetric::Profit => t!("profit_monitor.column.profit"),
            ReportMetric::Deals => t!("profit_monitor.column.trades"),
            ReportMetric::WinRate => t!("profit_monitor.column.win_rate"),
            ReportMetric::ProfitFactor => t!("editor.tile.pf"),
            ReportMetric::AverageOrder => t!("telegram.report_average"),
        },
        Figure::FreeBalance => t!("editor.tile.free"),
        Figure::TotalBalance => t!("editor.tile.total"),
        Figure::OpenOrders => t!("conn.tip.orders"),
        Figure::OpenPnl => t!("editor.tile.pnl"),
        Figure::CoinChange { .. } => t!("editor.tile.coin"),
        Figure::ConnectedCores => t!("editor.tile.ready"),
        Figure::ExchangePing => t!("editor.tile.ping"),
    }
    .to_string()
}

/// Rolling days differ from the current calendar week and month.
pub(crate) fn period(value: TilePeriod) -> String {
    match value {
        TilePeriod::Today => t!("report.period.today"),
        TilePeriod::Yesterday => t!("report.period.yesterday"),
        TilePeriod::CurWeek => t!("report.period.cur_week"),
        TilePeriod::CurMonth => t!("report.period.cur_month"),
        TilePeriod::Days7 => t!("report.period.week"),
        TilePeriod::Days30 => t!("report.period.month"),
        TilePeriod::Days365 => t!("report.period.year"),
    }
    .to_string()
}

/// Only time spans that the market source can actually answer are offered.
pub(crate) fn interval(value: CoinPeriod) -> String {
    match value {
        CoinPeriod::Hour1 => t!("dock.coins.d1h"),
        CoinPeriod::Hours3 => t!("dock.coins.d3h"),
        CoinPeriod::Hours24 => t!("dock.coins.d24h"),
    }
    .to_string()
}

/// Sessions can be absent while the history of a configured server is still readable.
pub(crate) fn core(b: &Backend, id: u64) -> String {
    b.config
        .servers
        .iter()
        .find(|s| s.uid == id)
        .map(|s| flatten_lines(&s.name))
        .or_else(|| {
            b.session
                .sessions()
                .iter()
                .find(|s| s.id == id)
                .map(|s| flatten_lines(&s.name))
        })
        .unwrap_or_else(|| t!("tables.no_core").to_string())
}

/// Use the actual contributors on success and the requested scope only to explain a miss.
pub(super) fn scope(
    b: &Backend,
    group: &str,
    tile: &Tile,
    reading: &Result<Reading, Gap>,
) -> String {
    let measured = match reading {
        Ok(Reading::Report(key, _)) => {
            let ids = &key.selection.filter.core_uids;
            Some((ids.as_slice(), ids.len(), selected(b, group, tile, ids)))
        }
        Ok(Reading::Live(live)) => {
            Some((live.contributors.as_slice(), live.answered, live.selected))
        }
        Err(_) => None,
    };
    let names = |ids: &[u64]| {
        ids.iter()
            .map(|&id| core(b, id))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut partial = None;
    if let Some((ids, answered, selected)) = measured {
        if answered < selected {
            partial = Some(
                t!(
                    "editor.tile.partial",
                    answered = answered,
                    selected = selected
                )
                .to_string(),
            );
        }
        if partial.is_some() || !matches!(tile.cores, TableCores::All) {
            let choice = names(ids);
            return with_period(
                tile,
                partial.map_or_else(|| choice.clone(), |warning| format!("{warning} · {choice}")),
            );
        }
    }
    let choice = match &tile.cores {
        TableCores::All => picked(b, group)
            .map(|id| core(b, id))
            .unwrap_or_else(|| t!("orders.all_cores").to_string()),
        TableCores::Active => b
            .active_trade_core(group)
            .map(|id| core(b, id))
            .unwrap_or_else(|| t!("dock.twin.active_core").to_string()),
        TableCores::Uids(ids) => match picked(b, group).filter(|id| ids.contains(id)) {
            Some(id) => core(b, id),
            None => names(ids),
        },
    };
    with_period(tile, choice)
}

/// A number and its description always use the same period.
fn with_period(tile: &Tile, choice: String) -> String {
    match &tile.figure {
        Figure::Report { period: span, .. } => format!("{choice} · {}", period(*span)),
        Figure::CoinChange { coin, period } => {
            format!("{} · {} · {choice}", flatten_lines(coin), interval(*period))
        }
        _ => choice,
    }
}

/// An empty workspace has no contributors to name. A selection that excludes the
/// active core is different and keeps its requested scope beside the warning.
pub(super) fn gap(reason: Gap, b: &Backend, group: &str, tile: &Tile, detail: &str) -> String {
    let warning = match reason {
        Gap::NoCore
            if picked(b, group).is_some_and(|id| match &tile.cores {
                TableCores::Uids(ids) => !ids.contains(&id),
                TableCores::Active => b.active_trade_core(group).is_some_and(|uid| uid != id),
                TableCores::All => false,
            }) =>
        {
            t!("tables.outside_scope")
        }
        Gap::NoCore => {
            let empty = t!("tables.no_core");
            return match &tile.figure {
                Figure::Report { period: span, .. } => format!("{empty} · {}", period(*span)),
                Figure::CoinChange { period, .. } => format!("{empty} · {}", interval(*period)),
                _ => empty.to_string(),
            };
        }
        Gap::Offline => t!("own_button.offline"),
        Gap::Awaiting => t!("editor.tile.awaiting"),
        Gap::Stale => t!("editor.tile.stale"),
        Gap::Excluded => t!("editor.tile.excluded"),
        Gap::Unpriced => t!("assets.balance_unpriced"),
        Gap::NoTrades => t!("analytics.coins.no_trades"),
        Gap::NoOrders => t!("exchange_books.no_orders"),
        Gap::PartialOrders { answered, selected } => t!(
            "editor.tile.partial",
            answered = answered,
            selected = selected
        ),
        Gap::NoLosses => t!("editor.tile.losses"),
        Gap::NoMarket => t!("editor.tile.market"),
        Gap::NoHistory => t!("editor.tile.history"),
        Gap::NoPing => t!("editor.tile.latency"),
        Gap::Incomplete => t!("editor.tile.incomplete"),
        Gap::InvalidPeriod => t!("editor.tile.period_error"),
    };
    format!("{warning} · {detail}")
}
