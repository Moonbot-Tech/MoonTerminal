//! What the Detects feed takes in from a core's detect ring, and how long a card stays.
//!
//! Moved out of the terminal's Detects panel unchanged, so the station can apply the very same
//! admission rule. The terminal's panel ingest, its card expiry and Main's detect switch all call
//! these functions.

use std::collections::HashSet;

use moon_core::feed::DetectRow;

#[cfg(test)]
mod tests;

/// How many cards the Detects feed holds at once; past it, the oldest card leaves.
///
/// One number for every host that shows the feed: the terminal's panel keeps this many seats, and
/// the Mini App's `/api/detects` answers no more, so a phone lists no more cards than the desktop
/// holds, and a detect storm over hundreds of markets cannot grow the reply without bound. WHICH
/// cards fill the seats may still differ: the panel evicts by queue position (a refreshed card
/// keeps its slot), the route keeps the newest by receipt time.
pub const FEED_SEATS: usize = 48;

/// One core's rows newer than `last`, cut to the NEWEST row of each market, newest first.
///
/// The first half of "what the feed takes from a pass", shared with Main's detect switch for the
/// reason [`feed_admits`] is: the cut runs BEFORE eligibility, so a market whose newest row the feed
/// rejects shows nothing — and must open nothing — even when an older row of it would have passed.
///
/// Args:
///     detects: The core's detect ring, oldest first.
///     last: Highest sequence number an earlier pass already took.
///
/// Returns:
///     The surviving rows, newest first; the first one carries the pass's new cursor.
pub fn newest_per_market<'a>(
    detects: impl DoubleEndedIterator<Item = &'a DetectRow>,
    last: u64,
) -> Vec<&'a DetectRow> {
    let mut fresh: Vec<&DetectRow> = Vec::new();
    let mut newest_of_market: HashSet<&str> = HashSet::new();
    for det in detects.rev() {
        if det.seq <= last {
            break;
        }
        // Deduplicate before eligibility, exactly as the old ingest did.
        if newest_of_market.insert(det.market.as_str()) {
            fresh.push(det);
        }
    }
    fresh
}

/// Whether the Detects feed takes one core row in, and for how long its card would stay.
///
/// The ONE statement of "this detect is in the feed", shared by the panel's ingest and by Main's
/// detect switch (`ChartTabs::ingest`), which opens the charts of the rows the feed takes in.
/// Two copies would drift, and the drift would be a chart opening for a card nobody saw.
///
/// Three gates, in the feed's own order. The sound gate stays separate from the routing gate: a
/// chart-routed detect is an ordinary detect and still needs `SoundAlert` or an alert firing.
///
/// Args:
///     det: The core's detect row.
///     show_add_to_chart: Whether this group's feed shows chart-routed detects.
///     figure_duration_s: Resolved Alerts panel duration, for a strategy-less figure alert.
///     now_ms: Wall-clock time of this pass, in Unix milliseconds.
///
/// Returns:
///     The card's lifetime in milliseconds, or `None` when the feed does not show the row.
pub fn feed_admits(
    det: &DetectRow,
    show_add_to_chart: bool,
    figure_duration_s: u32,
    now_ms: f64,
) -> Option<f64> {
    if !det.sound_alert && !det.is_alert {
        return None;
    }
    if det.add_to_chart > 0 && !show_add_to_chart {
        return None;
    }
    let ttl = detect_card_ttl_ms(det.keep_alert_secs, det.is_alert, figure_duration_s);
    (!detect_expired(now_ms, det.time_ms, ttl)).then_some(ttl)
}

/// Card lifetime in milliseconds for one Detects-feed row.
///
/// A detect whose strategy named `KeepAlert` keeps that many seconds. A figure alert with no
/// strategy (`keep_alert_secs == 0`) uses the Alerts panel duration instead of the old 1-second
/// floor. Any other zero-KeepAlert detect still lasts one second, so a non-alert card is not
/// dropped on the ingest pass that built it.
///
/// Args:
///     keep_alert_secs: Strategy `KeepAlert`, or 0 when no strategy produced this row.
///     is_alert: Whether this row is a drawn-figure alert firing.
///     figure_duration_s: Resolved Alerts panel duration, used only for strategy-less alerts.
///
/// Returns:
///     Lifetime in milliseconds, always positive.
fn detect_card_ttl_ms(keep_alert_secs: u32, is_alert: bool, figure_duration_s: u32) -> f64 {
    let secs = if keep_alert_secs > 0 {
        keep_alert_secs
    } else if is_alert {
        figure_duration_s
    } else {
        1
    };
    (secs as f64) * 1000.0
}

/// Return whether a detection has outlived its `KeepAlert` window.
///
/// One rule for both readers: `prune` drops the cards that reach it, and ingestion refuses to build
/// a card — or pay for its market snapshot — for a row that would be dropped on the same pass.
///
/// Args:
///     now_ms: Wall-clock time of this pass, in Unix milliseconds.
///     born_ms: When the core reported the detection.
///     ttl_ms: `KeepAlert` for that detection, in milliseconds.
///
/// Returns:
///     `true` when the detection may no longer occupy the feed.
pub fn detect_expired(now_ms: f64, born_ms: f64, ttl_ms: f64) -> bool {
    now_ms - born_ms >= ttl_ms
}
