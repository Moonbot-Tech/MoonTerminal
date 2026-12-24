use std::collections::HashMap;

use crate::feed::{MarketDirty, MarketDirtyFlags};
use crate::market::MarketStore;

use super::*;

#[test]
fn orderbook_cadence_phase_is_stable_and_bounded() {
    let a = cadence_phase_ms(1, "BTCUSDT", ORDERBOOK_PULL_PERIOD_MS);
    let b = cadence_phase_ms(1, "BTCUSDT", ORDERBOOK_PULL_PERIOD_MS);
    let c = cadence_phase_ms(1, "ETHUSDT", ORDERBOOK_PULL_PERIOD_MS);

    assert_eq!(a, b);
    assert!(a < ORDERBOOK_PULL_PERIOD_MS);
    assert!(c < ORDERBOOK_PULL_PERIOD_MS);
}

#[test]
fn cadence_slot_waits_until_phase_then_advances_by_period() {
    assert_eq!(cadence_slot(99, 100, 200), None);
    assert_eq!(cadence_slot(100, 100, 200), Some(0));
    assert_eq!(cadence_slot(299, 100, 200), Some(0));
    assert_eq!(cadence_slot(300, 100, 200), Some(1));
}

/// The four per-market counters, so an assertion reads as one line and a fifth counter later
/// changes one place instead of every assertion.
fn counters(revs: MarketRevisions) -> (u64, u64, u64, u64) {
    (revs.history, revs.book, revs.meta, revs.archive)
}

#[test]
fn market_dirty_flags_bump_only_their_slice_revisions() {
    let source = MarketDataSource::new(MarketStore::shared(0.0));
    let mut providers = HashMap::new();
    providers.insert(7, 42);
    source.set_provider_map(&providers);

    let initial = source.market_revisions(7, "BTCUSDT").unwrap();
    assert_eq!(counters(initial), (0, 0, 0, 0));

    source.mark_dirty(
        42,
        &[MarketDirty::new("BTCUSDT", MarketDirtyFlags::ORDERBOOK)],
    );
    let after_book = source.market_revisions(7, "BTCUSDT").unwrap();
    assert_eq!(counters(after_book), (0, 1, 0, 0));

    source.mark_dirty(
        42,
        &[MarketDirty::new(
            "BTCUSDT",
            MarketDirtyFlags::HISTORY | MarketDirtyFlags::MARKET_META,
        )],
    );
    let after_history_meta = source.market_revisions(7, "BTCUSDT").unwrap();
    // The archive counter must stay at zero here: live history arriving at the edge is what cursors
    // are for. If it moved with HISTORY, every chart would force a full reset on every trade batch.
    assert_eq!(counters(after_history_meta), (1, 1, 1, 0));

    source.mark_dirty(
        42,
        &[MarketDirty::new(
            "BTCUSDT",
            MarketDirtyFlags::HISTORY | MarketDirtyFlags::HISTORY_ARCHIVE,
        )],
    );
    let after_archive = source.market_revisions(7, "BTCUSDT").unwrap();
    assert_eq!(counters(after_archive), (2, 1, 1, 1));
}

/// The periodic force-sample passes `ALL`, so an archive bit hiding in it would order a full
/// chart reset on every wanted-market change with no archive behind it.
#[test]
fn all_dirty_flags_exclude_the_chart_archive() {
    assert!(!MarketDirtyFlags::ALL.contains(MarketDirtyFlags::HISTORY_ARCHIVE));
    assert!(MarketDirtyFlags::ALL.contains(MarketDirtyFlags::HISTORY));
}

