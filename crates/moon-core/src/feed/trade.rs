//! Core manual trading: placing, moving, and canceling orders.
//! Translates domain trading `CoreCmd`s into high-level moonproto handles
//! (`client.trade()` / `client.orders()`). Some `MoonOrders` mutations update the local
//! `Orders` model before sending (including replace throttling and send-if-changed). New,
//! join, split, close, and sell operations are queued or sent without inserting them into
//! the local model; this layer only invokes the handle.
//!
//! moonproto is the API source of truth: `MoonTrade::new_order` (TNewOrderCommand, CmdId=3),
//! `MoonTrade::new_pending_order`,
//! `MoonOrders::move_order` (TOrderReplaceCommand, CmdId=6),
//! `MoonOrders::cancel` (TOrderCancelCommand, CmdId=10).

use moonproto::{
    BulkMoveKind, ClosePositionParams, MoonClient, MoveAllBuysParams, MoveAllSellsParams,
    NewOrderParams, OrderSide, OrderWorkerStatus, PendingOrderParams, PositionFilter,
    SellOrderParams, SplitOrderParams, VStopParams,
};

use crate::config::{MoveGestureCommand, MoveKind, MoveSide};
use crate::feed::{ImmunityTarget, OrderLinePriceKind, OrderStopKind, OrderTarget};

mod stop_move;

pub(in crate::feed) use stop_move::StopMoves;

/// Logs a trading call outcome consistently: `Ok` → `info` with `ctx`; `Err` → the same
/// context plus a `warn` with the error. Context text matches the former per-function logs
/// so log searches remain compatible.
pub(super) fn report<T, E: std::fmt::Display>(
    server_id: u64,
    ctx: impl std::fmt::Display,
    r: Result<T, E>,
) {
    match r {
        Ok(_) => log::info!("core {} {ctx}", crate::feed::core_label(server_id)),
        Err(error) => log::warn!(
            "core {} {ctx} failed: {error}",
            crate::feed::core_label(server_id)
        ),
    }
}

/// Why MoonProto would not send an opening order on `market` to this core, or `None` when it
/// would.
///
/// Since MoonBot 7.73 N11 MoonProto drops a `NewOrder` / `NewPendingOrder` whose market is not in
/// the core's own catalogue or is not one the core trades (`is_btc_market`, the core's quote
/// currency), and it says so only in its own log: the ticket comes back `Ok` and no event
/// follows. Checking the same two facts here first keeps the caller from reporting an order that
/// never left. While the core has no snapshot yet the decision stays MoonProto's, which defers
/// such commands until its Init finishes.
pub(crate) fn untradable_reason(client: &MoonClient, market: &str) -> Option<&'static str> {
    let snapshot = client.snapshot()?;
    match snapshot.markets().get(market) {
        None => Some("the core does not list this market"),
        Some(handle) if !handle.with(|m| m.is_btc_market) => {
            Some("the core does not trade this market")
        }
        Some(_) => None,
    }
}

/// The one place `short` becomes a wire side.
///
/// Both order builders in this file used to spell the ternary out, and `join_sells` a third time;
/// the field decides which side a live position opens on, so a flip fixed in one copy and missed in
/// another is money. `sells_to_zone`'s lookalike is deliberately NOT a caller — its ternary yields a
/// `PositionFilter`, which is a different type asking a different question.
fn order_side(short: bool) -> OrderSide {
    if short {
        OrderSide::Short
    } else {
        OrderSide::Long
    }
}

/// Places a new order (TNewOrderCommand). `short` is the POSITION side
/// (Long/Short, mirroring `is_short`); `strategy_id=None` sends `StratID=0`, marking a manual
/// order that may still be governed by the core's configured manual strategy. `size` is expressed
/// in the base coin, while `use_market_stop` comes from the order's confirmed group settings.
pub(super) fn place_order(
    client: &MoonClient,
    server_id: u64,
    market: String,
    short: bool,
    price: f64,
    size: f64,
    strategy_id: Option<u64>,
    use_market_stop: bool,
    planned_sell: f64,
) {
    if let Some(why) = untradable_reason(client, &market) {
        log::warn!(
            "core {} place order {market} short={short} {price}/{size} not sent: {why}",
            crate::feed::core_label(server_id)
        );
        return;
    }
    let params = new_order_params(
        market.clone(),
        short,
        price,
        size,
        strategy_id,
        use_market_stop,
        planned_sell,
    );
    // What actually RIDES, not what was asked for: `new_order_params` drops a target that is not
    // finite and positive, so logging the request would name a sell the order does not carry.
    let sent_sell = params.planned_sell_price;
    match client.trade().new_order(params) {
        Ok(_ticket) => log::info!(
            "core {} place order {market} short={short} {price}/{size} strat={strategy_id:?} sell={sent_sell}",
            crate::feed::core_label(server_id)
        ),
        // The same facts as the success line: a placement that FAILED is the one that needs them.
        Err(error) => {
            log::warn!(
                "core {} place order {market} short={short} {price}/{size} strat={strategy_id:?} sell={sent_sell} failed: {error}",
                crate::feed::core_label(server_id)
            )
        }
    }
}

/// Build complete MoonProto order parameters, including per-order stop-market semantics.
fn new_order_params(
    market: String,
    short: bool,
    price: f64,
    size: f64,
    strategy_id: Option<u64>,
    use_market_stop: bool,
    planned_sell: f64,
) -> NewOrderParams {
    let side = order_side(short);
    let mut params =
        NewOrderParams::new(market, side, price, size).with_market_stop(use_market_stop);
    if let Some(id) = strategy_id {
        params = params.with_strategy_id(id);
    }
    // A positive target only: the wire's zero means "no planned sell", and the core then applies
    // its own settings or the order's strategy, which is exactly what an absent target must do.
    if planned_sell.is_finite() && planned_sell > 0.0 {
        params = params.with_planned_sell_price(planned_sell);
    }
    params
}

/// Places a pending order: one the core holds until the price reaches `trigger_price`.
///
/// `trigger_price` is the CONDITION, not the entry — the core applies its own pending spread when
/// the trigger fires, so nothing derived from it rides along and there is no `planned_sell` here.
/// `strategy_id=None` creates a bare pending, which the core does NOT fill in with its configured
/// manual strategy; `size` and the strategy rules are otherwise `place_order`'s exactly.
#[allow(clippy::too_many_arguments)]
pub(super) fn place_pending_order(
    client: &MoonClient,
    server_id: u64,
    market: String,
    short: bool,
    trigger_price: f64,
    size: f64,
    strategy_id: Option<u64>,
    use_market_stop: bool,
) {
    if let Some(why) = untradable_reason(client, &market) {
        log::warn!(
            "core {} place pending order {market} short={short} trigger={trigger_price}/{size} \
             not sent: {why}",
            crate::feed::core_label(server_id)
        );
        return;
    }
    let params = pending_order_params(
        market.clone(),
        short,
        trigger_price,
        size,
        strategy_id,
        use_market_stop,
    );
    // Through `report`, unlike `place_order` beside it: that one logs what actually RODE, because
    // its builder drops a non-positive sell target. This builder drops nothing.
    report(
        server_id,
        format!(
            "place pending order {market} short={short} trigger={trigger_price}/{size} \
             strat={strategy_id:?}"
        ),
        client.trade().new_pending_order(params),
    );
}

