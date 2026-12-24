use std::path::Path;
use std::time::Duration;

use moon_tape_model::tape::Side;

use super::*;

fn print(at: i64) -> Tick {
    Tick {
        time_ms: at as f64,
        price: 1.0,
        qty: at as f32,
        side: Side::Buy,
    }
}

fn open(folder: &Path, ceiling: fn() -> Option<i64>) -> TradeCache {
    TradeCache::open_with_ceiling(folder.join("tape.sqlite"), ceiling).unwrap()
}

/// The seam: what is held stays, and each part added ends and begins at the millisecond beside it.
#[test]
fn only_what_is_missing_is_added() {
    let folder = tempfile::tempdir().unwrap();
    let cache = open(folder.path(), || None);
    cache.insert(
        "x",
        "M",
        10,
        20,
        vec![print(10), print(20)],
        TileSource::Core,
    );
    let ticks: Vec<Tick> = [5, 9, 10, 10, 15, 20, 21, 21, 30].map(print).into();
    let covered = Coverage::from_spans([(5, 25), (28, 30)]);
    let added = cache.add("x", "M", covered.clone(), ticks.clone(), TileSource::File);
    let expected = Added {
        covered: Coverage::from_spans([(5, 9), (21, 25), (28, 30)]),
        prints: 5,
    };
    assert_eq!(added.unwrap(), expected);
    let held: Vec<_> = (cache.read_waiting("x", "M", 0, 100).unwrap().into_iter())
        .map(|span| {
            let times: Vec<i64> = span.ticks.iter().map(|tick| tick.time_ms as i64).collect();
            (span.from_ms, span.to_ms, times, span.source)
        })
        .collect();
    assert_eq!(
        held,
        [
            (5, 9, vec![5, 9], TileSource::File),
            (10, 20, vec![10, 20], TileSource::Core),
            (21, 25, vec![21, 21], TileSource::File),
            (28, 30, vec![30], TileSource::File),
        ]
    );
    let again = cache
        .add("x", "M", covered, ticks, TileSource::File)
        .unwrap();
    assert_eq!(again, Added::default());
}

/// Past the ceiling an insert drops the oldest; a stretch brought in is not worth one.
#[test]
fn an_older_tape_is_not_dropped_for_it() {
    let folder = tempfile::tempdir().unwrap();
    let cache = open(folder.path(), || Some(400));
    let ticks = |from: i64| (from..from + 40).map(print).collect::<Vec<_>>();
    cache.insert("x", "OLD", 0, 40, ticks(0), TileSource::Core);
    cache.sync(Duration::from_secs(10)).unwrap();
    let room = cache.room().unwrap();
    assert_eq!(room, 400 - packed_bytes(&ticks(0), &Coverage::one((0, 40))));
    let whole = Coverage::one((0, 4_000));
    let refused = cache.add(
        "x",
        "NEW",
        whole,
        (0..4_000).map(print).collect(),
        TileSource::File,
    );
    assert!(matches!(refused, Err(AddError::NoRoom)));
    assert_eq!(cache.held("x", "NEW", 0, 4_000), Some(Coverage::none()));
    assert_eq!(cache.held("x", "OLD", 0, 40), Some(Coverage::one((0, 40))));
    assert_eq!(cache.room(), Some(room));
}
