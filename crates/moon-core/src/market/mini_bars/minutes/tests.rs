//! Which minute a price in memory belongs to, and what a minute knows of itself.

use moonproto::MoonTime;
use moonproto::state::TradeHistoryRow;

use super::*;

/// A minute boundary.
const T0: i64 = 1_800_000_000_000;

/// A group `s` seconds after [`T0`].
fn group(s: i64, low: f32, high: f32) -> MiniCandle {
    MiniCandle {
        time: MoonTime::from_unix_millis(T0 + s * 1_000),
        cnt: 2,
        min_price: low,
        max_price: high,
        buy_vol: 60.0,
        sell_vol: 40.0,
    }
}

fn trade(s: i64, price: f32) -> TradeHistoryRow {
    TradeHistoryRow {
        time: MoonTime::from_unix_millis(T0 + s * 1_000),
        price,
        qty: 1.0,
    }
}

/// The minutes of a memory that began long before `groups` and `trades`.
fn fold(groups: &[MiniCandle], trades: &[TradeHistoryRow]) -> LiveMinutes {
    fold_from(T0 - 3_600_000, groups, trades)
}

fn fold_from(oldest_ms: i64, groups: &[MiniCandle], trades: &[TradeHistoryRow]) -> LiveMinutes {
    let mut fold = Fold::default();
    for group in groups {
        fold.add_group(*group);
    }
    for row in trades {
        fold.add_trade(row);
    }
    fold.finish(oldest_ms, T0 + 3_600_000)
}

/// `(minute, low, high)` of every bar, and whether it has a body.
fn seen(bars: &[ChartCandle]) -> Vec<(i64, f32, f32, bool)> {
    bars.iter()
        .map(|b| {
            let minute = (b.t_open_ms as i64 - T0) / MINUTE_MS;
            (minute, b.low, b.high, has_open_and_close(b))
        })
        .collect()
}

fn minute(n: i64, low: f32, high: f32) -> ChartCandle {
    ChartCandle {
        open: low,
        close: high,
        ..range_bar(T0 + n * MINUTE_MS, low, high, 1.0)
    }
}

/// Groups give a range and no body; the trades after them give candles. A minute half in groups and
/// half in trades has the range of both and no open anybody saw.
///
/// Breakage: the first trade left in the ring taken for the minute's open, which is a body the
/// market never had.
#[test]
fn a_minute_has_a_body_only_when_all_its_trades_are_there() {
    let groups = [
        group(3, 99.0, 101.0),
        group(30, 98.0, 100.0),
        group(70, 97.0, 98.0),
    ];
    let trades = [trade(100, 97.5), trade(125, 96.0), trade(130, 99.0)];
    let bars = fold(&groups, &trades).over(&[], T0 + 180_000);
    assert_eq!(
        seen(&bars),
        [
            (0, 98.0, 101.0, false),
            (1, 97.0, 98.0, false),
            (2, 96.0, 99.0, true),
        ]
    );
    assert_eq!((bars[2].open, bars[2].close), (96.0, 99.0));
    assert_eq!(bars[0].quote_volume, 200.0);
}

/// A group that began two seconds before the minute ended is of both. What either of them reached
/// anyway is given to neither; what none did goes to the one that came nearer, once.
///
/// Breakage: the whole range put into the minute of its first trade — the high of 12:01 is then
/// drawn at 12:00 whenever the market trades without a pause.
#[test]
fn a_group_across_two_minutes_puts_no_price_into_both() {
    let around = |shared| {
        let groups = [group(20, 99.0, 100.0), shared, group(80, 101.0, 104.0)];
        seen(&fold(&groups, &[]).over(&[], T0 + 180_000))
    };
    // 103 was reached in the second minute, 99.5 in the first.
    let known = [(0, 99.0, 100.0, false), (1, 101.0, 104.0, false)];
    assert_eq!(around(group(58, 99.5, 103.0)), known);
    // Neither went to 105 or to 98.
    let beyond = [(0, 98.0, 100.0, false), (1, 101.0, 105.0, false)];
    assert_eq!(around(group(58, 98.0, 105.0)), beyond);
    // One trade is in its own minute, and so is a group the next one began before the minute ended.
    let one = MiniCandle {
        cnt: 1,
        ..group(58, 105.0, 105.0)
    };
    assert_eq!(around(one)[0], (0, 99.0, 105.0, false));
}

/// The exchange's own candle of a minute says which of the two a shared price is not of; and nothing
/// moves a candle that is whole.
#[test]
fn a_shared_price_goes_where_the_candle_says_it_can() {
    let groups = [
        group(20, 99.0, 100.0),
        group(58, 99.5, 105.0),
        group(80, 101.0, 104.0),
    ];
    let stored = [minute(0, 98.5, 100.5)];
    let bars = fold(&groups, &[]).over(&stored, T0 + 180_000);
    assert_eq!(
        seen(&bars),
        [(0, 98.5, 100.5, true), (1, 101.0, 105.0, false)]
    );
    let stored = [minute(0, 98.5, 100.5), minute(1, 100.5, 104.5)];
    let bars = fold(&groups, &[]).over(&stored, T0 + 180_000);
    assert_eq!(bars, stored);
}

/// The only group of its minute is a bar of that minute, and the minute it may have run on into has
/// no open: its first trade may be the group's.
#[test]
fn a_lone_shared_group_is_a_bar_and_takes_the_next_open() {
    let bars = fold(
        &[group(58, 99.0, 100.0)],
        &[trade(62, 100.5), trade(80, 101.0)],
    )
    .over(&[], T0 + 180_000);
    assert_eq!(
        seen(&bars),
        [(0, 99.0, 100.0, false), (1, 100.5, 101.0, false)]
    );
}

/// The minute the terminal connected in is not a bar, unless it is still forming; a stored one of
/// that minute is.
#[test]
fn the_minute_memory_begins_in_is_left_out() {
    let live = || fold_from(T0 + 20_000, &[], &[trade(20, 100.0), trade(70, 101.0)]);
    assert_eq!(
        seen(&live().over(&[], T0 + 180_000)),
        [(1, 101.0, 101.0, true)]
    );
    let stored = [minute(0, 98.5, 100.5)];
    let bars = live().over(&stored, T0 + 180_000);
    assert_eq!(seen(&bars)[0], (0, 98.5, 100.5, true));

    let mut fold = Fold::default();
    fold.add_trade(&trade(20, 100.0));
    let forming = fold.finish(T0 + 20_000, T0 + 30_000);
    assert_eq!(seen(&forming.bars), [(0, 100.0, 100.0, false)]);
    assert_eq!(Fold::default().finish(i64::MAX, T0), LiveMinutes::default());
}

/// The forming minute's stored copy is of the moment it was written.
#[test]
fn a_stored_minute_still_forming_is_not_read() {
    let stored = [minute(0, 90.0, 110.0)];
    let bars = fold(&[], &[trade(10, 100.0)]).over(&stored, T0 + 30_000);
    assert_eq!(seen(&bars), [(0, 100.0, 100.0, true)]);
}
