use super::fit_to_schema;
use std::collections::HashMap;

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn names(list: &'static [&str]) -> impl Fn(&str) -> bool {
    move |key| list.contains(&key)
}

/// What a fit on a spot core produced before #1160: the zero-off leverage and mark bounds, a
/// real spot bound, and the flags the save cleared for them.
fn spot_fit() -> Vec<(String, String)> {
    pairs(&[
        ("MaxLeverage", "0"),
        ("MarkPriceMin", "0"),
        ("MarkPriceMax", "0"),
        ("BinancePriceBug", "1.5"),
        ("IgnoreBase", "NO"),
        ("IgnorePing", "NO"),
        ("IgnoreFilters", "NO"),
    ])
}

/// A spot schema without leverage and mark bounds: those leave the save, and so does the
/// `IgnoreBase` they alone cleared. The price-bug bound and the flags it needs stay.
#[test]
fn a_spot_target_loses_the_futures_bounds_and_the_flag_they_cleared() {
    let spot = names(&[
        "BinancePriceBug",
        "IgnoreBase",
        "IgnorePing",
        "IgnoreFilters",
        "Comment",
    ]);
    let fitted = fit_to_schema(spot_fit(), spot, &HashMap::new());
    assert_eq!(
        fitted,
        pairs(&[
            ("BinancePriceBug", "1.5"),
            ("IgnorePing", "NO"),
            ("IgnoreFilters", "NO"),
        ])
    );
}

/// A flag the user staged on a subheader is their request, not a consequence of a bound.
#[test]
fn a_staged_flag_stays_when_its_bounds_leave() {
    let spot = names(&[
        "BinancePriceBug",
        "IgnoreBase",
        "IgnorePing",
        "IgnoreFilters",
    ]);
    let staged = HashMap::from([("IgnoreBase", false)]);
    let fitted = fit_to_schema(spot_fit(), spot, &staged);
    assert!(fitted.contains(&("IgnoreBase".to_string(), "NO".to_string())));
    assert!(!fitted.iter().any(|(k, _)| k == "MaxLeverage"));
}

/// Leverage alone on spot: nothing is left to write, so the stamp must not claim a save.
#[test]
fn a_save_left_with_only_its_stamp_writes_nothing() {
    let changes = pairs(&[
        ("MaxLeverage", "0"),
        ("IgnoreBase", "NO"),
        ("IgnoreFilters", "NO"),
    ]);
    let spot = names(&["IgnoreBase", "IgnoreFilters", "Comment"]);
    assert!(fit_to_schema(changes, spot, &HashMap::new()).is_empty());
}

/// A futures schema shows every bound.
#[test]
fn a_target_that_shows_everything_is_unchanged() {
    let futures = names(&[
        "MaxLeverage",
        "MarkPriceMin",
        "MarkPriceMax",
        "BinancePriceBug",
        "IgnoreBase",
        "IgnorePing",
        "IgnoreFilters",
    ]);
    assert_eq!(
        fit_to_schema(spot_fit(), futures, &HashMap::new()),
        spot_fit()
    );
}
