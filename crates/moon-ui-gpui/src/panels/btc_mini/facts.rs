//! GPUI-free facts of the mini panel: which core and market it shows, what it holds
//! retained, and its caption.

use moon_core::config::layout::{MiniCoin, WindowLayout};
use moon_core::session::CoreId;
use moon_core::util::fmt::{self, DeltaSign};

/// BTC follows the account quote. ETH names a specific pair, including in the empty state.
pub(super) fn exact_quote(coin: MiniCoin) -> Option<&'static str> {
    (coin == MiniCoin::Eth).then_some("USDT")
}

/// One core the panel could read the selected asset from.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Candidate {
    pub core: CoreId,
    /// Whether the core's own feed is ready.
    pub connected: bool,
    /// The selected market as the core's catalog spells it.
    pub market: Option<String>,
}

impl Candidate {
    /// Resolve only on connected cores. BTC keeps its configured quote, ETH requires USDT.
    pub(super) fn resolve(
        core: CoreId,
        connected: bool,
        coin: MiniCoin,
        lookup: impl FnOnce(&str, Option<&str>) -> Option<String>,
    ) -> Self {
        let quote = exact_quote(coin);
        Self {
            core,
            connected,
            market: connected.then(|| lookup(coin.symbol(), quote)).flatten(),
        }
    }
}

/// The core and market the panel shows.
///
/// The chart core wins when it is connected and lists the asset; otherwise the first such core in the
/// window's workspace order; otherwise nothing.
///
/// Args:
///     chart_core: The window's chart core, when it has one.
///     ordered: The workspace's cores in display order.
pub(super) fn pick_market(
    chart_core: Option<CoreId>,
    ordered: &[Candidate],
) -> Option<(CoreId, String)> {
    let usable = |c: &Candidate| {
        c.connected
            .then(|| c.market.clone())
            .flatten()
            .map(|m| (c.core, m))
    };
    chart_core
        .and_then(|core| ordered.iter().find(|c| c.core == core))
        .and_then(usable)
        .or_else(|| ordered.iter().find_map(usable))
}

/// The one market interest the panel holds: retained exactly once for the current pick.
#[derive(Debug, Default)]
pub(super) struct Held {
    pub coin: MiniCoin,
    current: Option<(CoreId, String)>,
}

/// What [`Held::switch`] asks the owner to do with the backend.
#[derive(Debug, Default, PartialEq)]
pub(super) struct RefChange {
    pub release: Option<(CoreId, String)>,
    pub retain: Option<(CoreId, String)>,
}

impl Held {
    /// Restore the choice without retaining any market until the catalog confirms it.
    pub(super) fn restore(layout: &WindowLayout, group: &str) -> Self {
        Self {
            coin: layout.mini_coin(group),
            current: None,
        }
    }

    /// Save a new choice even if the catalog is empty. A provider change alone only moves
    /// the subscription and must not schedule a layout write.
    pub(super) fn select(
        &mut self,
        coin: MiniCoin,
        next: Option<(CoreId, String)>,
        group: &str,
        layout: &mut WindowLayout,
        layout_dirty: &mut bool,
    ) -> RefChange {
        if self.coin != coin {
            self.coin = coin;
            layout.mini_coin_by_group.insert(group.to_owned(), coin);
            *layout_dirty = true;
        }
        self.switch(next)
    }

    /// Move the held interest to `next`; nothing changes when it is already held.
    pub(super) fn switch(&mut self, next: Option<(CoreId, String)>) -> RefChange {
        if self.current == next {
            return RefChange::default();
        }
        let release = std::mem::replace(&mut self.current, next.clone());
        RefChange {
            release,
            retain: next,
        }
    }

    /// Give up the interest for good (the panel is going away).
    pub(super) fn take(&mut self) -> Option<(CoreId, String)> {
        self.current.take()
    }

    /// The held pick.
    pub(super) fn current(&self) -> Option<&(CoreId, String)> {
        self.current.as_ref()
    }
}

/// One signed caption figure: its text and sign.
pub(super) type Figure = Option<(String, DeltaSign)>;

/// The caption's three figures: price, signed 1h and 24h deltas.
/// The deltas arrive already read through `moon_core::market::measured_signed_delta` (the rule
/// the Coins panel uses), so an unmeasured one is `None` and prints a dash, never 0.
pub(super) fn caption(
    last: f64,
    tick: Option<f64>,
    delta_1h: Option<f64>,
    delta_24h: Option<f64>,
) -> (String, Figure, Figure) {
    let price = if last.is_finite() && last > 0.0 {
        moon_chart::axes::format_price(last, tick)
    } else {
        "—".to_string()
    };
    (
        price,
        delta_1h.and_then(|v| fmt::signed_pct(v, 1)),
        delta_24h.and_then(|v| fmt::signed_pct(v, 1)),
    )
}
