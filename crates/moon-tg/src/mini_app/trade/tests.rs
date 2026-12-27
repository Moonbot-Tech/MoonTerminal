//! The chart's trading routes: a retried tap answered once, the order a known market rule turns a
//! tap into, and one live drive over a synthetic core.

use super::*;
use moon_app::manual_trading::ManualTrading;
use moon_core::config::{GroupExitSettings, TakeProfitMode};
use moon_core::market::{MarketQuantityUnit, OrderSizeRules};
use moon_core::telegram::web::dto::TradeRefusalDto;

/// A placed order's answer, as the ledger would keep it.
fn answer(size: &str) -> CommandResultDto {
    CommandResultDto {
        ok: true,
        sent: Some(OrderSentDto {
            side: "long",
            price: "1".into(),
            size: size.into(),
            usd: 1.0,
            planned_sell: None,
            stop_pct: None,
        }),
        ..Default::default()
    }
}

/// A repeat of an intent is answered with the first answer for ten minutes — what
/// `/api/chart/intent` reads after a lost answer — for that chat alone, and is a new tap after
/// that.
///
/// Mutation: key the ledger by intent alone, keep answers forever, or forget them within the
/// window. A second chat's tap with the same id then gets the first chat's order, an id reused an
/// hour later never sends, or an executed order reads `absent` to a page that asks a few minutes
/// later.
#[test]
fn a_repeated_intent_gets_the_first_answer_for_ten_minutes() {
    let mut ledger = IntentLedger::default();
    let t0 = Instant::now();
    ledger.put(7, "tap-0001".into(), t0, answer("50"));
    let later = t0 + Duration::from_secs(599);
    assert_eq!(ledger.get(7, "tap-0001", later), Some(answer("50")));
    assert_eq!(ledger.get(8, "tap-0001", later), None, "another chat");
    assert_eq!(ledger.get(7, "tap-0002", later), None, "another tap");
    assert_eq!(
        ledger.get(7, "tap-0001", t0 + Duration::from_secs(600)),
        None,
        "past the ten minutes"
    );
}

/// Narrowing access replaces the transport while the same bot keeps its tap replies.
#[test]
fn a_grant_change_keeps_only_the_same_bots_answers() {
    use moon_core::config::TelegramConfig;
    let mut before = TelegramConfig {
        authorized_chat_ids: vec![7, 8],
        ..Default::default()
    };
    let mut state = crate::TelegramState::new(&before, crate::HostKind::Station);
    let now = Instant::now();
    state
        .mini_trade_intents
        .put(7, "tap".into(), now, answer("50"));
    state.charts_busy = true;
    let mut saved = before.clone();
    saved.authorized_chat_ids.pop();
    crate::reconcile(&mut state, &saved, &before);
    assert!(state.charts_busy);
    assert_eq!(
        state.mini_trade_intents.get(7, "tap", now),
        Some(answer("50"))
    );

    before.token = moon_core::config::Secret::new("fixture-only");
    crate::reconcile(&mut state, &saved, &before);
    assert_eq!(state.mini_trade_intents.get(7, "tap", now), None);
}

/// The ledger stays bounded: past its cap the OLDEST answer goes, and the newest is kept.
#[test]
fn the_ledger_forgets_the_oldest_past_its_cap() {
    let mut ledger = IntentLedger::default();
    let t0 = Instant::now();
    for n in 0..=INTENT_CAP {
        ledger.put(7, format!("tap-{n:05}"), t0, answer(&n.to_string()));
    }
    assert_eq!(ledger.entries.len(), INTENT_CAP);
    assert_eq!(ledger.get(7, "tap-00000", t0), None);
    assert_eq!(
        ledger.get(7, &format!("tap-{INTENT_CAP:05}"), t0),
        Some(answer(&INTENT_CAP.to_string()))
    );
}

/// The core's own exit generation on a fixture core: take profit 3 % (Normal), stop -5 % off.
fn core_exit() -> GroupExitSettings {
    GroupExitSettings {
        take_profit_pct: 3.0,
        take_profit_mode: TakeProfitMode::Normal,
        fixed_sell_pcts: [0.5, 1.0, 1.5, 2.0, 2.5, 3.0],
        fixed_sell_slot: None,
        stop_loss_pct: -5.0,
        stop_loss_enabled: false,
        use_stop_market: true,
    }
}

