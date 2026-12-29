//! Use the same live ring and sequence counter as the aggregate log.

/// A whole-panel plate must cover the message body as well as the header.
pub(super) fn seed(core: &mut moon_core::session::store::CoreData, suffix: char) {
    core.log.push_back(moon_core::applog::LogLine {
        ts: "12:01:02".into(),
        // The dock starts with the errors-only filter enabled.
        level: log::Level::Error,
        target: String::new(),
        msg: format!("LINE_{suffix}"),
    });
    core.log_seq += 1;
}
