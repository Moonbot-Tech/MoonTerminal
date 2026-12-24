//! Disk hydration regressions without a process-wide cache or timing-dependent worker.

use super::*;
use crate::feed::types::Side;

/// The old full-focus hydrate and the gap hydrate preserve identical covered runs and ticks.
#[test]
fn gap_hydration_matches_full_read_answers() {
    let key = ("VENUE_A".into(), "XZETA".into());
    let archive = [span(0, 19), span(30, 90_000)];
    let old = Mutex::new(TickTileStore::default());
    let new = Mutex::new(TickTileStore::default());
    for focus in [
        Coverage::one((5, 10)),
        Coverage::one((0, 60_000)),
        Coverage::from_spans([(0, 9), (60_000, 90_000)]),
    ] {
        // Previous production behavior reads every intersecting row, then inserts whole rows.
        for &(from, to) in focus.spans() {
            for row in archive
                .iter()
                .filter(|row| row.to_ms >= from && row.from_ms <= to)
            {
                lock_tiles(&old).insert(
                    key.clone(),
                    row.from_ms,
                    row.to_ms,
                    row.ticks.clone(),
                    row.source,
                );
            }
        }
        hydrate_with(
            &new,
            &key,
            &focus,
            || 1,
            |from, to| {
                Some(
                    archive
                        .iter()
                        .filter(|row| row.to_ms >= from && row.from_ms <= to)
                        .cloned()
                        .collect(),
                )
            },
        );
        let previous = lock_tiles(&old);
        let current = lock_tiles(&new);
        let covered = held_coverage(&previous, &key, &focus, Coverage::none());
        assert_eq!(
            held_coverage(&current, &key, &focus, Coverage::none()),
            covered
        );
        assert_eq!(
            format!(
                "{:?}",
                read_coverage(&previous, &key, &covered, venue_caps::TickValue::Base)
            ),
            format!(
                "{:?}",
                read_coverage(&current, &key, &covered, venue_caps::TickValue::Base)
            )
        );
    }
}

/// A synthetic archive row with a print on each inclusive edge.
fn span(from_ms: i64, to_ms: i64) -> trade_cache::StoredSpan {
    trade_cache::StoredSpan {
        from_ms,
        to_ms,
        ticks: [from_ms, to_ms]
            .into_iter()
            .map(|time| Tick {
                time_ms: time as f64,
                price: 10.0,
                qty: 2.0,
                side: Side::Buy,
            })
            .collect(),
        source: TileSource::Station,
    }
}

/// Repeat queries keep every print, including the tail, without reading disk again.
#[test]
fn repeat_hydration_reads_only_new_gaps() {
    let tiles = Mutex::new(TickTileStore::default());
    let key = ("VENUE_A".into(), "XALPHA".into());
    let calls = RefCell::new(Vec::new());
    let read = |from, to| {
        calls.borrow_mut().push((from, to));
        Some(vec![span(from, to)])
    };
    hydrate_with(&tiles, &key, &Coverage::one((0, 60_000)), || 1, read);
    hydrate_with(&tiles, &key, &Coverage::one((0, 60_000)), || 1, read);
    assert_eq!(*calls.borrow(), vec![(0, 60_000)]);
    hydrate_with(&tiles, &key, &Coverage::one((30_000, 90_000)), || 1, read);
    assert_eq!(*calls.borrow(), vec![(0, 60_000), (60_001, 90_000)]);
    let store = lock_tiles(&tiles);
    assert_eq!(
        store
            .read(&key, 0, 90_000)
            .iter()
            .map(|t| t.time_ms as i64)
            .collect::<Vec<_>>(),
        vec![0, 60_000, 60_001, 90_000]
    );
    assert!(store.covers(&key, 0, 90_000));
}

/// A filing invalidates both ends, even when the first query refreshes only one of them.
#[test]
fn refiling_rechecks_each_stale_span_without_duplicating_prints() {
    let tiles = Mutex::new(TickTileStore::default());
    let key = ("VENUE_A".into(), "XBETA".into());
    let focus = Coverage::from_spans([(0, 9), (20, 29)]);
    let calls = RefCell::new(Vec::new());
    let read = |from, to| {
        calls.borrow_mut().push((from, to));
        Some(vec![span(from, to)])
    };
    hydrate_with(&tiles, &key, &focus, || 1, read);
    hydrate_with(&tiles, &key, &Coverage::one((0, 9)), || 2, read);
    hydrate_with(&tiles, &key, &focus, || 2, read);
    hydrate_with(&tiles, &key, &focus, || 2, read);
    assert_eq!(*calls.borrow(), vec![(0, 9), (20, 29), (0, 9), (20, 29)]);
    let store = lock_tiles(&tiles);
    assert_eq!(held_coverage(&store, &key, &focus, Coverage::none()), focus);
    assert_eq!(store.read(&key, 0, 29).len(), 4);
}

