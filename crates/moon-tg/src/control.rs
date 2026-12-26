//! The owner's commands to the cores, in one place for the Mini App and the bot's Control
//! section: the owner check, the choice of cores the owner sees, and the session calls the
//! desktop makes for the same buttons.
//!
//! Every function here checks the owner first and sends nothing to a core that is not configured;
//! the run switches and "cancel all" go only to connected cores (`dispatch_run`, K1). Callers turn
//! a [`Refusal`] into their own words: the Mini App's error codes, the chat's lines.
//!
//! The Mini App chart's trading — place, move, Take, Cancel Buy, Join, Split, leverage — lives
//! here too, on the terminal's own rules from `moon_app::manual_trading`: it goes only to a
//! connected core, and every money number in it is computed by the code the terminal's chart
//! uses. The manual-trading views over the Mini App's state are built here and nowhere else in the
//! bot, so the session calls they make stay inside this module as well. So does the Mini App
//! strategy editor's save (`strategy_edit`): its values are checked by the editor, its send is here.

use std::time::Instant;

use moon_app::manual_trading::{
    ManualOrderRefusal, ManualView, apply_group_exit_edit, planned_sell_price,
};
use moon_core::config::telegram_access::TelegramReportAccess;
use moon_core::config::{
    GroupExitSettings, MoveGestureCommand, MoveKind, MoveSide, SPLIT_ORDER_PARTS,
};
use moon_core::feed::{ClientSettingsEdit, OrderLinePriceKind, OrderRow, OrderTarget};
use moon_core::session::{CoreId, CoreStore, RunDispatch, RunSwitch};
use moon_core::telegram::menu_action::OrderBan;
use moon_core::telegram::web::dto::{OrderLineDto, StrategyPendingDto, TradeRefusalDto};
use moon_core::venue::MarketKind;

use crate::TgHost;

/// Why a command was not carried out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The chat is not the owner.
    NotOwner,
    /// No such core, order or market among what the owner sees.
    NotFound,
    /// The core is not connected; nothing was sent.
    Offline,
    /// The core's command channel refused the send.
    Unavailable,
    /// The core has not sent its settings yet, so its blacklist cannot be edited.
    NotReady,
    /// The order has no strategy coin list to put its coin on: a manual order, or a strategy kind
    /// without one.
    NoList,
    /// The light station keeps no orders, so it cannot tell which to cancel; nothing was sent.
    LightStation,
}

/// Whether `chat` is the owner: the one check every command passes first.
pub(crate) fn is_owner(host: &dyn TgHost, chat: i64) -> bool {
    host.config().telegram.report_access(chat) == Some(TelegramReportAccess::Owner)
}

/// [`is_owner`] as a gate.
fn owner(host: &dyn TgHost, chat: i64) -> Result<(), Refusal> {
    if is_owner(host, chat) {
        Ok(())
    } else {
        Err(Refusal::NotOwner)
    }
}

/// The cores the owner sees, with their names, in the order the bot lists them.
pub(crate) fn owner_cores(host: &dyn TgHost) -> Vec<(CoreId, String)> {
    crate::mini_app::visible_cores(host, &TelegramReportAccess::Owner)
        .into_iter()
        .map(|(id, name, _)| (id, name))
        .collect()
}

/// Whether `core` is one of the cores the owner sees.
fn known(host: &dyn TgHost, core: CoreId) -> bool {
    owner_cores(host).iter().any(|(id, _)| *id == core)
}

/// Set one run switch on one core: sent only when the core is connected and not already there.
///
/// Returns:
///     Whether it was sent; `false` when the core already is in the asked state. A core the owner
///     does not see is `NotFound`; one not connected, `Offline`; a refused send, `Unavailable`.
pub(crate) fn run_one(
    host: &dyn TgHost,
    chat: i64,
    core: CoreId,
    switch: RunSwitch,
    on: bool,
) -> Result<bool, Refusal> {
    owner(host, chat)?;
    if !known(host, core) {
        return Err(Refusal::NotFound);
    }
    let outcome = host.session().dispatch_run(&[core], switch, on);
    if outcome.offline > 0 {
        return Err(Refusal::Offline);
    }
    if outcome.refused() > 0 {
        return Err(Refusal::Unavailable);
    }
    Ok(!outcome.sent.is_empty())
}

/// Set one run switch on several cores in one gated call.
///
/// Args:
///     cores: Requested ids; unknown ids and repeats are dropped before sending.
///
/// Returns:
///     The cores addressed and what happened to each. None of them known is `NotFound`.
pub(crate) fn run_many(
    host: &dyn TgHost,
    chat: i64,
    cores: &[CoreId],
    switch: RunSwitch,
    on: bool,
) -> Result<(Vec<CoreId>, RunDispatch), Refusal> {
    owner(host, chat)?;
    let visible: Vec<CoreId> = owner_cores(host).into_iter().map(|(id, _)| id).collect();
    let targets = crate::mini_app::scope_targets(cores, &visible);
    if targets.is_empty() {
        return Err(Refusal::NotFound);
    }
    let outcome = host.session().dispatch_run(&targets, switch, on);
    Ok((targets, outcome))
}

