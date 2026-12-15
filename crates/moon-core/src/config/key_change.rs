//! Replacing a core's connection key without ever being left with neither.
//!
//! A core gives no positive answer to a key change over MoonProto, and an answer over SSH can be
//! lost on the way, so the terminal keeps the key that worked beside the one that may have replaced
//! it until a real connection decides between them. Both live in `servers.enc` and nowhere else.
//! [`ServerConfig::key`] stays the CONFIRMED key throughout: a terminal too old to know this module
//! still reads the core and its last key that worked.

use super::endpoint_override::parse_endpoint_override;
use super::key_endpoint::target_from_key;
use super::{Secret, ServerConfig};
use crate::core_move::key_packet::ConnectionPacket;

/// What a row keeps while its key is being replaced.
#[derive(Clone, Debug)]
pub enum KeyChange {
    /// The core was told on its server to make a new key, and the key it made has not reached the
    /// terminal yet. Only that server can say which key is active now.
    Asked,
    /// The replacement key. Which of the two the core takes is not known yet.
    Replacement(Secret),
}

impl KeyChange {
    /// The replacement key, when the terminal has it.
    pub fn replacement(&self) -> Option<&Secret> {
        match self {
            Self::Asked => None,
            Self::Replacement(key) => Some(key),
        }
    }
}

/// Why a pasted key cannot replace a core's key. Nothing is sent or stored for any of these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyRefusal {
    /// The pasted text is not a MoonBot connection key, or its checksum does not hold.
    Unreadable,
    /// The row's own key is missing or unreadable, so the core could not be told what to replace.
    NoCurrentKey,
    /// The core already has this very key.
    SameKey,
    /// Another core of this terminal uses this key.
    OtherCore {
        /// That core's name.
        name: String,
    },
    /// The key names another address or port than this core's.
    OtherEndpoint {
        /// The address and port in the pasted key, `None` when it names no address.
        pasted: Option<String>,
        /// The address and port this terminal reaches the core at.
        core: String,
    },
}

/// Check that `text` can replace the key of core `uid`, before anything is stored or sent.
///
/// The core changes only its key, never its address, while the terminal then reads the address
/// from the new package. So the two packages must lead to the same place: with the row's typed
/// Address laid over both, and — since that Address can hide any difference — also in the address
/// the pasted package itself names, which may be either the one in the current package or the one
/// the core is reached at (a moved core keeps its old package and has the new address typed).
///
/// Returns:
///     The pasted key, trimmed and ready to be stored.
pub fn check_replacement(
    servers: &[ServerConfig],
    uid: u64,
    text: &str,
) -> Result<Secret, KeyRefusal> {
    let text = text.trim();
    let new = ConnectionPacket::parse(text).ok_or(KeyRefusal::Unreadable)?;
    let row = servers
        .iter()
        .find(|server| server.uid == uid)
        .ok_or(KeyRefusal::NoCurrentKey)?;
    let current = ConnectionPacket::parse(row.key.expose()).ok_or(KeyRefusal::NoCurrentKey)?;
    if current.same_key(&new) {
        return Err(KeyRefusal::SameKey);
    }
    let held_by = |server: &&ServerConfig| {
        let pending = server.key_change.as_ref().and_then(KeyChange::replacement);
        std::iter::once(&server.key)
            .chain(pending)
            .any(|key| same_connection_key(key.expose(), text))
    };
    if let Some(other) = servers.iter().filter(|s| s.uid != uid).find(held_by) {
        return Err(KeyRefusal::OtherCore {
            name: other.name.clone(),
        });
    }
    let typed = parse_endpoint_override(&row.endpoint_override)
        .ok()
        .flatten();
    let dialed = target_from_key(row.key.expose(), typed.as_ref());
    let replaced = target_from_key(text, typed.as_ref());
    let named = target_from_key(text, None);
    let named_by_current = target_from_key(row.key.expose(), None);
    let names_another_core = named
        .as_ref()
        .is_some_and(|target| !target.localhost_fallback)
        && named != dialed
        && named != named_by_current;
    if replaced != dialed || names_another_core {
        return Err(KeyRefusal::OtherEndpoint {
            pasted: named.filter(|t| !t.localhost_fallback).map(|t| t.text()),
            core: dialed.map(|t| t.text()).unwrap_or_default(),
        });
    }
    Ok(Secret::new(text))
}

/// Whether two exported keys hold the same key, whatever address either names. MoonBot stamps
/// every export anew, so the texts of one key differ each time it is copied.
pub fn same_connection_key(a: &str, b: &str) -> bool {
    match (ConnectionPacket::parse(a), ConnectionPacket::parse(b)) {
        (Some(a), Some(b)) => a.same_key(&b),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
