//! Figure-specific controls. History belongs either to a Report period or to a live sample.

use moon_core::config::presets::{
    library::{CoinPeriod, Figure, LibraryId, ReportMetric, Tile, TilePeriod, TileView},
    sections::blocks::CoinRef,
};
use rust_i18n::t;

use super::super::{coin, tables};
use super::{Form, caption, edit_tile};
use crate::panels::tile::{Face, labels};

/// Changing a Report metric keeps its period. A coin choice always stores a specific market.
fn figures(current: &Figure) -> Vec<(Figure, String)> {
    let report = |metric| Figure::Report {
        metric,
        period: match current {
            Figure::Report { period, .. } => *period,
            _ => TilePeriod::Today,
        },
    };
    let coin = match current {
        Figure::CoinChange { .. } => current.clone(),
        _ => Figure::CoinChange {
            coin: "SOL".into(),
            period: CoinPeriod::Hours24,
        },
    };
    [
        report(ReportMetric::Profit),
        report(ReportMetric::Deals),
        report(ReportMetric::WinRate),
        report(ReportMetric::ProfitFactor),
        report(ReportMetric::AverageOrder),
        Figure::FreeBalance,
        Figure::TotalBalance,
        Figure::OpenOrders,
        Figure::OpenPnl,
        coin,
        Figure::ConnectedCores,
        Figure::ExchangePing,
    ]
    .into_iter()
    .map(|figure| {
        let label = labels::figure(&figure);
        (figure, label)
    })
    .collect()
}

/// Reuse the tile's exact reader and the table's existing independent selection control.
pub(super) fn fields(form: &mut Form<'_>, id: LibraryId, tile: &Tile) {
    let line = tile.view == TileView::NumberAndLine;
    let face = Face {
        id: "own-tile-preview".into(),
        tile: tile.clone(),
        backend: form.editor.backend.clone(),
        group: form.editor.group.clone(),
        card: None,
    };
    super::preview(
        form,
        "editor-tile-preview",
        216.,
        if line { 100. } else { 78. },
        face,
    );

    caption(
        form,
        id,
        t!("editor.title").to_string(),
        tile.title.clone(),
        labels::figure(&tile.figure),
    );
    form.choice(
        "figure",
        t!("editor.figure").to_string(),
        tile.figure.clone(),
        figures(&tile.figure),
        |e, n, figure, cx| edit_tile(e, n, |t| t.figure = figure, cx),
    );
    if let Figure::CoinChange {
        coin: market,
        period,
    } = &tile.figure
    {
        coin::field(form, CoinRef::Fixed(market.clone()), |e, n, choice, cx| {
            edit_tile(
                e,
                n,
                |t| {
                    if let CoinRef::Fixed(market) = choice
                        && let Figure::CoinChange { coin, .. } = &mut t.figure
                    {
                        *coin = market;
                    }
                },
                cx,
            )
        });
        form.choice(
            "interval",
            t!("editor.span").to_string(),
            *period,
            [CoinPeriod::Hour1, CoinPeriod::Hours3, CoinPeriod::Hours24]
                .into_iter()
                .map(|p| (p, labels::interval(p)))
                .collect(),
            |e, n, next, cx| {
                edit_tile(
                    e,
                    n,
                    |t| {
                        if let Figure::CoinChange { period, .. } = &mut t.figure {
                            *period = next;
                        }
                    },
                    cx,
                )
            },
        );
    }
    // A symbol can be quoted by several cores. Keep the chosen source editable after a
    // figure change, including when a previously pinned core is outside the current rail.
    tables::cores(form, tile.cores.clone());
    if let Figure::Report { period, .. } = tile.figure {
        form.choice(
            "tile-period",
            t!("chart_labels.menu.period").to_string(),
            period,
            [
                TilePeriod::Today,
                TilePeriod::Yesterday,
                TilePeriod::Days7,
                TilePeriod::CurWeek,
                TilePeriod::Days30,
                TilePeriod::CurMonth,
                TilePeriod::Days365,
            ]
            .into_iter()
            .map(|p| (p, labels::period(p)))
            .collect(),
            |e, n, next, cx| {
                edit_tile(
                    e,
                    n,
                    |t| {
                        if let Figure::Report { period, .. } = &mut t.figure {
                            *period = next;
                        }
                    },
                    cx,
                )
            },
        );
    }
    if matches!(
        tile.figure,
        Figure::Report { .. } | Figure::CoinChange { .. } | Figure::OpenPnl
    ) {
        form.choice(
            "tile-view",
            t!("editor.view").to_string(),
            tile.view,
            vec![
                (TileView::Number, t!("editor.number").to_string()),
                (TileView::NumberAndLine, t!("editor.line").to_string()),
            ],
            |e, n, next, cx| edit_tile(e, n, |t| t.view = next, cx),
        );
    }
}
