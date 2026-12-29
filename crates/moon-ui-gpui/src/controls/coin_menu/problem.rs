//! Report the row that opened the menu even after the table publishes a new snapshot.

use super::{Backend, CoinMenuCtx, OrderSide, PanelCopy};
use moon_core::problem_report::input::{Order, OrderState, Origin, Side, Trade};
use moon_ui::{MoonMenuItem, MoonWindowExt as _};
use rust_i18n::t;

/// Capture public values only. A table points to the current leg, a chart names its own.
pub(super) fn item(
    ctx: &CoinMenuCtx,
    backend: &Backend,
    painted: Option<&moon_core::feed::OrderRow>,
    copy: Option<PanelCopy>,
) -> MoonMenuItem {
    let core = ctx.core;
    let coin = (!ctx.shown_coin().is_empty()).then(|| ctx.shown_coin().to_string());
    let strategy = ctx.strat_id;
    let detail = ctx.report.as_ref().map(|report| report.details);
    let task = ctx.order.map(moon_core::feed::OrderTarget::uid);
    let store = backend.session.store();
    let row = diagnostic_row(
        painted,
        task,
        &ctx.market,
        store.core(core).map(|d| d.orders.as_slice()),
    );
    let mut order = Order {
        chart_market: (ctx.origin == super::CoinMenuOrigin::ChartLine).then(|| ctx.market.clone()),
        copy,
        uid: core,
        coin: coin.clone(),
        strategy,
        ..Default::default()
    };
    let origin = if let Some(detail) = detail {
        order.copy = detail.copy.map(PanelCopy::Report);
        order.task = detail.task;
        order.side = detail
            .short
            .map(|short| if short { Side::Short } else { Side::Long });
        Origin::TradeRow(Trade {
            order,
            newrecid: detail.newrecid,
            report_uid: detail.report_uid,
            opened: detail.opened,
            closed: detail.closed,
            offset_secs: detail.offset_secs,
        })
    } else {
        order.task = row
            .map(|r| r.uid)
            .or(task)
            .and_then(|uid| i64::try_from(uid).ok());
        order_subject(order, ctx.side, ctx.short, row)
    };
    #[cfg(test)]
    crate::problem_report::work::tests::observe_menu(&origin);
    MoonMenuItem::with_key(
        "coin-report-problem",
        t!("problem_report.title").to_string(),
    )
    .on_click(move |_, window, cx| {
        window.close_context_menu(cx);
        crate::problem_report::report_object(origin.clone(), Some(core), coin.clone(), window, cx);
    })
}

/// A chart supplies a live leg. An Orders cell always supplies its own immutable publication.
pub(super) fn diagnostic_row<'a>(
    painted: Option<&'a moon_core::feed::OrderRow>,
    task: Option<u64>,
    market: &str,
    live: Option<&'a [moon_core::feed::OrderRow]>,
) -> Option<&'a moon_core::feed::OrderRow> {
    painted.or_else(|| {
        let uid = task?;
        live?.iter().find(|r| r.uid == uid && r.market == market)
    })
}

/// Own the entry phase and leg price before a later publication can replace this row.
pub(super) fn order_subject(
    mut order: Order,
    side: Option<OrderSide>,
    short: bool,
    row: Option<&moon_core::feed::OrderRow>,
) -> Origin {
    let state = row.and_then(OrderState::from_row);
    let side = side.or(match state {
        Some(OrderState::Entry {
            phase: "BuySet", ..
        }) => Some(OrderSide::Buy),
        Some(OrderState::Entry { .. } | OrderState::PositionOpen) => Some(OrderSide::Sell),
        _ => None,
    });
    let price = row
        .zip(side)
        .map(|(r, side)| match side {
            OrderSide::Buy => r.buy_price,
            OrderSide::Sell => r.sell_price,
        })
        .filter(|price| price.is_finite() && *price > 0.);
    order.side = side.map(|leg| match (leg, short) {
        (OrderSide::Buy, false) | (OrderSide::Sell, true) => Side::Buy,
        (OrderSide::Sell, false) | (OrderSide::Buy, true) => Side::Sell,
    });
    Origin::OrderRow {
        order,
        price,
        state,
    }
}