/// A chart tap on a known market rule becomes exactly the order the terminal's chart would send
/// for the same numbers: the size through the terminal's collateral conversion and minimum, the
/// take as a sell price from the expected fill, the stop written into the core's own generation
/// with nothing else of it touched — and a tap below the minimum is refused, never rounded up.
///
/// The expected numbers are worked out by hand from the rules stated in the comments, not read
/// back from the code under test.
#[test]
fn a_chart_tap_is_the_terminal_order_for_a_known_rule() {
    // Linear USDT market, $5 minimum, a USDT account (rate 1): the wire size is dollars.
    let linear = OrderSizeRules {
        unit: MarketQuantityUnit::Coins,
        min_order_usd: Some(5.0),
    };
    let size =
        ManualTrading::manual_order_collateral_size(1, "BTCUSDT", 50.0, 64000.0, linear, || {
            Some(1.0)
        });
    assert_eq!(size, Ok(50.0));
    assert_eq!(
        ManualTrading::manual_order_collateral_size(1, "BTCUSDT", 4.99, 64000.0, linear, || {
            Some(1.0)
        }),
        Err(moon_app::manual_trading::ManualOrderRefusal::BelowMinimum {
            usd: 4.99,
            minimum: 5.0
        }),
        "below the minimum is refused, not rounded up to $5"
    );
    // Coin-margined contracts: the size is the coin, usd / price.
    let inverse = OrderSizeRules {
        unit: MarketQuantityUnit::Contracts(100.0),
        min_order_usd: Some(100.0),
    };
    assert_eq!(
        ManualTrading::manual_order_collateral_size(
            1,
            "BTCUSD_PERP",
            1000.0,
            50000.0,
            inverse,
            || { None }
        ),
        Ok(0.02)
    );

    // A resting long at 64000 (the ask is above it, so it fills at its own price), take 1.5 %,
    // stop 2 %: sell at 64000 × 1.015 = 64960, the core's stop at -2 % and switched on.
    let order = control::ChartOrder {
        core: 1,
        market: "BTCUSDT".into(),
        short: false,
        price: 64000.0,
        usd: 50.0,
        take_pct: Some(1.5),
        stop_pct: Some(2.0),
    };
    let placed =
        control::compose_order(&order, true, 50.0, 50.0, core_exit(), 64000.0).expect("placed");
    let want_exit = GroupExitSettings {
        stop_loss_pct: -2.0,
        stop_loss_enabled: true,
        ..core_exit()
    };
    // The sell is the f64 product the core's own formula gives, which is 64960 to within the
    // last bit; the core puts it on the exchange grid.
    let sell = placed.planned_sell.expect("a take was asked");
    assert!((sell - 64960.0).abs() < 1e-6, "{sell}");
    assert_eq!(
        placed,
        PlacedOrder {
            futures: true,
            short: false,
            price: 64000.0,
            size: 50.0,
            usd: 50.0,
            planned_sell: Some(sell),
            exit: want_exit,
        }
    );
    let sent = sent_dto(&placed);
    println!("[order] BTCUSDT long $50 @64000 tp1.5 sl2 -> {sent:?}");
    assert_eq!(sent.side, "long");
    // The same tap on a spot core is a plain buy, and says so.
    let spot =
        control::compose_order(&order, false, 50.0, 50.0, core_exit(), 64000.0).expect("spot");
    assert_eq!(sent_dto(&spot).side, "buy");
    assert_eq!((sent.size.as_str(), sent.stop_pct), ("50", Some(-2.0)));
    let sent_sell: f64 = sent
        .planned_sell
        .as_deref()
        .expect("sell")
        .parse()
        .expect("decimal");
    assert_eq!(
        sent_sell, sell,
        "the string reads back as the very price sent"
    );

    // The stop is reported as the core arms it, on its 0.1 % grid: 2.34 % arms -2.3 %.
    let fine = control::ChartOrder {
        stop_pct: Some(2.34),
        ..order.clone()
    };
    let placed =
        control::compose_order(&fine, true, 50.0, 50.0, core_exit(), 64000.0).expect("fine");
    assert_eq!(sent_dto(&placed).stop_pct, Some(-2.3));
    assert_eq!(
        control::armed_stop_pct(&core_exit()),
        None,
        "the core's stop is off"
    );

    // A marketable short tapped at 63000 with the bid at 64000 fills at the bid; its take sells
    // BELOW the fill at the core's division: 64000 / 1.02. No stop asked: the core's own stays.
    let short = control::ChartOrder {
        short: true,
        price: 63000.0,
        take_pct: Some(2.0),
        stop_pct: None,
        ..order.clone()
    };
    let placed =
        control::compose_order(&short, true, 50.0, 50.0, core_exit(), 64000.0).expect("short");
    let sell = placed.planned_sell.expect("a take was asked");
    assert!((sell - 62745.098039215685).abs() < 1e-6, "{sell}");
    assert_eq!(sent_dto(&placed).side, "short");
    assert_eq!(placed.exit, core_exit());

    // No take asked: the order carries none and the core prices its sell from its own.
    let bare = control::ChartOrder {
        take_pct: None,
        ..order.clone()
    };
    assert_eq!(
        control::compose_order(&bare, true, 50.0, 50.0, core_exit(), 64000.0)
            .expect("bare")
            .planned_sell,
        None
    );

    // A stop past the core's 20 % is refused, not clamped to 20 %.
    let wide = control::ChartOrder {
        stop_pct: Some(20.5),
        ..order
    };
    assert_eq!(
        control::compose_order(&wide, true, 50.0, 50.0, core_exit(), 64000.0),
        Err(TradeRefusalDto::ExitOutOfRange)
    );
}