/// Regression target: a manual order on a coin-margined market is sized in CONTRACTS. Sending the
/// USD figure itself placed a $500 order as 500 contracts — $50 000 — on the 2026-08-31 QQ run.
///
/// The discriminator is the market's own quote currency, measured on that run: `BTCUSD_PERP`,
/// `SOLUSD_260925` and `ADAUSD_PERP` all report an EMPTY quote with `contract_size` 100 / 10 / 10,
/// while `futures_type` — which looks like the authoritative settlement enum — arrives unset on
/// every one of them.
#[test]
fn a_market_without_a_quote_counts_contracts_and_a_quoted_one_counts_coins() {
    use MarketQuantityUnit::{Coins, Contracts};

    // Coin-margined: no quote currency, because the contract is denominated in USD.
    assert_eq!(
        market_quantity_unit("", 100.0),
        Some(Contracts(100.0)),
        "BTCUSD_PERP: $100 a contract"
    );
    assert_eq!(market_quantity_unit("", 10.0), Some(Contracts(10.0)));
    assert_eq!(market_quantity_unit("   ", 10.0), Some(Contracts(10.0)));
    // An empty quote with `contract_size == 1.0` is how a LINEAR Hyperliquid market presents
    // itself (`HFUN` in label_tests.rs), so the pair — not the empty quote alone — decides. Reading
    // it as contracts would send the USD figure through as a coin quantity.
    assert_eq!(market_quantity_unit("", 1.0), Some(Coins));

    // Quoted markets count coins, whatever the quote is.
    for quote in ["USDT", "USDC", "FDUSD", "USD", "BTC", "TRY", "RUB"] {
        assert_eq!(
            market_quantity_unit(quote, 1.0),
            Some(Coins),
            "{quote}-quoted markets report a coin amount"
        );
    }
    // The trap the rule exists for: a LINEAR quanto future carrying a contract size. Reading it as
    // inverse would divide the order by 10 000. Gate's `ASTEROID_USDT` is USDT-quoted.
    assert_eq!(market_quantity_unit("USDT", 10_000.0), Some(Coins));

    // No quote AND no contract value: NOT KNOWN, so a caller sizing real money refuses instead of
    // sending the USD figure as a quantity.
    assert_eq!(market_quantity_unit("", 0.0), None);
    assert_eq!(market_quantity_unit("", f64::NAN), None);
}

/// The arithmetic the QQ run got wrong, stated as numbers: a preset in USD divided by the
/// contract's value is the contract count the exchange takes.
#[test]
fn a_usd_preset_becomes_a_contract_count() {
    let contracts = |usd: f64, contract_size: f64| match market_quantity_unit("", contract_size) {
        Some(MarketQuantityUnit::Contracts(value)) => usd / value,
        other => panic!("expected a contract count, got {other:?}"),
    };
    // BTCUSD_PERP, $100 a contract: the run sent 500 and meant 5.
    assert_eq!(contracts(500.0, 100.0), 5.0);
    // SOLUSD_260925 and ADAUSD_PERP, $10 a contract: the run sent 500 and meant 50.
    assert_eq!(contracts(500.0, 10.0), 50.0);
    // Below one contract the exchange's own minimum decides; the terminal states the fraction
    // rather than rounding a money figure the user did not ask for.
    assert_eq!(contracts(50.0, 100.0), 0.5);
}

/// Regression target: `market/source/mod.rs:max_order_notional` must keep a stated cap ahead of
/// the quantity fallback, or the Screener and trading toolbar show an order size the exchange did
/// not state and an operator can size an order against the wrong limit.
#[test]
fn stated_max_order_notional_precedes_the_quantity_fallback() {
    assert_eq!(
        max_order_notional("USDT", 250.0, 4.0, 100.0, 10.0),
        MaxOrder {
            value: 250.0,
            source: MaxOrderSource::Stated,
        }
    );
}

/// Regression target: `market/source/mod.rs:max_order_notional` must multiply a linear quantity
/// cap by its ask, not by a QUANTO contract size, or the toolbar reports a maximum far above the
/// exchange limit and its order is rejected.
#[test]
fn linear_quantity_cap_uses_the_current_ask_even_with_a_contract_size() {
    assert_eq!(
        max_order_notional("USDT", 0.0, 6.0, 2.0, 10_000.0),
        MaxOrder {
            value: 12.0,
            source: MaxOrderSource::Derived,
        }
    );
}

