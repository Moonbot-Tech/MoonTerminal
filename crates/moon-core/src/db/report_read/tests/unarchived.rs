//! Strategies the archive never held: named by their own trades in the picker and both masks.

use rusqlite::Connection;

use super::super::{ReportFilter, distinct_strategies};
use super::{analytics_coins, parity_expected, parity_fixture, report_coins};

/// The parity trades, whose only strategy unknown to the archive is now named by its trade.
fn fixture() -> Connection {
    let conn = parity_fixture(true);
    let named = conn
        .execute(
            "UPDATE orders_rep SET channelname = 'MoonShot: (strategy <Gone_Fast>)'
             WHERE coin = 'UNK'",
            [],
        )
        .expect("name the unknown strategy");
    assert_eq!(named, 1);
    conn
}

/// Breaks on: `distinct_strategies` falling back to the id without asking the trades, which lists
/// a bare 19-digit number in the Report's strategy picker.
#[test]
fn the_picker_shows_the_name_the_trades_carry() {
    let names = distinct_strategies(&fixture(), &ReportFilter::default())
        .expect("strategy choices")
        .into_iter()
        .map(|strategy| strategy.name)
        .collect::<Vec<_>>();
    assert!(names.contains(&"Gone_Fast".to_string()), "{names:?}");
}

/// Breaks on: either mask resolving names from the archive alone. A positive mask then never finds
/// such a strategy by the name the picker shows, and an exclusion never drops it.
#[test]
fn both_masks_find_and_exclude_a_strategy_named_by_its_trades() {
    let conn = fixture();
    for (mask, expected) in [
        ("gone", &["UNK"][..]),
        ("gone, test", &["UNK", "TST"][..]),
        ("fast !gone", &["EMA"][..]),
        (
            "!gone !test",
            &[
                "EMA", "HOOK", "CYR", "LIT", "STR", "MAN0", "MANNULL", "OTHER",
            ][..],
        ),
    ] {
        let want = parity_expected(expected);
        assert_eq!(report_coins(&conn, mask), want, "Report, mask {mask:?}");
        assert_eq!(
            analytics_coins(&conn, mask),
            want,
            "Analytics, mask {mask:?}"
        );
    }
}
