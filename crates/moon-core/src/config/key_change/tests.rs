use std::net::Ipv4Addr;

use super::*;
use crate::config::TransportVersion;

const CORE_IP: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 7);

/// A fresh key naming `ip:port`, as MoonBot exports it.
fn key(ip: Ipv4Addr, port: u16) -> String {
    ConnectionPacket::generate(ip, port, TransportVersion::V0)
        .unwrap()
        .export()
        .unwrap()
}

/// A configured core with the given key and typed address.
fn core(uid: u64, key: &str, address: &str) -> ServerConfig {
    ServerConfig {
        uid,
        name: format!("core {uid}"),
        key: Secret::new(key),
        endpoint_override: address.to_owned(),
        ..toml::from_str(&format!("id = {uid}")).unwrap()
    }
}

/// A new key of the same core passes, with the whitespace a clipboard adds dropped.
#[test]
fn a_new_key_of_the_same_core_is_taken() {
    let servers = [core(1, &key(CORE_IP, 3000), "")];
    let new = key(CORE_IP, 3000);
    let taken = check_replacement(&servers, 1, &format!("  {new}\n")).unwrap();
    assert_eq!(taken.expose(), new);
}

/// Garbage, the key in use — exported anew, so its text differs — and a row without a key of its
/// own are each refused before anything could be sent.
#[test]
fn garbage_and_the_key_in_use_are_refused() {
    let current = ConnectionPacket::generate(CORE_IP, 3000, TransportVersion::V0).unwrap();
    let servers = [core(1, &current.export().unwrap(), ""), core(2, "", "")];
    assert_eq!(
        check_replacement(&servers, 1, "not a key").unwrap_err(),
        KeyRefusal::Unreadable
    );
    let again = current.export().unwrap();
    assert_ne!(again, servers[0].key.expose());
    assert_eq!(
        check_replacement(&servers, 1, &again).unwrap_err(),
        KeyRefusal::SameKey
    );
    assert_eq!(
        check_replacement(&servers, 2, &key(CORE_IP, 3000)).unwrap_err(),
        KeyRefusal::NoCurrentKey
    );
}

/// A key another core of this terminal uses, or is about to use, would take that core over.
#[test]
fn a_key_of_another_core_is_refused() {
    let theirs = key(CORE_IP, 3000);
    let pending = key(CORE_IP, 3000);
    let mut other = core(2, &theirs, "");
    other.key_change = Some(KeyChange::Replacement(Secret::new(pending.clone())));
    let servers = [core(1, &key(CORE_IP, 3000), ""), other];
    for taken in [&theirs, &pending] {
        assert_eq!(
            check_replacement(&servers, 1, taken).unwrap_err(),
            KeyRefusal::OtherCore {
                name: "core 2".into()
            }
        );
    }
}

/// A key naming another address or port belongs to another core, also when a typed Address would
/// make the terminal dial the same place with either key.
#[test]
fn a_key_of_another_endpoint_is_refused() {
    let elsewhere = key(Ipv4Addr::new(203, 0, 113, 4), 3000);
    let other_port = key(CORE_IP, 3001);
    for address in ["", "198.51.100.7:3000"] {
        let servers = [core(1, &key(CORE_IP, 3000), address)];
        for pasted in [&elsewhere, &other_port] {
            let refusal = check_replacement(&servers, 1, pasted).unwrap_err();
            assert!(
                matches!(&refusal, KeyRefusal::OtherEndpoint { core, .. } if core == "198.51.100.7:3000"),
                "{refusal:?}"
            );
        }
    }
}

/// A core moved to another server keeps its old key and has the new address typed; its new key
/// may name either place. A key with no address is taken only when the typed one supplies it.
#[test]
fn a_moved_core_and_a_key_without_an_address() {
    let new_home = Ipv4Addr::new(203, 0, 113, 4);
    let moved = [core(1, &key(CORE_IP, 3000), "203.0.113.4:3000")];
    for pasted in [key(new_home, 3000), key(CORE_IP, 3000)] {
        assert!(check_replacement(&moved, 1, &pasted).is_ok());
    }
    let blank = key(Ipv4Addr::UNSPECIFIED, 3000);
    assert!(check_replacement(&moved, 1, &blank).is_ok());
    let followed = [core(1, &key(CORE_IP, 3000), "")];
    assert!(matches!(
        check_replacement(&followed, 1, &blank).unwrap_err(),
        KeyRefusal::OtherEndpoint { pasted: None, .. }
    ));
}

/// Neither key may reach a log through the row's own `Debug`.
#[test]
fn debug_prints_no_key() {
    let (current, next) = (key(CORE_IP, 3000), key(CORE_IP, 3000));
    let mut row = core(1, &current, "");
    row.key_change = Some(KeyChange::Replacement(Secret::new(next.clone())));
    let shown = format!("{row:?} {:?}", row.key_change);
    assert!(!shown.contains(&current) && !shown.contains(&next));
}
