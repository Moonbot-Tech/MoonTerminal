//! Which of a core's two keys its session dials while a key change is undecided.
//!
//! A row under change holds the confirmed key and its replacement
//! (`ServerConfig::replacement_key`). The session dials the replacement unless told otherwise, so a
//! terminal restarted in the middle of a change tries the key the core most likely took; the one
//! driving the change switches between them ([`SessionManager::dial_confirmed_key`]). Every place
//! that starts a feed resolves the key here.

use std::collections::HashSet;

use super::{CoreId, SessionManager};
use crate::config::ServerConfig;

/// The server as its feed is to dial it: with the replacement key in place of the confirmed one,
/// unless the core is in `confirmed` or no replacement is stored.
pub(super) fn dialed(server: &ServerConfig, confirmed: &HashSet<CoreId>) -> ServerConfig {
    let mut dialed = server.clone();
    match &server.replacement_key {
        Some(key) if !confirmed.contains(&server.id) => dialed.key = key.clone(),
        _ => {}
    }
    dialed
}

impl SessionManager {
    /// Have `core` dial its confirmed key (`true`) or the replacement (`false`) while its row
    /// holds both. Takes effect at the next [`SessionManager::reconcile`], which restarts the feed
    /// only when the dialed key really changed.
    pub fn dial_confirmed_key(&mut self, core: CoreId, confirmed: bool) {
        if confirmed {
            self.dial_confirmed.insert(core);
        } else {
            self.dial_confirmed.remove(&core);
        }
    }
}

#[cfg(test)]
mod tests;
