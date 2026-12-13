//! The Orders strategy mask: which rows a typed strategy query keeps.

use moon_core::feed::OrderRow;
use moon_core::strategy_query::StrategyQuery;

use super::{matches_strategy_mask, shown_strat_name};

/// One fixture row with the given strategy id and captured strategy name.
fn row(strat_id: u64, strat_name: &str) -> OrderRow {
    let mut row = crate::panels::orders::tests::fixture()
        .remove(0)
        .2
        .remove(0);
    row.strat_id = strat_id;
    row.strat_name = strat_name.to_string();
    row
}

/// Whether `row` survives the mask typed as `text`.
fn keeps(row: &OrderRow, text: &str) -> bool {
    matches_strategy_mask(row, &StrategyQuery::parse(text))
}

/// An empty or blank field must never hide an order: a restored layout with no mask, or a stray
/// space, shows every row.
#[test]
fn an_empty_or_blank_mask_keeps_every_row() {
    for text in ["", "   ", ","] {
        assert!(keeps(&row(7, "Drops 1m"), text), "{text:?}");
        assert!(keeps(&row(0, ""), text), "{text:?}");
    }
}

/// The report's grammar, not a second parser: any case, comma = any, space = every word.
#[test]
fn the_mask_reads_the_shared_query_grammar() {
    let drops = row(7, "Drops 1m");
    assert!(keeps(&drops, "drops"));
    assert!(keeps(&drops, "DROPS 1M"));
    assert!(keeps(&drops, "ema, drops"));
    assert!(!keeps(&drops, "drops 5m"));
    assert!(!keeps(&drops, "drops !1m"));
    // `%` and `_` are ordinary characters, not SQL wildcards.
    assert!(!keeps(&drops, "dr%ps"));
    assert!(keeps(&row(7, "a_b%c"), "_b%"));
    let tagged = row(7, "Drops [AB12]");
    assert!(keeps(&tagged, "[????]"));
    assert!(!keeps(&tagged, "[???]"));
    assert!(!keeps(&tagged, "![*]"));
}

/// A positive word hides an order whose Name cell shows a dash, and an exclusion-only mask keeps
/// it — the shared query keeps a blank name that does not contain the excluded word.
#[test]
fn a_blank_name_fails_a_positive_word_and_passes_an_exclusion() {
    for blank in [row(0, ""), row(7, "")] {
        assert!(!keeps(&blank, "drops"));
        assert!(keeps(&blank, "!test"));
    }
}

/// A hand order with no strategy shows a dash even if the row carried a name, so the mask must not
/// keep it by that name: the filter and the cell read the same text.
#[test]
fn a_hand_order_is_matched_by_the_dash_it_shows_not_by_a_stray_name() {
    let hand = row(0, "Drops 1m");
    assert_eq!(shown_strat_name(&hand), "");
    assert!(!keeps(&hand, "drops"));
}
