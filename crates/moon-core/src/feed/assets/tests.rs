use moonproto::{ExchangeCode, ExchangeTypeMask, ServerInfo};

use super::{
    BalancesState, MarketsState, build_assets, coin_margined_equity, contracts_to_coins,
    source_priced,
};

/// Exercise the published row without a market-price dependency.
fn quote_balance(
    exchange_code: Option<ExchangeCode>,
    free: f64,
    locked: f64,
    full: f64,
) -> super::GlobalBalanceRow {
    let mut balances = BalancesState::new();
    balances.global.btc_balance_total = free;
    balances.global.btc_balance_locked = locked;
    balances.global.btc_balance_full = full;
    let info = ServerInfo {
        exchange_code,
        // A server can advertise both capabilities on a spot connection.
        exchange_type_mask: Some(ExchangeTypeMask::SPOT | ExchangeTypeMask::FUTURES),
        base_currency_name: Some("USDT".into()),
        ..Default::default()
    };
    build_assets(
        &MarketsState::new(),
        Default::default(),
        Some(&balances),
        &info,
        None,
    )
    .global
}

/// Placing a spot buy order moves funds out of the free balance without reducing the total.
#[test]
fn binance_spot_keeps_locked_funds_in_the_total() {
    for (free, locked) in [(100.0, 0.0), (12.25, 87.75), (0.0, 100.0)] {
        let row = quote_balance(Some(ExchangeCode::Binance), free, locked, 0.0);
        assert!(row.usd_rate_known);
        assert_eq!(row.free_usdt, free);
        assert_eq!(row.total_usdt, 100.0);
        assert_eq!(row.btc_full, 0.0);
    }
}

/// The locked amount is only needed to reconstruct a missing Binance Spot total.
#[test]
fn reported_equity_and_other_venues_keep_their_balance_semantics() {
    let row = quote_balance(Some(ExchangeCode::Binance), 20.0, 30.0, 55.0);
    assert_eq!(row.total_usdt, 55.0);
    for code in [
        Some(ExchangeCode::FBinance),
        Some(ExchangeCode::ByBit),
        None,
    ] {
        let row = quote_balance(code, 20.0, 30.0, 0.0);
        assert_eq!(row.total_usdt, 20.0);
    }
}

/// Only fields used to compute equity must be finite.
#[test]
fn binance_spot_rejects_corrupt_balance_inputs() {
    let spot = Some(ExchangeCode::Binance);
    assert!(!quote_balance(spot, 10.0, f64::NAN, 0.0).usd_rate_known);
    assert!(!quote_balance(spot, 10.0, 5.0, f64::NAN).usd_rate_known);
    assert!(quote_balance(spot, 10.0, f64::NAN, 15.0).usd_rate_known);
}

/// Breakage: a COIN-M account holding one coin or more. Its global row is denominated in that
/// coin while the account's base currency reads as USD at rate 1, so the "dollar" equity was the
/// coin count — 1.016 BTC published as 1.02$ instead of the ~58 000$ its wallets are worth. The
/// old test compared that coin count against one dollar and stopped picking the wallets as soon
/// as the account held a whole coin.
#[test]
fn a_coin_m_account_holding_a_whole_coin_is_valued_by_its_wallets() {
    let account = crate::venue::venue(ExchangeCode::QBinance.stable_id());
    assert!(coin_margined_equity(account, true, 1.016, 58_285.0));
    assert!(coin_margined_equity(account, true, 0.42, 19_700.0));
    // A held inverse wallet whose coins are all unpriced still is not a dollar figure.
    assert!(coin_margined_equity(account, true, 1.016, 0.0));
}

/// Breakage: a USDT-margined account read from its wallets — its global row IS in dollars, and
/// a coin balance on a linear market says nothing about the margin currency.
#[test]
fn a_linear_account_keeps_its_global_equity() {
    let account = crate::venue::venue(ExchangeCode::FBinance.stable_id());
    assert!(!coin_margined_equity(account, false, 9_742.9, 46_854.0));
    // The legacy reading stays for a coin-margined account whose contract size is unknown.
    assert!(coin_margined_equity(None, false, 0.0, 46_854.0));
}

