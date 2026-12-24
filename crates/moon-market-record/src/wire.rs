//! Shared wire data for recorded trade tape and market-list prices.

use serde::{Deserialize, Serialize};

#[cfg(doc)]
use crate::store::tiles::TileSource;

/// Stretches of one market a client lacks: of its tape (`tape.fetch`) or of its
/// market-list prices (`prices.fetch`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TapeWant {
    /// The exchange key the tape is filed under (`"{code}:{dex:08x}"`).
    pub exchange: String,
    /// The exchange-native market name.
    pub market: String,
    /// Inclusive `(from_ms, to_ms)` stretches, true-UTC milliseconds, ascending and disjoint.
    pub spans: Vec<(i64, i64)>,
}

/// One covered stretch of a wanted market: every print the station recorded in it — none is a
/// quiet stretch, still covered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TapePiece {
    /// Index of its [`TapeWant`] in the request.
    pub item: u32,
    pub from_ms: i64,
    pub to_ms: i64,
    /// The prints, packed as the tape file packs them, in base64
    /// (`market::trade_replay::trade_cache::encode_prints`).
    pub prints: String,
    /// Which source the station filed them under, as [`TileSource::code`] writes it; it says what
    /// the quantities count. `None` from a station that predates the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<i64>,
}

/// Where an answer that hit the tape reply budget stopped: ask again from `item`, its spans cut
/// to start at `from_ms`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TapeResume {
    pub item: u32,
    pub from_ms: i64,
}

/// The answer to `tape.fetch`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tape {
    /// Ascending by item, then by time. A wanted stretch not covered by any piece is one the
    /// station does not hold.
    pub pieces: Vec<TapePiece>,
    /// `None`: every wanted stretch was answered.
    pub resume: Option<TapeResume>,
}

/// Where a [`PriceIndex`] answer stopped: one filed segment's key, the last one listed.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PriceKey {
    pub exchange: String,
    pub market: String,
    pub from_ms: i64,
}

/// The stretches the station holds of one market's prices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceHeld {
    /// The exchange key the prices are filed under (`"{code}:{dex:08x}"`).
    pub exchange: String,
    pub market: String,
    /// Inclusive `(from_ms, to_ms)` stretches, true-UTC milliseconds, ascending; abutting
    /// segments come as one stretch.
    pub spans: Vec<(i64, i64)>,
}

/// The answer to `prices.index`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceIndex {
    /// Ascending by exchange, then market. One market may continue on the next page.
    pub markets: Vec<PriceHeld>,
    /// `None`: everything was listed; otherwise ask again with `after` set to it.
    pub resume: Option<PriceKey>,
}

/// One covered stretch of a wanted market's prices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PricePiece {
    /// Index of its [`TapeWant`] in the request.
    pub item: u32,
    pub from_ms: i64,
    pub to_ms: i64,
    /// The stretch as the price file packs a segment, in base64
    /// ([`crate::price::remote::encode_piece`]).
    pub data: String,
}

/// The answer to `prices.fetch`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prices {
    /// Ascending by item, then by time. A wanted stretch not covered by any piece is one the
    /// station does not hold.
    pub pieces: Vec<PricePiece>,
    /// `None`: every wanted stretch was answered; otherwise ask again from there.
    pub resume: Option<TapeResume>,
}

/// Counts and last-pass progress for the station's automatic closed-trade tape catch-up.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TapeCatchup {
    /// Whether the recorder has a fetch pass awaiting settlement.
    #[serde(default)]
    pub running: bool,
    /// Automatic recovery switch; absent on stations predating switch support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<bool>,
    /// Archive recovery switch; absent on stations predating switch support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archives: Option<bool>,
    /// Retention limit; absent on stations predating retention support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age_days: Option<u16>,
    /// Emulator recording choice; presence also signals retention support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_emulator: Option<bool>,
    /// Keep tape only for trades the tuner can replay; presence signals support for the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tuner_only: Option<bool>,
    /// Minimum post-close tape in seconds; presence signals automatic tuner-tail support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_tail_s: Option<u32>,
    /// Incomplete tails finalised for the current recording window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail_final: Option<u32>,
    /// Tape database bytes, including its WAL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db_bytes: Option<u64>,
    /// Listed trades whose tape is complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tape_trades: Option<u32>,
    /// Sparse close-age histogram of trades with complete tape.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tape_ages: Vec<TapeAge>,
    /// Completed catch-up trades per elapsed hour of recovery work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catchup_rate_per_hour: Option<u32>,
    /// Latest retention purge progress or outcome.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_purge"
    )]
    pub purge: Option<TapePurge>,
    /// Jobs awaiting tape that is still within reach.
    pub pending: u32,
    /// Closed-trade tape windows filled by catch-up.
    pub filled: u32,
    /// Trades without a resolved market or any supported replay source.
    pub no_route: u32,
    /// Trades older than every available source's retention.
    pub out_of_reach: u32,
    /// Jobs that failed during the last pass.
    pub failed: u32,
    /// UTC milliseconds of the latest catch-up pass, or `None` before one ran.
    pub last_pass_ms: Option<i64>,
    /// Compressed archive bytes received by catch-up during the current hourly pass.
    pub archive_bytes: u64,
    /// Why the last pass's failed jobs failed, one count per reason. Empty from a station older
    /// than it — an added field with a default, so neither end of version 2 misreads the other.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_by: Vec<(CatchupFailReason, u32)>,
}

