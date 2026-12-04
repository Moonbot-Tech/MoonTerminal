use super::*;

fn handshake(mask: ExchangeTypeMask, dex_name: &str) -> ServerInfo {
    ServerInfo {
        exchange_type_mask: Some(mask),
        dex_name: Some(dex_name.to_string()),
        ..ServerInfo::default()
    }
}

#[test]
fn a_venue_without_the_dex_bit_has_no_book() {
    let mask = ExchangeTypeMask::FUTURES;
    assert_eq!(CoreMarket::from_handshake(&handshake(mask, "")), None);
}

#[test]
fn a_futures_core_names_its_deployer_and_the_main_book_is_empty() {
    let mask = ExchangeTypeMask::FUTURES | ExchangeTypeMask::DEX;
    assert_eq!(
        CoreMarket::from_handshake(&handshake(mask, "xyz")),
        Some(CoreMarket::Deployer("xyz".to_string()))
    );
    assert_eq!(
        CoreMarket::from_handshake(&handshake(mask, "")),
        Some(CoreMarket::Deployer(String::new()))
    );
}

/// MoonBot sends no deployer name on spot; only the Predict bit tells the two books apart.
#[test]
fn a_spot_core_reads_its_book_from_the_predict_bit() {
    let spot = ExchangeTypeMask::SPOT | ExchangeTypeMask::DEX;
    assert_eq!(
        CoreMarket::from_handshake(&handshake(spot, "")),
        Some(CoreMarket::Spot(SpotBook::Crypto))
    );
    assert_eq!(
        CoreMarket::from_handshake(&handshake(spot | ExchangeTypeMask::PREDICT, "")),
        Some(CoreMarket::Spot(SpotBook::Predict))
    );
}

#[test]
fn an_older_core_offers_no_spot_currency_list() {
    assert_eq!(spot_currencies_from_handshake(&ServerInfo::default()), None);
}

#[test]
fn offered_spot_currencies_keep_only_nameable_ones() {
    let info = ServerInfo {
        spot_currencies: Some(vec![
            BaseCurrency::USDT,
            BaseCurrency::EMPTY,
            BaseCurrency::USDC,
            BaseCurrency::UNKNOWN,
        ]),
        ..ServerInfo::default()
    };
    assert_eq!(
        spot_currencies_from_handshake(&info),
        Some(vec!["USDT".to_string(), "USDC".to_string()])
    );
}
