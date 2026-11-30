use super::*;

/// Kilobytes, megabytes, gigabytes, each at its own precision and rounded to the nearest.
#[test]
fn sizes_read_in_their_unit() {
    {
        let _locale = crate::test_locale::force("en");
        assert_eq!(size_text(10), "0 KB");
        assert_eq!(size_text(1536), "2 KB");
        assert_eq!(size_text(609 * 1024 * 1024 + 300 * 1024), "609.3 MB");
        assert_eq!(size_text(24 * 1024 * 1024 * 1024 - 1), "24.00 GB");
    }
    // The locale lock is held per guard: the next one only after the first is gone.
    let _locale = crate::test_locale::force("ru");
    assert_eq!(size_text(1024 * 1024 * 1024), "1.00 ГБ");
}

/// A size that rounds up to 1024 of its unit prints as one of the next unit, as every other
/// shortener in the repository carries it (`util::fmt::short`: `999.6 k` prints as `1 m`).
///
/// By hand, in binary units: `1_048_575` bytes is `1023.999 KiB`, which rounds to `1024 KB` —
/// one MiB, so `1.0 MB`. A GiB less `52_428` bytes is `1024 - 52428/1048576 = 1023.950001 MiB`,
/// which rounds to `1024.0 MB` — one GiB, so `1.00 GB`. Just below either carry the unit stays:
/// `1_048_063` bytes is `1023.499 KiB`, `1023 KB`; a GiB less `60_000` bytes is `1023.943 MiB`,
/// `1023.9 MB`.
#[test]
fn a_size_rounding_up_to_1024_prints_in_the_next_unit() {
    let _locale = crate::test_locale::force("en");
    assert_eq!(size_text(1024 * 1024 - 1), "1.0 MB");
    assert_eq!(size_text(1024 * 1024 * 1024 - 52_428), "1.00 GB");
    assert_eq!(size_text(1024 * 1024 * 1024 - 1), "1.00 GB");
    assert_eq!(size_text(1_048_063), "1023 KB");
    assert_eq!(size_text(1024 * 1024 * 1024 - 60_000), "1023.9 MB");
}