/// Build complete MoonProto pending-order parameters.
///
/// No `planned_sell_price`: see [`place_pending_order`]. `use_market_stop` is passed on because the
/// core reads it for a UDP strategy candidate; a Manual strategy uses its own retained setting and a
/// bare pending ignores the flag entirely.
fn pending_order_params(
    market: String,
    short: bool,
    trigger_price: f64,
    size: f64,
    strategy_id: Option<u64>,
    use_market_stop: bool,
) -> PendingOrderParams {
    let side = order_side(short);
    let mut params = PendingOrderParams::new(market, side, trigger_price, size)
        .with_market_stop(use_market_stop);
    if let Some(id) = strategy_id {
        params = params.with_strategy_id(id);
    }
    params
}

/// Moves/replaces the selected leg of a core order to a new price, as when dragging its line. The
/// runtime throttles repeats (`replace_sent_time`) and derives side/market from the local order;
/// it sends nothing once the order has left the selected phase, and `Ok` still means only queued.
pub(super) fn move_order(client: &MoonClient, server_id: u64, order: OrderTarget, new_price: f64) {
    report(
        server_id,
        format!("move order {} -> {new_price}", order.uid()),
        client.orders().move_order(order, new_price),
    );
}

/// Cancels the selected leg of a core order (TOrderCancelCommand). The runtime sends nothing once
/// the order has left the selected phase; for pending (OS_None), it repeats replace-then-cancel.
pub(super) fn cancel_order(client: &MoonClient, server_id: u64, order: OrderTarget) {
    report(
        server_id,
        format!("cancel order {}", order.uid()),
        client.orders().cancel(order),
    );
}

/// Forces the cancellation of the selected leg of a stuck core order (MoonBot 7.73 N2+):
/// `ForceCancelBuy` for `BuySet`, `ForceCancelSell` for `SellSet`. The runtime sends nothing for
/// any other status, nor once the order has left the selected one. `Ok` means queued: the order
/// leaves the list only when the core's own updates say so, and it may stay open on the exchange.
pub(super) fn force_cancel_order(client: &MoonClient, server_id: u64, order: OrderTarget) {
    report(
        server_id,
        format!("force cancel order {}", order.uid()),
        client.orders().force_cancel(order),
    );
}

/// Runs the core's exchange-wide entry-order cancellation (MoonBot 7.73 N1+, MoonProto UI/63):
/// one `trade().cancel_all_exchange_buys()` request and nothing else.
///
/// Deliberately not `trade().cancel_all_buys()`, which handles the core's own BUY/pending orders:
/// this one has the core fetch the open orders from the exchange and apply its exchange-specific
/// entry/exit filter, orders placed outside MoonBot included, and leaves core-only pending orders
/// alone. No local market or order is enumerated and nothing is cleared here — `Ok` means queued,
/// and the core's own order updates say what the exchange did.
pub(super) fn cancel_all_exchange_buys(client: &MoonClient, server_id: u64) -> Result<(), String> {
    let result = client.trade().cancel_all_exchange_buys();
    report(
        server_id,
        "cancel all exchange entry orders",
        result.as_ref(),
    );
    result.map_err(|error| error.to_string())
}

/// Toggles panic sell for a market, matching the chart button's market-level semantics.
/// This maps to `orders().switch_panic_sell_by_market`; the runtime applies the toggle to
/// the market's orders and sends the required packets.
pub(super) fn panic_sell_market(client: &MoonClient, server_id: u64, market: String, on: bool) {
    report(
        server_id,
        format!("panic sell market {market} on={on}"),
        client
            .orders()
            .switch_panic_sell_by_market(market.clone(), on),
    );
}

/// Toggles panic sell for one SPECIFIC order (`TTurnPanicSellCommand` by `uid`). The runtime
/// gates repeats through send-if-changed against its live order model.
pub(super) fn turn_order_panic_sell(client: &MoonClient, server_id: u64, uid: u64, on: bool) {
    report(
        server_id,
        format!("turn order panic sell {uid} on={on}"),
        client.orders().turn_panic_sell(uid, on),
    );
}

/// Closes a market POSITION (`TDoClosePositionCommand`, market_sell=true), as triggered by the
/// Assets row's `Market sell` button for an open position. The runtime determines the side.
pub(super) fn market_sell_position(
    client: &MoonClient,
    server_id: u64,
    market: &str,
) -> Result<(), String> {
    let result = client
        .trade()
        // `::new()`/`limit_orders()` performs a LIMIT close (market_sell=false), which might
        // remain unfilled and make `Market sell` appear ineffective. The button must close AT
        // MARKET, so use `market_order()` (market_sell=true); the runtime determines the side.
        .close_position(ClosePositionParams::market_order(market));
    report(
        server_id,
        format_args!("market close position {market}"),
        result.as_ref(),
    );
    result.map_err(|error| error.to_string())
}

/// Re-places the closing order of a market POSITION (`TDoClosePositionCommand`,
/// market_sell=false), as triggered by the Assets row's `Order` button. The core cancels its own
/// sell orders on the market and places a limit close for the whole position at its own offset
/// from the market price; the runtime determines the side. Unlike [`market_sell_position`], the
/// order may rest unfilled — that is the button's purpose: a limit re-placed where the price is now.
pub(super) fn limit_close_position(
    client: &MoonClient,
    server_id: u64,
    market: &str,
) -> Result<(), String> {
    let result = client
        .trade()
        .close_position(ClosePositionParams::limit_orders(market));
    report(
        server_id,
        format_args!("limit close position {market}"),
        result.as_ref(),
    );
    result.map_err(|error| error.to_string())
}

/// Fraction of the market price a spot `Market sell` prices its limit order at.
///
/// Ported from the core's own sale on the 2026-09-03 BinKEAUSDC run: last ask 78528.68 priced the
/// order at 62822.94 — exactly `* 0.8` — and it filled at 78528.67. A venue that refuses a price
/// this far out corrects it itself: Bitget answered `25205 trading price cannot be below 2%` and
/// the core retried at its own bound, filling on the second try (2026-09-03 AERO).
const MARKET_SELL_PRICE_FACTOR: f64 = 0.8;

