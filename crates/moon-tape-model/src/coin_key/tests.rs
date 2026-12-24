use super::{coin_match_key, split_coin_list, strip_contract_suffix};

#[test]
fn match_key_folds_contract_and_case() {
    assert_eq!(coin_match_key(" btc_rp "), "BTC");
    assert_eq!(coin_match_key("BTC"), "BTC");
    assert_eq!(coin_match_key("1kFLOKI"), "1KFLOKI");
}

/// Ground truth from the report replica: 3858 of 4031 distinct coins carry no
/// underscore at all, the rest end in `_RP` or `_MMDD`; the strategy lists hold
/// base tokens.
#[test]
fn contract_suffix_only_known_tails() {
    assert_eq!(strip_contract_suffix("BTC_RP"), "BTC");
    assert_eq!(strip_contract_suffix("LTC_1230"), "LTC");
    // A coin without a contract stays as it is, unusual case included.
    assert_eq!(strip_contract_suffix("1kFLOKI"), "1kFLOKI");
    assert_eq!(strip_contract_suffix("ENA"), "ENA");
    // An unknown tail is part of the name, not a contract — keep it.
    assert_eq!(strip_contract_suffix("FOO_BAR"), "FOO_BAR");
    assert_eq!(
        strip_contract_suffix("FOO_2"),
        "FOO_2",
        "only a 4-digit MMDD"
    );
    assert_eq!(strip_contract_suffix("_RP"), "_RP");
}

/// Keep the original token spelling and discard empty entries and JSON punctuation.
#[test]
fn split_coin_list_preserves_tokens_and_handles_wire_separators() {
    let list = " [\"COIN1\",'coin1_suffix']; COIN2\r\n\tCOIN3 ";
    assert_eq!(
        split_coin_list(list).collect::<Vec<_>>(),
        ["COIN1", "coin1_suffix", "COIN2", "COIN3"]
    );
    assert_eq!(split_coin_list(" ; [ ] ").count(), 0);
}
