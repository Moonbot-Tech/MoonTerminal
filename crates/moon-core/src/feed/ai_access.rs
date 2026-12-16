//! Whether this process lets an AI client reach its cores.
//!
//! One question, asked by the feed and by the session's automation calls: may a core's feed mint
//! the evidence an AI read or command is bound to, and take an AI's temporary market reads? A
//! station answers yes for its whole life ([`super::station::enabled`]). A terminal answers yes
//! only while its user keeps AI access switched on, and the switch moves while cores are connected:
//! each feed pass reads it, so a flip reconnects nothing.

use std::sync::atomic::{AtomicBool, Ordering};

/// The terminal's switch; off until its host turns it on. A station never needs it.
static TERMINAL: AtomicBool = AtomicBool::new(false);

/// Whether AI access is on in this process: always on a station, by the user's switch in a terminal.
pub fn enabled() -> bool {
    TERMINAL.load(Ordering::Relaxed) || super::station::enabled()
}

/// Record the terminal's switch. The caller wakes the feeds
/// ([`SessionManager::set_ai_access`](crate::session::SessionManager::set_ai_access)).
pub(crate) fn set(on: bool) {
    TERMINAL.store(on, Ordering::Relaxed);
}
