//! Check the grammar used to locate private names in log lines.

use super::*;

/// A deleted strategy still needs an id, without an empty name token.
#[test]
fn strategy_keeps_its_id_with_or_without_a_name() {
    assert_eq!(
        strat_label(Some(55), "UNIT_01").to_string(),
        "strat 55 «UNIT_01»"
    );
    assert_eq!(strat_label(Some(55), "").to_string(), "strat 55");
    assert_eq!(strat_label(None, "NEW").to_string(), "strat ? «NEW»");
    assert_eq!(strat_label(Some(0), "NEW").to_string(), "strat ? «NEW»");
    assert_eq!(strat_label(None, "").to_string(), "strat ?");
}

/// A delimiter or line break must never leave part of a name outside the label.
#[test]
fn private_names_stay_inside_one_pair_of_quotes() {
    assert_eq!(group_label("A»B").to_string(), "group «A>B»");
    assert_eq!(preset_label("A\r\nB\tC").to_string(), "preset «A  B C»");
    assert_eq!(
        strat_label(Some(5), "A»B\nC").to_string(),
        "strat 5 «A>B C»"
    );
}
