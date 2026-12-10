use super::{shifted, unix_ms_i64_of};

/// A pinned clock that reads the wrong side of its origin puts a capture run's "today" into the
/// wrong month; one that overflows would have to panic or lie, and must do neither.
#[test]
fn a_shifted_clock_moves_both_ways_and_never_leaves_the_range() {
    let real = std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_800_000_000_000);
    assert_eq!(
        unix_ms_i64_of(shifted(real, -17_000_000_000)),
        1_783_000_000_000
    );
    assert_eq!(unix_ms_i64_of(shifted(real, 5_000)), 1_800_000_005_000);
    assert_eq!(shifted(real, 0), real);
    // Past the epoch backwards: the system time stands rather than wrapping or panicking.
    assert_eq!(
        shifted(std::time::UNIX_EPOCH, i64::MIN),
        std::time::UNIX_EPOCH
    );
}

/// Frozen reads use one timestamp and restore their enclosing clock when dropped.
#[test]
fn frozen_clock_is_scoped() {
    let outer = std::time::UNIX_EPOCH + std::time::Duration::from_millis(12_345);
    let inner = outer + std::time::Duration::from_millis(1);
    let _outer = super::freeze_clock(Some(outer));
    assert_eq!(super::now_unix_ms_i64(), 12_345);
    {
        let _inner = super::freeze_clock(Some(inner));
        assert_eq!(super::now_unix_ms_i64(), 12_346);
    }
    assert_eq!(super::now(), outer);
    assert_eq!(
        std::thread::spawn(super::frozen_clock).join().unwrap(),
        None
    );
}
