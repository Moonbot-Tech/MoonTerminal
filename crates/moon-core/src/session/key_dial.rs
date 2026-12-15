//! Which of a core's two keys its session dials while a key change is undecided.
//!
//! A row under change holds the confirmed key and its replacement (`config::KeyChange`). The
//! session dials the replacement unless told otherwise, so a terminal restarted in the middle of a
//! change tries the key the core most likely took; the one driving the change switches between them
//! ([`SessionManager::dial_confirmed_key`]). Every place that starts a feed resolves the key here.

use std::borrow::Cow;
use std::collections::HashSet;

use super::{CoreId, SessionManager};
use crate::config::{KeyChange, ServerConfig};

/// The server as its feed is to dial it: with the replacement key in place of the confirmed one,
/// unless the core is in `confirmed` or no replacement is stored.
pub(super) fn dialed<'a>(
    server: &'a ServerConfig,
    confirmed: &HashSet<CoreId>,
) -> Cow<'a, ServerConfig> {
    let replacement = server
        .key_change
        .as_ref()
        .and_then(KeyChange::replacement)
        .filter(|_| !confirmed.contains(&server.id));
    match replacement {
        Some(key) => {
            let mut server = server.clone();
            server.key = key.clone();
            Cow::Owned(server)
        }
        None => Cow::Borrowed(server),
    }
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
