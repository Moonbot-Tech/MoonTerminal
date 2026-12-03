//! The header's market badge beside the core selector (#855): the book the active core trades and
//! the token it settles in, as MoonBot's button next to the exchange name names them.
//!
//! A Hyperliquid futures core reads `crypto · USDC` or `xyz · USDC`, a spot core `Crypto · USDC` or
//! `Predict · USDC`, every other venue its quote currency alone (`USDT`, `USDC`, `BTC`). Read-only on
//! purpose: switching a live core's book or quote mixes its trades in one report history and
//! leaves positions on the old book unwatched, so a core meant for another book is a separate core.

use gpui::*;
use moon_ui::MoonTag;
use rust_i18n::t;

use moon_core::session::CoreId;
use moon_core::venue::market::{CoreMarket, SpotBook};

use crate::Backend;

/// The caption of a book: MoonBot's `crypto` for the main perp book, whose wire name is empty, the
/// deployer's wire name otherwise, or a spot book's name.
fn book_label(market: &CoreMarket) -> String {
    match market {
        CoreMarket::Deployer(name) if name.is_empty() => t!("header.market.main_book").to_string(),
        CoreMarket::Deployer(name) => name.clone(),
        CoreMarket::Spot(SpotBook::Crypto) => t!("header.market.spot_crypto").to_string(),
        CoreMarket::Spot(SpotBook::Predict) => t!("header.market.spot_predict").to_string(),
    }
}

/// What the badge reads.
///
/// Args:
///     book: The core's book caption, for a Hyperliquid core.
///     base: The core's account currency from BaseCheck.
///
/// Returns:
///     `book · base`, either part alone when the other is unknown; `None` when both are.
fn badge_text(book: Option<String>, base: Option<&str>) -> Option<String> {
    let base = base.map(str::trim).filter(|b| !b.is_empty());
    match (book, base) {
        (Some(book), Some(base)) => Some(format!("{book} · {base}")),
        (Some(book), None) => Some(book),
        (None, Some(base)) => Some(base.to_string()),
        (None, None) => None,
    }
}

/// Build the header's market badge for the group's active trade core.
///
/// Args:
///     core: The active trade core, `None` in the Auto Overview, which names no single core.
///     backend: Shared terminal state.
///     cx: Application context.
///
/// Returns:
///     The badge, or `None` when there is no core or it has reported nothing to name yet.
pub(crate) fn market_badge(
    core: Option<CoreId>,
    backend: &Entity<Backend>,
    cx: &App,
) -> Option<AnyElement> {
    let core = core?;
    let session = &backend.read(cx).session;
    let text = badge_text(
        session.core_market(core).map(book_label),
        session.core_base(core),
    )?;
    Some(
        div()
            .id("header-market")
            .flex_none()
            .tooltip(crate::panels::common::text_tooltip(
                t!("header.market.tip").to_string(),
            ))
            .child(MoonTag::new().outline().rounded_full().label(text))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests;
