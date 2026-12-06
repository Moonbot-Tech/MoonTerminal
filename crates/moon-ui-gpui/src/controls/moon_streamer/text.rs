//! What the Moon Streamer block and the Core Status badge say about a core's stream, and in which
//! tone. Both read one classification (`CoreMoonStreamer::reception` and the listener state) and
//! one tone mapping, so the block and the badge cannot disagree about a link; the badge's words are
//! its own shorter ones.

use std::net::Ipv4Addr;

use moon_ui::MoonPalette;
use rust_i18n::t;

use moon_core::feed::{
    CoreMoonStreamer, MoonStreamerListener, MoonStreamerReception, MoonStreamerReport,
};

/// How a status line reads, mapped to the palette at draw time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    /// Nothing to act on: switched off, or no data.
    Muted,
    /// Working as configured.
    Good,
    /// Configured but blocked by a setting the reader can change.
    Warn,
    /// Configured and broken: the core is losing trades.
    Bad,
}

impl Tone {
    /// The palette colour of this tone.
    pub(crate) fn color(self, p: MoonPalette) -> u32 {
        match self {
            Self::Muted => p.text_muted,
            Self::Good => p.green_text,
            Self::Warn => p.amber,
            Self::Bad => p.red_text,
        }
    }
}

/// Parse a typed stream server address.
///
/// Only a usable unicast IPv4: the core takes no host name, and `0.0.0.0` or the broadcast address
/// would be stored as a source no server can answer from. Surrounding blanks are forgiven, since a
/// pasted address often carries them.
pub(crate) fn parse_server_ip(text: &str) -> Option<Ipv4Addr> {
    let ip: Ipv4Addr = text.trim().parse().ok()?;
    (!ip.is_unspecified() && !ip.is_broadcast() && !ip.is_multicast()).then_some(ip)
}

/// A percentage as the block prints it: one decimal, without a trailing `.0` on whole numbers.
fn percent(value: f64) -> String {
    if !value.is_finite() {
        return "—".into();
    }
    let rounded = (value * 10.0).round() / 10.0;
    if rounded.fract() == 0.0 {
        format!("{rounded:.0}")
    } else {
        format!("{rounded:.1}")
    }
}

/// The reception status line of the block.
pub(crate) fn reception_line(state: &CoreMoonStreamer) -> (Tone, String) {
    match state.reception() {
        MoonStreamerReception::Off => (Tone::Muted, t!("moon_streamer.rx.off").to_string()),
        MoonStreamerReception::Unsupported => {
            (Tone::Warn, t!("moon_streamer.rx.unsupported").to_string())
        }
        MoonStreamerReception::NeedsFastCharts => {
            (Tone::Warn, t!("moon_streamer.rx.fast_charts").to_string())
        }
        MoonStreamerReception::Online {
            trades_per_second,
            packet_loss_percent,
        } => (
            Tone::Good,
            t!(
                "moon_streamer.rx.online",
                tps = trades_per_second,
                loss = percent(packet_loss_percent),
                max = percent(state.receiver.max_packet_loss_percent)
            )
            .to_string(),
        ),
        MoonStreamerReception::Silent => (Tone::Bad, t!("moon_streamer.rx.silent").to_string()),
    }
}

/// The distribution status line of the block.
pub(crate) fn distribution_line(state: &CoreMoonStreamer) -> (Tone, String) {
    if !state.distribution_enabled {
        return (Tone::Muted, t!("moon_streamer.tx.off").to_string());
    }
    let d = &state.distribution;
    match d.listener {
        MoonStreamerListener::NotStarted => {
            (Tone::Muted, t!("moon_streamer.tx.starting").to_string())
        }
        MoonStreamerListener::Listening => (
            Tone::Good,
            t!(
                "moon_streamer.tx.listening",
                port = state.udp_port,
                n = d.subscribers
            )
            .to_string(),
        ),
        MoonStreamerListener::BindFailed => (
            Tone::Bad,
            t!("moon_streamer.tx.bind_failed", port = state.udp_port).to_string(),
        ),
        MoonStreamerListener::Unknown(code) => (
            Tone::Muted,
            t!("moon_streamer.tx.unknown", code = code).to_string(),
        ),
    }
}

/// The Core Status badge: its tone, and the words it carries when something is wrong.
///
/// A healthy or idle stream gets no words — the badge then reads just "stream" in its tone, and
/// the numbers live in the tooltip. Words appear only for the states the trader has to act on,
/// so the badge stays short beside the core name exactly when nothing needs reading. A failed
/// server outranks a working reception; a silent reception outranks everything.
///
/// `None` is a core that says nothing about the streamer — older than 7.73 N1, or not reporting
/// yet.
pub(crate) fn status_cell(report: &MoonStreamerReport) -> Option<(Tone, Option<String>)> {
    let state = match report {
        MoonStreamerReport::Unknown => return None,
        MoonStreamerReport::Switch(_) => return Some((Tone::Muted, None)),
        MoonStreamerReport::Full(state) => state,
    };
    let server_failed = state.distribution_enabled
        && state.distribution.listener == MoonStreamerListener::BindFailed;
    let cell = match state.reception() {
        MoonStreamerReception::Silent => {
            (Tone::Bad, Some(t!("core_status.stream.silent").to_string()))
        }
        _ if server_failed => (
            Tone::Bad,
            Some(t!("core_status.stream.serve_failed").to_string()),
        ),
        MoonStreamerReception::Unsupported | MoonStreamerReception::NeedsFastCharts => (
            Tone::Warn,
            Some(t!("core_status.stream.blocked").to_string()),
        ),
        MoonStreamerReception::Online { .. } => (Tone::Good, None),
        MoonStreamerReception::Off
            if state.distribution.listener == MoonStreamerListener::Listening =>
        {
            (Tone::Good, None)
        }
        MoonStreamerReception::Off => (Tone::Muted, None),
    };
    Some(cell)
}

/// The Core Status badge's tooltip: both block lines, so the short badge need not carry them.
pub(crate) fn status_tooltip(report: &MoonStreamerReport) -> Option<String> {
    match report {
        MoonStreamerReport::Unknown => None,
        MoonStreamerReport::Switch(_) => Some(t!("moon_streamer.switch_only").to_string()),
        MoonStreamerReport::Full(state) => Some(format!(
            "{}\n{}",
            reception_line(state).1,
            distribution_line(state).1
        )),
    }
}

#[cfg(test)]
mod tests;
