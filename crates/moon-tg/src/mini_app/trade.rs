//! The Mini App chart's trading routes: the market a chart trades, the market search, and the
//! owner's trading writes.
//!
//! The writes themselves are [`crate::control`]'s, on the terminal's own manual-trading rules;
//! this module turns the page's requests into those calls and their answers into the page's
//! documents, and remembers every write's answer by the page's `intent`: a repeat of the same
//! intent gets the same result and sends nothing again. A tap whose answer the page lost — a
//! `504`, a dropped connection — is resolved through [`mini_chart_intent`], which the page asks
//! until it knows whether that intent executed.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use moon_core::feed::order_math::position_qty;
use moon_core::telegram::web::MiniAppApiError;
use moon_core::telegram::web::dto::{
    ChartMarketDto, ChartPositionDto, ChartTradeDto, CommandErrorDto, CommandResultDto, IntentDto,
    IntentStateDto, MarketHitDto, MarketsDto, OrderSentDto, TradeSideDto, price_text,
};

use super::commands::miss;
use super::dto::command_hit;
use super::mini_owner;
use crate::TgHost;
use crate::control::{self, ChartOrder, PlacedOrder, TradeError};

/// How long a write's answer is kept for a repeat of its `intent`.
///
/// Ten minutes: the page asks [`mini_chart_intent`] after a lost answer, possibly from a phone
/// that slept meanwhile, and an executed intent forgotten too early reads `absent` — the page
/// would then take a placed order for one never sent.
const INTENT_TTL: Duration = Duration::from_secs(600);

/// Most answers kept at once; past it the oldest is forgotten first. A thousand trading taps within
/// [`INTENT_TTL`] is far past a person's pace, so the cap bounds memory and the TTL decides.
const INTENT_CAP: usize = 1024;

/// Most markets `POST /api/markets/search` answers with.
const SEARCH_LIMIT: usize = 30;

/// Answers to the chart's trading writes by `(chat, intent)`, oldest first, for [`INTENT_TTL`].
#[derive(Default)]
pub(crate) struct IntentLedger {
    entries: VecDeque<(i64, String, Instant, CommandResultDto)>,
}

impl IntentLedger {
    /// Forget answers older than [`INTENT_TTL`] at `now`.
    fn prune(&mut self, now: Instant) {
        while self
            .entries
            .front()
            .is_some_and(|(_, _, at, _)| now.saturating_duration_since(*at) >= INTENT_TTL)
        {
            self.entries.pop_front();
        }
    }

    /// The answer already given to `chat`'s `intent`, while it is kept.
    fn get(&mut self, chat: i64, intent: &str, now: Instant) -> Option<CommandResultDto> {
        self.prune(now);
        self.entries
            .iter()
            .find(|(c, i, _, _)| *c == chat && i == intent)
            .map(|(_, _, _, result)| result.clone())
    }

    /// Keep `result` as the answer to `chat`'s `intent`, dropping the oldest past [`INTENT_CAP`].
    fn put(&mut self, chat: i64, intent: String, now: Instant, result: CommandResultDto) {
        self.prune(now);
        while self.entries.len() >= INTENT_CAP {
            self.entries.pop_front();
        }
        self.entries.push_back((chat, intent, now, result));
    }
}

/// Whether this chat's chart write named `intent` has executed, and its answer.
///
/// Queued behind every write sent before it (`telegram::runtime::mini_app::poll`, its own Work
/// item in the owner's FIFO queue), so by the time it runs each of those writes has run and put
/// its answer in the ledger: `absent` means that intent never reached the owner, or its answer is
/// older than [`INTENT_TTL`].
///
/// Returns:
///     The state and the stored answer. `Err` is only the owner gate.
pub(super) fn mini_chart_intent(
    host: &mut dyn TgHost,
    chat_id: i64,
    intent: &str,
) -> Result<IntentDto, MiniAppApiError> {
    mini_owner(host, chat_id)?;
    let result = host
        .state_mut()
        .mini_trade_intents
        .get(chat_id, intent, Instant::now());
    Ok(IntentDto {
        state: if result.is_some() {
            IntentStateDto::Done
        } else {
            IntentStateDto::Absent
        },
        result,
    })
}

