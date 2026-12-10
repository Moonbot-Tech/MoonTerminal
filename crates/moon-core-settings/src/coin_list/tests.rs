use super::split_coin_list;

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