/// Cancel every buy order of one connected core still waiting for its fill: the chart's Cancel
/// Buy, once per market that holds one, through the core's order commands, as Panic Sell goes.
/// Positions and their sells stay. The exchange-wide Engine cancel is not used: a Hyperliquid
/// core left its pending buys in place under it (LinKvo, 04.10).
///
/// Returns:
///     How many pending buys the core held; `0` sends nothing. A light station, which keeps no
///     orders, is `LightStation` and sends nothing either.
pub(crate) fn cancel_buys(
    host: &mut dyn TgHost,
    chat: i64,
    core: CoreId,
) -> Result<usize, Refusal> {
    owner(host, chat)?;
    if !known(host, core) {
        return Err(Refusal::NotFound);
    }
    // The session refuses an unconnected core too; checking first names the reason.
    if !host.session().core_run_state(core).online {
        return Err(Refusal::Offline);
    }
    // An empty order list there says nothing about the core's buys.
    if moon_core::feed::station::profile() == Some(moon_core::feed::station::Profile::Reports) {
        return Err(Refusal::LightStation);
    }
    let buys = pending_buy_markets(host, core);
    let markets: std::collections::BTreeSet<String> = buys.iter().cloned().collect();
    for market in markets {
        host.session()
            .cancel_market_buys(core, market)
            .map_err(|_| Refusal::Unavailable)?;
    }
    Ok(buys.len())
}

/// How many buys `core` still waits to fill.
pub(crate) fn pending_buys(host: &dyn TgHost, core: CoreId) -> usize {
    pending_buy_markets(host, core).len()
}

