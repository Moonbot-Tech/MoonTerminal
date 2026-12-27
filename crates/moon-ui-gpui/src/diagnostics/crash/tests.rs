//! The POSIX signal writer must preserve UTC milliseconds without libc formatting.

use super::decimal;

/// A dropped leading or trailing digit would misdate the crash.
#[test]
fn signal_digits_preserve_epoch_milliseconds() {
    for (time, digits) in [
        (0, "0"),
        (1_704_067_200_007, "1704067200007"),
        (u64::MAX, "18446744073709551615"),
    ] {
        assert_eq!(decimal(time, &mut [0; 20]), digits.as_bytes());
    }
}