/// End to end over a running session and a synthetic core — which takes commands and executes
/// none, so nothing reaches an exchange: every route answers through the dispatcher, a write to a
/// core not yet connected is refused, a repeated tap is answered without a second send, and the
/// trading rules refuse what the synthetic core cannot price (no market figures, no futures).
///
/// Counting positions as buys or missing data as zero would misreport a late cancellation.
/// `MOON_SYNTH_CORE_STATE=1` gives the core its recorded orders:
/// `MOON_SYNTH_CORE_STATE=1 cargo test -p moon-tg chart_trade_live -- --ignored --nocapture`.
#[test]
#[ignore = "drives a synthetic core; needs MOON_SYNTH_CORE_STATE=1"]
fn chart_trade_live_over_a_synthetic_core() {
    use crate::mini_app::reads::mini_cores;
    use moon_core::telegram::web::MiniAppApiRequest;
    use moon_core::telegram::web::dto::OrderLineDto;
    use std::sync::mpsc::sync_channel;

    use crate::mini_app::tests::scale::ScaleHost;

    assert!(
        std::env::var("MOON_SYNTH_CORE_STATE").is_ok_and(|v| v != "0"),
        "run with MOON_SYNTH_CORE_STATE=1"
    );
    let server = moon_core::config::ServerConfig {
        id: 1,
        uid: 1,
        name: "Synthetic 1".into(),
        active: true,
        feed: Default::default(),
        key: moon_core::config::Secret::new(""),
        replacement_key: None,
        endpoint_override: String::new(),
        endpoint_to_station: false,
        group: "Synthetic".into(),
        market: "BTCUSDT".into(),
        color: [0, 0, 0],
        synthetic: true,
        chart_bundle: String::new(),
        default_alert_strategy: 0,
        own_trade_config: false,
        strat_slots: None,
        manual_strategy: None,
        trade: None,
        transport: None,
        workspace_membership: Default::default(),
        total_mode: Default::default(),
    };
    let (wake, wakes) = moon_core::feed::feed_wake_pair();
    let mut host = ScaleHost::with_servers(vec![server], Some(wake));
    let trade = |host: &mut ScaleHost, chat: i64, intent: &str, command: ChartTradeDto| {
        let (reply, answer) = sync_channel(1);
        crate::mini_app::dispatch(
            host,
            MiniAppApiRequest::ChartTrade {
                identity: identity(chat),
                chat_id: chat,
                intent: intent.into(),
                command: command.clone(),
                reply,
            },
        );
        let result = answer.try_recv().expect("answered");
        println!("[live] {intent} {command:?} -> {result:?}");
        result
    };
    let order = |side, usd| ChartTradeDto::Order {
        core: 1,
        market: "BTCUSDT".into(),
        side,
        price: 64000.0,
        usd,
        take_pct: Some(1.5),
        stop_pct: Some(2.0),
    };

    // Before the core reports Ready it is not connected: refused, nothing sent.
    let early = trade(&mut host, 7, "tap-early-1", order(TradeSideDto::Long, 50.0))
        .expect("owner may trade");
    assert_eq!(early.error, Some(CommandErrorDto::Offline));
    assert_eq!(
        control::cancel_order(&mut host, 7, 1, 5, "BuySet"),
        Err(control::Refusal::Offline)
    );
    assert_eq!(
        control::panic_market(&mut host, 7, 1, "BTCUSDT", true),
        Err(control::Refusal::Offline)
    );
    assert_eq!(mini_cores(&host, 7).unwrap().cores[0].pending_buys, None);

    let deadline = Instant::now() + Duration::from_secs(20);
    while !host.session.core_run_state(1).online
        || host
            .session
            .store()
            .core(1)
            .is_none_or(|core| core.orders.is_empty())
    {
        assert!(
            Instant::now() < deadline,
            "the synthetic core never came up"
        );
        // The synthetic core streams its book many times a second, so a wake always comes.
        let _ = wakes.recv();
        wakes.clear();
        host.session.drain();
    }

    // The synthetic feed publishes a filled long, one resting entry and a filled short.
    assert_eq!(mini_cores(&host, 7).unwrap().cores[0].pending_buys, Some(1));

    // A chat that is not the owner is refused by the owner gate, and nothing is remembered.
    host.config.telegram.authorized_chat_ids.push(9);
    host.config.telegram.chat_profile_mut(9).core_uids.push(1);
    assert_eq!(mini_cores(&host, 9).unwrap().cores[0].pending_buys, None);
    assert!(trade(&mut host, 9, "tap-viewer", order(TradeSideDto::Long, 50.0)).is_err());
    assert_eq!(
        host.state
            .mini_trade_intents
            .get(9, "tap-viewer", Instant::now()),
        None
    );

    // A synthetic core publishes no market figures, so the terminal's sizing has no rule to
    // size by and the order is refused rather than sized on a guess.
    let unknown = trade(&mut host, 7, "tap-order-1", order(TradeSideDto::Long, 50.0))
        .expect("owner may trade");
    assert_eq!(unknown.refusal, Some(TradeRefusalDto::MarketUnknown));
    // Its venue is not known, so a short is never sent on a guess.
    let short = trade(
        &mut host,
        7,
        "tap-order-2",
        order(TradeSideDto::Short, 50.0),
    )
    .expect("owner may trade");
    assert_eq!(short.refusal, Some(TradeRefusalDto::ShortOnSpot));
    let lev = trade(
        &mut host,
        7,
        "tap-lev-1",
        ChartTradeDto::Leverage {
            core: 1,
            market: "BTCUSDT".into(),
            leverage: 5.0,
        },
    )
    .expect("owner may trade");
    assert_eq!(lev.refusal, Some(TradeRefusalDto::NotFutures));

    // Market-wide writes reach the core's command channel.
    for (intent, command) in [
        (
            "tap-take-1",
            ChartTradeDto::Take {
                core: 1,
                market: "BTCUSDT".into(),
                price: 65000.0,
            },
        ),
        (
            "tap-cancel-1",
            ChartTradeDto::CancelBuys {
                core: 1,
                market: "BTCUSDT".into(),
            },
        ),
        (
            "tap-split-1",
            ChartTradeDto::Split {
                core: 1,
                market: "BTCUSDT".into(),
            },
        ),
    ] {
        let result = trade(&mut host, 7, intent, command).expect("owner may trade");
        assert!(result.ok, "{intent}: {result:?}");
    }

    // The fixture has no single side with a pair of joinable exits.
    let join = trade(
        &mut host,
        7,
        "tap-join-01",
        ChartTradeDto::Join {
            core: 1,
            market: "BTCUSDT".into(),
            short: false,
        },
    )
    .expect("owner may trade");
    assert_eq!(join.refusal, Some(TradeRefusalDto::NoSuchLine));

    // One own order: a filled one's entry is history, its exit moves.
    let (uid, phase, filled, stop, market) = {
        let core = host.session.store().core(1).expect("core");
        let row = core
            .orders
            .iter()
            .find(|row| !row.job_is_done)
            .expect("a recorded open order");
        (
            row.uid,
            row.status.clone(),
            row.filled,
            row.stop_loss.is_some(),
            row.market.clone(),
        )
    };
    println!("[live] order uid={uid} filled={filled} stop={stop}");
    assert_eq!(
        control::panic_market(&mut host, 7, 1, &market, false),
        Ok(false)
    );
    assert_eq!(
        control::panic_market(&mut host, 8, 1, &market, true),
        Err(control::Refusal::NotOwner)
    );
    let mv = |line| ChartTradeDto::Move {
        core: 1,
        uid,
        phase: phase.clone(),
        line,
        price: 64500.0,
    };
    let buy = trade(&mut host, 7, "tap-move-buy", mv(OrderLineDto::Buy)).expect("owner");
    let take = trade(&mut host, 7, "tap-move-take", mv(OrderLineDto::Take)).expect("owner");
    if filled {
        assert_eq!(buy.refusal, Some(TradeRefusalDto::NoSuchLine));
        assert!(take.ok, "{take:?}");
    } else {
        assert!(buy.ok, "{buy:?}");
        assert_eq!(take.refusal, Some(TradeRefusalDto::NoSuchLine));
    }
    let missing = trade(
        &mut host,
        7,
        "tap-move-none",
        ChartTradeDto::Move {
            core: 1,
            uid: u64::MAX,
            phase: phase.clone(),
            line: OrderLineDto::Take,
            price: 1.0,
        },
    )
    .expect("owner");
    assert_eq!(missing.error, Some(CommandErrorDto::NotFound));

    // The same order asked about in the phase of a page that still showed the other leg.
    let other = if filled { "BuySet" } else { "SellSet" };
    let stale = trade(
        &mut host,
        7,
        "tap-move-stale",
        ChartTradeDto::Move {
            core: 1,
            uid,
            phase: other.into(),
            line: if filled {
                OrderLineDto::Take
            } else {
                OrderLineDto::Buy
            },
            price: 64500.0,
        },
    )
    .expect("owner");
    assert_eq!(stale.refusal, Some(TradeRefusalDto::NoSuchLine));
    assert_eq!(
        control::cancel_order(&mut host, 7, 1, uid, other),
        Err(control::Refusal::NotFound)
    );
    assert_eq!(control::cancel_order(&mut host, 7, 1, uid, &phase), Ok(()));

    // The same tap again gets the same answer and sends nothing: the take of a filled order is
    // the one write here that went out, and its repeat is answered from the ledger.
    let again = trade(&mut host, 7, "tap-move-take", mv(OrderLineDto::Take)).expect("owner");
    assert_eq!(again, take);
    let unknown_again =
        trade(&mut host, 7, "tap-order-1", order(TradeSideDto::Long, 50.0)).expect("owner");
    assert_eq!(unknown_again, unknown);

    // The reads: search answers from the fixture sample a synthetic core searches, and a market
    // the core does not list is not found.
    let found = super::mini_markets_search(&host, 7, 1, "BTC").expect("owner may search");
    println!("[live] search BTC -> {:?}", found.markets);
    assert_eq!(
        super::mini_chart_market(&host, 7, 1, "NOSUCHMARKETUSDT"),
        Err(MiniAppApiError::MarketUnavailable)
    );
    assert_eq!(
        super::mini_markets_search(&host, 7, 99, "BTC"),
        Err(MiniAppApiError::MarketUnavailable),
        "a core the chat does not see"
    );

    // A lost answer is resolved through the intent read: an executed intent is `done` with the
    // very answer its write gave, one never sent is `absent`. Through the dispatcher in the order
    // the owner queue delivers them — the write first, then the read sent after it.
    let intent = |host: &mut ScaleHost, name: &str| {
        let (reply, answer) = sync_channel(1);
        crate::mini_app::dispatch(
            host,
            MiniAppApiRequest::ChartIntent {
                identity: identity(7),
                chat_id: 7,
                intent: name.into(),
                reply,
            },
        );
        let dto = answer
            .try_recv()
            .expect("answered")
            .expect("owner may read");
        println!("[live] intent {name} -> {dto:?}");
        dto
    };
    let joined = trade(
        &mut host,
        7,
        "tap-join-02",
        ChartTradeDto::Join {
            core: 1,
            market: "BTCUSDT".into(),
            short: false,
        },
    )
    .expect("owner");
    let read = intent(&mut host, "tap-join-02");
    assert_eq!(
        (read.state, read.result),
        (
            moon_core::telegram::web::dto::IntentStateDto::Done,
            Some(joined)
        )
    );
    let read = intent(&mut host, "tap-never-sent");
    assert_eq!(
        (read.state, read.result),
        (moon_core::telegram::web::dto::IntentStateDto::Absent, None)
    );
    // A lone short exit is the position the phone shows. Its Join must not
    // merge the two long exits. An unfilled short entry instead leaves the long visible.
    let mut rows = vec![crate::mini_app::tests::resting_order(99.0, 101.0); 3];
    for (i, row) in rows.iter_mut().enumerate() {
        row.market = "BTCUSDT".into();
        row.uid = 41 + i as u64;
        row.filled = true;
        row.status = "SellSet".into();
    }
    rows[0].is_short = true;
    host.session.store_mut().core_mut(1).unwrap().orders = rows;
    let join = |short| ChartTradeDto::Join {
        core: 1,
        market: "BTCUSDT".into(),
        short,
    };
    assert_eq!(position(&host, 1, "BTCUSDT").unwrap().side, "short");
    let refused = trade(&mut host, 7, "shown-short", join(true)).unwrap();
    assert_eq!(refused.refusal, Some(TradeRefusalDto::NoSuchLine));
    let entry = &mut host.session.store_mut().core_mut(1).unwrap().orders[0];
    entry.status = "BuySet".into();
    entry.filled = false;
    assert_eq!(position(&host, 1, "BTCUSDT").unwrap().side, "long");
    let stale = trade(&mut host, 7, "stale-short", join(true)).unwrap();
    assert_eq!(stale.refusal, Some(TradeRefusalDto::NoSuchLine));
    let sent = trade(&mut host, 7, "shown-long", join(false)).unwrap();
    assert!(sent.ok && sent.refusal.is_none());

    if let Some(hit) = found.markets.first() {
        let market = super::mini_chart_market(&host, 7, 1, &hit.market);
        println!("[live] market {} -> {market:?}", hit.market);
    }
}

