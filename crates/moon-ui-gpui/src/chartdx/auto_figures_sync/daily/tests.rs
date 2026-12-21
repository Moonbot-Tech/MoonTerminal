use super::{archive_reaches_listing, history_from_ms, listed_ms};
use moon_core::market::trade_replay::venue_caps::KlineRoute;

const DAY: i64 = 86_400_000;

/// The history a row needs is counted in whole UTC days back from today, whatever the hour.
/// Mutation: count from `now` itself (the start would move every five minutes and the top-up memo
/// would see a new window each time).
#[test]
fn the_history_starts_whole_days_before_today() {
    let today = 20_000 * DAY;
    assert_eq!(
        history_from_ms(32, today + 13 * 3_600_000),
        today - 31 * DAY
    );
    assert_eq!(history_from_ms(32, today), today - 31 * DAY);
}

/// No listing is claimed when the bars reach the start of what was asked (the market is older),
/// when nothing is known of the venue, or when the venue was never asked: nothing in this test run
/// asked it. Mutation: take the first cached bar for the listing whenever there is one.
#[test]
fn a_listing_is_claimed_only_on_the_venues_answer() {
    let from = 19_000 * DAY;
    assert_eq!(
        listed_ms("2:00000000", "XUSDT", Some((from + DAY / 2) as f64), from),
        None
    );
    assert_eq!(listed_ms("2:00000000", "XUSDT", None, from), None);
    assert_eq!(
        listed_ms("nonsense", "XUSDT", Some((from + 90 * DAY) as f64), from),
        None
    );
    assert_eq!(
        listed_ms(
            "2:00000000",
            "NEVERASKED",
            Some((from + 90 * DAY) as f64),
            from
        ),
        None
    );
}

/// The routes whose old stretches answered with nothing mean nothing traded there are these
/// four; a depth-bounded one is never among them. Mutation: trust Hyperliquid, which keeps
/// 5 000 bars of any kind and answers empty beyond them.
#[test]
fn only_archives_from_the_listing_establish_one() {
    assert!(archive_reaches_listing(KlineRoute::BinanceUsdM));
    assert!(archive_reaches_listing(KlineRoute::Bybit));
    assert!(!archive_reaches_listing(KlineRoute::Hyperliquid));
    assert!(!archive_reaches_listing(KlineRoute::GateFutures));
}

/// One missing day is asked for — the month across it is nothing until it comes — and so is the
/// stretch before the first day; a series complete up to yesterday asks nothing, today being not
/// closed. Mutation: floor the window at two days, as the chart's general top-up does, and a single
/// lost day blanks the month, the year and all history until the 5-minute rows age out.
#[test]
fn a_single_missing_day_is_asked_for() {
    use moon_core::market::ChartCandle;
    let today = 20_000 * DAY;
    let day = |d: i64| ChartCandle {
        t_open_ms: (d * DAY) as f64,
        open: 1.0,
        high: 1.0,
        low: 1.0,
        close: 1.0,
        volume: 1.0,
        quote_volume: 1.0,
    };
    let from = today - 10 * DAY;
    let mut days: Vec<ChartCandle> = (19_990..20_000).map(day).collect();
    days.push(day(20_000));
    assert_eq!(super::missing_window(&days, from, today + 3_600_000), None);
    days.retain(|b| b.t_open_ms != (19_995 * DAY) as f64);
    let window = super::missing_window(&days, from, today + 3_600_000).expect("one day");
    assert_eq!((window.from_ms, window.to_ms), (19_995 * DAY, 19_996 * DAY));
    let window = super::missing_window(&days[3..], from - 5 * DAY, today + 3_600_000)
        .expect("before and in");
    assert_eq!(
        (window.from_ms, window.to_ms),
        (from - 5 * DAY, 19_996 * DAY)
    );
    // At 00:02 yesterday may be a lagging bucket, not a hole to ask every market for.
    days.retain(|b| b.t_open_ms != (19_999 * DAY) as f64);
    let window = super::missing_window(&days, from, today + 120_000).expect("the 15th still");
    assert_eq!(window.to_ms, 19_996 * DAY);
}