/// Other spot holdings cannot replace the quote balance when it falls below one dollar.
#[test]
fn binance_spot_keeps_a_small_quote_wallet_separate_from_coin_holdings() {
    let account = crate::venue::venue(ExchangeCode::Binance.stable_id());
    assert!(!coin_margined_equity(account, false, 0.25, 100.0));
}

/// Rebuilding on price ticks wastes a catalog allocation; reusing a changed catalog hides markets.
#[test]
fn market_names_follow_catalog_revision_and_unknown_always_rebuilds() {
    use super::cached_market_names;
    use std::sync::Arc;

    let mut cache = None;
    let first = cached_market_names(&mut cache, Some((1, 1)), || ["SYNQUOTE".into()].into());
    let same = cached_market_names(&mut cache, Some((1, 1)), || {
        panic!("unchanged catalog rebuilt")
    });
    assert!(Arc::ptr_eq(&first, &same));
    let changed = cached_market_names(&mut cache, Some((1, 2)), || {
        ["SYNQUOTE".into(), "NEWQUOTE".into()].into()
    });
    assert!(!Arc::ptr_eq(&first, &changed));
    assert!(changed.contains("NEWQUOTE"));
    let unknown = cached_market_names(&mut cache, None, || ["UNKNOWNQUOTE".into()].into());
    let unknown_again = cached_market_names(&mut cache, None, || ["OTHERQUOTE".into()].into());
    assert!(!Arc::ptr_eq(&unknown, &unknown_again));
    assert!(unknown_again.contains("OTHERQUOTE"));
}

/// A global-sourced account needs a usable base-currency rate.
#[test]
fn global_source_requires_a_finite_positive_rate() {
    assert!(source_priced(false, false, false, 1.0));
    assert!(!source_priced(false, false, false, 0.0));
    assert!(!source_priced(false, false, false, -1.0));
    assert!(!source_priced(false, false, false, f64::NAN));
    assert!(!source_priced(false, false, false, f64::INFINITY));
}

/// A corrupt `btc_full` disqualifies the global source even when the rate is perfect.
///
/// The trap this guards: `NaN.abs() > 1e-9` is false, so a non-finite `btc_full` silently took
/// the "field not published" fallback and reported available funds as though they were equity
/// — locked balance and unrealized PnL dropped, at full rendering strength.
#[test]
fn corrupt_full_disqualifies_the_global_source() {
    assert!(!source_priced(false, false, true, 1.0));
    assert!(!source_priced(false, true, true, 1.0));
}

/// A coin-margined account is judged by its wallets, which `btc_full` never fed — so the same
/// corruption must NOT disqualify it, or a healthy COIN-M account would read as unpriced.
#[test]
fn coin_margined_source_is_judged_by_its_wallets() {
    assert!(source_priced(true, true, true, 0.0));
    assert!(!source_priced(true, false, false, 1.0));
}

/// Breakage: every wallet re-dated whenever any one of them is answered — a refresh that gets a
/// fresh Spot list while the Futures request fails would stamp the old Futures list with the new
/// time, and a reader picking the newest list among an account's cores would take the stale one.
#[test]
fn a_wallet_is_dated_only_when_its_own_revision_moves() {
    let mut arrivals = super::WalletArrivals::default();
    assert_eq!(arrivals.observe([0, 0, 0], 1_000), [0, 0, 0]);
    assert_eq!(arrivals.observe([1, 2, 0], 2_000), [2_000, 2_000, 0]);
    // Spot is answered again; Futures is not.
    assert_eq!(arrivals.observe([3, 2, 0], 3_000), [3_000, 2_000, 0]);
    // A transfer between two wallets moves both of them, and only them.
    assert_eq!(arrivals.observe([3, 4, 4], 4_000), [3_000, 4_000, 4_000]);
}

