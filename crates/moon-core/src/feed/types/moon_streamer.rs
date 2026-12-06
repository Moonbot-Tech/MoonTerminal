//! Moon Streamer: the core's shared trade-stream reception and distribution, as the terminal sees
//! and drives it.
//!
//! Moon Streamer is a paid core module. One bot takes the exchange's all-trades stream and serves
//! it over UDP to other bots; a receiving bot then takes its trades from that server instead of its
//! own exchange connection. The terminal never consumes the stream itself — its trades come from
//! the core — so what lives here is remote configuration of a CORE, mainly for a Linux core that has
//! no window of its own.
//!
//! What a core reports depends on its build, and [`MoonStreamerReport`] keeps the three cases apart
//! instead of folding them into optional fields: 7.73 N1 sends only the reception switch, N2 and
//! later the full configuration with a diagnostic sample (`moonproto::MoonStreamerState`), anything
//! older nothing at all. Every type here is the terminal's own projection, so the UI does not depend
//! on the transport.

use std::net::Ipv4Addr;

/// Where a receiving core takes its trades from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoonStreamerSource {
    /// Moonbot's own public stream server. The core itself warns against it on a trading VPS.
    Common,
    /// The user's own stream server, by IPv4 address.
    Custom(Ipv4Addr),
}

/// The local UDP listener of a distributing core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoonStreamerListener {
    /// No listener yet. With distribution on, the core may still be loading market data, so this
    /// is not a failure by itself.
    NotStarted,
    /// The socket is open. It proves nothing about reachability from outside.
    Listening,
    /// The core could not open the port.
    BindFailed,
    /// A status this terminal does not know yet, kept with its wire code.
    Unknown(u8),
}

/// Receiver diagnostics the core sampled on its last refresh.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoonStreamerReceiver {
    /// Recent traffic from the selected source arrived — the link, not the configured switch.
    pub online: bool,
    /// Trades per second the receiver counted.
    pub trades_per_second: i32,
    /// Smoothed packet loss, in percent.
    pub packet_loss_percent: f64,
    /// Highest smoothed packet loss seen, in percent.
    pub max_packet_loss_percent: f64,
    /// Subscribers the SOURCE server advertises, not this core's own.
    pub source_users: i32,
    /// Packets dropped for a bad checksum.
    pub checksum_errors: i32,
}

/// Distribution diagnostics of this core's own stream server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoonStreamerDistribution {
    pub listener: MoonStreamerListener,
    /// A port-check probe reached the core at some point; not a current firewall test.
    pub port_ping_seen: bool,
    /// Bots currently subscribed to this core's stream.
    pub subscribers: i32,
}

/// The full Moon Streamer state a 7.73 N2+ core reports.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoreMoonStreamer {
    /// The configured reception switch. [`MoonStreamerReceiver::online`] is the actual link.
    pub receive_enabled: bool,
    pub source: MoonStreamerSource,
    /// The last custom server the core stored, offered back after a switch to Common.
    pub last_custom_server: Option<Ipv4Addr>,
    /// The configured distribution switch. [`MoonStreamerDistribution::listener`] is the socket.
    pub distribution_enabled: bool,
    /// Whether the core accepts changes at all, as opposed to only a diagnostic refresh.
    pub can_configure: bool,
    /// Whether this core's exchange and quote have a stream port, i.e. reception can work here.
    pub reception_supported: bool,
    /// Whether the core runs Fast Charts, without which reception does not start.
    pub fast_charts: bool,
    /// The UDP port the core reports for its stream. A number alone proves no open socket.
    pub udp_port: u16,
    pub receiver: MoonStreamerReceiver,
    pub distribution: MoonStreamerDistribution,
}

/// What a core has said about Moon Streamer, by what its build can say.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum MoonStreamerReport {
    /// Nothing: a core before 7.73 N1, or one that has not sent its runtime report yet.
    #[default]
    Unknown,
    /// 7.73 N1: only the reception switch, with no address, distribution or link status behind it.
    Switch(bool),
    /// 7.73 N2 and later: the whole configuration and the last diagnostic sample.
    Full(CoreMoonStreamer),
}

impl MoonStreamerReport {
    /// The full state, on a core that reports it.
    pub fn full(&self) -> Option<&CoreMoonStreamer> {
        match self {
            Self::Full(state) => Some(state),
            Self::Unknown | Self::Switch(_) => None,
        }
    }

