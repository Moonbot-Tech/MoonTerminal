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

#[cfg(test)]
mod tests;
