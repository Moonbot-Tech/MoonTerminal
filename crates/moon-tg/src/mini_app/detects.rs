//! The Mini App's Detects feed: the cards the terminal's Detects feed would show right now.
//!
//! The admission rule is not restated here. Each visible core's detect ring goes through
//! `moon_app::detects::newest_per_market` and `feed_admits` — the functions the terminal's panel
//! ingest calls — so a row earns a card, and a lifetime, by the desktop's own rule. The read is
//! stateless: every poll recomputes the live cards from the ring, which is bounded per core by the
//! store, so a page that missed polls loses nothing still alive. The reply holds at most
//! `moon_app::detects::FEED_SEATS` cards, the panel's own seat count. What the desktop panel keeps
//! on top of that rule is its own state, and the phone does not reproduce it: a card held from an
//! earlier pass while a newer row of the same market is refused, the group scope, and the user's
//! own Alerts duration (the host passes the shipped default).

use std::sync::OnceLock;

use moon_app::detects::{FEED_SEATS, feed_admits, newest_per_market};
use moon_core::config::BadgesConfig;
use moon_core::feed::DetectRow;
use moon_core::telegram::web::MiniAppApiError;
use moon_core::telegram::web::dto::{DetectDto, DetectsDto};

use super::{mini_access, visible_cores};
use crate::TgHost;

#[cfg(test)]
mod tests;

/// Answer `POST /api/detects` for one chat on the owner thread.
///
/// Authorization is the other reads': the live Mini App gate and the chat's grant, then only the
/// cores that grant may see ([`visible_cores`]). The figure-alert lifetime is the Alerts panel's
/// shipped default: the user's own choice lives in the terminal's window layout, which neither
/// host hands to the bot.
///
/// Args:
///     host: The terminal or the station.
///     chat_id: Paired chat that sent the request.
///     show_add_to_chart: Whether chart-routed detects get a card too, as the terminal feed's
///         switch of the same name says.
///
/// Returns:
///     The live cards, newest first, or `Rejected` when the chat has no grant.
pub(super) fn mini_detects(
    host: &dyn TgHost,
    chat_id: i64,
    show_add_to_chart: bool,
) -> Result<DetectsDto, MiniAppApiError> {
    let access = mini_access(host, chat_id).ok_or(MiniAppApiError::Rejected)?;
    let listed = visible_cores(host, &access);
    let store = host.session().store();
    let source = host.session().market_source();
    let now_ms = moon_core::util::now_unix_ms_i64();
    let detects = detect_cards(
        listed.iter().filter_map(|(id, name, _)| {
            store
                .core(*id)
                .map(|data| (*id, name.as_str(), data.detects.iter().map(|row| &**row)))
        }),
        &host.config().badges,
        |core, market| source.market_label(core, market).display_coin().to_string(),
        show_add_to_chart,
        moon_core::config::resolve_alert_duration_s(None),
        now_ms,
    );
    Ok(DetectsDto {
        run: run_id().to_string(),
        now_ms,
        detects,
    })
}

/// Build the live cards of several cores' detect rings.
///
/// Per core: the ring's newest row of each market (`newest_per_market` from the start of the
/// ring), kept only when `feed_admits` gives it a lifetime at `now_ms`. Then every core's rows are
/// ordered newest first — equal receipt times keep the cores' display order — and only the newest
/// [`FEED_SEATS`] become cards, as the panel keeps only that many seats. The cut comes before a
/// card is built, so a storm over many markets pays no coin label for a card nobody sees.
///
/// Args:
///     cores: `(core id, display name, detect ring oldest first)` in display order.
///     badges: The kind → badge configuration the terminal's cards are drawn with.
///     coin: The base coin label of a core's market, as the terminal card prints it.
///     show_add_to_chart: The feed's switch for chart-routed detects.
///     figure_duration_s: Lifetime of a strategy-less figure alert, in seconds.
///     now_ms: The host clock, Unix milliseconds.
///
/// Returns:
///     At most [`FEED_SEATS`] cards, newest first.
pub(super) fn detect_cards<'a, R>(
    cores: impl IntoIterator<Item = (u64, &'a str, R)>,
    badges: &BadgesConfig,
    coin: impl Fn(u64, &str) -> String,
    show_add_to_chart: bool,
    figure_duration_s: u32,
    now_ms: i64,
) -> Vec<DetectDto>
where
    R: DoubleEndedIterator<Item = &'a DetectRow>,
{
    let mut admitted = Vec::new();
    for (core, name, ring) in cores {
        for det in newest_per_market(ring, 0) {
            if let Some(ttl) = feed_admits(det, show_add_to_chart, figure_duration_s, now_ms as f64)
            {
                admitted.push((core, name, det, ttl));
            }
        }
    }
    // Stable: within one receipt time the cores keep their display order, and one core's rows
    // keep newest-per-market order.
    admitted.sort_by(|a, b| b.2.time_ms.total_cmp(&a.2.time_ms));
    admitted.truncate(FEED_SEATS);
    admitted
        .into_iter()
        .map(|(core, name, det, ttl)| card(core, name, det, ttl, badges, &coin))
        .collect()
}

/// One card from an admitted row.
///
/// `kind_label` is the badge the terminal draws: the configured code for the kind and direction,
/// or nothing when that kind's badge is switched off.
fn card(
    core: u64,
    name: &str,
    det: &DetectRow,
    ttl_ms: f64,
    badges: &BadgesConfig,
    coin: &impl Fn(u64, &str) -> String,
) -> DetectDto {
    let kind_label = if badges.active(det.kind) {
        badges.code(det.kind, det.is_short).to_string()
    } else {
        String::new()
    };
    DetectDto {
        core: core.to_string(),
        core_name: name.to_string(),
        seq: det.seq,
        market: det.market.clone(),
        coin: coin(core, &det.market),
        time_ms: det.time_ms as i64,
        ttl_ms: ttl_ms as i64,
        strat_name: det.strat_name.clone(),
        kind: det.kind,
        kind_label,
        is_short: det.is_short,
        is_alert: det.is_alert,
        add_to_chart: det.add_to_chart,
        // Redacted when the feed built the row, before the store kept it.
        text: det.msg.clone(),
    }
}

/// This host process's run: the process id and the first request's clock, in hex.
///
/// The store numbers detects per core from one again after a restart, so `(core, seq)` names a
/// card only within one run; the page drops what it remembers when this changes.
fn run_id() -> &'static str {
    static RUN: OnceLock<String> = OnceLock::new();
    RUN.get_or_init(|| {
        format!(
            "{:x}-{:x}",
            std::process::id(),
            moon_core::util::now_unix_ms_i64()
        )
    })
}
