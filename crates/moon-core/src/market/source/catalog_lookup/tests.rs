use super::{exact_pair_in, spellings_on};
use crate::market::MarketLabel;
use crate::symbol::Exchange;

/// An exact pair after many same-identity hits must win even when it uses an index as its key.
/// Treating a plausible spelling as a listing would invent a market on the final miss.
#[test]
fn exact_pair_checks_raw_tokens_beyond_the_suggestion_page() {
    let label = |name: &str| {
        let (coin, quote) = match name {
            "XALPHAUSDT" => ("1000XALPHA", "USDT"),
            "@701" => ("XALPHA", "USDT"),
            key if key.starts_with('@') => ("XALPHA", "USDC"),
            _ => return None,
        };
        Some(MarketLabel {
            coin: coin.into(),
            canonic: "XALPHA".into(),
            quote: quote.into(),
            contract: None,
        })
    };
    let keys: Vec<_> = (0..64).map(|key| format!("@{key}")).collect();
    let aliases = keys.iter().map(String::as_str).chain(["@701"]);
    assert_eq!(
        exact_pair_in(Exchange::Bybit, "XALPHA", "USDT", aliases, label).as_deref(),
        Some("@701")
    );
    assert_eq!(
        exact_pair_in(
            Exchange::Bybit,
            "XALPHA",
            "USDT",
            ["@702"].into_iter(),
            label
        ),
        None
    );
    assert_eq!(
        exact_pair_in(Exchange::Bybit, "XALPHA", "BTC", std::iter::empty(), label),
        None
    );
}

/// A coin delisted after the trade is spelled in the core's ACCOUNT currency, not its quote
/// setting: a BTC-quoted setting must not turn a USDT core's tape name into `...BTC`.
#[test]
fn an_unlisted_coin_is_spelled_in_the_account_currency() {
    assert_eq!(
        spellings_on(Exchange::Bybit, "ETHBTC", Some("USDT".into()), "SPORTFUN"),
        vec!["SPORTFUNUSDT".to_string()]
    );
    assert_eq!(
        spellings_on(Exchange::Gate, "BTCUSDT", Some("USDT".into()), "SPORTFUN"),
        vec!["SPORTFUN_USDT".to_string()]
    );
}

/// Without a stated account currency the quote setting decides, and a stored value that is
/// already a market of that quote is its own only spelling — never `SPORTFUNUSDTUSDT`.
#[test]
fn the_setting_decides_without_an_account_currency_and_a_full_market_stays() {
    assert_eq!(
        spellings_on(Exchange::Bybit, "BTCUSDT", None, "SPORTFUN"),
        vec!["SPORTFUNUSDT".to_string()]
    );
    assert_eq!(
        spellings_on(
            Exchange::Bybit,
            "BTCUSDT",
            Some("USDT".into()),
            "SPORTFUNUSDT"
        ),
        vec!["SPORTFUNUSDT".to_string()]
    );
}
