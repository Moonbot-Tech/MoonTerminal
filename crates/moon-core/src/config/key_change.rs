//! Making the key that replaces a core's connection key.
//!
//! The replacement is kept beside the key it replaces (`ServerConfig::replacement_key`) until a
//! real connection decides between them; `backend::key_change` in the terminal drives that.

use std::net::Ipv4Addr;

use super::Secret;
use super::key_endpoint::target_from_key;
use crate::core_move::key_packet::ConnectionPacket;

/// Why no key can be made to replace a core's present one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoReplacement {
    /// The present key is missing or unreadable.
    Unreadable,
    /// The present key names an IPv6 address, which a packet written here cannot carry.
    Ipv6,
    /// The system gave no random bytes.
    Random(String),
}

/// Make a new key for the core that `current` leads to.
///
/// Only the key differs. Address, port and transport mode are taken over as `current` has them,
/// missing ones included: the core ignores those of a package sent to it, while this terminal and
/// the station go on finding the core by them, with or without an address typed over the key's.
pub fn replacement_for(current: &str) -> Result<Secret, NoReplacement> {
    let packet = ConnectionPacket::parse(current).ok_or(NoReplacement::Unreadable)?;
    let address = packet.ipv4.unwrap_or(Ipv4Addr::UNSPECIFIED);
    let new = ConnectionPacket::generate(address, packet.port, packet.mode)
        .and_then(|packet| packet.export())
        .map_err(|error| NoReplacement::Random(format!("{error:#}")))?;
    // Compared as dialed rather than by the address family: whatever a packet cannot carry over
    // shows here.
    if target_from_key(&new, None) != target_from_key(current, None) {
        return Err(NoReplacement::Ipv6);
    }
    Ok(Secret::new(new))
}

#[cfg(test)]
mod tests;
