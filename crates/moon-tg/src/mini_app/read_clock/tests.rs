use super::*;

/// A clock whose steps took the given milliseconds.
fn clock(steps: &[(&'static str, u64)]) -> ReadClock {
    ReadClock {
        steps: steps
            .iter()
            .map(|&(name, ms)| (name, Duration::from_millis(ms)))
            .collect(),
        ..ReadClock::start("/api/trades")
    }
}

/// The steps are summed: none of them has to be slow by itself.
#[test]
fn only_a_slow_read_names_its_steps() {
    assert_eq!(clock(&[("rows", 400), ("owner", 100)]).slow_line(), None);
    assert_eq!(
        clock(&[("queue", 1), ("rows", 400), ("owner", 101)])
            .slow_line()
            .as_deref(),
        Some(
            "[mini-api] slow read route=/api/trades total_ms=502 queue_ms=1 rows_ms=400 owner_ms=101"
        )
    );
}
