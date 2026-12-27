use std::collections::HashMap;
use std::sync::Arc;

use moon_core::db::order_traces::TraceEntry;
use moon_core::feed::{ArchivedLineKind, ArchivedOrderTrace, FeedMsg, ReportTracesOutcome};
use moon_core::session::CoreStore;

// Named imports, not `super::*`: the parent glob-imports gpui, whose `test` attribute would
// shadow the built-in one under a glob and recurse.
use super::{SLOT_CAP, TraceResolver, TraceState};

fn line() -> ArchivedOrderTrace {
    ArchivedOrderTrace {
        own: true,
        kind: ArchivedLineKind::Entry,
        stop_price: None,
        stop_time_ms: None,
        points: vec![(1_000.0, 1.0)],
    }
}

fn lines() -> Arc<[ArchivedOrderTrace]> {
    Arc::from(vec![line()])
}

#[test]
fn archive_hits_settle_and_misses_are_asked_up_to_the_cap() {
    let mut r = TraceResolver::default();
    let to_read = r.begin_read(7, &[1, 0, 2, 2, 3, 4]);
    assert_eq!(to_read, vec![1, 2, 3, 4]);
    assert_eq!(r.state(7, 1), TraceState::Loading);
    // Nothing is read twice while loading.
    assert!(r.begin_read(7, &[1, 2]).is_empty());

    let mut read = HashMap::new();
    read.insert(1, TraceEntry::Lines(lines()));
    read.insert(
        2,
        TraceEntry::Empty {
            checked_at_ms: 1_000,
        },
    );
    read.insert(3, TraceEntry::Empty { checked_at_ms: 0 });
    let stale_now = 1_000 + 10 * 24 * 60 * 60 * 1000;
    let ask = r.apply_read(7, &read, &to_read, 1, stale_now, 5);
    // 2's empty answer is stale too at this clock, so the misses are 2, 3, 4 — one gets asked.
    assert_eq!(ask, vec![2]);
    assert!(matches!(r.state(7, 1), TraceState::Lines(_)));
    assert_eq!(r.state(7, 2), TraceState::Pending);
    assert_eq!(r.state(7, 3), TraceState::Unasked);
    assert_eq!(r.state(7, 4), TraceState::Unasked);
    // A later call reaching the unasked rows asks without another read.
    assert!(r.begin_read(7, &[3, 4]).is_empty());
    assert_eq!(r.begin_unasked(7, &[4, 3], 1, 5), vec![4]);
    assert_eq!(r.state(7, 4), TraceState::Pending);
    assert_eq!(r.state(7, 3), TraceState::Unasked);
}

#[test]
fn a_fresh_empty_answer_from_the_archive_is_final_for_the_session() {
    let mut r = TraceResolver::default();
    let to_read = r.begin_read(1, &[9]);
    let mut read = HashMap::new();
    read.insert(
        9,
        TraceEntry::Empty {
            checked_at_ms: 1_000,
        },
    );
    assert!(r.apply_read(1, &read, &to_read, 10, 2_000, 0).is_empty());
    assert_eq!(r.state(1, 9), TraceState::Empty);
}

#[test]
fn a_new_ask_cannot_revive_a_pending_row_from_a_previous_source() {
    let mut r = TraceResolver::default();
    let mut store = CoreStore::default();
    store.ensure(3);
    let first = store.core(3).unwrap().trace_source;
    assert!(!r.adopt_all(&store, vec![(3, 5, ReportTracesOutcome::Ready(lines()))]));
    r.begin_retry(3, 5, first);
    r.begin_retry(3, 6, first);
    assert!(!r.adopt_all(&store, Vec::new()));
    assert_eq!(r.state(3, 5), TraceState::Pending);
    assert!(r.adopt_all(
        &store,
        vec![(3, 5, ReportTracesOutcome::Ready(Arc::from([])))]
    ));
    assert_eq!(r.state(3, 5), TraceState::Empty);
    assert_eq!(r.state(3, 6), TraceState::Pending);

    store.core_mut(3).unwrap().apply(FeedMsg::RunStateForgotten);
    r.begin_retry(3, 7, store.core(3).unwrap().trace_source);
    assert!(r.adopt_all(&store, vec![(3, 6, ReportTracesOutcome::Ready(lines()))]));
    assert_eq!(r.state(3, 6), TraceState::Failed);
    assert_eq!(r.state(3, 7), TraceState::Pending);
    assert!(r.adopt_all(&store, vec![(3, 7, ReportTracesOutcome::Ready(lines()))]));
    assert_eq!(r.state(3, 7), TraceState::Lines(lines()));
}