/// Run one chart trading write, or answer a repeat of its `intent` with the first answer.
///
/// Args:
///     chat_id: Paired chat that sent it.
///     intent: The page's id for the tap.
///     command: What to do.
///
/// Returns:
///     The command's result document; a refusal names its reason in `refusal`. `Err` is only the
///     owner gate, which is never remembered.
pub(super) fn mini_chart_trade(
    host: &mut dyn TgHost,
    chat_id: i64,
    intent: String,
    command: ChartTradeDto,
) -> Result<CommandResultDto, MiniAppApiError> {
    mini_owner(host, chat_id)?;
    let now = Instant::now();
    if let Some(done) = host
        .state_mut()
        .mini_trade_intents
        .get(chat_id, &intent, now)
    {
        log::info!(
            "mini app chart {}: a repeat of an answered tap, nothing sent",
            command.route()
        );
        return Ok(done);
    }
    let result = run(host, chat_id, &command);
    let outcome = match (&result.error, &result.refusal) {
        (None, _) => "sent".to_string(),
        (_, Some(refusal)) => format!("refused {refusal:?}"),
        (Some(error), None) => format!("{error:?}"),
    };
    log::info!(
        "mini app chart {}: {command:?} -> {outcome}",
        command.route()
    );
    host.state_mut()
        .mini_trade_intents
        .put(chat_id, intent, now, result.clone());
    Ok(result)
}

/// Send one command through the owner commands and put its outcome into the page's document.
fn run(host: &mut dyn TgHost, chat: i64, command: &ChartTradeDto) -> CommandResultDto {
    let done = match command {
        ChartTradeDto::Order {
            core,
            market,
            side,
            price,
            usd,
            take_pct,
            stop_pct,
        } => {
            let order = ChartOrder {
                core: *core,
                market: market.clone(),
                short: *side == TradeSideDto::Short,
                price: *price,
                usd: *usd,
                take_pct: *take_pct,
                stop_pct: *stop_pct,
            };
            return match control::chart_order(host, chat, &order) {
                Ok(placed) => CommandResultDto {
                    sent: Some(sent_dto(&placed)),
                    ..command_hit(None)
                },
                Err(error) => trade_miss(error),
            };
        }
        ChartTradeDto::Move {
            core,
            uid,
            phase,
            line,
            price,
        } => control::chart_move(host, chat, *core, *uid, phase, *line, *price),
        ChartTradeDto::Take {
            core,
            market,
            price,
        } => control::chart_take(host, chat, *core, market, *price),
        ChartTradeDto::CancelBuys { core, market } => {
            control::chart_cancel_buys(host, chat, *core, market)
        }
        ChartTradeDto::Join {
            core,
            market,
            short,
        } => control::chart_join(host, chat, *core, market, *short),
        ChartTradeDto::Split { core, market } => control::chart_split(host, chat, *core, market),
        ChartTradeDto::Leverage {
            core,
            market,
            leverage,
        } => control::chart_leverage(host, chat, *core, market, *leverage),
    };
    match done {
        Ok(()) => command_hit(None),
        Err(error) => trade_miss(error),
    }
}

/// The page's document for a refused trading write.
fn trade_miss(error: TradeError) -> CommandResultDto {
    match error {
        TradeError::Command(refusal) => miss(refusal),
        TradeError::Rule(refusal) => CommandResultDto {
            ok: false,
            error: Some(CommandErrorDto::Refused),
            refusal: Some(refusal),
            ..Default::default()
        },
    }
}

/// What a placed order handed to the core, as the page reads it.
pub(super) fn sent_dto(placed: &PlacedOrder) -> OrderSentDto {
    OrderSentDto {
        side: match (placed.futures, placed.short) {
            (false, _) => "buy",
            (true, true) => "short",
            (true, false) => "long",
        },
        price: price_text(placed.price),
        size: price_text(placed.size),
        usd: placed.usd,
        planned_sell: placed.planned_sell.map(price_text),
        stop_pct: control::armed_stop_pct(&placed.exit),
    }
}

/// The owner's name for `core`, `None` for a core the owner does not see.
fn owner_core_name(host: &dyn TgHost, core: u64) -> Option<String> {
    control::owner_cores(host)
        .into_iter()
        .find(|(id, _)| *id == core)
        .map(|(_, name)| name)
}

/// Whether `core`'s catalog lists `market` under exactly this spelling.
///
/// The one gate a chart route that takes a market from the page passes before it reads or asks
/// anything for it: the page's string is otherwise free input, and what it names would reach the
/// venue's REST gate and the fill memo. The spelling is the catalog's own, found the way the
/// terminal's header finds a market by name (`search_markets`, which also answers a coin token or
/// a prefix: only an exact name counts here).
///
/// Cost: one pass over the core's catalog, a few string comparisons per market under a
/// per-market read lock, allocating only for the (at most five) hits: far under a millisecond for
/// the thousands of markets a venue lists, so it may run on the owner thread.
///
/// False while the core's catalog has not arrived yet: a list still arriving lists nothing.
pub(super) fn market_listed(
    source: &moon_core::market::MarketDataSource,
    core: u64,
    market: &str,
) -> bool {
    source
        .search_markets(core, market, 5)
        .iter()
        .any(|listed| listed == market)
}