/// The market of each buy `core` has not filled yet: not on the exchange (`None`) or a limit buy
/// waiting (`BuySet`) — the orders the feed's Cancel Buy takes.
fn pending_buy_markets(host: &dyn TgHost, core: CoreId) -> Vec<String> {
    host.session()
        .store()
        .core(core)
        .map(|data| {
            data.orders
                .iter()
                .filter(|order| {
                    !order.job_is_done && matches!(order.status.as_str(), "None" | "BuySet")
                })
                .map(|order| order.market.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// The leg of open order `uid` a page showed in `phase`, to be cancelled or moved.
///
/// The page speaks JSON and cannot carry an [`OrderTarget`], so it sends back the phase it showed.
///
/// Returns:
///     The host's own target of the order while it is still in `phase`. `None` once the order left
///     it (an entry that filled is its take from then on) or is gone.
pub(crate) fn shown_leg(
    store: &CoreStore,
    core: CoreId,
    uid: u64,
    phase: &str,
) -> Option<OrderTarget> {
    let order = store
        .core(core)?
        .orders
        .iter()
        .find(|order| order.uid == uid)?;
    (order.status == phase).then_some(order.target)
}

/// Cancel one open order in the phase the page showed it in.
///
/// Returns:
///     `NotFound` when the order is not on the core's open orders or has left that phase; nothing
///     is sent then.
pub(crate) fn cancel_order(
    host: &mut dyn TgHost,
    chat: i64,
    core: CoreId,
    uid: u64,
    phase: &str,
) -> Result<(), Refusal> {
    trading_core(host, chat, core)?;
    let Some(order) = shown_leg(host.session().store(), core, uid, phase) else {
        return Err(Refusal::NotFound);
    };
    host.session_mut()
        .cancel_order(core, order)
        .map_err(|_| Refusal::Unavailable)
}

/// Arm or disarm Panic Sell on one market, toggled only when it is not already in the asked state.
///
/// Returns:
///     The armed state after the call. A core that is not there, or a market not on its open
///     orders, is `NotFound`; a refused toggle, `Unavailable`.
pub(crate) fn panic_market(
    host: &mut dyn TgHost,
    chat: i64,
    core: CoreId,
    market: &str,
    on: bool,
) -> Result<bool, Refusal> {
    trading_core(host, chat, core)?;
    let Some(data) = host.session().store().core(core) else {
        return Err(Refusal::NotFound);
    };
    if !data.orders.iter().any(|order| order.market == market) {
        return Err(Refusal::NotFound);
    }
    if host.is_panic_armed(core, market) == on {
        return Ok(on);
    }
    if !host.toggle_panic_sell(core, market.to_string()) {
        return Err(Refusal::Unavailable);
    }
    Ok(host.is_panic_armed(core, market))
}

/// What [`panic_all`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PanicAll {
    /// Markets armed now.
    pub armed: usize,
    /// Markets that already were.
    pub already: usize,
    /// Cores skipped as not connected.
    pub offline: usize,
    /// Markets whose toggle was refused.
    pub refused: usize,
}

/// Panic-sell every market with an open position on each of `cores`, one market at a time, as
/// the desktop's Panic Sell button does.
///
/// Args:
///     cores: Requested ids; unknown ids and repeats are dropped.
///
/// Returns:
///     What happened. None of the cores known is `NotFound`.
pub(crate) fn panic_all(
    host: &mut dyn TgHost,
    chat: i64,
    cores: &[CoreId],
) -> Result<PanicAll, Refusal> {
    owner(host, chat)?;
    let visible: Vec<CoreId> = owner_cores(host).into_iter().map(|(id, _)| id).collect();
    let targets = crate::mini_app::scope_targets(cores, &visible);
    if targets.is_empty() {
        return Err(Refusal::NotFound);
    }
    let mut done = PanicAll::default();
    for core in targets {
        if !host.session().core_run_state(core).online {
            done.offline += 1;
            continue;
        }
        // Real positions only: Panic Sell arms the whole market, and one armed for an emulator
        // position would hit the next real order there.
        for market in open_position_markets(host, core, true) {
            if host.is_panic_armed(core, &market) {
                done.already += 1;
            } else if host.toggle_panic_sell(core, market) {
                done.armed += 1;
            } else {
                done.refused += 1;
            }
        }
    }
    Ok(done)
}

/// Markets where `core` holds an open position — an entry filled and not yet closed — each once;
/// with `real_only`, only positions on the exchange, not the core's emulator.
pub(crate) fn open_position_markets(
    host: &dyn TgHost,
    core: CoreId,
    real_only: bool,
) -> Vec<String> {
    let mut markets: Vec<String> = Vec::new();
    if let Some(data) = host.session().store().core(core) {
        for order in &data.orders {
            let open = order.filled && !order.job_is_done && !(real_only && order.emulator);
            if open && !markets.contains(&order.market) {
                markets.push(order.market.clone());
            }
        }
    }
    markets
}

/// Queue one core for the host's reconnect path; the next status read shows the outcome.
pub(crate) fn reconnect(host: &mut dyn TgHost, chat: i64, core: CoreId) -> Result<(), Refusal> {
    owner(host, chat)?;
    if !known(host, core) {
        return Err(Refusal::NotFound);
    }
    host.request_reconnect(core);
    Ok(())
}

/// Turn one strategy on or off without touching the core's strategy engine.
///
/// A toggle already on its way to the same state is not sent twice: the pending entry lives
/// until the core's echo or its timeout (`mini_app::dto::strategy_pending`).
///
/// Returns:
///     `Ok` once sent or already pending. A core or strategy the owner does not see is
///     `NotFound`; a refused send, `Unavailable`.
pub(crate) fn strategy_toggle(
    host: &mut dyn TgHost,
    chat: i64,
    core: CoreId,
    id: u64,
    on: bool,
) -> Result<(), Refusal> {
    owner(host, chat)?;
    if !known(host, core) {
        return Err(Refusal::NotFound);
    }
    let now = Instant::now();
    let listed = host.session().store().core(core).and_then(|data| {
        data.strategies
            .iter()
            .find(|row| row.id == id)
            .map(|row| (data.strategies_ack_rev, data.strategies_rev, row.checked))
    });
    let Some((ack_before, rev_before, checked)) = listed else {
        return Err(Refusal::NotFound);
    };
    let already = host
        .state()
        .mini_strategy_wanted
        .get(&(core, id))
        .is_some_and(|entry| {
            entry.0 == on
                && crate::mini_app::dto::strategy_pending(
                    *entry, ack_before, rev_before, checked, now,
                ) == Some(StrategyPendingDto::Pending)
        });
    if already {
        return Ok(());
    }
    host.session_mut()
        .apply_strategies(core, vec![(id, on)], None)
        .map_err(|_| Refusal::Unavailable)?;
    host.state_mut()
        .mini_strategy_wanted
        .insert((core, id), (on, now, ack_before, rev_before));
    Ok(())
}

/// Send settings edits to `core`'s strategies through the terminal's own Apply
/// (`SessionManager::edit_strategies`), so the core replays its guards and every terminal sees
/// the edit. The caller has already checked the values against the strategies it read (the Mini
/// App's editor, `mini_app::strategy_params`); this is the owner gate and the send.
///
/// Returns:
///     `Ok` once sent. A core the owner does not see is `NotFound`; a disconnected one,
///     `Offline`; a refused send, `Unavailable`.
pub(crate) fn strategy_edit(
    host: &mut dyn TgHost,
    chat: i64,
    core: CoreId,
    edits: Vec<(u64, Vec<(String, String)>)>,
) -> Result<(), Refusal> {
    owner(host, chat)?;
    if !known(host, core) {
        return Err(Refusal::NotFound);
    }
    if !host.session().core_run_state(core).online {
        return Err(Refusal::Offline);
    }
    host.session_mut()
        .edit_strategies(core, edits)
        .map_err(|error| {
            log::warn!("strategy edit on core {core} failed: {error:#}");
            Refusal::Unavailable
        })
}

/// Whether a toggle of `core`'s strategy `id` is still on its way: sent and neither echoed by the
/// core nor timed out.
pub(crate) fn strategy_waiting(host: &dyn TgHost, core: CoreId, id: u64) -> bool {
    let Some(entry) = host.state().mini_strategy_wanted.get(&(core, id)).copied() else {
        return false;
    };
    let Some(data) = host.session().store().core(core) else {
        return false;
    };
    let Some(row) = data.strategies.iter().find(|row| row.id == id) else {
        return false;
    };
    crate::mini_app::dto::strategy_pending(
        entry,
        data.strategies_ack_rev,
        data.strategies_rev,
        row.checked,
        Instant::now(),
    ) == Some(StrategyPendingDto::Pending)
}

/// Put one coin on the core's own blacklist, or with `lift` take it off.
///
/// Returns:
///     Whether a command was sent; `false` when the list already said so. A core that has not
///     sent its settings yet is `NotReady`: there is no list to edit.
pub(crate) fn core_blacklist(
    host: &dyn TgHost,
    chat: i64,
    core: CoreId,
    coin: &str,
    lift: bool,
) -> Result<bool, Refusal> {
    owner(host, chat)?;
    if !known(host, core) {
        return Err(Refusal::NotFound);
    }
    if !host.session().core_run_state(core).online {
        return Err(Refusal::Offline);
    }
    write_core_list(host, core, coin, lift)
}

/// The session's core-blacklist write, with a core whose settings are not in yet named as such.
fn write_core_list(
    host: &dyn TgHost,
    core: CoreId,
    coin: &str,
    lift: bool,
) -> Result<bool, Refusal> {
    if core_blacklist_state(host, core).is_none() {
        return Err(Refusal::NotReady);
    }
    host.session()
        .write_core_blacklist(core, coin, lift)
        .map_err(|_| Refusal::Unavailable)
}

/// `core`'s own blacklist as it last sent it: whether it is on, and its coins.
pub(crate) fn core_blacklist_state(host: &dyn TgHost, core: CoreId) -> Option<(bool, Vec<String>)> {
    let settings = host
        .session()
        .store()
        .core(core)?
        .client_settings
        .as_ref()?;
    let coins = settings
        .blacklist_text
        .split(',')
        .map(str::trim)
        .filter(|coin| !coin.is_empty())
        .map(str::to_string)
        .collect();
    Some((settings.use_blacklist, coins))
}

/// `core`'s open positions — entries filled and not yet closed — newest first.
pub(crate) fn open_orders(host: &dyn TgHost, core: CoreId) -> Vec<OrderRow> {
    let mut orders: Vec<OrderRow> = host
        .session()
        .store()
        .core(core)
        .map(|data| {
            data.orders
                .iter()
                .filter(|order| order.filled && !order.job_is_done)
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    orders.sort_by_key(|order| std::cmp::Reverse(order.uid));
    orders
}

/// One of `core`'s open positions by its uid.
pub(crate) fn open_order(host: &dyn TgHost, core: CoreId, uid: u64) -> Option<OrderRow> {
    open_orders(host, core)
        .into_iter()
        .find(|order| order.uid == uid)
}

/// An open position of a connected core the owner sees, for a command on it.
fn order_for_command(
    host: &dyn TgHost,
    chat: i64,
    core: CoreId,
    uid: u64,
) -> Result<OrderRow, Refusal> {
    owner(host, chat)?;
    if !known(host, core) {
        return Err(Refusal::NotFound);
    }
    let order = open_order(host, core, uid).ok_or(Refusal::NotFound)?;
    if !host.session().core_run_state(core).online {
        return Err(Refusal::Offline);
    }
    Ok(order)
}

/// Panic-sell one open position.
pub(crate) fn order_panic(
    host: &mut dyn TgHost,
    chat: i64,
    core: CoreId,
    uid: u64,
) -> Result<(), Refusal> {
    order_for_command(host, chat, core, uid)?;
    host.session()
        .turn_order_panic_sell(core, uid, true)
        .map_err(|_| Refusal::Unavailable)
}

/// Put an open position's coin on a blacklist: the core's own, its strategy's `CoinsBlackList`,
/// or the core's temporary list for a span, keyed by the order's market.
///
/// Returns:
///     Whether anything was sent; `false` when the coin already was listed. A manual order, or a
///     strategy whose kind has no coin list, is `NoList` for the strategy's list.
pub(crate) fn order_ban(
    host: &mut dyn TgHost,
    chat: i64,
    core: CoreId,
    uid: u64,
    ban: OrderBan,
) -> Result<bool, Refusal> {
    let order = order_for_command(host, chat, core, uid)?;
    let sent = match ban {
        OrderBan::Core => return write_core_list(host, core, &order.coin, false),
        OrderBan::Strategy => {
            let listed =
                order.strat_id != 0 && host.session().strategy_has_blacklist(core, order.strat_id);
            if !listed {
                return Err(Refusal::NoList);
            }
            host.session()
                .write_strategy_blacklist(core, order.strat_id, &order.coin, false)
        }
        OrderBan::Temp(span) => host
            .session()
            .set_temp_ban(core, order.market.clone(), Some(span.duration()))
            .map(|()| true),
    };
    sent.map_err(|_| Refusal::Unavailable)
}

/// Why a chart trading command was not carried out: one of the owner commands' refusals, or a
/// rule of the trade itself that the page names to the trader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TradeError {
    /// The owner gate, an unknown core or order, a core not connected, or a refused send.
    Command(Refusal),
    /// The command reached the trading rules and they refused it; nothing was sent.
    Rule(TradeRefusalDto),
}

impl From<Refusal> for TradeError {
    /// An owner-command refusal as it is.
    fn from(refusal: Refusal) -> Self {
        Self::Command(refusal)
    }
}

/// A chart order as the trader asked for it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ChartOrder {
    pub core: CoreId,
    pub market: String,
    /// Position side: a short only on a futures market.
    pub short: bool,
    /// Limit price, as tapped. Not snapped: the terminal's chart sends its own price unsnapped
    /// too, and the core puts it on the exchange's grid.
    pub price: f64,
    /// Order amount in USD.
    pub usd: f64,
    /// Take profit in percent, carried as the order's sell price; `None` leaves the sell to the
    /// core's own take profit.
    pub take_pct: Option<f64>,
    /// Stop distance in percent (positive); `None` keeps the core's own stop setting.
    pub stop_pct: Option<f64>,
}

/// What a chart order handed to the core: the arguments of the terminal's own `place_order`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PlacedOrder {
    /// Whether the core trades futures; on spot the order is a plain buy.
    pub futures: bool,
    pub short: bool,
    pub price: f64,
    /// Wire size, in the account's balance currency for this market.
    pub size: f64,
    pub usd: f64,
    /// Sell price the order carries; `None` sends the wire's zero ("no target").
    pub planned_sell: Option<f64>,
    /// The exit generation the order waits behind: the core's own, with the asked stop.
    pub exit: GroupExitSettings,
}

/// The longest stop distance the core keeps, in percent (`GroupExitSettings::canonical_stop_loss_pct`
/// clamps at -20).
const MAX_STOP_PCT: f64 = 20.0;

/// The checks every chart trading write passes first: the owner, a core the owner sees, and a core
/// connected now — a command queued for a core that is not would fire whenever it comes back.
fn trading_core(host: &dyn TgHost, chat: i64, core: CoreId) -> Result<(), Refusal> {
    owner(host, chat)?;
    if !known(host, core) {
        return Err(Refusal::NotFound);
    }
    if !host.session().core_run_state(core).online {
        return Err(Refusal::Offline);
    }
    Ok(())
}

/// The market type `core` trades, `None` while its venue is not known.
pub(crate) fn market_kind(host: &dyn TgHost, core: CoreId) -> Option<MarketKind> {
    host.session()
        .core_venues()
        .get(&core)
        .and_then(|venue| venue.resolved())
        .map(|venue| venue.kind)
}

/// Whether `core` trades futures: a known venue that is not spot. An unknown venue is not, so a
/// short is never sent on a guess.
pub(crate) fn trades_futures(host: &dyn TgHost, core: CoreId) -> bool {
    market_kind(host, core).is_some_and(|kind| kind != MarketKind::Spot)
}

/// The terminal's manual-trading reads over the Mini App's own state, for the rules a chart order
/// shares with the desktop (`moon_app::manual_trading`).
fn manual_view(host: &dyn TgHost) -> ManualView<'_> {
    ManualView {
        state: &host.state().mini_manual,
        session: host.session(),
        config: host.config(),
    }
}

/// Place one manual limit order from the chart, the terminal's way for an order with no manual
/// strategy (`panels/chart/trade.rs`, `place_order_at_pos`):
///
/// - the same refusals first — a market a Compact core did not load, a spot quote that is not the
///   account's ([`ManualView::manual_order_refusal`]);
/// - the size from the USD amount through the terminal's own conversion and the market's minimum
///   ([`ManualView::manual_order_size_base_for_usd`]) — below the minimum is refused, never
///   rounded up;
/// - behind the exit barrier (`sync_exit`), with the core's OWN exit generation and only the asked
///   stop written into it through the toolbar's quantization, so the barrier changes nothing else
///   the trader set on the core, and switches the core's own manual strategy off so the order
///   stays bare — as every terminal order without one does;
/// - the stop pinned at the fill by the host's stop desk ([`TgHost::stop_desk`], the terminal's own
///   where the terminal hosts the bot);
/// - the take as the order's sell price, measured from the expected fill
///   ([`ManualView::manual_expected_fill`], [`planned_sell_price`]). Always carried when asked,
///   unlike the terminal, which may leave a marketable order's sell to the core: here the core's
///   take profit is not the one the trader picked, so only the price says it.
///
/// Returns:
///     What was handed to the core. Refusals send nothing.
pub(crate) fn chart_order(
    host: &mut dyn TgHost,
    chat: i64,
    order: &ChartOrder,
) -> Result<PlacedOrder, TradeError> {
    trading_core(host, chat, order.core)?;
    let (core, market) = (order.core, order.market.as_str());
    if order.short && !trades_futures(host, core) {
        return Err(TradeError::Rule(TradeRefusalDto::ShortOnSpot));
    }
    let view = manual_view(host);
    view.manual_order_refusal(core, market).map_err(|refusal| {
        TradeError::Rule(match refusal {
            ManualOrderRefusal::CompactMissing { .. } => TradeRefusalDto::CompactMissing,
            ManualOrderRefusal::QuoteMismatch { .. } => TradeRefusalDto::QuoteMismatch,
        })
    })?;
    let Some((size, usd)) =
        view.manual_order_size_base_for_usd(core, market, order.price, order.usd)
    else {
        // Named after the fact, from the rules the conversion read: the refusal itself is the
        // terminal's, and its own log line above says which floor it met.
        let rules = host
            .session()
            .market_source()
            .order_size_rules(core, market);
        let reason = match rules {
            None => TradeRefusalDto::MarketUnknown,
            Some(rules) if rules.min_order_usd.is_some_and(|floor| order.usd < floor) => {
                TradeRefusalDto::BelowMinimum
            }
            Some(_) => TradeRefusalDto::NoRate,
        };
        return Err(TradeError::Rule(reason));
    };
    let Some(exit) = host
        .session()
        .store()
        .core(core)
        .and_then(|data| data.client_settings.as_ref())
        .map(|settings| settings.group_exit_settings())
    else {
        return Err(TradeError::Rule(TradeRefusalDto::NotReady));
    };
    let entry = view.manual_expected_fill(core, market, order.price, order.short);
    let futures = trades_futures(host, core);
    let placed = compose_order(order, futures, size, usd, exit, entry).map_err(TradeError::Rule)?;
    let (exit, planned_sell) = (placed.exit, placed.planned_sell);
    // Queued before the send, as the terminal does, so the order cannot appear before its stop is
    // looking for it; taken back below when nothing went out. On the host's own desk — the
    // terminal's, where it hosts the bot — so one desk binds every bare order of this core.
    let queued = host
        .stop_desk()
        .queue_bare_stop(core, market, order.short, exit);
    let sent = host.session().place_order(
        core,
        market.to_string(),
        order.short,
        order.price,
        size,
        None,
        exit,
        planned_sell.unwrap_or(0.0),
        true,
    );
    if sent.is_err() && queued {
        host.stop_desk().cancel_pending_stop(core, market);
    }
    sent.map_err(|_| TradeError::Command(Refusal::Unavailable))?;
    log::info!(
        "mini app chart order: core={} market={market} side={} price={} size={size} usd={usd} \
         sell={planned_sell:?} stop_on={} stop={}",
        moon_core::feed::core_label(core),
        if order.short { "short" } else { "long" },
        order.price,
        exit.stop_loss_enabled,
        exit.stop_loss_pct,
    );
    Ok(placed)
}

/// The side the terminal reads `market`'s position on, for Take and Join and for the position the
/// chart shows ([`ManualView::market_position_short`]).
pub(crate) fn position_short(host: &dyn TgHost, core: CoreId, market: &str) -> bool {
    manual_view(host).market_position_short(core, market)
}

/// The stop the core arms for an order behind `exit`, in percent (negative): the value the barrier
/// stores — snapped to the core's 0.1 % grid — and the pin uses (`StopDesk::queue_bare_stop`),
/// written as that decimal. `None` when no stop is armed.
pub(crate) fn armed_stop_pct(exit: &GroupExitSettings) -> Option<f64> {
    let pct = GroupExitSettings::wire_stop_loss_pct(exit.stop_loss_pct)?;
    (exit.stop_loss_enabled && pct < 0.0)
        .then(|| moon_core::util::fmt::round_to(f64::from(pct), 1))
        .flatten()
}

/// The pure half of a chart order: from what was read, the order the core is handed.
///
/// Args:
///     order: What the trader asked for.
///     futures: Whether the core trades futures; a spot order reports its side as a buy.
///     size: Wire size the terminal's conversion gave for `usd`.
///     usd: The USD amount it came from.
///     exit: The core's own exit generation, as its settings state it.
///     entry: Where the order is expected to fill ([`ManualView::manual_expected_fill`]).
///
/// Returns:
///     The order with the asked stop written into `exit` through the toolbar's quantization and
///     the asked take as a sell price from `entry`; `ExitOutOfRange` for a stop past the core's
///     20 % or a take no price can carry.
pub(crate) fn compose_order(
    order: &ChartOrder,
    futures: bool,
    size: f64,
    usd: f64,
    mut exit: GroupExitSettings,
    entry: f64,
) -> Result<PlacedOrder, TradeRefusalDto> {
    if let Some(stop) = order.stop_pct {
        let in_range = stop.is_finite() && stop > 0.0 && stop <= MAX_STOP_PCT;
        let applied = in_range
            && apply_group_exit_edit(&mut exit, ClientSettingsEdit::StopLossPct(-(stop as f32)))
            && apply_group_exit_edit(&mut exit, ClientSettingsEdit::PanicIfPriceDrop(true));
        if !applied {
            return Err(TradeRefusalDto::ExitOutOfRange);
        }
    }
    let planned_sell = match order.take_pct {
        Some(take) => Some(
            planned_sell_price(entry, take, order.short).ok_or(TradeRefusalDto::ExitOutOfRange)?,
        ),
        None => None,
    };
    Ok(PlacedOrder {
        futures,
        short: order.short,
        price: order.price,
        size,
        usd,
        planned_sell,
        exit,
    })
}

/// Pin the stops of the Mini App's bare chart orders as they fill, on the bot's owner tick: the
/// host's desk ([`TgHost::tick_stop_desk`]) — the station's, ticked here; the terminal's own,
/// ticked by its coordination tick and left alone here.
///
/// Cheap while nothing waits: the queue returns before reading any core.
pub(crate) fn tick_trade_stops(host: &mut dyn TgHost) {
    host.tick_stop_desk();
}

/// Whether an open order holds `line` now, so `/api/chart/move` may move it: an entry while it is
/// not filled at all (the terminal grabs one only while `fill_pct <= 0`; after any fill the limit
/// is history and the position is managed through its exit), the exit once filled, the stop
/// while it has a price. The chart's levels state the same answer (`CoinLevelDto::movable`).
pub(crate) fn line_open(filled: bool, fill_pct: f32, has_stop: bool, line: OrderLineDto) -> bool {
    match line {
        OrderLineDto::Buy => !filled && fill_pct <= 0.0,
        OrderLineDto::Take => filled,
        OrderLineDto::Stop => has_stop,
    }
}

/// Move one line of one own open order to `price`, the way the terminal's chart drag does
/// (`panels/chart/trade.rs`, `finish_order_drag`): the entry and the exit limit through
/// `move_order` — the exit's per-order Panic Sell dropped first, or the core's panic worker puts
/// the price back — and the stop through `move_order_stop_price` as a fixed price.
///
/// Returns:
///     `NotFound` for an order the core does not hold open; `NoSuchLine` for a line the order
///     does not have now — an entry already (partly) filled, an exit or a stop not yet placed, an
///     entry or an exit of an order that has left `phase`, the one the page showed.
pub(crate) fn chart_move(
    host: &mut dyn TgHost,
    chat: i64,
    core: CoreId,
    uid: u64,
    phase: &str,
    line: OrderLineDto,
    price: f64,
) -> Result<(), TradeError> {
    trading_core(host, chat, core)?;
    let Some(order) = host.session().store().core(core).and_then(|data| {
        data.orders
            .iter()
            .find(|order| order.uid == uid && !order.job_is_done)
            .cloned()
    }) else {
        return Err(Refusal::NotFound.into());
    };
    if !line_open(
        order.filled,
        order.fill_pct,
        order.stop_loss.is_some(),
        line,
    ) {
        return Err(TradeError::Rule(TradeRefusalDto::NoSuchLine));
    }
    let leg = shown_leg(host.session().store(), core, uid, phase)
        .ok_or(TradeError::Rule(TradeRefusalDto::NoSuchLine));
    let sent = match line {
        OrderLineDto::Buy => host.session().move_order(core, leg?, price),
        OrderLineDto::Take => {
            let leg = leg?;
            let panicking = host
                .session()
                .store()
                .core(core)
                .is_some_and(|data| data.order_lines.order_panic_sell(uid));
            if panicking {
                host.session()
                    .turn_order_panic_sell(core, uid, false)
                    .map_err(|_| Refusal::Unavailable)?;
            }
            host.session().move_order(core, leg, price)
        }
        OrderLineDto::Stop => {
            host.session()
                .move_order_stop_price(core, uid, OrderLinePriceKind::StopLoss, price)
        }
    };
    sent.map_err(|_| Refusal::Unavailable)?;
    log::info!(
        "mini app chart move: core={} uid={uid} line={line:?} price={price}",
        moon_core::feed::core_label(core)
    );
    Ok(())
}

/// The terminal's Take on one market: Moonbot's Move TP, then Move Open, both "parallel shift to
/// the price" on both sides, in Moonbot's dispatch order — the shipped gesture rows
/// (`MoveKindSlot::DISPATCH`, `same_hotkeys_for_move`). The core moves the position's exits while
/// any stand, otherwise the entries of one side, keeping their spacing; the side on a hedged market
/// is read as the terminal reads it ([`ManualView::market_position_short`]).
pub(crate) fn chart_take(
    host: &mut dyn TgHost,
    chat: i64,
    core: CoreId,
    market: &str,
    price: f64,
) -> Result<(), TradeError> {
    trading_core(host, chat, core)?;
    let hedge_short = position_short(host, core, market);
    let row = |sell| MoveGestureCommand {
        sell,
        kind: MoveKind::default(),
        side: MoveSide::Both,
    };
    host.session()
        .move_orders_to_price(
            core,
            market.to_string(),
            price,
            vec![row(true), row(false)],
            hedge_short,
        )
        .map_err(|_| Refusal::Unavailable)?;
    Ok(())
}

/// The chart's Cancel Buy on one market: the core's own command, sent as the terminal's button
/// sends it.
pub(crate) fn chart_cancel_buys(
    host: &mut dyn TgHost,
    chat: i64,
    core: CoreId,
    market: &str,
) -> Result<(), TradeError> {
    trading_core(host, chat, core)?;
    host.session()
        .cancel_market_buys(core, market.to_string())
        .map_err(|_| Refusal::Unavailable)?;
    Ok(())
}

/// The terminal's Join on one market: its sells joined, on the side the terminal reads for it.
pub(crate) fn chart_join(
    host: &mut dyn TgHost,
    chat: i64,
    core: CoreId,
    market: &str,
) -> Result<(), TradeError> {
    trading_core(host, chat, core)?;
    let short = position_short(host, core, market);
    host.session()
        .join_sells(core, market.to_string(), short)
        .map_err(|_| Refusal::Unavailable)?;
    Ok(())
}

/// The terminal's Split on one market: its one sell split in the "Split" hotkey's fixed parts
/// ([`SPLIT_ORDER_PARTS`]); the core does it only while exactly one sell stands.
pub(crate) fn chart_split(
    host: &mut dyn TgHost,
    chat: i64,
    core: CoreId,
    market: &str,
) -> Result<(), TradeError> {
    trading_core(host, chat, core)?;
    host.session()
        .split_order_for_market(core, market.to_string(), SPLIT_ORDER_PARTS)
        .map_err(|_| Refusal::Unavailable)?;
    Ok(())
}

/// Set one futures market's leverage, as the toolbar's Apply does — a whole number, here also
/// within the venue's bounds (1 to its maximum for this market), which the toolbar's slider holds
/// it to by its own range.
///
/// Returns:
///     `NotFutures` on spot or an unknown venue, `NotReady` while the venue's maximum is unknown,
///     `LeverageOutOfRange` for a fraction or a value outside the bounds.
pub(crate) fn chart_leverage(
    host: &mut dyn TgHost,
    chat: i64,
    core: CoreId,
    market: &str,
    leverage: f64,
) -> Result<(), TradeError> {
    trading_core(host, chat, core)?;
    if !trades_futures(host, core) {
        return Err(TradeError::Rule(TradeRefusalDto::NotFutures));
    }
    let Some(max) = host
        .session()
        .market_source()
        .market_figures(core, market, false)
        .and_then(|figures| figures.max_leverage)
    else {
        return Err(TradeError::Rule(TradeRefusalDto::NotReady));
    };
    if leverage.fract() != 0.0 || !(1.0..=f64::from(max)).contains(&leverage) {
        return Err(TradeError::Rule(TradeRefusalDto::LeverageOutOfRange));
    }
    host.session()
        .set_leverage(core, market.to_string(), leverage as i32)
        .map_err(|_| Refusal::Unavailable)?;
    log::info!(
        "mini app chart leverage: core={} market={market} -> {leverage}",
        moon_core::feed::core_label(core)
    );
    Ok(())
}
