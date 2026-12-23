//! Connection configuration for carrying strategies during a core move.

pub(super) use moon_strategy_ops::snapshot::connect;
pub use moon_strategy_ops::snapshot::{Carried, ClientConfig, StrategySet, read_set, write_set};
use moonproto::TransportMode;

/// A MoonProto client configuration for a core, from its connection packet and the endpoint to
/// dial. `mode` overrides the transport mode the packet names.
pub fn client_config(
    packet: &str,
    host: &str,
    port: u16,
    mode: Option<TransportMode>,
) -> anyhow::Result<ClientConfig> {
    let info = moonproto::parse_key_info(packet)
        .ok_or_else(|| anyhow::anyhow!("not a Moonbot core connection packet"))?;
    let mode = mode
        .or_else(|| info.network.map(|n| n.transport_mode))
        .unwrap_or(TransportMode::V0);
    Ok(crate::feed::station::with_application(
        ClientConfig::new(
            host.to_owned(),
            port,
            info.keys.master_key,
            info.keys.mac_key,
        )
        .with_transport_mode(mode),
    ))
}