/// Failed initial and invalidated reads never acknowledge disk freshness or invent coverage.
#[test]
fn failed_hydration_remains_retryable() {
    let tiles = Mutex::new(TickTileStore::default());
    let key = ("VENUE_A".into(), "XGAMMA".into());
    let focus = Coverage::one((0, 9));
    assert!(
        !hydrate_with(&tiles, &key, &focus, || 1, |_, _| None),
        "a failed read is no settled miss"
    );
    assert!(!lock_tiles(&tiles).covers(&key, 0, 9));
    assert!(hydrate_with(
        &tiles,
        &key,
        &focus,
        || 1,
        |from, to| Some(vec![span(from, to)]),
    ));
    assert!(
        hydrate_with(&tiles, &key, &focus, || 1, |_, _| None),
        "nothing left to read settles the answer"
    );
    assert!(!hydrate_with(&tiles, &key, &focus, || 2, |_, _| None));
    let calls = Cell::new(0);
    hydrate_with(
        &tiles,
        &key,
        &focus,
        || 2,
        |from, to| {
            calls.set(calls.get() + 1);
            Some(vec![span(from, to)])
        },
    );
    assert_eq!(calls.get(), 1);
}

/// A filing during I/O is newer than that read's snapshot and still invalidates the next ask.
#[test]
fn filing_during_hydration_is_not_acknowledged_early() {
    let tiles = Mutex::new(TickTileStore::default());
    let key = ("VENUE_A".into(), "XETA".into());
    let focus = Coverage::one((0, 9));
    let revision = Cell::new(1);
    hydrate_with(
        &tiles,
        &key,
        &focus,
        || revision.get(),
        |from, to| {
            revision.set(2);
            Some(vec![span(from, to)])
        },
    );
    let calls = Cell::new(0);
    hydrate_with(
        &tiles,
        &key,
        &focus,
        || revision.get(),
        |from, to| {
            calls.set(calls.get() + 1);
            Some(vec![span(from, to)])
        },
    );
    assert_eq!(calls.get(), 1);
}

/// A trim during disk I/O cannot resurrect the deleted tape.
#[test]
fn trim_discards_inflight_hydration() {
    let tiles = Mutex::new(TickTileStore::default());
    let key = ("VENUE_A".into(), "XDELTA".into());
    hydrate_with(
        &tiles,
        &key,
        &Coverage::one((0, 9)),
        || 1,
        |from, to| {
            lock_tiles(&tiles).forget();
            Some(vec![span(from, to)])
        },
    );
    assert!(lock_tiles(&tiles).read(&key, 0, 9).is_empty());
}

/// Tiles evicted for space must be fetched again despite their earlier successful hydration.
#[test]
fn evicted_tape_is_read_again() {
    let tiles = Mutex::new(TickTileStore::default());
    let key = ("VENUE_A".into(), "XEPSILON".into());
    let focus = Coverage::one((0, 9));
    hydrate_with(
        &tiles,
        &key,
        &focus,
        || 1,
        |from, to| Some(vec![span(from, to)]),
    );
    for index in 0..super::super::super::tick_tiles::TILE_STORE_MAX_TILES {
        lock_tiles(&tiles).insert(
            ("VENUE_B".into(), format!("X{index}")),
            0,
            9,
            vec![],
            TileSource::Core,
        );
    }
    assert!(!lock_tiles(&tiles).covers(&key, 0, 9));
    let calls = Cell::new(0);
    hydrate_with(
        &tiles,
        &key,
        &focus,
        || 1,
        |from, to| {
            calls.set(calls.get() + 1);
            Some(vec![span(from, to)])
        },
    );
    assert_eq!(calls.get(), 1);
    assert!(lock_tiles(&tiles).covers(&key, 0, 9));
}

/// Another reader evicting this query's planned-held tiles mid-read cannot shrink its answer:
/// the answer equals a serial read of the same tiles and disk.
#[test]
fn concurrent_eviction_keeps_the_answer_whole() {
    let tiles = Mutex::new(TickTileStore::default());
    let key: TileKey = ("VENUE_A".into(), "XTHETA".into());
    let disk = |from: i64, to: i64| Some(vec![span(from, to)]);
    hydrate_with(&tiles, &key, &Coverage::one((0, 30_000)), || 1, disk);
    let focus = Coverage::one((0, 60_000));
    let serial = answer_with(
        &tiles,
        &key,
        &focus,
        venue_caps::TickValue::Base,
        || 1,
        disk,
    );
    let tiles = Mutex::new(TickTileStore::default());
    hydrate_with(&tiles, &key, &Coverage::one((0, 30_000)), || 1, disk);
    let raced = answer_with(
        &tiles,
        &key,
        &focus,
        venue_caps::TickValue::Base,
        || 1,
        |from, to| {
            // A second held reader fills the store past its tile ceiling between plan and answer.
            for index in 0..super::super::super::tick_tiles::TILE_STORE_MAX_TILES {
                lock_tiles(&tiles).insert(
                    ("VENUE_B".into(), format!("X{index}")),
                    0,
                    9,
                    vec![],
                    TileSource::Core,
                );
            }
            disk(from, to)
        },
    );
    assert_eq!(serial.covered, Coverage::one((0, 60_000)));
    assert_eq!(raced.covered, serial.covered);
    assert_eq!(format!("{:?}", raced.ticks), format!("{:?}", serial.ticks));
    assert!(raced.settled);
}