/// Regression target: `market/source/mod.rs:max_order_notional` must convert a quote-less
/// coin-margined contract through contract size, or an operator sees a cap wrong by the price
/// factor and submits an invalid order.
#[test]
fn inverse_quantity_cap_uses_contract_size_without_an_ask() {
    assert_eq!(
        max_order_notional("", 0.0, 7.0, 50.0, 10.0),
        MaxOrder {
            value: 70.0,
            source: MaxOrderSource::Derived,
        }
    );
}

/// Regression target: `market/source/mod.rs:max_order_notional` must distinguish no exchange cap
/// from a linear cap waiting for its first ask, or the UI tells an operator that a known limit is
/// absent instead of still loading.
#[test]
fn max_order_notional_distinguishes_absent_from_pending_conversion() {
    assert_eq!(
        max_order_notional("USDT", 0.0, 0.0, 100.0, 1.0),
        MaxOrder {
            value: 0.0,
            source: MaxOrderSource::Absent,
        }
    );
    assert_eq!(
        max_order_notional("USDT", 0.0, 4.0, 0.0, 1.0),
        MaxOrder {
            value: 0.0,
            source: MaxOrderSource::Pending,
        }
    );
}

/// A hedged core keeps its legs SEPARATELY: the net size is zero while a short is open, and reading
/// the net alone would caption that market as flat. This is the same rule the Assets panel needed.
#[test]
fn a_leg_only_short_is_a_position() {
    let pos = moonproto::state::MarketBalancePosition {
        short_pos_size: 2.0,
        short_pos_price: 100.0,
        short_liq_price: 130.0,
        ..Default::default()
    };

    let (size, price, liq) = super::read::position_of(&pos);

    assert_eq!(size, Some(-2.0), "a short reads as a negative size");
    assert_eq!(price, 100.0);
    assert_eq!(liq, 130.0);
}

/// Direction is not always carried by the sign: a core can report a POSITIVE size with
/// `pos_dir == Sell`, and a caption that trusted the sign would paint that short as a long.
#[test]
fn a_positive_size_marked_sell_reads_as_a_short() {
    let pos = moonproto::state::MarketBalancePosition {
        pos_size: 3.0,
        pos_price: 50.0,
        liq_price: 70.0,
        pos_dir: moonproto::OrderType::Sell,
        ..Default::default()
    };

    let (size, ..) = super::read::position_of(&pos);

    assert_eq!(size, Some(-3.0));
}

/// A flat market has no position, and withholding the size withholds the entry and liquidation
/// prices with it — printing them beside no position would state prices nothing is held at.
#[test]
fn a_flat_market_reports_no_position() {
    let (size, price, liq) = super::read::position_of(&Default::default());
    assert_eq!((size, price, liq), (None, 0.0, 0.0));
}

/// `OrderType::Sell` is byte 0 — which is also `OrderType::default()`, what a core writes when it
/// states no direction at all. A hedge leg already knows its direction from the leg it was read
/// from, so the flag must not be consulted there: doing so printed every long-only hedge position
/// as a short.
#[test]
fn a_long_leg_stays_long_when_the_direction_flag_is_absent() {
    let pos = moonproto::state::MarketBalancePosition {
        long_pos_size: 2.0,
        long_pos_price: 100.0,
        long_liq_price: 70.0,
        // The default, i.e. "the core said nothing".
        pos_dir: moonproto::OrderType::default(),
        ..Default::default()
    };

    let (size, price, liq) = super::read::position_of(&pos);

    assert_eq!(size, Some(2.0), "a long leg is not a short");
    assert_eq!(price, 100.0);
    assert_eq!(liq, 70.0);
}

/// The reference terminal's own reading of one market, captured beside ours (BICO on OKX Futures,
/// 2026-08-24): rate `-0.2313`, next charge `7:53:37` away, on a machine at UTC+2.
///
/// Breakage: multiplying the rate printed `-23.13 %`, a funding no venue has ever charged; reading
/// the time as UTC printed `9h 55m`, exactly one zone too far.
#[test]
fn the_funding_reading_matches_the_reference_terminal() {
    let offset_ms = 2 * 3_600_000;
    // The instant the core reported, expressed on the client's clock: two hours ahead of the UTC
    // instant it means.
    let due_utc_ms = 1_756_000_000_000;
    let (pct, at_ms) = funding_from_wire(-0.2313, due_utc_ms + offset_ms, offset_ms);
    assert_eq!(pct, Some(-0.2313), "the wire value is already a percentage");
    assert_eq!(at_ms, Some(due_utc_ms), "the countdown is measured in UTC");
}