/// Wire terms for a spot market sale: `(limit price, order size)`.
///
/// The size is the COIN QUANTITY, and the only field that was ever wrong here is the price.
/// Measured on Bitget, 2026-09-03: a sale sent as `size=103.79, price=0.0035616` came back as
/// `Sell: 103.8 MANTRA` and was rejected for `less than the minimum amount 1 USDT` (103.78 coins
/// ≈ $0.37) instead of selling the 29141.29 held; a second, `size=79.679`, sold exactly
/// `79.67 AERO` out of 198.01. The core takes the number as coins and rounds it to the lot step.
///
/// Do NOT carry `NewOrderParams::size` semantics over: an OPENING order says how much balance
/// currency to spend, while this command says how much coin to sell. They are different commands.
///
/// The price is what breaks a spot Market Sell: `TDoSellOrderCommand` has no market-order flag
/// (unlike `ClosePosition`, which carries a real `market_sell` bool), and `price=0` is not a
/// market order. Sent with a zero, a 0.005 BTC holding reached Binance as `quantity=499.99999` —
/// `0.005 / 1e-5`, the lot step the core substituted for the zero — and NOTIONAL rejected it five
/// times (2026-09-03 BinKEAUSDC log). Moonbot's own Market Sell instead prices a LIMIT order far
/// enough through the book to fill like a market one, which is what this reproduces.
///
/// Args:
///     qty: Coin quantity being sold, which rides as the order size unchanged.
///     price: Last market price in the market's quote currency.
///
/// Returns:
///     `None` unless both inputs and the limit they produce are finite and positive — the zero
///     price is exactly the input that produced the runaway quantity above.
fn market_sell_terms(qty: f64, price: f64) -> Option<(f64, f64)> {
    if !qty.is_finite() || qty <= 0.0 || !price.is_finite() || price <= 0.0 {
        return None;
    }
    let limit = price * MARKET_SELL_PRICE_FACTOR;
    (limit.is_finite() && limit > 0.0).then_some((limit, qty))
}

/// Sells a market's SPOT TOKEN at market (`TDoSellOrderCommand`), as triggered by the Assets
/// holding row's `Market sell` button. See [`market_sell_terms`] for what actually rides in the
/// two numeric fields; terms that cannot be built send nothing at all.
pub(super) fn market_sell_token(
    client: &MoonClient,
    server_id: u64,
    market: &str,
    qty: f64,
    price: f64,
) -> Result<(), String> {
    let Some((limit, size)) = market_sell_terms(qty, price) else {
        log::warn!(
            "core {} market sell token {market}: qty={qty} price={price} yields no sendable order terms, nothing sent",
            crate::feed::core_label(server_id)
        );
        return Err("invalid sell terms".to_string());
    };
    let result = client
        .trade()
        .sell_order(SellOrderParams::new(market, limit, size));
    report(
        server_id,
        format_args!("market sell token {market} qty={qty} size={size} limit={limit}"),
        result.as_ref(),
    );
    result.map_err(|error| error.to_string())
}

/// Sells a market's SPOT TOKEN with a limit order at the trader's own `price`
/// (`TDoSellOrderCommand`), as triggered by OK in the Assets row's `Order` dialog. `qty` is the
/// coin quantity and rides as the order size unchanged, exactly as in [`market_sell_token`]; the
/// only difference is that the price is sent as given. The same guard applies: a zero or
/// non-finite price is the input that made the core invent a quantity, so it sends nothing.
pub(super) fn limit_sell_token(
    client: &MoonClient,
    server_id: u64,
    market: &str,
    qty: f64,
    price: f64,
) -> Result<(), String> {
    if !qty.is_finite() || qty <= 0.0 || !price.is_finite() || price <= 0.0 {
        log::warn!(
            "core {} limit sell token {market}: qty={qty} price={price} yields no sendable order terms, nothing sent",
            crate::feed::core_label(server_id)
        );
        return Err("invalid sell terms".to_string());
    }
    let result = client
        .trade()
        .sell_order(SellOrderParams::new(market, price, qty));
    report(
        server_id,
        format_args!("limit sell token {market} qty={qty} price={price}"),
        result.as_ref(),
    );
    result.map_err(|error| error.to_string())
}

/// Cancels a market's pending buy orders (`Cancel Buy`). Takes an OWNED snapshot, selects
/// uncanceled orders for this market in a pre-fill buy phase (`OS_None` means not yet on the
/// exchange; `BuySet` means a limit buy awaits a fill), and cancels each in that phase.
/// Filled positions (`BuyDone`/sell phases) and terminal orders remain untouched, and so does a buy
/// that fills between this snapshot and the send.
pub(super) fn cancel_market_buys(client: &MoonClient, server_id: u64, market: &str) {
    let Some(snap) = client.snapshot() else {
        log::warn!(
            "core {} cancel market buys {market}: no snapshot yet",
            crate::feed::core_label(server_id)
        );
        return;
    };
    let buys: Vec<_> = snap
        .orders()
        .iter()
        .filter(|o| {
            o.market_name == market
                && !o.pending_cancel
                && (o.status == OrderWorkerStatus::None || o.status == OrderWorkerStatus::BuySet)
        })
        .collect();
    log::info!(
        "core {} cancel market buys {market}: {} pending",
        crate::feed::core_label(server_id),
        buys.len()
    );
    for buy in buys {
        if let Err(error) = client.orders().cancel(buy) {
            log::warn!(
                "core {} cancel market buys {market} uid {} failed: {error}",
                crate::feed::core_label(server_id),
                buy.uid
            );
        }
    }
}

/// Joins all sell orders for a market (the sell-line context-menu action). `short` is the
/// POSITION side (mirroring `is_short`) and determines `OrderSide`. Maps to `trade().join_orders`.
pub(super) fn join_sells(client: &MoonClient, server_id: u64, market: String, short: bool) {
    let side = order_side(short);
    report(
        server_id,
        format!("join sells {market} short={short}"),
        client.trade().join_orders(market, side),
    );
}

/// Shift a market's live orders of one side by a percent of their price.
///
/// The core picks the orders by their own phase — `SellSet` for sells, `BuySet` for buys, checked
/// in moonproto before the send — so no local "is it filled yet" guess is involved, and it does the
/// arithmetic. `percent` is whole percent, signed. Three consequences worth knowing:
///
/// - the percent variant deliberately INCLUDES click-immune orders, unlike the replace-kind and
///   price-zone ones (moonproto `docs/trade_actions.md`), matching the core;
/// - the phase is not the exchange side: on a short position the sell phase holds exchange buys;
/// - nothing moves locally on the press. Per-order `move_order` used to rewrite the retained price
///   on its way out, so the line jumped at once; a bulk move waits for the core's echo, like every
///   other market-level command here.
///
/// As with the other bulk actions, the log line means the intent was QUEUED: moonproto drops it
/// later and silently when the market holds no order of that phase.
pub(super) fn shift_orders_percent(
    client: &MoonClient,
    server_id: u64,
    market: String,
    sell: bool,
    percent: f64,
) {
    let side = if sell { "sells" } else { "buys" };
    let ctx = format!("shift {side} {market} by {percent:+}%");
    if sell {
        report(
            server_id,
            ctx,
            client
                .trade()
                .move_all_sells(market, MoveAllSellsParams::percent(percent)),
        );
    } else {
        report(
            server_id,
            ctx,
            client
                .trade()
                .move_all_buys(market, MoveAllBuysParams::percent(percent)),
        );
    }
}

