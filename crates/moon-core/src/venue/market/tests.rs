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

/// The closed deployers MoonBot hides, names the command would cut, NUL garbage and a case
/// duplicate never reach the menu; the main book's empty name does.
#[test]
fn switchable_deployers_drop_what_the_core_could_not_trade_or_find() {
    let known = [
        ("", 0),
        ("xyz", 0),
        ("Hyna", 0),
        ("\0\0\0\0", 0),
        ("a_name_of_16_byt", 0),
        ("XYZ", 360),
        ("km2", 360),
    ];
    let names: Vec<_> = switchable_deployers(known)
        .into_iter()
        .map(|d| (d.name, d.token))
        .collect();
    assert_eq!(
        names,
        vec![
            (String::new(), "USDC"),
            ("xyz".to_string(), "USDC"),
            ("km2".to_string(), "USDH"),
        ]
    );
}

fn two_deployers() -> Vec<Deployer> {
    switchable_deployers([("", 0), ("xyz", 0)])
}

/// The picker needs a connected futures core of N13 or later with a real choice.
#[test]
fn deployer_choices_need_a_guarded_connected_futures_core_with_a_choice() {
    let futures = CoreMarket::Deployer(String::new());
    let list = two_deployers();
    let n13 = (Some(773), Some("N13"));
    assert_eq!(
        deployer_choices(Some(&futures), &list, true, n13.0, n13.1),
        Some(&list[..])
    );
    // N12 takes the command but switches with orders still open: no picker.
    assert_eq!(
        deployer_choices(Some(&futures), &list, true, Some(773), Some("N12")),
        None
    );
    assert_eq!(
        deployer_choices(Some(&futures), &list, false, n13.0, n13.1),
        None
    );
    assert_eq!(
        deployer_choices(Some(&futures), &list[..1], true, n13.0, n13.1),
        None
    );
    let spot = CoreMarket::Spot(SpotBook::Crypto);
    assert_eq!(
        deployer_choices(Some(&spot), &list, true, n13.0, n13.1),
        None
    );
    assert_eq!(deployer_choices(None, &list, true, n13.0, n13.1), None);
}

#[test]
fn the_current_deployer_is_matched_without_case() {
    assert!(CoreMarket::Deployer("xyz".to_string()).trades_on_deployer("XYZ"));
    assert!(CoreMarket::Deployer(String::new()).trades_on_deployer(""));
    assert!(!CoreMarket::Deployer(String::new()).trades_on_deployer("xyz"));
    assert!(!CoreMarket::Spot(SpotBook::Crypto).trades_on_deployer(""));
}