/// What the chart needs to trade `market` on `core`: its names, type, price grid, minimum order,
/// leverage, last price and this core's position on it.
///
/// Returns:
///     `MarketUnavailable` for a core the owner does not see or a market its catalog does not
///     list.
///     `Err` from the owner gate for a viewer.
pub(super) fn mini_chart_market(
    host: &dyn TgHost,
    chat_id: i64,
    core: u64,
    market: &str,
) -> Result<ChartMarketDto, MiniAppApiError> {
    mini_owner(host, chat_id)?;
    let name = owner_core_name(host, core).ok_or(MiniAppApiError::MarketUnavailable)?;
    let source = host.session().market_source();
    if !market_listed(&source, core, market) {
        return Err(MiniAppApiError::MarketUnavailable);
    }
    let label = source.market_label(core, market);
    let futures = control::trades_futures(host, core);
    let figures = source.market_figures(core, market, false);
    Ok(ChartMarketDto {
        core: name,
        market: market.to_string(),
        coin: label.display_coin().to_string(),
        quote: label.quote.clone(),
        futures,
        short_allowed: futures,
        price_step: source
            .price_tick(core, market)
            .map_or_else(|| "0".to_string(), price_text),
        min_order_usd: source
            .order_size_rules(core, market)
            .and_then(|rules| rules.min_order_usd),
        leverage: figures
            .as_ref()
            .and_then(|figures| figures.leverage_x)
            .map(f64::from),
        leverage_max: figures
            .as_ref()
            .and_then(|figures| figures.max_leverage)
            .map(f64::from),
        last_price: source
            .market_ticker(core, market)
            .map(|t| price_text(t.last)),
        position: position(host, core, market),
    })
}

/// This core's open position on `market`, from its open orders: every filled order not yet
/// closed, its quantity summed and its entry weighted by it, on the side the chart's Take and Join
/// act on — a hedged market shows that leg, the other when it holds nothing.
fn position(host: &dyn TgHost, core: u64, market: &str) -> Option<ChartPositionDto> {
    let data = host.session().store().core(core)?;
    // (quantity, quantity × entry) for long, then short.
    let mut legs = [(0.0_f64, 0.0_f64); 2];
    for order in data
        .orders
        .iter()
        .filter(|order| order.market == market && order.filled && !order.job_is_done)
    {
        let Some(qty) = position_qty(order).filter(|qty| qty.is_finite() && *qty > 0.0) else {
            continue;
        };
        let leg = &mut legs[usize::from(order.is_short)];
        leg.0 += qty;
        leg.1 += qty * order.buy_price;
    }
    // The leg Take and Join act on (`control::position_short`, the terminal's reading), unless
    // it holds nothing — so a hedged market shows the position those buttons move.
    let mut short = control::position_short(host, core, market);
    if legs[usize::from(short)].0 <= 0.0 {
        short = !short;
    }
    let (qty, value) = legs[usize::from(short)];
    (qty > 0.0 && value.is_finite() && value > 0.0).then(|| ChartPositionDto {
        side: if short { "short" } else { "long" },
        qty: price_text(qty),
        entry: price_text(value / qty),
    })
}

/// The markets of `core` matching `query`, ranked as the terminal's coin search ranks them
/// (moonproto's search: exact, then prefix, then contains), at most [`SEARCH_LIMIT`].
///
/// The terminal also re-reads a query typed on a Russian keyboard layout as Latin keys; that
/// normalization lives in the desktop's search box and is not applied here.
///
/// Returns:
///     `MarketUnavailable` for a core the owner does not see. `Err` from the owner gate for a
///     viewer.
pub(super) fn mini_markets_search(
    host: &dyn TgHost,
    chat_id: i64,
    core: u64,
    query: &str,
) -> Result<MarketsDto, MiniAppApiError> {
    mini_owner(host, chat_id)?;
    owner_core_name(host, core).ok_or(MiniAppApiError::MarketUnavailable)?;
    let futures = control::trades_futures(host, core);
    let markets = host
        .session()
        .market_source()
        .labelled_search(core, query, SEARCH_LIMIT)
        .into_iter()
        .map(|(market, label)| MarketHitDto {
            market,
            coin: label.display_coin().to_string(),
            quote: label.quote,
            futures,
        })
        .collect();
    Ok(MarketsDto { markets })
}

#[cfg(test)]
mod tests;