#[test]
fn one_drain_can_fail_the_whole_ui_queue() {
    let mut r = TraceResolver::default();
    let mut store = CoreStore::default();
    store.ensure(3);
    let source = store.core(3).unwrap().trace_source;
    let replies = (1..=1024)
        .map(|uid| {
            r.begin_retry(3, uid, source);
            (3, uid, ReportTracesOutcome::Failed("offline".into()))
        })
        .collect();
    assert!(r.adopt_all(&store, replies));
    assert!((1..=1024).all(|uid| r.state(3, uid) == TraceState::Failed));
}

#[test]
fn a_core_gone_from_the_store_fails_its_pending_rows() {
    let mut r = TraceResolver::default();
    r.begin_retry(4, 1, 0);
    let store = CoreStore::default();
    assert!(r.adopt_all(&store, Vec::new()));
    assert_eq!(r.state(4, 1), TraceState::Failed);
}

#[test]
fn eviction_keeps_what_is_in_flight() {
    let mut r = TraceResolver::default();
    r.begin_retry(1, -1, 0);
    for uid in 1..=(SLOT_CAP as i64 + 10) {
        r.set(1, uid, TraceState::Empty, 0);
    }
    assert_eq!(r.state(1, -1), TraceState::Pending);
    assert_eq!(
        r.state(1, 1),
        TraceState::Unknown,
        "the oldest settled row went"
    );
    assert!(r.slots.len() <= SLOT_CAP);
}

/// The station's lines land on every row met without lines — settled, pending, unasked or being
/// read — and a pending ask is not left to overwrite them; a row not met reads the archive, and a
/// row with lines keeps its own.
#[test]
fn pulled_lines_land_on_rows_settled_without_them() {
    let mut r = TraceResolver::default();
    let to_read = r.begin_read(7, &[1, 2, 3, 4]);
    let mut read = HashMap::new();
    read.insert(1, TraceEntry::Lines(lines()));
    read.insert(
        2,
        TraceEntry::Empty {
            checked_at_ms: 1_000,
        },
    );
    r.apply_read(7, &read, &to_read, 1, 1_000, 5);
    assert_eq!(r.state(7, 2), TraceState::Empty);
    assert_eq!(r.state(7, 3), TraceState::Pending);
    assert_eq!(r.state(7, 4), TraceState::Unasked);
    for uid in [1, 2, 3, 4, 9] {
        let changed = r.adopt_pulled(7, uid, lines());
        assert_eq!(changed, [2, 3, 4].contains(&uid), "row {uid}");
    }
    for uid in [2, 3, 4] {
        assert!(matches!(r.state(7, uid), TraceState::Lines(_)), "row {uid}");
    }
    assert_eq!(r.state(7, 9), TraceState::Unknown);
    // A row read from the archive while the station's lines were adopted: the read no longer
    // speaks for it.
    let reading = r.begin_read(7, &[10]);
    assert!(r.adopt_pulled(7, 10, lines()));
    let empty = HashMap::from([(
        10,
        TraceEntry::Empty {
            checked_at_ms: 1_000,
        },
    )]);
    assert!(r.apply_read(7, &empty, &reading, 1, 1_000, 5).is_empty());
    assert!(matches!(r.state(7, 10), TraceState::Lines(_)));
    // The core's later empty answer for 3 is no longer awaited: the pending set lost it.
    assert!(!r.adopt_all(&CoreStore::default(), Vec::new()));
}

/// Time the chart's trace-wake walk: every durable row is stamped and every answered trace cloned.
///
/// A chart holds up to 1000 rows. One core revision — a single filed answer — currently rebuilds
/// the whole map on the UI thread.
#[test]
#[ignore = "manual heavy-user timing probe"]
fn bench_goal_e_trace_walk() {
    use std::hint::black_box;
    use std::time::Instant;

    const ROWS: i64 = 1_000;
    let uids: Vec<i64> = (1..=ROWS).collect();
    let mut resolver = TraceResolver::default();
    let requested = resolver.begin_read(1, &uids);
    let read: HashMap<_, _> = uids
        .iter()
        .map(|uid| (*uid, TraceEntry::Lines(lines())))
        .collect();
    resolver.apply_read(1, &read, &requested, 0, 0, 1);
    let start = Instant::now();
    for _ in 0..50 {
        let mut sig = 0u64;
        let mut map: HashMap<i64, Arc<[ArchivedOrderTrace]>> = HashMap::new();
        for uid in &uids {
            let (state, stamp) = resolver.stamped(1, *uid);
            sig = sig.wrapping_mul(31).wrapping_add(stamp);
            if let Some(answered) = state.lines().filter(|lines| !lines.is_empty()) {
                map.insert(*uid, answered.clone());
            }
        }
        black_box((sig, map.len()));
    }
    println!(
        "goal_e_trace_walk_1000: {} ns/iter",
        start.elapsed().as_nanos() / 50
    );
}
