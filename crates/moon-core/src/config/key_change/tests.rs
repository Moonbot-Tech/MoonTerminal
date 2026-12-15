use std::net::Ipv4Addr;

use super::*;
use crate::config::{TransportVersion, parse_endpoint_override};
use crate::core_move::key_packet::tests::{ipv6_export, legacy_export};

/// A key as MoonBot exports it for `ip:port`.
fn exported(ip: Ipv4Addr, port: u16, mode: TransportVersion) -> String {
    ConnectionPacket::generate(ip, port, mode)
        .unwrap()
        .export()
        .unwrap()
}

/// A key as old MoonBot builds exported it: the container alone, with no address around it.
fn legacy() -> String {
    legacy_export(
        &ConnectionPacket::generate(Ipv4Addr::UNSPECIFIED, 0, TransportVersion::V0).unwrap(),
    )
}

/// The replacement is another key that leads to the same core in every way this terminal and the
/// station read it: with the row's typed address and without, and over the same transport mode.
#[test]
fn only_the_key_differs() {
    let cases = [
        exported(Ipv4Addr::new(198, 51, 100, 7), 5017, TransportVersion::V2),
        // Copied from a MoonBot whose window names no address: the row has one typed.
        exported(Ipv4Addr::UNSPECIFIED, 5017, TransportVersion::V1),
        legacy(),
    ];
    for current in &cases {
        let new = replacement_for(current).unwrap();
        let old_packet = ConnectionPacket::parse(current).unwrap();
        let new_packet = ConnectionPacket::parse(new.expose()).unwrap();
        assert!(!old_packet.same_key(&new_packet));
        assert_eq!(old_packet.mode, new_packet.mode);
        for typed in ["", "203.0.113.4:3001", ":3001", "core.example.net"] {
            let typed = parse_endpoint_override(typed).unwrap();
            assert_eq!(
                target_from_key(new.expose(), typed.as_ref()),
                target_from_key(current, typed.as_ref()),
                "{typed:?}"
            );
        }
    }
}

/// MoonProto itself must take the packet, in its key reader and in the request that sends it: a
/// package it refuses would leave a change that can never be asked for. The client dials a port of
/// this machine nothing listens on.
#[test]
fn moonproto_accepts_the_pair() {
    use moonproto::{ClientConfig, ConnectConfig, InitConfig, MoonClient};
    for current in [
        exported(Ipv4Addr::LOCALHOST, 9, TransportVersion::V0),
        legacy(),
    ] {
        let new = replacement_for(&current).unwrap();
        let old_keys = moonproto::import_key(&current).unwrap();
        let new_keys = moonproto::import_key(new.expose()).unwrap();
        assert!(old_keys.master_key != new_keys.master_key);
        // Named as the feed names its clients: MoonProto starts no nameless one.
        let config = crate::feed::station::with_application(ClientConfig::new(
            "127.0.0.1".to_owned(),
            9,
            old_keys.master_key,
            old_keys.mac_key,
        ));
        let client =
            MoonClient::connect(config, ConnectConfig::new(InitConfig::default())).unwrap();
        client
            .settings()
            .request_key_change(&current, new.expose())
            .expect("MoonProto must accept both packages");
        assert!(
            client
                .settings()
                .request_key_change(&current, "not a key")
                .is_err()
        );
    }
}

/// With no readable key there is nothing to tell the core to replace, and an IPv6 address cannot
/// be carried over: a key without it would send this terminal to its own machine.
#[test]
fn a_key_that_cannot_be_replaced_is_refused() {
    for unreadable in ["", "not a key"] {
        assert_eq!(
            replacement_for(unreadable).unwrap_err(),
            NoReplacement::Unreadable
        );
    }
    let ipv6 = ipv6_export("2001:db8::7".parse().unwrap(), 5017);
    assert!(target_from_key(&ipv6, None).is_some_and(|t| !t.localhost_fallback));
    assert_eq!(replacement_for(&ipv6).unwrap_err(), NoReplacement::Ipv6);
}

/// Neither key may reach a log through the row's own `Debug`.
#[test]
fn debug_prints_no_key() {
    let current = exported(Ipv4Addr::LOCALHOST, 3000, TransportVersion::V0);
    let new = replacement_for(&current).unwrap();
    let row = crate::config::ServerConfig {
        key: Secret::new(current.clone()),
        replacement_key: Some(new.clone()),
        ..toml::from_str("id = 1").unwrap()
    };
    let shown = format!("{row:?}");
    assert!(!shown.contains(&current) && !shown.contains(new.expose()));
}