/// Which legs of one market hold an order a bulk move may take.
///
/// The answers moonproto's own candidate check gives before it sends a replace-kind move
/// (`Orders::has_move_all_buys_candidate` / `has_move_all_sells_candidate`): an order counts for a
/// leg when it is in that leg's phase — `BuySet` or `SellSet` — on this market and is not
/// click-immune. Transcribed rather than called because the buy half of that check takes types
/// moonproto does not export. Kept per position side because a move addresses one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct MovableLegs {
    buys_long: bool,
    buys_short: bool,
    sells_long: bool,
    sells_short: bool,
}

impl MovableLegs {
    /// Collect the legs of `market` from `(market, status, is_short, immune_for_clicks)` rows.
    fn of<'a>(
        orders: impl Iterator<Item = (&'a str, OrderWorkerStatus, bool, bool)>,
        market: &str,
    ) -> Self {
        let mut legs = Self::default();
        for (name, status, short, immune) in orders {
            if name != market || immune {
                continue;
            }
            let buy = status == OrderWorkerStatus::BuySet;
            let sell = status == OrderWorkerStatus::SellSet;
            legs.buys_long |= buy && !short;
            legs.buys_short |= buy && short;
            legs.sells_long |= sell && !short;
            legs.sells_short |= sell && short;
        }
        legs
    }

    /// The position side `command` moves, or `None` when its leg holds no order there.
    ///
    /// A row bound to one side answers for that side only. A row bound to BOTH — the shipped
    /// mirror puts one gesture on both — takes whichever side actually holds its leg. Only when
    /// both sides do is the question open, and then `hedge_short`, the side the chart reads the
    /// market's position as, decides: a click on a hedged market never reprices both positions.
    fn side_for(self, command: MoveGestureCommand, hedge_short: bool) -> Option<MoveSide> {
        let (long, short) = if command.sell {
            (self.sells_long, self.sells_short)
        } else {
            (self.buys_long, self.buys_short)
        };
        match (command.side, long, short) {
            (MoveSide::Long, true, _) | (MoveSide::Both, true, false) => Some(MoveSide::Long),
            (MoveSide::Short, _, true) | (MoveSide::Both, false, true) => Some(MoveSide::Short),
            (MoveSide::Both, true, true) if hedge_short => Some(MoveSide::Short),
            (MoveSide::Both, true, true) => Some(MoveSide::Long),
            _ => None,
        }
    }
}

/// The row of a shared move gesture that gets the press, narrowed to the side it moves: the first,
/// in the order given, whose leg holds an order, or `None` when no claimed leg does.
///
/// The side comes back settled — never `Both` — by [`MovableLegs::side_for`].
fn first_move_with_orders(
    moves: &[MoveGestureCommand],
    legs: MovableLegs,
    hedge_short: bool,
) -> Option<MoveGestureCommand> {
    moves.iter().find_map(|command| {
        legs.side_for(*command, hedge_short)
            .map(|side| MoveGestureCommand { side, ..*command })
    })
}

/// Move a market's orders onto a clicked price — Moonbot's Move Open / Move TP.
///
/// `moves` is every row the press claimed, in the order the rows answer
/// (`HotkeysConfig::resolve_move_gesture`). The press goes to the FIRST of them whose leg holds an
/// order to move and to none when no leg does — Moonbot's rule, and the reason one gesture may sit
/// on Move TP and Move Open at once: it moves the take profit while one stands and the entry orders
/// while none does. The choice is made here, beside moonproto's order state, and not in the UI:
/// moonproto drops a bulk move with no candidate silently AFTER the send is accepted, so a row sent
/// blind would swallow the press its neighbour was bound for. The same place settles the side of a
/// row bound to both ([`MovableLegs::side_for`]), with `hedge_short` breaking the one tie.
///
/// The state read is the published snapshot, which can trail moonproto's own send-time check by a
/// runtime turn: if the chosen row's last order goes in between, or the domain is not ready, the
/// send is dropped there and the press is spent — the next row is not offered it. Nothing closer
/// to the send is exposed, and the next click reads a fresh snapshot.
///
/// Everything about WHICH orders move and where each one lands is the core's: the wire carries the
/// arrangement (`ReplaceMultiKind`), one destination price and the position side. That is the whole
/// reason this is a bulk command rather than a per-order replace — Moonbot's "Parallel Shift to
/// cursor" puts the nearest line on the click and keeps the spacing of the rest, arithmetic the
/// terminal has no orders list precise enough to reproduce.
///
/// Like every other bulk send here, the log line says the intent was QUEUED, not that the core
/// acted on it.
pub(super) fn move_orders_to_price(
    client: &MoonClient,
    server_id: u64,
    market: String,
    price: f64,
    moves: &[MoveGestureCommand],
    hedge_short: bool,
) {
    let Some(snap) = client.snapshot() else {
        log::warn!(
            "core {} move orders {market}: no snapshot yet",
            crate::feed::core_label(server_id)
        );
        return;
    };
    let legs = MovableLegs::of(
        snap.orders().iter().map(|o| {
            (
                o.market_name.as_str(),
                o.status,
                o.is_short,
                o.immune_for_clicks,
            )
        }),
        &market,
    );
    let Some(MoveGestureCommand { sell, kind, side }) =
        first_move_with_orders(moves, legs, hedge_short)
    else {
        log::info!(
            "core {} move orders {market} to {price:.8}: no order to move for {moves:?} — sending nothing",
            crate::feed::core_label(server_id)
        );
        return;
    };
    let move_kind = match kind {
        // The caller drops a `None` kind before it gets here: Moonbot leaves such a gesture inert
        // rather than sending a command with no arrangement.
        MoveKind::None => return,
        MoveKind::ParallelShift => BulkMoveKind::Shift,
        MoveKind::TopVolume => BulkMoveKind::TopVolume,
        MoveKind::LowVolume => BulkMoveKind::LowVolume,
        MoveKind::TopProfit => BulkMoveKind::TopProfit,
        MoveKind::AllToOnePrice => BulkMoveKind::All,
        MoveKind::LastSet => BulkMoveKind::LastSet,
        MoveKind::LastMoved => BulkMoveKind::LastMoved,
    };
    let filter = match side {
        MoveSide::Long => PositionFilter::Long,
        MoveSide::Short => PositionFilter::Short,
        MoveSide::Both => PositionFilter::Both,
    };
    let what = if sell { "sells" } else { "buys" };
    let ctx = format!("move {what} {market} to {price:.8} kind={kind:?} side={side:?}");
    if sell {
        report(
            server_id,
            ctx,
            client.trade().move_all_sells(
                market,
                MoveAllSellsParams::replace_kind(move_kind, price, filter),
            ),
        );
    } else {
        report(
            server_id,
            ctx,
            client.trade().move_all_buys(
                market,
                MoveAllBuysParams::replace_kind(move_kind, price, filter),
            ),
        );
    }
}

