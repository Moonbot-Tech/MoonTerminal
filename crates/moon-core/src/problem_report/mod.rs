//! The problem report a trader sends to the users' chat: what the terminal remembers for it.
//!
//! Nothing here touches the interface and nothing is ever sent: the parts below only remember,
//! compose and write to the user's own disk.

pub mod clean;
pub mod compose;
pub mod crash_text;
pub(crate) mod feed_record;
pub mod freezes;
pub mod history;
pub mod input;
pub mod link_drops;
pub mod logs;
pub mod runs;
pub mod store;

pub use compose::{Report, compose};
pub use feed_record::enable;

/// One ceiling for the composed text and for the saved file.
const MAX_REPORT_BYTES: usize = 3_000_000;
const UNKNOWN: &str = "неизвестно";
const DAY_MS: i64 = 86_400_000;

/// UTC clock to whole seconds.
fn time(ms: i64) -> String {
    crate::applog::split_unix_ms(ms)
        .1
        .get(..8)
        .unwrap_or(UNKNOWN)
        .into()
}

/// Russian civil date with an optional year.
fn stamp(ms: i64, year: bool) -> String {
    let (date, _) = crate::applog::split_unix_ms(ms);
    let mut parts = date.rsplit('-');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(d), Some(m), Some(y)) => format!(
            "{d}.{m}{} {}",
            if year { format!(".{y}") } else { String::new() },
            time(ms)
        ),
        _ => UNKNOWN.into(),
    }
}

#[cfg(test)]
mod tests;
