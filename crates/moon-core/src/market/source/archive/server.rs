//! The ChartServer half of the archive gate (Moonbot 7.73 N6, `history().request_server_chart`).
//!
//! A core keeps a short chart archive of its own: a VPS core in its memory-saving mode holds
//! 3–5 thousand trades of a market, which is ten to thirty minutes of a busy coin. On request the
//! same core downloads Moonbot's ChartServer archive of the market and passes it on without keeping
//! it — measured on 2026-12-01: 30,000 trades on Binance (90–180 minutes), 15,000 on Hyperliquid,
//! 7,500 on Gate, plus ten hours of 5-second mini-candles, in about one second.
//!
//! # Order
//!
//! The ChartServer archive is asked AFTER the core's own archive answered, never instead of it.
//! MoonProto splices an archive into the ring by time: rows older than the archive's first trade
//! stay, its span replaces the overlap, the live tail stays after it. Asked second, a ChartServer
//! archive deepens a shallow VPS ring and leaves whatever a desktop core holds beyond it (a desktop
//! core keeps up to 98,000 trades); asked first or alone it would cut that deeper history off.
//! And a core that never answered its own archive (older than 7.73 N5) is not asked a second
//! request it would not answer either, which MoonProto would retry every fifteen seconds forever.
//!
//! # Who decides
//!
//! The core's own switch, «Подгрузка графиков с сервера» (`visual.auto_request_charts`): Moonbot's
//! hint for it reads "auto-load charts from the MoonServer; if unchecked, you can still load the
//! chart manually through the menu", and the manual load is the coin menu's row. A core whose
//! settings have not arrived yet counts as switched on — Moonbot's default.
//!
//! A market the switch held back is reopened when the core's config arrives with the switch on,
//! so turning it on while the chart is open loads the market on its next read.
//!
//! A core that refuses for every market — 400 from a core older than N6, which does not know the
//! method, 403 from one whose license has no ChartServer downloads — is asked no further under the
//! same connection and core process: a reconnect or a confirmed restart asks again. A busy core
//! (503: four downloads at once) is asked again a few seconds later.

use std::time::{Duration, Instant};

use moonproto::MoonClient;

/// ChartServer downloads this terminal keeps in flight per core at once. The core runs four for
/// all its clients together — other terminals and this one's manual loads are not counted here —
/// and answers a fifth with 503, which is retried ([`SERVER_BUSY_TRIES`]).
pub(super) const SERVER_IN_FLIGHT: usize = 3;

/// Why a manual load was not sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::market::source) enum ManualRefusal {
    /// The market's own core archive has not answered under this client yet.
    NotReady,
    /// The client refused to send it; its text.
    Client(String),
}

/// Wait before asking a busy core again.
pub(super) const SERVER_BUSY_RETRY: Duration = Duration::from_secs(5);

/// Attempts per market and connection while the core keeps answering "busy".
pub(super) const SERVER_BUSY_TRIES: u8 = 3;

/// The ChartServer request of one market under one installed client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Server {
    /// Not asked yet: the core's own archive has not answered, or nobody read the market since.
    Unasked,
    /// A reader claimed the send and is deciding or sending outside the lock.
    Sending { tries: u8 },
    /// MoonProto took the request; `waited` once a tape reader sat out its whole deadline for it,
    /// so that the next reader of the market does not wait again.
    Accepted {
        ticket: u64,
        tries: u8,
        waited: bool,
    },
    /// The core answered with "busy"; asked again after [`SERVER_BUSY_RETRY`].
    Busy { tries: u8, at: Instant },
    /// Answered — merged, or refused for good.
    Answered,
    /// Not asked because the core's switch was off when the market was due. Not due either: the
    /// core's config turning the switch on returns it to [`Self::Unasked`]
    /// (`ArchiveGate::switch_turned_on`).
    SwitchedOff,
    /// Not asked under this client: refused locally (the client would not send it), or busy too
    /// often. Final until a reconnect or a confirmed restart.
    Skipped,
}

impl Server {
    /// Whether the request may be sent now, given that the core's own archive has answered.
    pub(super) fn due(self, now: Instant) -> bool {
        match self {
            Self::Unasked => true,
            Self::Busy { tries, at } => {
                tries < SERVER_BUSY_TRIES && now.duration_since(at) >= SERVER_BUSY_RETRY
            }
            _ => false,
        }
    }

    /// The attempts already spent on this market, carried into the next send.
    pub(super) fn tries(self) -> u8 {
        match self {
            Self::Sending { tries } | Self::Accepted { tries, .. } | Self::Busy { tries, .. } => {
                tries
            }
            _ => 0,
        }
    }

    /// When a re-offer is due, for a reader that schedules its next look.
    pub(super) fn retry_at(self, now: Instant) -> Option<Instant> {
        match self {
            Self::Unasked => Some(now),
            Self::Busy { tries, at } if tries < SERVER_BUSY_TRIES => {
                Some((at + SERVER_BUSY_RETRY).max(now))
            }
            _ => None,
        }
    }

    /// Whether a tape reader that copies the ring should still wait for this download.
    pub(super) fn holds_a_reader(self) -> bool {
        matches!(
            self,
            Self::Sending { .. } | Self::Accepted { waited: false, .. }
        )
    }
}

/// Whether `client`'s core lets charts load from ChartServer on their own — its
/// `visual.auto_request_charts`, on while the settings have not arrived.
///
/// The one reading of the switch: the gate asks it before every automatic send, and the coin
/// menu's manual row (`MarketDataSource::server_chart_is_automatic`) asks it to stay out of the
/// way while the gate already loads the chart.
pub(in crate::market::source) fn wanted(client: &MoonClient) -> bool {
    let snapshot = client.snapshot_versioned();
    snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.settings().shared_config.as_ref())
        .is_none_or(|config| config.visual.auto_request_charts)
}

/// A manual ChartServer load — the coin menu's row — waiting for its answer.
pub(super) struct ManualAsk {
    /// The core the user clicked, named in the result's toast; its provider may be another core.
    pub core: crate::session::CoreId,
    pub market: String,
}

/// What a manual ChartServer load ended with, for the toast that reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerChartResult {
    /// The core the user clicked.
    pub core: crate::session::CoreId,
    pub market: String,
    pub answer: crate::feed::ChartArchiveAnswer,
}

#[cfg(test)]
mod tests;