/// Spread a market's sell orders evenly across a price zone — Moonbot's "sells to rectangle".
///
/// The core does the spreading; this only names the market and the two prices.
///
/// The log line says the intent was QUEUED, not that the core acted: `move_all_sells` returns as
/// soon as the intent is in, and moonproto drops it later and silently when the domain is not ready
/// or the market holds no non-immune `SellSet` order (`client/domain_trade.rs`). An empty market is
/// therefore harmless but still logs a send.
pub(super) fn sells_to_zone(
    client: &MoonClient,
    server_id: u64,
    market: String,
    min_price: f64,
    max_price: f64,
    short: bool,
) {
    // The side comes from the market's own position, exactly as `join_sells` above takes it: a zone
    // drawn on a short's chart addresses that short's exits, not a long's that happens to share the
    // market. moonproto's PriceZone candidate check ignores the side, but the wire carries it and
    // the core reads it.
    let side = if short {
        PositionFilter::Short
    } else {
        PositionFilter::Long
    };
    report(
        server_id,
        format!("sells to zone {market} {min_price:.8}..{max_price:.8} short={short}"),
        client.trade().move_all_sells(
            market,
            MoveAllSellsParams::price_zone(min_price, max_price, side),
        ),
    );
}

/// Which order a market-level split (hotkey) should target.
#[derive(Debug, PartialEq, Eq)]
enum SplitTarget {
    /// Exactly one order on the market has a live sell leg.
    One(u64),
    /// Zero or several candidates — never guess, so send nothing.
    Ambiguous,
}

/// Resolve the sole active sell order on `market`.
///
/// A market-level split hotkey carries no specific order, but protocol v4
/// addresses a split by server order uid, so the terminal must choose one.
/// Policy: target the order on `market` in the `SellSet` phase only when
/// EXACTLY ONE exists; zero or several yields `Ambiguous`, so an ambiguous
/// split is never sent to the wrong order. `candidates` are
/// `(market_name, uid, has_live_sell_leg)`.
fn resolve_market_split_target<'a>(
    candidates: impl Iterator<Item = (&'a str, u64, bool)>,
    market: &str,
) -> SplitTarget {
    let mut found: Option<u64> = None;
    for (name, uid, has_live_sell_leg) in candidates {
        if name == market && has_live_sell_leg {
            if found.is_some() {
                return SplitTarget::Ambiguous;
            }
            found = Some(uid);
        }
    }
    found.map_or(SplitTarget::Ambiguous, SplitTarget::One)
}

/// Split a specific sell order selected from a line or row into `parts`.
/// Protocol v4 addresses the order by its server `uid`.
pub(super) fn split_order(client: &MoonClient, server_id: u64, uid: u64, parts: i32) {
    report(
        server_id,
        format!("split order uid={uid} parts={parts}"),
        client
            .trade()
            .split_order(SplitOrderParams::new(uid, parts)),
    );
}

/// Split the sole active sell order for a market-level hotkey.
///
/// [`resolve_market_split_target`] selects the order because no row or line is
/// targeted. Zero or multiple candidates send nothing rather than guessing.
pub(super) fn split_order_for_market(
    client: &MoonClient,
    server_id: u64,
    market: String,
    parts: i32,
) {
    let Some(snap) = client.snapshot() else {
        log::warn!(
            "core {} split order {market}: no snapshot yet",
            crate::feed::core_label(server_id)
        );
        return;
    };
    let target = resolve_market_split_target(
        snap.orders().iter().map(|o| {
            (
                o.market_name.as_str(),
                o.uid,
                o.status == OrderWorkerStatus::SellSet,
            )
        }),
        &market,
    );
    match target {
        SplitTarget::One(uid) => report(
            server_id,
            format!("split order {market} uid={uid} parts={parts}"),
            client
                .trade()
                .split_order(SplitOrderParams::new(uid, parts)),
        ),
        SplitTarget::Ambiguous => log::warn!(
            "core {} split order {market}: not exactly one active sell order — sending nothing",
            crate::feed::core_label(server_id)
        ),
    }
}

