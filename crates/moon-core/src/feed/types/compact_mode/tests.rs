use super::*;

/// A strategy row with a whitelist, checked or not.
fn row(checked: bool, list: &str) -> StrategyRow {
    StrategyRow {
        id: 1,
        name: String::new(),
        kind: String::new(),
        kind_ordinal: 0,
        folder_path: String::new(),
        last_edit_ms: 0,
        active: Some(checked),
        checked,
        is_short: false,
        fields: vec![(
            crate::feed::FIELD_COINS_WHITE_LIST.to_string(),
            list.to_string(),
        )],
    }
}

/// Only checked strategies count, and a coin named twice in two cases is one market.
#[test]
fn counts_distinct_coins_of_checked_strategies_only() {
    let summary = compact_whitelist(&[
        row(true, "BTC, eth"),
        row(true, "ETH;SOL"),
        row(false, "DOGE"),
    ]);
    assert_eq!(summary.checked, 2);
    assert_eq!(summary.with_list, 2);
    assert_eq!(summary.coins, 3);
    assert!(!summary.loads_nothing());
}

/// Checked strategies without a whitelist leave the core with only its reference BTC.
#[test]
fn checked_strategies_without_a_list_load_nothing() {
    let summary = compact_whitelist(&[row(true, ""), row(false, "BTC")]);
    assert_eq!(summary.checked, 1);
    assert_eq!(summary.with_list, 0);
    assert!(summary.loads_nothing());
}

/// A wildcard entry is not a coin: it is counted apart and keeps the list from reading empty.
#[test]
fn a_wildcard_is_counted_apart() {
    let summary = compact_whitelist(&[row(true, "1000*, BTC")]);
    assert_eq!(summary.coins, 1);
    assert_eq!(summary.masks, 1);
    assert!(!summary.loads_nothing());
}

/// Past the limit the core drops coins; at the limit it does not.
#[test]
fn over_the_limit_only_past_four_hundred() {
    let list = |n: usize| {
        (0..n)
            .map(|i| format!("C{i}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    assert!(!compact_whitelist(&[row(true, &list(400))]).over_limit());
    assert!(compact_whitelist(&[row(true, &list(401))]).over_limit());
}
