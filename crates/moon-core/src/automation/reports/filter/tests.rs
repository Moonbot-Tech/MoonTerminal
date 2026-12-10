//! The Automation filter boundary and its wire validation messages.

use super::*;
use crate::automation::reports::trade::Trade;

/// The name at the time of the trade matches too: a renamed strategy keeps its history.
#[test]
fn a_strategy_name_matches_the_name_at_trade() {
    let filter = TradeFilter {
        strategy_name: Some("MainShot".into()),
        ..Default::default()
    };
    let residual = residual(&filter, &[]).unwrap();
    let mut trade = Trade::sample(1, 7, "ACE", 1, 1.0);
    assert!(!residual.keeps(&trade));
    trade.name_at_trade = Some(std::sync::Arc::from("MainShotL"));
    assert!(residual.keeps(&trade));
}

/// Every typed filter validation failure retains its existing Automation text.
#[test]
fn filter_validation_messages_are_stable() {
    let missing = TradeFilter::default();
    assert_eq!(
        window(&missing).unwrap_err().to_string(),
        "filter.from_ms and filter.to_ms are required"
    );
    let invalid = TradeFilter {
        from_ms: Some(1),
        to_ms: Some(filter::MAX_WINDOW_MS + 2),
        ..TradeFilter::default()
    };
    assert_eq!(
        window(&invalid).unwrap_err().to_string(),
        "the window must be positive and at most 366 days"
    );
    let hold = TradeFilter {
        hold_ms_min: Some(2),
        hold_ms_max: Some(1),
        ..TradeFilter::default()
    };
    let hold_error = residual(&hold, &[]).err().expect("invalid hold bounds");
    assert_eq!(
        hold_error.to_string(),
        "hold_ms bounds must be nonnegative and ordered"
    );
    let entry = TradeFilter {
        entry: vec![filter::EntryBound {
            field: "UnlistedField".into(),
            min: Some(0.0),
            max: None,
        }],
        ..TradeFilter::default()
    };
    let entry_error = residual(&entry, &[]).err().expect("unknown entry field");
    assert_eq!(
        entry_error.to_string(),
        "entry field UnlistedField is not a tuner field"
    );
    let strategy = TradeFilter {
        strategy_ids: vec![" -5 ".into()],
        ..TradeFilter::default()
    };
    assert_eq!(
        strategy_ids(&strategy).unwrap_err().to_string(),
        "strategy id  -5  is not a decimal unsigned integer"
    );
}