/// Enables or disables an order's stop (SL/TS/VStop) by `uid`.
///
/// Moonbot MODEL (confirmed live on 2026-07-08): an order may have NO per-order stop of its
/// own; the stop then comes from its effective strategy, or from ClientSettings for a manual
/// order without a strategy, and will trigger even though per-order wire fields are empty
/// (zeroes). The wire does NOT distinguish `explicitly disabled` from `not set`.
/// This gives three rules:
/// - effective state (for the UI and packet assembly) = our explicit override (terminal clicks,
///   [`stop_override`]), otherwise the per-order flag, effective-strategy flag, or a nonzero
///   ClientSettings default for a manual order without a strategy;
/// - `update_stops` carries the ENTIRE StopSettings: the neighboring group (SL↔TS) is assembled
///   from EFFECTIVE parameters, or toggling SL would overwrite strategy TS with zeroes and vice
///   versa;
/// - SL falls back from wire and disable memory to strategy and settings. Trailing without
///   a fixed percentage uses the general setting directly. VStop uses wire/memory only.
///
/// The runtime compares against the live model through send-if-changed. SL/TS → `update_stops`,
/// VStop → `update_vstop`.
pub(super) fn set_order_stop(
    client: &MoonClient,
    server_id: u64,
    uid: u64,
    kind: OrderStopKind,
    on: bool,
    stop_moves: &mut StopMoves,
) {
    let Some(snap) = client.snapshot() else {
        log::warn!(
            "core {} set order stop {uid} {kind:?}->{on}: no snapshot yet",
            crate::feed::core_label(server_id)
        );
        return;
    };
    let Some(o) = snap.orders().iter().find(|o| o.uid == uid) else {
        log::warn!(
            "core {} set order stop {uid} {kind:?}->{on}: order not tracked",
            crate::feed::core_label(server_id)
        );
        return;
    };
    // Effective order strategy: its own OR the core settings' `manual strategy`, which governs
    // manual orders with strat_id=0. A 0 means no strategy at all, so stops use ClientSettings
    // defaults. Keep this synchronized with feed/live/convert/orders.rs (display).
    let strat_id = super::strategies::effective_strat_id(&snap, o.strat_id);
    let has_strat = snap.strats().snapshot(strat_id).is_some();
    let cs = snap.settings().client_settings.as_ref();
    let (cs_sl, cs_ts) = cs
        .map(|c| (f64::from(c.price_drop_level), f64::from(c.trailing_drop)))
        .unwrap_or((0.0, 0.0));
    log::info!(
        "core {} set order stop {uid} {kind:?}->{on}: found order emulator={} sl={} ts={} vstop={} \
         strat_id={} eff_strat={} has_strat={} cs={} price_drop={cs_sl} trailing_drop={cs_ts}",
        crate::feed::core_label(server_id),
        o.emulator_mode,
        o.stops.stop_loss_enabled(),
        o.stops.trailing_enabled(),
        o.vstop_on,
        o.strat_id,
        strat_id,
        has_strat,
        cs.is_some()
    );
    let result = match kind {
        OrderStopKind::StopLoss | OrderStopKind::Trailing => {
            let stops = stop_moves.latest(uid, o.stops);
            // The `enabled by default` flag comes from the strategy field, or, without a strategy
            // (manual order), from a nonzero core-settings default. Settings `drop` percentages
            // are NEGATIVE (price_drop_level=-1.1 → SL 1.1%): nonzero means enabled, and level
            // resolution below takes the absolute value.
            //
            // It applies only while the order still AWAITS its stops: the core materializes them at
            // the fill, and from then on the order's own flags are the state. Resolved here, at the
            // single place it is read, so the rule stays out of every resolve call below — and a
            // click on one group cannot revive the neighbour the trader switched off.
            let entry_filled = crate::feed::order_entry_filled(o);
            let inherited =
                |strat_on| crate::feed::stop_inherited_from_strategy(entry_filled, strat_on);
            let strat_sl_on = inherited(if has_strat {
                super::strategies::strat_field_bool(&snap, strat_id, "UseStopLoss")
            } else {
                o.strat_id == 0 && cs_sl != 0.0
            });
            let strat_ts_on = inherited(if has_strat {
                super::strategies::strat_field_bool(&snap, strat_id, "UseTrailing")
            } else {
                o.strat_id == 0 && cs_ts != 0.0
            });
            let strat_sl_level = super::strategies::strat_field_double(&snap, strat_id, "StopLoss");
            let sl_resolve = |forced: Option<bool>| {
                resolve_stop_group(
                    server_id,
                    uid,
                    OrderStopKind::StopLoss,
                    forced,
                    stops.stop_loss_enabled(),
                    stops.stop_loss_fixed(),
                    stops.stop_loss_level(),
                    stops.stop_loss_spread(),
                    strat_sl_on,
                    strat_sl_level,
                    Some(cs_sl),
                )
            };
            let ts_resolve = |forced: Option<bool>| {
                resolve_stop_group(
                    server_id,
                    uid,
                    OrderStopKind::Trailing,
                    forced,
                    stops.trailing_enabled(),
                    stops.trailing_fixed(),
                    stops.trailing_level(),
                    stops.trailing_spread(),
                    strat_ts_on,
                    None,
                    None,
                )
            };
            let sl = sl_resolve((kind == OrderStopKind::StopLoss).then_some(on));
            let ts = ts_resolve((kind == OrderStopKind::Trailing).then_some(on));
            // The toggled group must resolve, or nothing is sent. If the neighboring group has no
            // level, preserve its wire state (no worse than before) but emit a warning.
            let (target, other) = if kind == OrderStopKind::StopLoss {
                (&sl, &ts)
            } else {
                (&ts, &sl)
            };
            if on && target.is_none() {
                log::warn!(
                    "core {} set order stop {uid} {kind:?}->on: нет уровня (провод/память/стратегия/дефолт пусты), не шлём",
                    crate::feed::core_label(server_id)
                );
                return;
            }
            if other.is_none() {
                log::warn!(
                    "core {} set order stop {uid} {kind:?}: у соседнего стопа нет уровня — его страта может погаснуть",
                    crate::feed::core_label(server_id)
                );
            }
            let apply_sl = |s: moonproto::StopSettings, g: &Option<(bool, bool, f64, f64)>| match g
            {
                Some((true, true, level, spread)) => s.with_stop_loss_fixed(*level, *spread),
                Some((true, false, level, spread)) => s.with_stop_loss_percent(*level, *spread),
                Some((false, ..)) => s.without_stop_loss(),
                None => s, // No level found: preserve the wire state.
            };
            let apply_ts = |s: moonproto::StopSettings, g: &Option<(bool, bool, f64, f64)>| match g
            {
                Some((true, true, level, spread)) => s.with_trailing_fixed(*level, *spread),
                Some((true, false, level, spread)) => s.with_trailing_percent(*level, *spread),
                Some((false, ..)) => s.without_trailing(),
                None => s,
            };
            let next = apply_ts(apply_sl(stops, &sl), &ts);
            // First-OFF PRIMER for a default stop: per-order wire fields are empty (zeroes), and
            // `disable` (without_*) is bit-for-bit identical to the local model. moonproto's
            // send_stops_if_changed suppresses the packet, the core receives NOTHING, and the stop
            // stays enabled by strategy/settings default. First materialize the effective per-order
            // stop (enable at the current level is behaviorally a no-op because it is already armed),
            // then send the ordinary OFF; both packets differ from the model and reach the core.
            // Asked of the model itself, not of `stops`: a stop-loss move on its way is in the latter
            // only, and the OFF would go out bit-for-bit equal to the former.
            let target_wire_on = if kind == OrderStopKind::StopLoss {
                o.stops.stop_loss_enabled()
            } else {
                o.stops.trailing_enabled()
            };
            if !on && !target_wire_on {
                let enable = if kind == OrderStopKind::StopLoss {
                    sl_resolve(Some(true))
                } else {
                    ts_resolve(Some(true))
                };
                if let Some((true, ..)) = enable {
                    let primer = if kind == OrderStopKind::StopLoss {
                        apply_ts(apply_sl(stops, &enable), &ts)
                    } else {
                        apply_ts(apply_sl(stops, &sl), &enable)
                    };
                    report(
                        server_id,
                        format!("set order {uid} {kind:?} primer(on)"),
                        stop_moves.write_set(client, uid, o.stops, primer),
                    );
                } else {
                    log::warn!(
                        "core {} set order stop {uid} {kind:?}->off: праймер без уровня — первый OFF может заглушиться send-if-changed",
                        crate::feed::core_label(server_id)
                    );
                }
            }
            if !on {
                remember_stop_group(server_id, uid, kind, &stops);
            }
            note_stop_override(server_id, uid, kind, on);
            stop_moves.write_set(client, uid, o.stops, next)
        }
        OrderStopKind::VStop => {
            let params = if on {
                // VStop has no default; only wire state or memory can provide its parameters.
                let Some((fixed, level, vol)) = restore_from_wire_or_memory(
                    server_id,
                    uid,
                    kind,
                    o.vstop_fixed,
                    o.vstop_level,
                    o.vstop_vol,
                ) else {
                    log::warn!(
                        "core {} set order stop {uid} {kind:?}->on: нет уровня (провод/память пусты), не шлём",
                        crate::feed::core_label(server_id)
                    );
                    return;
                };
                if fixed {
                    VStopParams::fixed(level, vol)
                } else {
                    VStopParams::percent(level, vol)
                }
            } else {
                // Primer as for SL/TS: send_vstop_if_changed suppresses disable when the wire is
                // empty (the model is already all zeroes). A primer is impossible without a level,
                // so warn in that case.
                if !o.vstop_on {
                    if let Some((fixed, level, vol)) = restore_from_wire_or_memory(
                        server_id,
                        uid,
                        kind,
                        o.vstop_fixed,
                        o.vstop_level,
                        o.vstop_vol,
                    ) {
                        let primer = if fixed {
                            VStopParams::fixed(level, vol)
                        } else {
                            VStopParams::percent(level, vol)
                        };
                        report(
                            server_id,
                            format!("set order {uid} {kind:?} primer(on)"),
                            client.orders().update_vstop(uid, primer),
                        );
                    } else {
                        log::warn!(
                            "core {} set order stop {uid} {kind:?}->off: праймер без уровня — первый OFF может заглушиться send-if-changed",
                            crate::feed::core_label(server_id)
                        );
                    }
                }
                remember_stop_params(
                    server_id,
                    uid,
                    kind,
                    o.vstop_fixed,
                    o.vstop_level,
                    o.vstop_vol,
                );
                VStopParams::disabled()
            };
            note_stop_override(server_id, uid, kind, on);
            client.orders().update_vstop(uid, params)
        }
    };
    report(
        server_id,
        format!("set order {uid} {kind:?} -> {on}"),
        result,
    );
}

