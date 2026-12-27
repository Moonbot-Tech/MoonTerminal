//! Finished Mini App responses and the exact inputs that permit reusing them.
//!
//! A finished report or trades read answers the same chat and grant for [`REPORT_CACHE_TTL`], as it
//! always has. After that it answers again only while every input is unchanged — the data's revision
//! ([`ReportRevision`]), the period's window, the zone, the language and the cores' names, exchanges
//! and order. A host that cannot name the revision keeps the plain TTL. A trades list whose inputs
//! did change still answers at once, with its age, while one read runs behind it. Orders and Strategies have no
//! TTL: their cached DTOs answer only while order and strategy revisions, live rates, panic state,
//! visibility and pending-toggle timing all remain equal.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use jiff::tz::TimeZone;
use moon_core::config::telegram_access::TelegramReportAccess;
use moon_core::db::CoreNames;
use moon_core::session::core_order::CoreOrder;
use moon_core::telegram::web::dto::{
    OrdersDto, ReportDto, ReportPeriodDto, StrategiesDto, TradesDto,
};
use moon_core::venue::CoreVenue;

#[cfg(doc)]
use crate::TgHost;
use crate::host::ReportRevision;
use crate::report::MiniTrade;

/// How long a finished read answers the same chat without its inputs being compared.
pub(super) const REPORT_CACHE_TTL: Duration = Duration::from_secs(15);

/// Fingerprint the entire grant, including inactive cores. A process-local seed keeps
/// the tag opaque across restarts. Authorization still compares the full grant.
pub(super) fn report_scope(access: &TelegramReportAccess, zone: &TimeZone) -> String {
    static SEED: LazyLock<RandomState> = LazyLock::new(RandomState::new);
    let ids = match access {
        TelegramReportAccess::Owner => None,
        TelegramReportAccess::Viewer(ids) => {
            let mut ids = ids.clone();
            ids.sort_unstable();
            ids.dedup();
            Some(ids)
        }
    };
    format!("{:016x}", SEED.hash_one((ids, format!("{zone:?}"))))
}

/// Resolve the next civil boundary in the same zone as ReportRequest::bounds.
/// A fixed 24-hour duration would be wrong on either side of a DST transition.
pub(super) fn valid_until_ms(period: ReportPeriodDto, now: i64, zone: &TimeZone) -> Option<i64> {
    use moon_core::util::display_time;

    let today = display_time::date(now, zone)?;
    let last = match period {
        ReportPeriodDto::Today | ReportPeriodDto::Yesterday => today,
        ReportPeriodDto::Month | ReportPeriodDto::LastMonth => today.last_of_month(),
    };
    display_time::day_start(last.tomorrow().ok()?, zone)?.checked_mul(1000)
}

/// Everything a report read is computed from besides its chat, window and grant.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReportInputs {
    pub(super) revision: ReportRevision,
    /// The process locale the exchange sections are captioned in.
    pub(super) locale: String,
    pub(super) names: CoreNames,
    pub(super) venues: HashMap<u64, CoreVenue>,
    pub(super) order: CoreOrder,
}

/// Everything a trades read is computed from besides its chat and grant.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TradesInputs {
    pub(super) revision: ReportRevision,
    pub(super) zone: TimeZone,
    pub(super) names: CoreNames,
}

/// Live values that can change one core's Orders response without moving its order revision.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OrderValueInputs {
    pub(super) usd_rate: Option<f64>,
    pub(super) panic_armed: bool,
}

/// One visible core's contribution to the Orders cache key.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OrderCoreInputs {
    pub(super) core: u64,
    pub(super) name: String,
    pub(super) exchange: String,
    pub(super) revision: u64,
    pub(super) values: Vec<OrderValueInputs>,
}

/// Everything an Orders response is computed from besides its chat and grant.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OrdersInputs {
    pub(super) epoch: u64,
    pub(super) cores: Vec<OrderCoreInputs>,
}

/// The last finished Mini App Orders response.
pub(crate) struct CachedOrders {
    pub(super) chat: i64,
    pub(super) access: TelegramReportAccess,
    pub(super) inputs: OrdersInputs,
    pub(super) dto: OrdersDto,
}

