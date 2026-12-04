//! The kept one-minute days off a fixed set of rows: a long position's whole span, only on the
//! markets the cache holds, and nothing for a window a broken stamp stretched over years.

// NOT `use super::*`: the glob would pull in the `gpui::test` macro re-exported through the
// grandparent's `use gpui::*` and shadow `#[test]`.
use std::collections::HashMap;

use moon_core::db::ReportAxis;
use moon_core::db::ReportStamp;
use moon_core::db::tape_owners::TapeOwner;
use moon_core::market::kline_cache::MinuteInventory;

use super::super::Margins;
use super::{DAY_MS, claim_days};

const MARGINS: Margins = Margins {
    margin_ms: 60_000,
    long_position_ms: 5 * 60_000,
};

/// A closed row of core 1 on `coin`, stamped in UTC milliseconds.
fn owner(coin: &str, buy_ms: i64, close_ms: i64) -> TapeOwner {
    TapeOwner {
        core_uid: 1,
        coin: coin.into(),
        buy: ReportStamp::Millis(buy_ms),
        close: ReportStamp::Millis(close_ms),
        strategy_id: 42,
        sell_reason: "Sell Price".into(),
        buy_set_ms: None,
        kind: String::new(),
    }
}

/// The catalog's answer: every coin trades on one exchange under its own name.
fn live(owner: &TapeOwner) -> Option<(String, String)> {
    Some(("13:x".into(), owner.coin.clone()))
}

/// A three-day position keeps every day its window touches — the middle too, which only bars
/// draw, and the context the window pads around the hold (half the hold on each side: the window
/// runs from day − 2, 13:00 to day + 4, 13:00). A row on a market the cache holds no bars of keeps
/// nothing, and a row that resolves to no market at all is counted as unresolved.
///
/// Breakage: claiming the window's focus (a long position's middle loses its bars) or the bare
/// hold (the padded context the trade window draws loses its bars), claiming markets the cache
/// does not hold (the list grows with every coin ever traded), an off-by-one at the last day, or
/// an unresolved row going uncounted (the pass would replace the list and drop its days).
#[test]
fn a_long_position_keeps_every_day_of_its_window_on_the_markets_held() {
    let inventory = MinuteInventory {
        keys: vec![("13:x".into(), "SYN".into())],
        floor_day: Some(0),
    };
    let day = 20_000;
    let long = owner(
        "SYN",
        day * DAY_MS + 3_600_000,
        (day + 3) * DAY_MS + 3_600_000,
    );
    let unheld = owner("OTHER", day * DAY_MS + 3_600_000, day * DAY_MS + 7_200_000);
    let offline = owner("GHOST", day * DAY_MS + 3_600_000, day * DAY_MS + 7_200_000);
    let (days, unresolved) = claim_days(
        &inventory,
        &[&long, &unheld, &offline],
        &[ReportAxis::default()],
        &HashMap::from([(1, "USDT".to_string())]),
        MARGINS,
        |owner| (owner.coin != "GHOST").then(|| live(owner)).flatten(),
    );
    let expected: Vec<(String, String, i64)> = (day - 2..=day + 4)
        .map(|d| ("13:x".to_string(), "SYN".to_string(), d))
        .collect();
    assert_eq!(days, expected);
    assert_eq!(unresolved, 1, "the offline row the name cannot spell");
}

/// A window a broken stamp stretched over years keeps nothing, rather than every day of one
/// market for years.
#[test]
fn a_window_longer_than_a_year_keeps_nothing() {
    let inventory = MinuteInventory {
        keys: vec![("13:x".into(), "SYN".into())],
        floor_day: Some(0),
    };
    // A real entry, an exit two thousand days later: the window exists, and only the guard stops it.
    let day = 20_000;
    let broken = owner("SYN", day * DAY_MS, (day + 2_000) * DAY_MS);
    let (days, _) = claim_days(
        &inventory,
        &[&broken],
        &[ReportAxis::default()],
        &HashMap::from([(1, "USDT".to_string())]),
        MARGINS,
        live,
    );
    assert!(days.is_empty(), "{days:?}");
}