/// A machine at UTC needs no correction at all.
#[test]
fn a_utc_machine_reads_the_time_unchanged() {
    let (_, at_ms) = funding_from_wire(0.01, 1_756_000_000_000, 0);
    assert_eq!(at_ms, Some(1_756_000_000_000));
}

/// West of Greenwich the offset is negative, so the correction adds rather than subtracts.
#[test]
fn a_negative_offset_moves_the_other_way() {
    let offset_ms = -5 * 3_600_000;
    let due_utc_ms = 1_756_000_000_000;
    let (_, at_ms) = funding_from_wire(0.01, due_utc_ms + offset_ms, offset_ms);
    assert_eq!(at_ms, Some(due_utc_ms));
}

/// A venue that charges no funding says so with a zero TIME, and both halves must go quiet.
///
/// Breakage: testing the RATE instead hides a real zero — a futures market between charges — and
/// prints "0.00 %" for a spot market, which claims funding here is free rather than absent.
#[test]
fn a_market_without_funding_reports_neither_half() {
    assert_eq!(funding_from_wire(0.0, 0, 0), (None, None));
    assert_eq!(funding_from_wire(0.01, -1, 0), (None, None));
    // A real zero rate on a market that DOES charge funding still prints.
    assert_eq!(
        funding_from_wire(0.0, 1_756_000_000_000, 0),
        (Some(0.0), Some(1_756_000_000_000))
    );
}

/// A non-finite rate is dropped while the time survives: the countdown is still known.
#[test]
fn a_broken_rate_does_not_take_the_countdown_with_it() {
    let (pct, at_ms) = funding_from_wire(f64::NAN, 1_756_000_000_000, 0);
    assert_eq!(pct, None);
    assert_eq!(at_ms, Some(1_756_000_000_000));
}

