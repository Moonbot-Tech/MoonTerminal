use moon_core::db::tuner::ticks::DealId;

use super::super::trades::TradeId;
use super::*;

/// A trade of strategy 1 on the tape that starts at zero, entered and left at these moments.
fn trade(side: Side, n: usize, (from, to): (i64, i64)) -> Trade {
    of(1, 0, side, n, (from, to))
}

fn of(strategy: i64, tape_ms: i64, side: Side, n: usize, (from, to): (i64, i64)) -> Trade {
    let strategy = (strategy, 7);
    let id = match side {
        Side::Real => TradeId::Real {
            strategy,
            key: (7, DealId::from_row(0, n as i64)),
        },
        _ => TradeId::Made {
            strategy,
            side,
            tape_ms,
            n,
        },
    };
    Trade {
        id,
        side,
        play: Some(0),
        kind: 6,
        is_short: false,
        entry: (from, 10.0),
        exit: (to, 11.0),
        is_open: false,
        value: 1.0,
        strategy: "s".into(),
        ran: Default::default(),
    }
}

/// The rows as the places of their trades: as it stands, V1, the real one.
fn laid(trades: &[Trade]) -> Vec<[Option<usize>; 3]> {
    rows_of(trades).iter().map(|row| row.by).collect()
}

/// Two variants of one trade are one row, whether they were in the market together or only entered
/// within seconds; one far from the other has a row with a dash.
///
/// Mutation: pair by order alone.
#[test]
fn two_variants_of_one_trade_are_one_row() {
    let trades = [
        trade(Side::Now, 0, (0, 60_000)),
        trade(Side::V1, 0, (40_000, 90_000)),
        trade(Side::Now, 1, (200_000, 201_000)),
        trade(Side::V1, 1, (201_000 + NEAR_MS - 1_000, 210_000)),
        trade(Side::Now, 2, (400_000, 401_000)),
        trade(Side::V1, 2, (401_000 + NEAR_MS, 410_000)),
    ];
    assert_eq!(
        laid(&trades),
        [
            [Some(0), Some(1), None],
            [Some(2), Some(3), None],
            [Some(4), None, None],
            [None, Some(5), None],
        ]
    );
}

/// One is paired once, with the closest entry, whatever came first.
#[test]
fn the_closest_entries_are_paired_first() {
    let trades = [
        trade(Side::Now, 0, (0, 100_000)),
        trade(Side::Now, 1, (50_000, 100_000)),
        trade(Side::V1, 0, (49_000, 100_000)),
    ];
    assert_eq!(
        laid(&trades),
        [[Some(0), None, None], [Some(1), Some(2), None]]
    );
}

/// Trades of two strategies, or of two tapes, are never one.
#[test]
fn strategies_and_tapes_are_told_apart() {
    let trades = [
        of(1, 0, Side::Now, 0, (0, 9_000)),
        of(2, 0, Side::V1, 0, (0, 9_000)),
        of(3, 0, Side::Now, 0, (0, 9_000)),
        of(3, 5_000, Side::V1, 0, (0, 9_000)),
    ];
    assert_eq!(rows_of(&trades).len(), 4);
}

/// A real trade joins the row it was in the market with, by either variant of it; another
/// strategy's, or one of another time, is a row of its own.
#[test]
fn a_real_trade_joins_its_row() {
    let trades = [
        trade(Side::V1, 0, (30_000, 60_000)),
        trade(Side::Real, 1, (31_000, 45_000)),
        trade(Side::Real, 2, (500_000, 510_000)),
        of(2, 0, Side::Real, 3, (30_000, 60_000)),
    ];
    assert_eq!(
        laid(&trades),
        [
            [None, Some(0), Some(1)],
            [None, None, Some(3)],
            [None, None, Some(2)],
        ]
    );
}

/// The arrows go from row to row and keep to the side in focus where the next one has it; a row
/// with nothing on the chart is stepped over, and the ends are the ends.
#[test]
fn arrows_go_from_row_to_row() {
    let trades = [
        trade(Side::Now, 0, (0, 1_000)),
        trade(Side::V1, 0, (0, 1_000)),
        trade(Side::V1, 1, (100_000, 101_000)),
        trade(Side::Now, 1, (200_000, 201_000)),
        trade(Side::V1, 2, (200_000, 201_000)),
    ];
    let rows = rows_of(&trades);
    let none = BTreeSet::new();
    let go = |focus, hidden: &BTreeSet<Side>, step| neighbour(&rows, focus, hidden, 150_000, step);
    assert_eq!(rows.len(), 3);
    assert_eq!(go(Some((0, Side::Now)), &none, 1), Some(2));
    assert_eq!(go(Some((1, Side::V1)), &none, 1), Some(4));
    assert_eq!(go(Some((2, Side::Now)), &none, 1), None);
    assert_eq!(go(Some((0, Side::Now)), &none, -1), None);
    let hidden = BTreeSet::from([Side::V1]);
    assert_eq!(go(Some((0, Side::Now)), &hidden, 1), Some(3));
    assert_eq!(go(None, &none, 1), Some(4), "from where the chart looks");
    assert_eq!(go(None, &hidden, -1), Some(0));
    assert_eq!(neighbour(&[], None, &none, 0, 1), None);
}