/// Why one catch-up job failed; the terminal words it, the station only names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatchupFailReason {
    /// The venue answered with an HTTP error status or its own error code.
    Http,
    /// Invalid request parameters or bounds permanently settled this job, not its host.
    RequestFault,
    /// The request timed out or the connection failed.
    Network,
    /// The venue's rate limit or the shared host gate stopped the request.
    Throttled,
    /// The archive file or the venue's response could not be read.
    Corrupt,
    /// The daily archive is still missing well past its publish delay.
    ArchiveMissing,
    /// Filing the tape would cross the station's disk reserve.
    NoRoom,
    /// Anything else, including a reason a newer station names and this build does not know.
    #[serde(other)]
    Other,
}

impl CatchupFailReason {
    /// The reason's wire name, also the tail of its locale key and its word in the station log.
    pub fn key(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::RequestFault => "request_fault",
            Self::Network => "network",
            Self::Throttled => "throttled",
            Self::Corrupt => "corrupt",
            Self::ArchiveMissing => "archive_missing",
            Self::NoRoom => "no_room",
            Self::Other => "other",
        }
    }
}

/// Station recovery choices sent only to stations reporting switch support.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatchupSwitches {
    /// Automatically recover closed-trade tape.
    pub auto: bool,
    /// Allow daily archives beyond REST retention.
    pub archives: bool,
}

/// Station retention choices sent only to stations reporting retention support.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TapeKeep {
    /// Maximum close age of retained tape in days; zero keeps tape forever.
    pub max_age_days: u16,
    /// Record tape for emulator trades.
    pub record_emulator: bool,
    /// Keep tape only for trades the tuner can replay; `None` for a station that does not
    /// report the choice, which then never receives the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tuner_only: Option<bool>,
    /// Tuner's minimum post-close tape; omitted for stations without the capability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_tail_s: Option<u32>,
}

impl TapeKeep {
    /// Finite horizons narrow infinity or a longer finite acknowledged horizon.
    pub fn narrows_age(self, draft: Self) -> bool {
        draft.max_age_days != 0
            && (self.max_age_days == 0 || draft.max_age_days < self.max_age_days)
    }

    /// Disabling emulator recording removes its independently attributed tape.
    pub fn drops_emulator(self, draft: Self) -> bool {
        self.record_emulator && !draft.record_emulator
    }

    /// Switching on "only trades the tuner can use" removes the tape of the other trades.
    pub fn drops_untunable(self, draft: Self) -> bool {
        self.tuner_only != Some(true) && draft.tuner_only == Some(true)
    }

    /// Shared station and terminal rule for a destructive policy change.
    pub fn removes_tape(self, draft: Self) -> bool {
        self.narrows_age(draft) || self.drops_emulator(draft) || self.drops_untunable(draft)
    }
}

/// Supported finite retention limits; zero separately means keep forever.
pub const MAX_AGE_DAYS_RANGE: std::ops::RangeInclusive<u16> = 1..=3650;

/// Upgrade default retains five years without scheduling a purge during initial config apply.
pub const DEFAULT_MAX_AGE_DAYS: u16 = 1825;

/// Clamp a finite retention limit while preserving the keep-forever sentinel.
pub fn clamp_max_age_days(days: u16) -> u16 {
    if days == 0 {
        0
    } else {
        days.clamp(*MAX_AGE_DAYS_RANGE.start(), *MAX_AGE_DAYS_RANGE.end())
    }
}

/// Complete trades grouped by their close age in days.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TapeAge {
    /// Whole days since the trade closed.
    pub days: u16,
    /// Complete non-emulator trades at this age.
    pub plain: u32,
    /// Complete emulator trades at this age.
    pub emulator: u32,
}

/// Retention purge progress and its latest durable outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TapePurge {
    /// Coverage spans processed so far and in the whole purge.
    Running { done: u64, total: u64 },
    /// Completed purge and the disk bytes it reclaimed.
    Done { at_ms: i64, freed_bytes: u64 },
    /// Failed purge, worded by the terminal from its reason.
    Failed { at_ms: i64, reason: PurgeFail },
}

/// Why retention could not finish reclaiming disk space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PurgeFail {
    /// The delete transaction failed and rolled back.
    DeleteFailed,
    /// Disk exhaustion rolled back the delete without removing tape.
    DeleteNoRoom,
    /// Compaction ran out of disk space after deletion committed.
    NoRoom,
    /// The database does not support incremental compaction.
    NotShrinkable,
    /// A reader held the checkpoint busy; compaction will be retried.
    Deferred,
    /// Unknown failures, including reasons introduced by newer stations.
    #[serde(other)]
    Other,
}

/// A future purge state must not discard the surrounding station status.
fn lenient_purge<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<TapePurge>, D::Error> {
    let value = serde_json::Value::deserialize(de)?;
    Ok(serde_json::from_value(value).ok())
}

/// The window around a trade the tape is recorded in (the terminal's `[trade_replay]`, the
/// station's `[tape]` in `station.toml`): the station's own, set from the terminal's Settings by
/// hand, never behind the user's back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TapeWindow {
    /// Seconds of prints on each side of a trade.
    pub margin_s: u32,
    /// From how many minutes a position is recorded as its two ends.
    pub long_position_min: u32,
}

#[cfg(test)]
mod tests;