/// The venue's minimum is one figure in MONEY, whatever unit the market's quantity counts.
///
/// Regression target, 2026-09-06: Gate's `STONKS_USDT` reports `min_qty=1000` — one 1000-coin
/// contract, about $17.70 at 0.0177 — and the order path compared a trader's `$200` against that
/// `1000` as if both were the same unit, refusing eight orders in a row while Moonbot placed $120
/// ones on the same contract.
#[test]
fn the_venue_minimum_is_one_money_figure_for_both_units() {
    use MarketQuantityUnit::{Coins, Contracts};

    // GateF STONKS_USDT: `max(step, 1000) * 0.0177` in a USDT quote, which is USD one for one. The
    // coin count never reaches the comparison — $200 clears a $17.70 floor.
    let floor = min_order_floor(Coins, 1000.0, 17.7, Some(1.0)).expect("a priced lot has a floor");
    assert!((floor - 17.7).abs() < 1e-9);
    assert!(200.0 > floor, "the order that was refused");
    // BB1 VELVETUSDT: 10 coins at 0.0712 is $0.71, floored by the exchange's $5 min_notional —
    // which the lot value already carries and the coin minimum alone would have missed.
    assert_eq!(min_order_floor(Coins, 10.0, 5.0, Some(1.0)), Some(5.0));
    // A quote currency that is not the dollar is converted, not assumed.
    assert_eq!(
        min_order_floor(Coins, 1.0, 0.5, Some(60_000.0)),
        Some(30_000.0)
    );

    // Coin-margined: a contract is denominated in quote currency, so the floor is the count times
    // one contract's value — no rate, no price, and never below one whole contract, which cannot be
    // split. SOLUSD_260925 is $10 a contract; BTCUSD_PERP $100.
    assert_eq!(min_order_floor(Contracts(10.0), 1.0, 0.0, None), Some(10.0));
    assert_eq!(
        min_order_floor(Contracts(100.0), 0.0, 0.0, None),
        Some(100.0)
    );
    assert_eq!(min_order_floor(Contracts(10.0), 3.0, 0.0, None), Some(30.0));
    // A broken count must not take the floor down with it: an infinite `min_qty` would multiply
    // out to infinity and be discarded as "no floor at all", letting through what one contract
    // would have stopped.
    assert_eq!(
        min_order_floor(Contracts(10.0), f64::INFINITY, 0.0, None),
        Some(10.0)
    );
    assert_eq!(
        min_order_floor(Contracts(10.0), f64::NAN, 0.0, None),
        Some(10.0)
    );
    // Its lot value is coin-priced and must never be reached for: on `BTCUSD_PERP` it reads about
    // $60 000 where one contract is $100.
    assert_eq!(
        min_order_floor(Contracts(100.0), 1.0, 60_000.0, Some(1.0)),
        Some(100.0)
    );

    // NOT KNOWN is `None`, and the caller must not block on it: the exchange rejects an undersized
    // order itself, whereas a floor invented from figures that have not arrived refuses orders the
    // venue would have taken.
    assert_eq!(
        min_order_floor(Coins, 1000.0, 17.7, None),
        None,
        "unpriceable quote"
    );
    assert_eq!(
        min_order_floor(Coins, 1000.0, 0.0, Some(1.0)),
        None,
        "no price tick yet"
    );
    assert_eq!(min_order_floor(Coins, 0.0, -5.0, Some(1.0)), None);
    assert_eq!(min_order_floor(Coins, 0.0, f64::NAN, Some(1.0)), None);
    assert_eq!(min_order_floor(Coins, 0.0, 17.7, Some(f64::NAN)), None);
    assert_eq!(min_order_floor(Coins, 0.0, 17.7, Some(0.0)), None);
    assert_eq!(
        min_order_floor(Coins, 0.0, f64::MAX, Some(f64::MAX)),
        None,
        "overflow is not a floor"
    );
}

/// Regression target: `market/source/mod.rs:position_cap` must hide a zero or non-finite
/// `bn_max_value` rather than state a cap of nothing.
#[test]
fn position_cap_hides_zero_and_non_finite() {
    use super::limits::position_cap;
    assert_eq!(position_cap(0.0), None);
    assert_eq!(position_cap(-5.0), None);
    assert_eq!(position_cap(f64::NAN), None);
    assert_eq!(position_cap(f64::INFINITY), None);
    assert_eq!(position_cap(25_000.0), Some(25_000.0));
}

/// Regression target: `limits.rs:position_cap_quote` must state a coin-margined market's cap in
/// the quote currency, like `max_order` beside it.
///
/// The edit this catches: passing the raw coin count through on a COIN-M market. Binance COIN-M
/// reports `maxQty` — 50 BTC here — and the toolbar would then compare `50` against a per-order
/// cap of `$1 000 000` and call the 50 the binding ceiling, while the real cap is $5 000 000.
#[test]
fn position_cap_is_converted_to_quote_on_a_coin_margined_market() {
    use MarketQuantityUnit::{Coins, Contracts};
    // Linear: already a quote-currency notional, untouched and independent of the price.
    assert_eq!(
        position_cap_quote(25_000.0, Some(Coins), 0.0),
        Some(25_000.0)
    );
    // Coin-margined: coins times the ask — what MoonBot's own clamp multiplies it by.
    assert_eq!(
        position_cap_quote(50.0, Some(Contracts(100.0)), 100_000.0),
        Some(5_000_000.0)
    );
    // No price yet, an unknown unit, or no stated cap: nothing to state, never the raw count.
    assert_eq!(position_cap_quote(50.0, Some(Contracts(100.0)), 0.0), None);
    assert_eq!(position_cap_quote(50.0, None, 100_000.0), None);
    assert_eq!(
        position_cap_quote(0.0, Some(Contracts(100.0)), 100_000.0),
        None
    );
}

