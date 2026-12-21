//! Which cells blink, and that a blink ends.

use moon_core::feed::ExchangeId;

use super::super::select::MarketId;
use super::newcomers;

fn grid(markets: &[&str]) -> Vec<Option<MarketId>> {
    let id = |market: &&str| {
        (!market.is_empty()).then(|| {
            let binance = ExchangeId { code: 4, dex: 0 };
            MarketId::new(binance, market.to_string())
        })
    };
    markets.iter().map(id).collect()
}

/// A coin that was not on the grid blinks, into a taken cell or an empty one; one that moved to
/// another cell, one that stayed and a cell that fell empty do not. Mutation: compare cell by cell —
/// a coin that changed places blinks as if it were new.
#[test]
fn only_a_coin_that_was_nowhere_on_the_grid_blinks() {
    let before = grid(&["SOL", "DOGE", "", "ETH"]);
    let after = grid(&["SOL", "XRP", "ADA", ""]);
    assert_eq!(newcomers(&before, &after), [1, 2]);
    assert!(newcomers(&before, &grid(&["DOGE", "SOL", "ETH", ""])).is_empty());
}