/// One visible core's revisions and display fields in the Strategies cache key.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StrategyCoreInputs {
    pub(super) core: u64,
    pub(super) name: String,
    pub(super) exchange: String,
    pub(super) orders_revision: u64,
    pub(super) strategies_revision: u64,
    pub(super) acknowledgement_revision: u64,
    /// `strategies_running_rev`: a strategy starting or stopping on the core moves neither of
    /// the two revisions above, and without it the rows' `active` would be served stale.
    pub(super) activity_revision: u64,
}

/// One pending toggle and whether its display has crossed the confirmation deadline.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StrategyWaitInputs {
    pub(super) core: u64,
    pub(super) strategy: u64,
    pub(super) entry: (bool, Instant, u64, u64),
    pub(super) timed_out: bool,
}

/// Everything a Strategies response is computed from besides its chat and grant.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StrategiesInputs {
    pub(super) cores: Vec<StrategyCoreInputs>,
    pub(super) wanted: Vec<StrategyWaitInputs>,
}

/// The last finished Mini App Strategies response.
pub(crate) struct CachedStrategies {
    pub(super) chat: i64,
    pub(super) access: TelegramReportAccess,
    pub(super) inputs: StrategiesInputs,
    pub(super) dto: StrategiesDto,
}

/// The last finished Mini App report.
pub(crate) struct CachedReport {
    pub(super) chat: i64,
    pub(super) period: ReportPeriodDto,
    pub(super) access: TelegramReportAccess,
    pub(super) at: Instant,
    /// What it was read from, or `None` when it may only answer within the TTL.
    pub(super) inputs: Option<ReportInputs>,
    pub(super) window: (i64, i64),
    pub(super) zone: TimeZone,
    pub(super) dto: ReportDto,
}

/// The last finished Mini App trades read.
pub(crate) struct CachedTrades {
    pub(super) chat: i64,
    pub(super) access: TelegramReportAccess,
    pub(super) at: Instant,
    /// When the read began: the rows are no newer than that, and their age counts from it.
    pub(super) read_at: Instant,
    /// What it was read from, or `None` when it may only answer within the TTL.
    pub(super) inputs: Option<TradesInputs>,
    /// The rows as read. The page's own fields — strategy names, exchanges, "today" — come from
    /// live state and are built again for an answer past the TTL, as a new read would build them.
    pub(super) trades: Vec<MiniTrade>,
    /// The answer as built when the read finished, served within the TTL.
    pub(super) dto: TradesDto,
}

/// What to do with a cached read for one request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reuse {
    /// Answer from the cache as it was built: within the TTL.
    Serve,
    /// Answer from the rows as read, built again: past the TTL with every input unchanged.
    Rebuild,
    /// The inputs moved, or cannot be compared: only a read says what is true now. The cache is
    /// still this request's own, for a route that may show it with its age meanwhile.
    Refresh,
    /// Forget the cache — it belongs to another grant — and read.
    Drop,
    /// Another chat's or period's: read, keeping the cache until the read replaces it.
    Read,
}

/// Decide whether a cached read answers this request.
///
/// Args:
///     same_request: Whether the cache is this chat's, for this period.
///     age: How long ago the cached read finished.
///     same_grant: Whether the cache was admitted under the chat's current grant.
///     stored: The inputs the cached read was computed from.
///     current: The inputs a read now would be computed from.
///
/// Returns:
///     `Read` for another request; `Drop` under another grant; `Serve` within
///     [`REPORT_CACHE_TTL`]; `Rebuild` later while both inputs are known and equal; `Refresh`
///     otherwise.
pub(super) fn reuse<I: PartialEq>(
    same_request: bool,
    age: Duration,
    same_grant: bool,
    stored: Option<&I>,
    current: Option<&I>,
) -> Reuse {
    if !same_request {
        return Reuse::Read;
    }
    if !same_grant {
        return Reuse::Drop;
    }
    if age < REPORT_CACHE_TTL {
        return Reuse::Serve;
    }
    match (stored, current) {
        (Some(stored), Some(current)) if stored == current => Reuse::Rebuild,
        _ => Reuse::Refresh,
    }
}

#[cfg(test)]
mod tests;