/// Synthetic verified identity; the dispatcher reads only the chat id.
fn identity(chat: i64) -> moon_core::telegram::init_data::SignedInitData {
    moon_core::telegram::init_data::SignedInitData {
        auth_date: 1,
        user: moon_core::telegram::init_data::SignedUser {
            id: chat,
            first_name: "UNIT_01".into(),
            last_name: None,
            username: None,
            language_code: None,
        },
        chat: None,
        query_id: None,
    }
}

/// The phone's order meets the desktop's refusals before anything is queued or sent: in
/// `control::chart_order`, the Compact/quote guard and the sizing come before the stop is queued
/// and before `place_order`.
///
/// Mutation: move `manual_order_refusal` after the send, or queue the stop before the refusals.
/// A spot USDC account then sends BTCUSDT from the phone, or a refused tap leaves a stop waiting
/// to bind to the next order on that market.
#[test]
fn the_phone_order_meets_the_desktop_refusals_before_any_send() {
    let control = include_str!("../../control.rs");
    let order = &control[control
        .find("pub(crate) fn chart_order(")
        .expect("chart_order")..];
    let order = &order[..order
        .find(
            "
}
",
        )
        .expect("end of chart_order")];
    let at = |needle: &str| order.find(needle).unwrap_or_else(|| panic!("{needle}"));
    for guard in [
        ".manual_order_refusal(",
        ".manual_order_size_base_for_usd(",
        "compose_order(",
    ] {
        for effect in [".queue_bare_stop(", ".place_order("] {
            assert!(at(guard) < at(effect), "{guard} after {effect}");
        }
    }
}
