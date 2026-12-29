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

/// Neither compiler path convention should expose a registry, checkout or home directory.
#[test]
fn keep_only_crate_source_and_coordinates() {
    for root in [
        "home/build/.cargo/registry/src/index/pkg-1",
        "work/crates/pkg-1",
    ] {
        let path = format!("{root}/src/render/view.rs:72:5");
        for spelling in [path.clone(), path.replace('/', "\\")] {
            assert_eq!(
                super::source_location(&spelling),
                "pkg-1/src/render/view.rs:72:5"
            );
        }
    }
    assert_eq!(super::source_location("private/build/a.rs:5:4"), "a.rs:5:4");
    assert_eq!(
        super::source_location("home/private/src/a.rs:5:4"),
        "a.rs:5:4"
    );
}

/// A public trait symbol without line info must not duplicate the type before its module name.
#[test]
fn trait_frames_keep_the_first_qualified_module() {
    let symbol = "<usize as serde_json::value::index::Index>::index_or_insert";
    let local = "<view::Cell as core::fmt::Debug>::fmt";
    assert_eq!(
        super::frames(&format!("2: {symbol}\n3: {local}"), ""),
        [format!("serde_json {symbol}"), format!("view {local}")]
    );
}

/// Missing symbols must not turn a release stack into an empty or machine-specific report.
#[test]
fn stripped_frames_keep_module_offsets() {
    let stack = "  0: bin/engine.dll+0x34\n  1: dir\\render.dll+0x44\n  2: 0x1234 (no module)";
    assert_eq!(
        super::frames("0: <unknown>\n1: <unknown>", stack),
        ["engine.dll+0x34", "render.dll+0x44"]
    );
    assert_eq!(
        super::frames(
            "0: view::draw\n at private/src/view.rs:1\n1: <unknown>",
            stack
        ),
        ["view view::draw", "render.dll+0x44"]
    );
    assert_eq!(
        super::frames("", stack),
        ["engine.dll+0x34", "render.dll+0x44"]
    );
}
