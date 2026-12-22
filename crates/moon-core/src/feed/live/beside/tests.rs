use super::*;

/// A core on a server of its own keeps the whole share, one on this computer or beside it does not.
///
/// Breakage: a check by loopback alone, which misses a core added by the computer's network address.
#[test]
fn a_core_is_beside_on_this_machine_or_its_network() {
    let beside = |address: &str| is_beside(address.parse().expect("an address"));
    assert!(beside("127.0.0.1"));
    assert!(beside("192.168.7.20"));
    assert!(beside("::1"));
    // Documentation addresses: nobody has them.
    assert!(!beside("203.0.113.5"));
    assert!(!beside("2001:db8::5"));
}

/// The gate is told of the host the terminal downloads from, not of a venue without one.
#[test]
fn the_host_is_the_one_downloads_go_to() {
    let here = "127.0.0.1".parse().expect("an address");
    assert_eq!(shared_host(here, 4), Some("fapi.binance.com"));
    assert_eq!(shared_host(here, u8::MAX), None);
}
