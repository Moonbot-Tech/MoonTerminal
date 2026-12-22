//! What a click on a coin opens from the Screener: the setting, and the one function every tab of
//! the window opens a coin through.
//!
//! The clicked chart is always opened. The setting names the exchanges to show the same coin on
//! beside it; with none, the coin opens on Main as it did before the setting existed, on the
//! timeframe of the chart that was clicked — a row of the table has none and leaves Main's. The choice
//! travels inside the request to the chart tabs (`backend::CompareWith::Exchanges`), so a
//! comparison asked for elsewhere — a detect, a coin menu — never sees it.

use std::collections::HashSet;

use gpui::{App, Entity};
use moon_core::config::WindowLayout;
use moon_core::config::auto_figures::TfId;
use moon_core::config::trade_sounds::exchange_key;
use moon_core::feed::ExchangeId;
use moon_core::session::CoreId;
use moon_core::venue::{MarketKind, venue};

use crate::Backend;

/// Which exchanges a coin opens on beside the clicked one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OpenMode {
    /// None: the clicked coin alone, on Main.
    Coin,
    /// The futures and the spot market of the clicked exchange.
    Pair,
    /// Every connected exchange.
    All,
    /// The connected exchanges among the ticked ones.
    Ticked,
}

impl OpenMode {
    /// Every answer, in the order the settings popup lists them.
    pub(super) const ALL: [Self; 4] = [Self::Coin, Self::Pair, Self::All, Self::Ticked];

    /// What `layout.screener_open_mode` stores.
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Coin => "coin",
            Self::Pair => "pair",
            Self::All => "all",
            Self::Ticked => "ticked",
        }
    }

    /// Locale key of the answer's caption.
    pub(super) fn label_key(self) -> &'static str {
        match self {
            Self::Coin => "screener.open.coin",
            Self::Pair => "screener.open.pair",
            Self::All => "screener.open.all",
            Self::Ticked => "screener.open.ticked",
        }
    }

    /// The saved answer; the clicked coin alone for none, and for a key this build does not have.
    pub(super) fn saved(layout: &WindowLayout) -> Self {
        let key = layout.screener_open_mode.as_deref();
        Self::ALL
            .into_iter()
            .find(|mode| Some(mode.key()) == key)
            .unwrap_or(Self::Coin)
    }

    /// The exchanges to show the coin on beside the clicked one; empty for the coin alone.
    ///
    /// A HIP-3 DEX is an exchange of its own: it shares Hyperliquid's code and trades other
    /// instruments, so it is never the pair of plain Hyperliquid, nor plain Hyperliquid of it.
    ///
    /// Args:
    ///     clicked: The clicked core's exchange, `None` before the core has named it.
    ///     connected: The exchanges the cores are connected to.
    ///     ticked: `layout.screener_open_exchanges`.
    fn exchanges_beside(
        self,
        clicked: Option<ExchangeId>,
        connected: impl Iterator<Item = ExchangeId>,
        ticked: &[String],
    ) -> HashSet<ExchangeId> {
        let brand = clicked.and_then(|id| venue(id.code)).map(|v| v.brand);
        connected
            .filter(|id| Some(*id) != clicked)
            .filter(|id| match self {
                Self::Coin => false,
                Self::Pair => {
                    clicked.is_some_and(|clicked| clicked.dex == id.dex)
                        && venue(id.code).is_some_and(|v| {
                            Some(v.brand) == brand
                                && matches!(v.kind, MarketKind::Futures | MarketKind::Spot)
                        })
                }
                Self::All => true,
                Self::Ticked => ticked.contains(&exchange_key(*id)),
            })
            .collect()
    }
}

/// Whether the setting leaves one click on a coin's name in the table to choosing the coin, and opens
/// it with a double one.
pub(super) fn name_by_double(layout: &WindowLayout) -> bool {
    let coins = layout.screener_coins.as_deref();
    coins
        .and_then(|coins| coins.name_by_double)
        .unwrap_or(false)
}

/// Store the answer of [`name_by_double`].
pub(super) fn set_name_by_double(layout: &mut WindowLayout, on: bool) {
    layout.screener_coins.get_or_insert_default().name_by_double = Some(on);
}

/// Open the coin of a clicked Screener row or cell as the setting says.
///
/// No window is raised either way: the trader stays in the Screener where he was.
///
/// Args:
///     backend: The setting, the connected exchanges and the chart request live here.
///     target: Clicked core and its canonical market.
///     tf: The clicked chart's timeframe, `None` for a click that was not on a chart.
///     cx: Application context.
pub(super) fn open_coin(
    backend: &Entity<Backend>,
    target: (CoreId, String),
    tf: Option<TfId>,
    cx: &mut App,
) {
    backend.update(cx, |b, bcx| {
        let venues = b.session.core_venues();
        let exchanges = OpenMode::saved(&b.layout).exchanges_beside(
            venues.get(&target.0).map(|venue| venue.id),
            venues.values().map(|venue| venue.id),
            b.layout.screener_open_exchanges.as_deref().unwrap_or(&[]),
        );
        if exchanges.is_empty() {
            b.open_on_main_at(target, tf);
        } else {
            b.open_on_exchanges(target, exchanges, tf);
        }
        bcx.notify();
    });
}

#[cfg(test)]
mod tests;
