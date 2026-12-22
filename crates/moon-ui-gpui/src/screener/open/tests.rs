//! Which exchanges a clicked coin opens on, per answer of the setting.

use std::collections::HashSet;

use moon_core::config::WindowLayout;
use moon_core::config::trade_sounds::exchange_key;
use moon_core::feed::ExchangeId;

use super::{OpenMode, name_by_double, set_name_by_double};

const BYBIT_F: ExchangeId = ExchangeId::new(2);
const BINANCE_S: ExchangeId = ExchangeId::new(3);
const BINANCE_F: ExchangeId = ExchangeId::new(4);
const BINANCE_Q: ExchangeId = ExchangeId::new(6);
const HYPER_S: ExchangeId = ExchangeId::new(12);
const HYPER_F: ExchangeId = ExchangeId::new(13);

/// Everything one trader has connected, two DEXes of Hyperliquid included.
fn connected() -> Vec<ExchangeId> {
    vec![
        BYBIT_F,
        BINANCE_S,
        BINANCE_F,
        BINANCE_Q,
        HYPER_S,
        HYPER_F,
        ExchangeId::with_dex(13, "xyz"),
        ExchangeId::with_dex(13, "flx"),
    ]
}

/// The answer for `clicked` with nothing ticked.
fn beside(mode: OpenMode, clicked: ExchangeId) -> HashSet<ExchangeId> {
    mode.exchanges_beside(Some(clicked), connected().into_iter(), &[])
}

/// A click under the default answer must stay the click it was before the setting: one coin, Main.
/// The saved key decides, so an unwritten or a foreign one is that default too.
#[test]
fn an_unset_or_unknown_answer_opens_the_coin_alone() {
    let mut layout = WindowLayout::default();
    assert_eq!(OpenMode::saved(&layout), OpenMode::Coin);
    layout.screener_open_mode = Some("everything".into());
    assert_eq!(OpenMode::saved(&layout), OpenMode::Coin);
    for mode in OpenMode::ALL {
        layout.screener_open_mode = Some(mode.key().into());
        assert_eq!(OpenMode::saved(&layout), mode);
    }

    assert!(beside(OpenMode::Coin, BINANCE_F).is_empty());
}

/// A name opens its coin with one click until the trader asks for two, and again once he takes it back.
///
/// Mutation: ship the setting on, and one click on a name stops opening the coin for everybody.
#[test]
fn a_name_waits_for_two_clicks_only_when_asked() {
    let mut layout = WindowLayout::default();
    assert!(!name_by_double(&layout));
    layout.screener_coins = Some(Default::default());
    assert!(!name_by_double(&layout));
    for on in [true, false] {
        set_name_by_double(&mut layout, on);
        assert_eq!(name_by_double(&layout), on);
    }
}

/// "Futures and spot" adds the exchange's other market from either side, and never its delivery
/// contracts or another exchange.
#[test]
fn a_pair_is_the_other_market_of_the_clicked_exchange() {
    assert_eq!(beside(OpenMode::Pair, BINANCE_F), [BINANCE_S].into());
    assert_eq!(beside(OpenMode::Pair, BINANCE_S), [BINANCE_F].into());
    // A delivery-contract row is on neither of the two, so it brings both.
    assert_eq!(
        beside(OpenMode::Pair, BINANCE_Q),
        [BINANCE_F, BINANCE_S].into()
    );
    // Bybit spot is not connected: nothing is left, and the coin opens alone.
    assert!(beside(OpenMode::Pair, BYBIT_F).is_empty());
}

/// Comparing by brand alone would answer a plain Hyperliquid click with the tokenized shares of
/// every deployer, since they all share its code.
#[test]
fn a_hip3_dex_is_an_exchange_of_its_own() {
    assert_eq!(beside(OpenMode::Pair, HYPER_F), [HYPER_S].into());
    assert!(beside(OpenMode::Pair, ExchangeId::with_dex(13, "xyz")).is_empty());

    let ticked = [exchange_key(ExchangeId::with_dex(13, "xyz"))];
    let one = OpenMode::Ticked.exchanges_beside(Some(BINANCE_F), connected().into_iter(), &ticked);
    assert_eq!(one, [ExchangeId::with_dex(13, "xyz")].into());
}

/// "All" is every connected exchange but the clicked one, however many cores name it.
#[test]
fn all_takes_every_exchange_but_the_clicked_one() {
    let twice = connected().into_iter().chain(connected());
    let all = OpenMode::All.exchanges_beside(Some(BINANCE_F), twice, &[]);
    assert_eq!(all.len(), connected().len() - 1);
    assert!(!all.contains(&BINANCE_F));
}

/// Ticks are matched against what is connected now: a tick on the clicked exchange or on one that
/// is away adds nothing, and no ticks at all leave the coin alone.
#[test]
fn ticked_takes_only_connected_exchanges_that_are_ticked() {
    let ticked: Vec<String> = [BINANCE_F, BYBIT_F, ExchangeId::new(9)]
        .map(exchange_key)
        .into();
    let picked =
        OpenMode::Ticked.exchanges_beside(Some(BINANCE_F), connected().into_iter(), &ticked);
    assert_eq!(picked, [BYBIT_F].into());
    assert!(beside(OpenMode::Ticked, BINANCE_F).is_empty());
}

/// A core that has not named its exchange yet has no pair, and the named exchanges still open.
#[test]
fn an_unidentified_core_has_no_pair() {
    let pair = OpenMode::Pair.exchanges_beside(None, connected().into_iter(), &[]);
    assert!(pair.is_empty());
    let all = OpenMode::All.exchanges_beside(None, connected().into_iter(), &[]);
    assert_eq!(all.len(), connected().len());
}
