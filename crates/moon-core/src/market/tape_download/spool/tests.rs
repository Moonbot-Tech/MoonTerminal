use moon_market_record::fetch::bulk::Cause;
use moon_tape_model::tape::Side;

use super::*;

fn ticks(from_ms: i64, count: i64) -> Vec<Tick> {
    (0..count)
        .map(|n| Tick {
            time_ms: (from_ms + n * 7) as f64,
            price: 1.0 + n as f32 / 3.0,
            qty: 0.1 * (n + 1) as f32,
            side: if n % 3 == 0 { Side::Sell } else { Side::Buy },
        })
        .collect()
}

/// What goes in comes out bit for bit and in its place, a silence and a gap too, and a file that
/// was given up leaves nothing for the next one.
#[test]
fn entries_come_back_in_their_order() {
    let dir = tempfile::tempdir().unwrap();
    let mut spool = Spool::new(dir.path());
    spool.push(&ticks(5, 900), 10_000).unwrap();
    spool.clear().unwrap();
    assert!(spool.is_empty());
    let (one, two) = (ticks(100, 1_000), ticks(90_000, 3));
    let gap = Gap {
        from_ms: 20_001,
        to_ms: 30_000,
        cause: Cause::Missing { prints: 4 },
    };
    spool.push(&one, 10_000).unwrap();
    spool.push(&[], 20_000).unwrap();
    spool.push_gap(gap.clone());
    spool.push(&two, 95_000).unwrap();
    let mut out = Vec::new();
    let mut take = |entry: Entry| {
        out.push(format!("{entry:?}"));
        Ok(())
    };
    spool.drain(&mut take, |error| error).unwrap();
    let told = |ticks: &[Tick], through_ms| {
        let ticks = ticks.to_vec();
        format!("{:?}", Entry::Prints { ticks, through_ms })
    };
    let expected = [
        told(&one, 10_000),
        told(&[], 20_000),
        format!("{:?}", Entry::Gap(gap)),
        told(&two, 95_000),
    ];
    assert_eq!(out, expected);
    assert!(spool.is_empty());
}
