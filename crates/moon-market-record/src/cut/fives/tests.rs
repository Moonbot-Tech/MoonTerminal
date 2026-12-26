use moon_tape_model::tape::Side;

use super::*;

const FIVE: i64 = KIND_5M_MS;

fn print(time_ms: i64, price: f32, qty: f32) -> Tick {
    Tick {
        time_ms: time_ms as f64,
        price,
        qty,
        side: Side::Buy,
    }
}

fn rows(out: &[ChartCandle]) -> Vec<(i64, f32, f32)> {
    (out.iter())
        .map(|row| (row.t_open_ms as i64 / FIVE, row.close, row.volume))
        .collect()
}

/// Chunks that part anywhere make the candles of one piece, silent five minutes included, and the
/// five minutes a run begins or ends in make none.
///
/// Mutation: tell the open candle at the end of a chunk, or at the end of a run that breaks off
/// inside it, and a part of five minutes is stored as all of them.
#[test]
fn only_five_minutes_seen_whole_are_told_however_the_prints_are_split() {
    let prints = [
        print(FIVE - 1_000, 9.0, 1.0),
        print(FIVE, 10.0, 1.0),
        print(FIVE + 5, 12.0, 2.0),
        print(2 * FIVE - 1, 11.0, 4.0),
        print(4 * FIVE + 7, 13.0, 8.0),
        print(5 * FIVE + 7, 14.0, 16.0),
    ];
    let whole = [
        (1, 11.0, 7.0),
        (2, 11.0, 0.0),
        (3, 11.0, 0.0),
        (4, 13.0, 8.0),
    ];
    for at in 0..=prints.len() {
        let mut out = Vec::new();
        let mut fold = FiveFold::new(FIVE - 2_000, None);
        fold.push(&prints[..at], &mut out);
        fold.push(&prints[at..], &mut out);
        fold.finish(6 * FIVE - 2, &mut out);
        assert_eq!(rows(&out), whole, "split at {at}");
        assert_eq!(
            (out[0].open, out[0].high, out[0].low, out[0].quote_volume),
            (10.0, 12.0, 10.0, 10.0 + 24.0 + 44.0)
        );
    }
}

/// A run read to the end of a five minutes has them whole, and one that begins in silence is told
/// only from where a price is known.
#[test]
fn silence_is_a_candle_only_at_a_known_price() {
    let told = |price| {
        let mut out = Vec::new();
        let mut fold = FiveFold::new(FIVE, price);
        fold.push(&[print(3 * FIVE + 1, 5.0, 1.0)], &mut out);
        fold.finish(5 * FIVE - 1, &mut out);
        rows(&out)
    };
    assert_eq!(told(None), [(3, 5.0, 1.0), (4, 5.0, 0.0)]);
    assert_eq!(told(Some(4.0))[..2], [(1, 4.0, 0.0), (2, 4.0, 0.0)]);
}

/// Mutation: sum in `f32`, and past 16.8 million coins every further coin is lost.
#[test]
fn a_busy_candle_does_not_lose_its_small_prints() {
    let mut prints = vec![print(FIVE, 1.0, 16_777_216.0)];
    prints.extend((0..1_000).map(|at| print(FIVE + at, 1.0, 1.0)));
    let mut out = Vec::new();
    let mut fold = FiveFold::new(FIVE, None);
    fold.push(&prints, &mut out);
    fold.finish(2 * FIVE - 1, &mut out);
    assert_eq!(rows(&out), [(1, 1.0, 16_778_216.0)]);
}
