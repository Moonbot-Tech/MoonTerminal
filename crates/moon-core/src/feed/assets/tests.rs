use super::{coin_margined_equity, contracts_to_coins, source_priced};

/// Breakage: a COIN-M account holding one coin or more. Its global row is denominated in that
/// coin while the account's base currency reads as USD at rate 1, so the "dollar" equity was the
/// coin count — 1.016 BTC published as 1.02$ instead of the ~58 000$ its wallets are worth. The
/// old test compared that coin count against one dollar and stopped picking the wallets as soon
/// as the account held a whole coin.
#[test]
fn a_coin_m_account_holding_a_whole_coin_is_valued_by_its_wallets() {
    assert!(coin_margined_equity(true, 1.016, 58_285.0));
    assert!(coin_margined_equity(true, 0.42, 19_700.0));
    // A held inverse wallet whose coins are all unpriced still is not a dollar figure.
    assert!(coin_margined_equity(true, 1.016, 0.0));
}

/// Breakage: a USDT-margined account read from its wallets — its global row IS in dollars, and
/// a coin balance on a linear market says nothing about the margin currency.
#[test]
fn a_linear_account_keeps_its_global_equity() {
    assert!(!coin_margined_equity(false, 9_742.9, 46_854.0));
    // The legacy reading stays for a coin-margined account whose contract size is unknown.
    assert!(coin_margined_equity(false, 0.0, 46_854.0));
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
