//! A core that asks its exchange from the same address as this process.
//!
//! The exchange counts requests by address, so what the terminal or the station downloads there is
//! not left for the core's orders. The request gate is told of such a core and holds background work
//! back ([`ReplayGate::core_beside`](moon_market_record::fetch::gate::ReplayGate::core_beside)).

use std::net::{IpAddr, UdpSocket};

use moon_market_record::fetch::gate::{self, CoreBeside};
use moon_market_record::fetch::venue_caps::kline_route;

/// The host of `exchange_code`'s public endpoints, when a core at `address` reaches the exchange from
/// this process's address too.
pub(super) fn shared_host(address: IpAddr, exchange_code: u8) -> Option<&'static str> {
    let route = kline_route(crate::venue::venue(exchange_code)?)?;
    is_beside(address).then_some(route.host())
}

/// Tell the gate of the core until the answer is dropped.
pub(super) fn note(host: &'static str) -> CoreBeside<'static> {
    log::info!(
        "a core trades from this address: background requests to {host} are held back for it"
    );
    gate::shared().core_beside(host)
}

/// Whether what is at `address` leaves for the internet from the address this process does: on this
/// machine, or on its local network, behind the same router. A core on this machine that was added by
/// the outside address of a router is not recognised.
fn is_beside(address: IpAddr) -> bool {
    let local = match address {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
    };
    // Only an address of this machine's own can be bound.
    local || UdpSocket::bind((address, 0)).is_ok()
}

#[cfg(test)]
mod tests;
