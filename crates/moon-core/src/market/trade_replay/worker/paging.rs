//! Adapt the host route to the recorder's tick fetch seam.

use super::*;

#[cfg(test)]
pub(super) use moon_market_record::fetch::paging::walked_part;

/// Walk the pages for a route using its existing host gate key.
pub(crate) fn paginate_ticks<F, O>(
    route: TradeRoute,
    plan: &TickPlan,
    tick_budget: usize,
    page_budget: usize,
    cancelled: impl Fn() -> bool,
    expired: impl Fn(bool) -> bool,
    observer: &mut O,
    fetch: F,
) -> TickVerdict
where
    F: FnMut(i64, i64, Option<rest::TradeCursor>) -> Result<rest::TradePage, rest::FetchError>,
    O: TickObserver,
{
    moon_market_record::fetch::paging::paginate_ticks(
        route.host(),
        plan,
        tick_budget,
        page_budget,
        cancelled,
        expired,
        observer,
        fetch,
    )
}