/// Breakage: lists answered by a process that has gone away keeping their times — after a server
/// restart MoonProto still holds them, and dated as before they would vouch for the wallets of
/// whatever account the replacement runs. Only a wallet answered again gets a time.
#[test]
fn forgotten_arrivals_come_back_only_with_a_new_answer() {
    let mut arrivals = super::WalletArrivals::default();
    arrivals.observe([1, 2, 0], 2_000);
    arrivals.forget();
    assert_eq!(arrivals.observe([1, 2, 0], 3_000), [0, 0, 0]);
    assert_eq!(arrivals.observe([3, 2, 0], 4_000), [4_000, 0, 0]);
}

/// Breakage: an inverse position published in contracts. `(mark − entry) × size` then reads the
/// contract count as coins and inflates the PnL by `entry / contract_usd` — about 440× on a
/// 100$ BTC contract. The oracle is the inverse-contract PnL in USD,
/// `contracts × contract_usd × (mark / entry − 1)`, computed without the helper.
#[test]
fn inverse_contracts_become_coins_that_price_the_inverse_pnl() {
    let (contracts, contract_usd, entry, mark) = (88.0, 100.0, 44_000.0, 44_440.0);
    let coins = contracts_to_coins(contracts, Some(contract_usd), entry);
    let pnl = (mark - entry) * coins;
    let expected = contracts * contract_usd * (mark / entry - 1.0);
    assert!((pnl - expected).abs() < 1e-9, "{pnl} vs {expected}");
    // A short keeps its sign through the conversion.
    assert!(contracts_to_coins(-contracts, Some(contract_usd), entry) < 0.0);
}

/// Breakage: a linear market's coin size divided by a price, or an unpriced inverse size passed
/// through as if its contract count were coins.
#[test]
fn linear_sizes_pass_through_and_unpriced_inverse_sizes_are_unpriced() {
    assert_eq!(contracts_to_coins(2.5, None, 0.0), 2.5);
    assert!(contracts_to_coins(10.0, Some(10.0), 0.0).is_nan());
    assert_eq!(contracts_to_coins(0.0, Some(10.0), 0.0), 0.0);
}

/// Reported account wallets, from moonproto state to the total both surfaces show.
mod account_wallets;

/// Net shorts can arrive unsigned. A missing net direction must not reverse a hedge leg.
#[test]
fn signed_holdings_keep_both_equal_hedge_legs_visible_as_a_position() {
    use super::held_size;
    use moonproto::OrderType;
    assert_eq!(held_size(5.0, OrderType::Sell, 0.0, 0.0), -5.0);
    assert_eq!(held_size(-5.0, OrderType::Buy, 0.0, 0.0), -5.0);
    assert_eq!(held_size(0.0, OrderType::Sell, 5.0, 5.0), 5.0);
    assert_eq!(held_size(0.0, OrderType::Sell, 5.0, 6.0), -6.0);
    assert_eq!(held_size(0.0, OrderType::Sell, 0.0, 0.0), 0.0);
    assert!(held_size(f64::NAN, OrderType::Sell, 1.0, 0.0).is_nan());
}

/// A fresh spot wallet still needs its own quote and catalog before the balance snapshot arrives.
#[test]
fn an_unconfirmed_balance_publishes_only_market_metadata() {
    let info = ServerInfo {
        base_currency_name: Some("USDC".into()),
        exchange_type_mask: Some(ExchangeTypeMask::SPOT),
        ..Default::default()
    };
    let names = std::sync::Arc::new(["COINUSDC".to_owned()].into_iter().collect());
    let assets = build_assets(&MarketsState::new(), names, None, &info, None);
    assert!(!assets.futures_account);
    assert_eq!(assets.base_currency, "USDC");
    assert!(assets.markets.contains("COINUSDC"));
    assert!(assets.rows.is_empty() && !assets.global.usd_rate_known);
}