/// Resolves one stop group's effective `(enabled, fixed, level, spread)` parameters for a complete
/// StopSettings. `forced=Some(x)` identifies the toggled group and its click target; `None`
/// identifies the neighboring group, whose state is preserved so that toggling SL does not wipe TS
/// and vice versa.
///
/// `strat_on` is what the strategy would give an order that still awaits one, so callers clear it
/// once the entry has filled ([`crate::feed::order_entry_filled`]): the core materializes the stop
/// at the fill, and from then on the order's own flag is the state. Inheriting past that
/// point is how a click on the NEIGHBOUR revived a stop-loss the trader had switched off — the
/// packet carries the whole StopSettings, so a neighbour resolved as `wire_on || strat_on` re-armed
/// SL in the core while the table, reading the wire, still showed it OFF.
///
/// Only SL needs a fallback level from strategy/settings. TS retains its signed drop or
/// the general mode, including a zero placeholder. Returns `None` for an unresolved SL.
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_stop_group(
    server_id: u64,
    uid: u64,
    kind: OrderStopKind,
    forced: Option<bool>,
    wire_on: bool,
    wire_fixed: bool,
    wire_level: f64,
    wire_spread: f64,
    strat_on: bool,
    strat_level: Option<f64>,
    default_pct: Option<f64>,
) -> Option<(bool, bool, f64, f64)> {
    let enabled = forced
        .or_else(|| stop_override(server_id, uid, kind, wire_on))
        .unwrap_or(wire_on || strat_on);
    if !enabled {
        return Some((false, false, 0.0, 0.0));
    }
    // A global TS may legitimately carry zero. Keep its mode even when an older fixed
    // percentage is in memory, and only consult that memory when re-enabling.
    if kind == OrderStopKind::Trailing {
        if !wire_on && !wire_fixed && forced == Some(true) {
            if let Some((fixed, level, spread)) = stop_memory_get(server_id, uid, kind) {
                return Some((true, fixed, level, spread));
            }
        }
        return Some((true, wire_fixed, wire_level, wire_spread));
    }
    // Level precedence: wire → disable memory → strategy (strategy percentages are negative,
    // `drop by N%` → abs) → ClientSettings default.
    if wire_level != 0.0 && wire_level.is_finite() {
        return Some((true, wire_fixed, wire_level, wire_spread));
    }
    if let Some((fixed, level, spread)) = stop_memory_get(server_id, uid, kind) {
        return Some((true, fixed, level, spread));
    }
    if let Some(level) = strat_level.filter(|l| *l != 0.0 && l.is_finite()) {
        return Some((true, false, level.abs(), 0.0));
    }
    // Settings defaults are also negative (`drop by N%`), so take the absolute value.
    let pct = default_pct.filter(|p| *p != 0.0 && p.is_finite())?;
    Some((true, false, pct.abs(), 0.0))
}

/// Restores parameters from wire → memory without strategy/default fallbacks (VStop).
fn restore_from_wire_or_memory(
    server_id: u64,
    uid: u64,
    kind: OrderStopKind,
    fixed: bool,
    level: f64,
    extra: f64,
) -> Option<(bool, f64, f64)> {
    if level != 0.0 && level.is_finite() {
        return Some((fixed, level, extra));
    }
    stop_memory_get(server_id, uid, kind)
}

/// Explicit per-order stop overrides made FROM THE TERMINAL, scoped to the session.
/// The wire does not distinguish `explicitly disabled` from `not set` (both are zeroes), so the
/// strategy flag would otherwise mask our OFF in the table.
/// Key: (core, uid) → [Option<target flag>; 3].
fn stop_overrides_map()
-> &'static std::sync::Mutex<std::collections::HashMap<(u64, u64), [Option<bool>; 3]>> {
    static MEM: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<(u64, u64), [Option<bool>; 3]>>,
    > = std::sync::OnceLock::new();
    MEM.get_or_init(Default::default)
}

/// Records an override when a table toggle or form edit is sent.
pub(crate) fn note_stop_override(server_id: u64, uid: u64, kind: OrderStopKind, on: bool) {
    stop_overrides_map()
        .lock()
        .unwrap()
        .entry((server_id, uid))
        .or_default()[stop_kind_tag(kind) as usize] = Some(on);
}

/// Reads an override for the UI or packet assembly as the effective SL/TS/VStop flag.
/// Expiration invariant: the override lives while the wire AGREES with its target
/// (`target == wire_now`; our own sends immediately move the local model to the target).
/// A conflicting wire value means the per-order stop changed ON THE OTHER SIDE (core/MB),
/// so the override is discarded and wire/strategy takes effect. Without this, a server-side ON
/// would be masked forever by our old OFF.
pub(super) fn stop_override(
    server_id: u64,
    uid: u64,
    kind: OrderStopKind,
    wire_now: bool,
) -> Option<bool> {
    stop_overrides_map()
        .lock()
        .unwrap()
        .get(&(server_id, uid))
        .and_then(|f| f[stop_kind_tag(kind) as usize])
        .filter(|on| *on == wire_now)
}

/// Copies this core's explicit stop choices under one lock for an entire row build.
pub(crate) fn stop_overrides_for(
    server_id: u64,
) -> std::collections::HashMap<u64, [Option<bool>; 3]> {
    let overrides = stop_overrides_map().lock().unwrap();
    if overrides.is_empty() {
        return std::collections::HashMap::new();
    }
    overrides
        .iter()
        .filter_map(|(&(core, uid), flags)| (core == server_id).then_some((uid, *flags)))
        .collect()
}

/// Reconcile manual stop state with one complete order snapshot.
///
/// Only open orders retain terminal-local overrides and disabled-stop parameters. A terminal row or
/// an id absent from the complete snapshot can never need that state again; other cores are untouched.
pub(in crate::feed) fn reconcile_stop_orders(
    server_id: u64,
    orders: impl IntoIterator<Item = (u64, bool)>,
) {
    let open: std::collections::HashSet<u64> = orders
        .into_iter()
        .filter_map(|(uid, done)| (!done).then_some(uid))
        .collect();
    stop_overrides_map()
        .lock()
        .unwrap()
        .retain(|(core, uid), _| *core != server_id || open.contains(uid));
    stop_memory()
        .lock()
        .unwrap()
        .retain(|(core, uid, _), _| *core != server_id || open.contains(uid));
}

/// Drop every manual stop choice owned by a removed core, without touching another core's orders.
pub(in crate::feed) fn forget_stop_core(server_id: u64) {
    stop_overrides_map()
        .lock()
        .unwrap()
        .retain(|(core, _), _| *core != server_id);
    stop_memory()
        .lock()
        .unwrap()
        .retain(|(core, _, _), _| *core != server_id);
}