/// A core on a venue the exchange directory does not know still resolves to a replay address —
/// its key and its own prints need no directory — carrying no venue, so a reader of the venue's
/// REST can tell it has no route; before LinKvo 15.10 it was refused outright and neither the
/// recorder nor the trade window ever saw it. A known venue keeps its venue; a core without a
/// provider has no address at all.
#[test]
fn an_unknown_venue_resolves_without_a_venue() {
    let source = MarketDataSource::new(MarketStore::shared(0.0));
    {
        let mut inner = source.inner.write().unwrap();
        inner.core_provider.insert(1, 1);
        inner.core_provider.insert(2, 2);
        inner
            .provider_exchange
            .insert(1, crate::feed::ExchangeId::new(77));
        inner
            .provider_exchange
            .insert(2, crate::feed::ExchangeId::new(4));
    }
    let unknown = source
        .replay_address(1)
        .expect("an unknown venue still resolves");
    assert_eq!(unknown.exchange_key, "77:00000000");
    assert!(unknown.venue.is_none());
    let known = source.replay_address(2).expect("a known venue resolves");
    assert_eq!(known.exchange_key, "4:00000000");
    assert_eq!(known.venue, crate::venue::venue(4));
    assert!(matches!(
        source.replay_address(3),
        Err(ReplayAddressError::NotConnected)
    ));
}
/// An exchange outside the directory has no public route to count contracts, so its tape is the
/// core's coins; a core that is not connected cannot name its exchange, let alone its contracts.
#[test]
fn venue_caps_replay_value_needs_an_exchange_not_its_terms() {
    let source = crate::fixture::unlisted::source(42);
    assert_eq!(
        source.replay_tick_value(42, "XALPHA"),
        crate::market::trade_replay::venue_caps::TickValue::Base,
    );
    assert_eq!(
        source.replay_tick_value(99, "XALPHA"),
        crate::market::trade_replay::venue_caps::TickValue::Unknown,
    );
}

#[test]
fn the_price_tick_falls_back_to_the_precision_grid() {
    use super::read::tick_or_precision;
    assert_eq!(tick_or_precision(0.0001, 2, 1.5), Some(0.0001));
    assert_eq!(tick_or_precision(0.0, 4, 1.5), Some(0.0001));
    assert_eq!(tick_or_precision(f64::NAN, 2, 1.5), Some(0.01));
    // Precision zero says nothing finer than a whole unit; the ladder keeps the glass instead.
    assert_eq!(tick_or_precision(0.0, 0, 1.5), None);
    assert_eq!(tick_or_precision(0.0, -3, 1.5), None);
    assert_eq!(tick_or_precision(0.0, 40, 1.5), None);
}

/// Hyperliquid stores a `1e-11` placeholder where the tick goes; against a price of hundreds that
/// is no grid an `f32` axis coordinate can resolve, and printing it put 11 digits on the axis
/// (#1289). A coin whose price really sits that fine keeps its tick.
#[test]
fn a_tick_finer_than_the_price_can_resolve_is_not_a_grid() {
    use super::read::tick_or_precision;
    assert_eq!(tick_or_precision(1e-11, 0, 277.53), None);
    // The same placeholder arriving as a precision of eleven decimals.
    assert_eq!(tick_or_precision(0.0, 11, 7652.07), None);
    // A placeholder tick does not hide a precision that is a grid at this price.
    assert_eq!(tick_or_precision(1e-11, 2, 277.53), Some(0.01));
    // A coin priced at a few millionths really trades on that step.
    assert_eq!(tick_or_precision(1e-11, 0, 2e-6), Some(1e-11));
    // A real exchange grid at a large price: spot BTC on a cent, today and far past 2^24 steps.
    assert_eq!(tick_or_precision(0.01, 2, 73_850.0), Some(0.01));
    assert_eq!(tick_or_precision(0.01, 2, 500_000.0), Some(0.01));
    // The placeholder is refused down to a price of one cent.
    assert_eq!(tick_or_precision(1e-11, 0, 0.0101), None);
    // No price yet: nothing is judged, and nothing is latched.
    assert_eq!(tick_or_precision(0.01, 2, 0.0), None);
}
