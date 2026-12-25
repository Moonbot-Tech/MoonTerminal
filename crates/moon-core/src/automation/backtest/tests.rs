use super::*;
use crate::feed::types::{Side, Tick};
use crate::market::trade_replay::TileSource;
use crate::market::trade_replay::trade_cache::TradeCache;

const BINANCE_FUTURES: &str = "4:00000000";

fn print(time_ms: i64, price: f32) -> Tick {
    Tick {
        time_ms: time_ms as f64,
        price,
        qty: 2.0,
        side: Side::Buy,
    }
}

/// A tape file as a recorder leaves it: two spans that overlap by a print, and one of another
/// exchange.
fn recorded() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tape.sqlite");
    // The terminal's own ceiling follows the free disk, and on a full one keeps nothing.
    let cache = TradeCache::open_with_ceiling(path.clone(), || None).unwrap();
    let rows = |from: i64, to: i64| (from..=to).step_by(100).map(|at| print(at, 1.5)).collect();
    let source = TileSource::Venue;
    for (exchange, from, to) in [
        (BINANCE_FUTURES, 1_000, 2_000),
        (BINANCE_FUTURES, 2_000, 3_000),
        ("2:00000000", 1_000, 2_000),
    ] {
        cache.insert(exchange, "ABCUSDT", from, to, rows(from, to), source);
    }
    // The answer comes after everything queued before it.
    assert!(
        cache
            .read_waiting(BINANCE_FUTURES, "ABCUSDT", 0, 9_000)
            .is_some()
    );
    (dir, path)
}

#[test]
fn the_named_file_is_read_as_one_tape_of_the_cores_exchange() {
    let (_dir, path) = recorded();
    let scope = Scope::unconnected(1, BINANCE_FUTURES, None);
    let listed = tapes(&path, &scope, (0, 10_000)).unwrap();
    let [tape] = &listed[..] else {
        panic!("one tape: {listed:?}");
    };
    assert_eq!(
        (tape.from_ms, tape.to_ms, &*tape.coin),
        (1_000, 3_000, "ABC")
    );
    let list = TapeList::unmarked(listed.clone());
    let facts = facts(&path, &scope, &list, tape, false).unwrap();
    // The print both spans hold is told once, or an order would be filled by it twice.
    let times: Vec<_> = facts.ticks.iter().map(|tick| tick.time_ms as i64).collect();
    assert_eq!(times, (1_000..=3_000).step_by(100).collect::<Vec<_>>());
}

#[test]
fn ground_the_file_lost_is_no_tape_and_no_file_is_created() {
    let (dir, path) = recorded();
    let scope = Scope::unconnected(1, BINANCE_FUTURES, None);
    let mut tape = tapes(&path, &scope, (0, 10_000)).unwrap().remove(0);
    tape.to_ms += 500;
    let list = TapeList::unmarked(vec![tape.clone()]);
    let answer = facts(&path, &scope, &list, &tape, false);
    assert_eq!(answer.err(), Some(Unheld::Gone));
    let absent = dir.path().join("absent.sqlite");
    assert!(tapes(&absent, &scope, (0, 10_000)).unwrap().is_empty());
    assert!(!absent.exists());
}

#[test]
fn a_core_without_a_calculator_ends_a_run_and_a_refused_tape_does_not() {
    let core = |code| BacktestError::Core {
        code,
        message: String::new(),
    };
    for whole in [
        core(503),
        core(429),
        BacktestError::Unsupported,
        BacktestError::Interrupted,
    ] {
        assert!(matches!(Fault::from(whole), Fault::Unavailable(_)));
    }
    for one in [
        core(422),
        core(413),
        BacktestError::InvalidRequest("too large"),
    ] {
        assert!(matches!(Fault::from(one), Fault::Refused(_)));
    }
}