/// Remembers stop parameters erased by disabling. Key: (core, order uid, stop kind) →
/// (fixed, level, spread|vol). Complete order snapshots and core teardown bound its lifetime to
/// the order it can re-enable, never to process uptime.
fn stop_memory()
-> &'static std::sync::Mutex<std::collections::HashMap<(u64, u64, u8), (bool, f64, f64)>> {
    static MEM: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<(u64, u64, u8), (bool, f64, f64)>>,
    > = std::sync::OnceLock::new();
    MEM.get_or_init(Default::default)
}

fn stop_memory_get(server_id: u64, uid: u64, kind: OrderStopKind) -> Option<(bool, f64, f64)> {
    stop_memory()
        .lock()
        .unwrap()
        .get(&(server_id, uid, stop_kind_tag(kind)))
        .copied()
}

impl super::OrderRow {
    /// Seed the editor with the same percentage a table toggle restores after an explicit OFF.
    pub fn trailing_edit_pct(&self, core: u64) -> Option<f64> {
        if self.ts_on || self.ts_fixed_pct.is_some() {
            return self.ts_fixed_pct;
        }
        let (fixed, pct, _) = stop_memory_get(core, self.uid, OrderStopKind::Trailing)?;
        fixed.then_some(pct)
    }
}

/// Maps stop kinds to their shared override-array and stop-memory indices.
pub(in crate::feed) fn stop_kind_tag(kind: OrderStopKind) -> u8 {
    match kind {
        OrderStopKind::StopLoss => 0,
        OrderStopKind::Trailing => 1,
        OrderStopKind::VStop => 2,
    }
}

/// Remembers stop parameters before disabling when the level is meaningful.
fn remember_stop_params(
    server_id: u64,
    uid: u64,
    kind: OrderStopKind,
    fixed: bool,
    level: f64,
    extra: f64,
) {
    if (level != 0.0 || kind == OrderStopKind::Trailing) && level.is_finite() {
        stop_memory()
            .lock()
            .unwrap()
            .insert((server_id, uid, stop_kind_tag(kind)), (fixed, level, extra));
    }
}

/// Remembers an SL/TS group from StopSettings before disabling it.
pub(super) fn remember_stop_group(
    server_id: u64,
    uid: u64,
    kind: OrderStopKind,
    stops: &moonproto::StopSettings,
) {
    match kind {
        OrderStopKind::StopLoss => remember_stop_params(
            server_id,
            uid,
            kind,
            stops.stop_loss_fixed(),
            stops.stop_loss_level(),
            stops.stop_loss_spread(),
        ),
        OrderStopKind::Trailing => remember_stop_params(
            server_id,
            uid,
            kind,
            stops.trailing_fixed(),
            stops.trailing_level(),
            stops.trailing_spread(),
        ),
        OrderStopKind::VStop => {}
    }
}

/// Sets or clears the click-immunity mark of one order, or of every placed order of a market.
///
/// The runtime drops a finished order and one that already holds the value, checked against its
/// live state, so nothing is filtered by value here: this snapshot can trail a press made a moment
/// ago, and a filter reading it would lose the "clear" that follows a "set" at once.
pub(super) fn set_click_immunity(
    client: &MoonClient,
    server_id: u64,
    target: ImmunityTarget,
    on: bool,
) {
    let (what, uids) = match target {
        ImmunityTarget::Order(uid) => (format!("order {uid}"), vec![uid]),
        ImmunityTarget::Market(market) => {
            let Some(snap) = client.snapshot() else {
                log::warn!(
                    "core {} click immunity {market} -> {on}: no snapshot yet",
                    crate::feed::core_label(server_id)
                );
                return;
            };
            let uids = placed_orders(
                snap.orders()
                    .iter()
                    .map(|o| (o.uid, o.market_name.as_str(), o.status, o.job_is_done)),
                &market,
            );
            (market, uids)
        }
    };
    report(
        server_id,
        format!("click immunity {what} ({} orders) -> {on}", uids.len()),
        client.orders().set_immune_for_orders(uids, on),
    );
}

/// The orders of `market` that stand on the exchange: entry or exit placed, either side.
///
/// The phases a bulk move by a click walks ([`MovableLegs`]). A trigger still waiting has no such
/// phase, a filled entry whose exit is not placed yet has none either, and a finished order keeps
/// its last one until it is removed, so `done` is asked separately.
///
/// Args:
///     orders: `(uid, market, status, job_is_done)` of every order the core holds.
///     market: Core market name.
fn placed_orders<'a>(
    orders: impl Iterator<Item = (u64, &'a str, OrderWorkerStatus, bool)>,
    market: &str,
) -> Vec<u64> {
    orders
        .filter(|(_, name, status, done)| {
            *name == market
                && !done
                && matches!(
                    *status,
                    OrderWorkerStatus::BuySet | OrderWorkerStatus::SellSet
                )
        })
        .map(|(uid, ..)| uid)
        .collect()
}

/// Moves an order's stop/take line (dragged on the chart) to absolute `price`.
///
/// The stop-loss of an open position goes out alone and waits in `stop_moves` for the core's
/// receipt ([`stop_move::confirmed_path`] decides). What follows describes the other path.
///
/// SL becomes a fixed price stop, preserving the current spread;
/// take-profit uses `with_take_profit_price`. Other order stops remain unchanged because each
/// StopSettings builder touches only its own field group. The runtime gates the send through
/// send-if-changed against the live model.
pub(super) fn move_order_stop_price(
    client: &MoonClient,
    server_id: u64,
    uid: u64,
    kind: OrderLinePriceKind,
    price: f64,
    stop_moves: &mut StopMoves,
) {
    if !(price.is_finite() && price > 0.0) {
        return;
    }
    let Some(snap) = client.snapshot() else {
        log::warn!(
            "core {} move order stop price {uid} {kind:?}: no snapshot yet",
            crate::feed::core_label(server_id)
        );
        return;
    };
    let Some(o) = snap.orders().iter().find(|o| o.uid == uid) else {
        log::warn!(
            "core {} move order stop price {uid} {kind:?}: order not tracked",
            crate::feed::core_label(server_id)
        );
        return;
    };
    let info = snap.server_info();
    if stop_move::confirmed_path(
        kind,
        crate::feed::stop_loss_confirm_supported(
            info.server_version,
            info.version_suffix.as_deref(),
        ),
        o.status,
        o.job_is_done,
        o.pending_cancel,
    ) {
        let market = crate::feed::live::order_market_display(&snap, &o.market_name);
        stop_moves.send(client, server_id, uid, market, price);
        return;
    }
    let stops = stop_moves.latest(uid, o.stops);
    let next = match kind {
        OrderLinePriceKind::StopLoss => stops.with_stop_loss_fixed(price, stops.stop_loss_spread()),
        OrderLinePriceKind::TakeProfit => stops.with_take_profit_price(price),
    };
    report(
        server_id,
        format!("move order stop price {uid} {kind:?} -> {price}"),
        stop_moves.write_set(client, uid, o.stops, next),
    );
}

#[cfg(test)]
mod tests;
