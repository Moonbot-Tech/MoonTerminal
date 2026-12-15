//! Stream-server addresses a move left behind.
//!
//! A core's Moon Streamer settings travel with it, and every other bot that takes its trades from
//! the moved core keeps its own copy of the old address. Nothing breaks loudly: reception from a
//! machine that no longer serves goes silent, and a silent core sees no trades at all. So the
//! move's result names both — read from what the cores themselves report, so a corrected address
//! takes its line away.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use moon_core::feed::{ConnStatus, CoreMoonStreamer, MoonStreamerSource};

use super::MovePhase;
use crate::Backend;

/// What the terminal knew of the old core when its move started. The store forgets both once the
/// old core stops.
#[derive(Clone, Copy, Debug)]
pub(super) struct OldCore {
    /// The machine it ran on, as the terminal reached it.
    address: IpAddr,
    /// Its Moon Streamer state, the same one its settings carry to the new core.
    stream: Option<CoreMoonStreamer>,
}

/// Stream addresses that still name the machine a core was moved from.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct StaleStream {
    /// The stream server address stored in the moved core itself.
    pub(crate) own: Option<Ipv4Addr>,
    /// Names of the connected cores that take their stream from the moved core at its old address.
    pub(crate) others: Vec<String>,
}

/// Whether stream address `source`, stored by a core running at `home`, names `machine`.
///
/// A loopback address names whatever machine its core runs on, so it is compared by the core.
fn names_machine(source: Ipv4Addr, home: IpAddr, machine: IpAddr) -> bool {
    if source.is_loopback() {
        home == machine
    } else {
        IpAddr::V4(source) == machine
    }
}

/// The stream addresses left behind by a move from `old` to `new`.
///
/// Another core is named only when it receives and the moved core serves the very stream it takes:
/// distribution is on and both report one UDP port, which MoonBot derives from the exchange. A core receiving
/// another exchange's stream from that machine has some other server there, which did not move.
///
/// Args:
///     old: The machine the core left.
///     new: The machine it runs on now; a move within one machine leaves nothing behind.
///     moved: The moved core's Moon Streamer state.
///     others: The other connected cores: name, machine and state.
fn stale_stream<'a>(
    old: IpAddr,
    new: Option<IpAddr>,
    moved: &CoreMoonStreamer,
    others: impl IntoIterator<Item = (&'a str, IpAddr, &'a CoreMoonStreamer)>,
) -> StaleStream {
    if new == Some(old) {
        return StaleStream::default();
    }
    let stored = match moved.source {
        MoonStreamerSource::Custom(ip) => Some(ip),
        MoonStreamerSource::Common => moved.last_custom_server,
    };
    StaleStream {
        own: stored.filter(|ip| names_machine(*ip, old, old)),
        others: others
            .into_iter()
            .filter(|(_, home, state)| {
                moved.distribution_enabled
                    && state.receive_enabled
                    && state.udp_port == moved.udp_port
                    && matches!(state.source, MoonStreamerSource::Custom(ip)
                        if names_machine(ip, *home, old))
            })
            .map(|(name, ..)| name.to_owned())
            .collect(),
    }
}

impl Backend {
    /// Core `uid` as the store knows it now, for its move to remember; `None` when its feed never
    /// resolved an address.
    pub(super) fn core_move_old(&self, uid: u64) -> Option<OldCore> {
        let id = self.config.servers.iter().find(|s| s.uid == uid)?.id;
        let data = self.session.store().core(id)?;
        Some(OldCore {
            address: data.endpoint?.address,
            stream: data.moon_streamer.full().copied(),
        })
    }

    /// The stream addresses core `uid`'s finished move left naming its old machine.
    /// Empty while the move is not done.
    ///
    /// The moved core answers for itself once it is connected; until then its old state stands in,
    /// since the settings went over unchanged.
    pub(crate) fn core_move_stale_stream(&self, uid: u64) -> StaleStream {
        let none = StaleStream::default;
        let Some(job) = self.core_moves.get(uid) else {
            return none();
        };
        let (Some(old), MovePhase::Done { address }) = (job.old, &job.phase) else {
            return none();
        };
        let store = self.session.store();
        let Some(moved_id) = self
            .config
            .servers
            .iter()
            .find(|s| s.uid == uid)
            .map(|s| s.id)
        else {
            return none();
        };
        let Some(moved) = store
            .core(moved_id)
            .and_then(|data| data.moon_streamer.full().copied())
            .or(old.stream)
        else {
            return none();
        };
        let others = self.config.servers.iter().filter_map(|server| {
            let data = store.core(server.id).filter(|_| server.id != moved_id)?;
            matches!(data.status, ConnStatus::Ready).then_some(())?;
            Some((
                server.name.as_str(),
                data.endpoint?.address,
                data.moon_streamer.full()?,
            ))
        });
        stale_stream(
            old.address,
            address.parse::<SocketAddr>().ok().map(|a| a.ip()),
            &moved,
            others,
        )
    }
}

#[cfg(test)]
mod tests;
