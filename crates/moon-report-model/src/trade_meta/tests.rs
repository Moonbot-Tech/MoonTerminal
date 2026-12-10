//! Pin the detect caption extracted from report comments.

use super::detect_text;

include!("fixture.rs");

/// The health tail the core appends is not part of the detect line.
#[test]
fn the_diagnostic_tail_is_dropped() {
    let line = detect_text(REAL_COMMENT);
    assert!(line.starts_with("<HookTest1>Hook Short"), "kept: {line}");
    assert!(line.ends_with("InitialPrice: 0.020301"), "kept: {line}");
    assert!(!line.contains("CPU:"), "tail survived: {line}");
    assert!(!line.contains("Latency:"), "tail survived: {line}");
    assert!(!line.contains("Ping:"), "tail survived: {line}");
}

/// A detect written over two lines keeps BOTH, joined into one caption.
///
/// The reason this is not "the first line": a handful of strategies state their conditions over two
/// lines, and halving them silently is exactly the failure the caption cannot show.
#[test]
fn a_two_line_detect_survives_whole() {
    let line = detect_text("Depth: 2%\r\nBuffer: [1..3]\r\n CPU: Bot 3 Sys: 6");
    assert_eq!(line, "Depth: 2% Buffer: [1..3]");
}

/// A comment holding nothing but the core's own health reduces to nothing.
#[test]
fn a_diagnostics_only_comment_is_empty() {
    assert_eq!(detect_text(" CPU: Bot 3 Sys: 6\r\nLatency: 46 / 57"), "");
    assert_eq!(detect_text(""), "");
}

/// Only `CPU:` and `Latency:` are dropped: a detect line beginning with another of the core's
/// diagnostic WORDS is still the detect line.
#[test]
fn a_detect_line_starting_with_a_diagnostic_word_survives() {
    assert_eq!(
        detect_text("API burst detected: 12/s\r\n CPU: Bot 3 Sys: 6"),
        "API burst detected: 12/s"
    );
    assert_eq!(detect_text("Ping spike 400ms"), "Ping spike 400ms");
}