/// A tape past either ceiling of the shared store is answered whole, asked cold and asked again
/// with only its tail still held; the shared store itself keeps to its ceilings.
#[test]
fn a_tape_past_the_store_ceilings_is_answered_whole() {
    use super::super::super::tick_tiles::{TILE_STORE_MAX_TICKS, TILE_STORE_MAX_TILES};
    let many_prints = (3, TILE_STORE_MAX_TICKS as i64 / 2);
    let many_pieces = (TILE_STORE_MAX_TILES as i64 + 40, 2);
    for (pieces, prints) in [many_prints, many_pieces] {
        let tiles = Mutex::new(TickTileStore::default());
        let key: TileKey = ("VENUE_A".into(), "XLAMBDA".into());
        let disk = |from: i64, to: i64| {
            let rows = (0..pieces).map(|at| (at * prints, at * prints + prints - 1));
            let asked = rows.filter(|row| row.1 >= from && row.0 <= to);
            Some(
                asked
                    .map(|(from_ms, to_ms)| trade_cache::StoredSpan {
                        ticks: (from_ms..=to_ms)
                            .map(|time| span(time, time).ticks[0])
                            .collect(),
                        ..span(from_ms, to_ms)
                    })
                    .collect(),
            )
        };
        let whole = (0, pieces * prints - 1);
        for _ in 0..2 {
            let focus = Coverage::one(whole);
            let value = venue_caps::TickValue::Base;
            let answer = answer_with(&tiles, &key, &focus, value, || 1, disk);
            assert_eq!(answer.covered, focus);
            let times = answer.ticks.iter().map(|tick| tick.time_ms as i64);
            assert!(times.eq(whole.0..=whole.1), "every print once, in order");
            let shared = lock_tiles(&tiles).read(&key, whole.0, whole.1).len();
            let ceiling = TILE_STORE_MAX_TICKS.min(TILE_STORE_MAX_TILES * prints as usize);
            assert_eq!(shared, ceiling);
        }
    }
}

/// A tape with the core's coins beside the exchange's contracts reads in one unit, and its band is
/// the turnover of both. With the contract's size unknown the bars take the whole band: a slot for
/// the core's part alone would show the rest as untraded.
#[test]
fn a_mixed_tape_reads_in_coins() {
    let print = |time_ms: f64, qty: f32| Tick {
        time_ms,
        price: 2.0,
        qty,
        side: Side::Buy,
    };
    // Five coins each: a contract is ten of them.
    let runs = |value| {
        let mut store = TickTileStore::default();
        let key: TileKey = ("9:00000000".into(), "XKAPPA".into());
        let core = vec![print(2_000.0, 5.0)];
        store.insert(key.clone(), 2_000, 2_999, core, TileSource::Core);
        let mut runs = read_coverage(&store, &key, &Coverage::one((2_000, 2_999)), value);
        runs.push(fetched_run(vec![print(1_000.0, 0.5)], value));
        runs
    };
    let value = venue_caps::TickValue::LinearContracts {
        coins_per_contract: 10.0,
        step: 1.0,
    };
    let (ticks, slots) = flatten_runs(runs(value));
    assert_eq!(ticks.iter().map(|t| t.qty).collect::<Vec<_>>(), [5.0, 5.0]);
    assert_eq!(
        slots.iter().map(|s| s.buy).collect::<Vec<_>>(),
        [10.0, 10.0]
    );

    let (ticks, slots) = flatten_runs(runs(venue_caps::TickValue::Unknown));
    assert_eq!(ticks.iter().map(|t| t.qty).collect::<Vec<_>>(), [0.5, 5.0]);
    assert!(slots.is_empty());
}

/// With no core to ask, an exchange whose route counts coins is read as ever, and one that counts
/// contracts says that its sizes are not coins.
#[test]
fn a_missing_core_leaves_only_contract_exchanges_unsized() {
    let focus = Coverage::one((0, 30_000));
    let sized = |exchange: &str| {
        let tiles = Mutex::new(TickTileStore::default());
        let key: TileKey = (exchange.into(), "XIOTA".into());
        let fetched = |from: i64, to: i64| {
            Some(vec![trade_cache::StoredSpan {
                source: TileSource::Venue,
                ticks: vec![Tick {
                    time_ms: from as f64,
                    price: 1.0,
                    qty: 3.0,
                    side: Side::Buy,
                }],
                ..span(from, to)
            }])
        };
        let unknown = venue_caps::TickValue::Unknown;
        answer_with(&tiles, &key, &focus, unknown, || 1, fetched).sized
    };
    assert!(sized("4:00000000"));
    assert!(!sized("9:00000000"));
}