    /// Whether the core is configured to receive or to distribute — the two cases with a link
    /// worth watching. A core with both off has nothing a refresh could report.
    pub fn in_use(&self) -> bool {
        match self {
            Self::Full(state) => state.receive_enabled || state.distribution_enabled,
            Self::Switch(on) => *on,
            Self::Unknown => false,
        }
    }
}

/// What reception is doing on a core, in the order a reader cares about.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MoonStreamerReception {
    /// Reception is switched off; the core takes trades from its own exchange connection.
    Off,
    /// Switched on, but this core's exchange or quote has no stream port, so it never starts.
    Unsupported,
    /// Switched on, but Fast Charts is off, and reception does not start without it.
    NeedsFastCharts,
    /// Switched on and the stream is arriving.
    Online {
        trades_per_second: i32,
        packet_loss_percent: f64,
    },
    /// Switched on and nothing is arriving. The core dropped its own trade subscription and does
    /// not go back to the exchange by itself, so this core sees no trades at all.
    Silent,
}

impl CoreMoonStreamer {
    /// Classify reception from the configured switch, the core's own preconditions and the link.
    ///
    /// The preconditions come before the link: a core that cannot start reception reports it
    /// offline too, and "offline" would send the reader to the server instead of to the setting
    /// that actually blocks it.
    pub fn reception(&self) -> MoonStreamerReception {
        if !self.receive_enabled {
            MoonStreamerReception::Off
        } else if !self.reception_supported {
            MoonStreamerReception::Unsupported
        } else if !self.fast_charts {
            MoonStreamerReception::NeedsFastCharts
        } else if self.receiver.online {
            MoonStreamerReception::Online {
                trades_per_second: self.receiver.trades_per_second,
                packet_loss_percent: self.receiver.packet_loss_percent,
            }
        } else {
            MoonStreamerReception::Silent
        }
    }
}

/// One Moon Streamer request to a core (moonproto `client.moon_streamer()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoonStreamerCmd {
    /// Ask for the current configuration and a fresh diagnostic sample. The core does not push
    /// its counters on its own, so a view that shows them asks while it is on screen.
    Refresh,
    /// Switch reception. On a 7.73 N1 core this is the only request it knows, and the feed sends
    /// it through the older settings command.
    SetReceive(bool),
    /// Select the source without touching either switch.
    SetSource(MoonStreamerSource),
    /// Switch this core's own stream server.
    SetDistribution(bool),
    /// Reconnect reception to the selected source without changing anything.
    Reconnect,
    /// Fetch the subscriber report the core's own window shows.
    RequestSubscribers,
}

impl MoonStreamerCmd {
    /// Whether a late delivery after an outage could do harm. Switching reception or the server
    /// changes where a core gets its trades, at a moment the operator no longer sees; a refresh or
    /// a report request changes nothing and is right to arrive late.
    pub fn is_live_action(self) -> bool {
        match self {
            Self::SetReceive(_)
            | Self::SetSource(_)
            | Self::SetDistribution(_)
            | Self::Reconnect => true,
            Self::Refresh | Self::RequestSubscribers => false,
        }
    }

    /// The Engine action kind the core answers this request with.
    pub fn action(self) -> MoonStreamerAction {
        match self {
            Self::Refresh => MoonStreamerAction::Refresh,
            Self::SetReceive(on) => MoonStreamerAction::Reception { on },
            Self::SetSource(source) => MoonStreamerAction::Source(source),
            Self::SetDistribution(on) => MoonStreamerAction::Distribution { on },
            Self::Reconnect => MoonStreamerAction::Reconnect,
            Self::RequestSubscribers => MoonStreamerAction::Subscribers,
        }
    }
}

/// Which Moon Streamer request an Engine action result answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoonStreamerAction {
    Refresh,
    Source(MoonStreamerSource),
    Reception { on: bool },
    Distribution { on: bool },
    Reconnect,
    Subscribers,
}

impl MoonStreamerAction {
    /// Whether the result stays out of the toasts. A refresh runs on a timer while a view is open,
    /// and a toast per answer — or per failure, every few seconds — would bury everything else;
    /// the view shows the state the refresh brought instead.
    pub fn is_silent(self) -> bool {
        matches!(self, Self::Refresh)
    }
}

#[cfg(test)]
mod tests;
