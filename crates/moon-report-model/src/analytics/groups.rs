//! Strategy and coin payloads and shared group quote rules.

use moon_tape_model::metrics::winrate;

use crate::quote::{QuoteCurrency, QuoteScope};

/// Aggregate for a strategy-and-core or coin group.
///
/// `Default` is "a group with no trades": every field is already zero/empty/None, and callers
/// need it to show a coin that is PRESENT in the set but was not traded in the current scope.
#[derive(Clone, Debug, Default)]
pub struct GroupStat {
    /// Group key: `strategyid@core_uid` for strategies, or the coin name for coins.
    pub key: String,
    /// Display name. For a strategy: its head in strategies.sqlite, or its own trades when it has
    /// no head, or the id.
    pub name: String,
    /// Whether [`Self::name`] is that fallback — the bare `strategyid` text — rather than a name.
    ///
    /// Stated rather than inferred: a name is free text a user typed, so a strategy legitimately
    /// CALLED "12345" is indistinguishable from the id fallback by comparison, and a consumer
    /// that compared would relabel it. Always `false` for a coin group, whose key IS its label.
    pub name_is_id: bool,
    /// Strategy type (`SignalType` of the current version, or of a deleted strategy's last one);
    /// empty for coins, without the DB, or for a strategy the DB holds no version of.
    pub kind: String,
    /// One core name from the group and the number of distinct cores (`Core` column).
    pub core: String,
    pub cores_n: i64,
    /// Current status from the strategies.sqlite head for the strategy's core: `None`
    /// means no strategy DB or a coin group; 0 means deleted, 1 present but disabled,
    /// and 2 present and enabled.
    pub alive: Option<i64>,
    /// Trades, Funding rows excluded (`calendar::NOT_A_TRADE`). `wins`, `pf`, `best`, `worst`
    /// and `avg_order` count trades only as well.
    pub n: i64,
    /// Active-lens profit, Funding money included — except under the Percent lens, where Funding
    /// has no spend to be a return on and is left out, as the Calendar does.
    pub profit: f64,
    /// Raw quote-currency profit, independent of the active Analytics profit lens.
    pub raw_profit: f64,
    /// Average positive order spend in quote currency over the lens-neutral trade scope.
    pub avg_order: f64,
    /// Homogeneity of the raw-money fields for this group.
    pub quote: QuoteScope,
    pub wins: i64,
    /// Group win sum divided by its loss sum. Returns 99 when the win sum is positive
    /// and the loss sum is zero, or 0 when both sums are zero.
    pub pf: f64,
    pub best: f64,
    pub worst: f64,
    /// Strategy's last edit date — the `LastEditDate` field of the version [`Self::kind`] comes
    /// from. Empty wherever that is empty, which says nothing about deletion: [`Self::alive`] does.
    pub lastedit: String,
    /// How many DISTINCT coins the strategy's `CoinsBlackList` / `CoinsWhiteList` name.
    ///
    /// Counted over normalized tokens, not raw entries: a list may repeat a coin in two
    /// spellings (`BTC`, `btc_rp`), and reporting the raw entry count would overstate what
    /// the list actually covers.
    ///
    /// Zero means BOTH "the list is empty" and "we cannot see it" (no strategy DB, deleted
    /// strategy) — callers that filter on it must not present the second as the first.
    pub bl: i64,
    pub wl: i64,
}

impl GroupStat {
    /// Return the group's winning-trade share as a percentage.
    pub fn winrate(&self) -> f64 {
        winrate(self.wins, self.n)
    }

    /// Return average active-lens profit per trade, or zero for an empty group.
    ///
    /// Returns:
    ///     Profit divided by trade count, or zero when the group is empty.
    pub fn avg(&self) -> f64 {
        if self.n > 0 {
            self.profit / self.n as f64
        } else {
            0.0
        }
    }

    /// Return raw total profit as a percentage of average positive order size.
    ///
    /// Mixed, unknown, empty, or non-positive order scopes return NaN so UI consumers cannot
    /// mistake unavailable raw money for a real zero.
    ///
    /// Returns:
    ///     Raw profit as a percentage of average order, or NaN when unavailable.
    pub fn profit_pct_of_avg_order(&self) -> f64 {
        if matches!(self.quote, QuoteScope::Single(_)) && self.avg_order > 0.0 {
            self.raw_profit / self.avg_order * 100.0
        } else {
            f64::NAN
        }
    }
}

/// Classify one group's raw quote fields from SQLite aggregate metadata.
///
/// Args:
///     min: Minimum integral quote ordinal.
///     max: Maximum integral quote ordinal.
///     integral: Rows carrying an integral quote value.
///     rows: Complete rows in the group.
///
/// Returns:
///     Empty, one known quote, mixed known quotes, or unknown.
pub fn group_quote_scope(
    min: Option<i64>,
    max: Option<i64>,
    integral: i64,
    rows: i64,
) -> QuoteScope {
    if rows == 0 {
        return QuoteScope::Empty;
    }
    if integral != rows {
        return QuoteScope::Unknown;
    }
    match (min, max) {
        (Some(min), Some(max)) if min == max => QuoteCurrency::from_report_ordinal(min)
            .map(QuoteScope::Single)
            .unwrap_or(QuoteScope::Unknown),
        (Some(min), Some(max))
            if QuoteCurrency::from_report_ordinal(min).is_some()
                && QuoteCurrency::from_report_ordinal(max).is_some() =>
        {
            QuoteScope::Mixed
        }
        _ => QuoteScope::Unknown,
    }
}

/// A top-trade row from the period's best or worst trades.
#[derive(Clone, Debug)]
pub struct TopTrade {
    pub closedate: i64,
    pub coin: String,
    /// Display name of the strategy, or the bare `strategyid` text when none resolved.
    pub strategy: String,
    /// Whether [`Self::strategy`] is that fallback rather than a name — see
    /// [`GroupStat::name_is_id`], which this mirrors, for why it is stated and not compared.
    pub strategy_is_id: bool,
    /// The row's own `strategyid`, exactly as SQLite stored it (`CAST(... AS TEXT)`).
    ///
    /// Carried beside the name so a consumer rendering its own label for an unresolved strategy
    /// has the identity to put in it without re-deriving one it does not have.
    pub strategy_id: String,
    /// Head status for this strategy, with [`GroupStat::alive`]'s encoding: `None` when no
    /// strategy database was attached OR the id is not numeric, `0` when the database does not
    /// know the pair, `1` present but disabled, `2` present and enabled.
    pub strategy_alive: Option<i64>,
    pub core_name: String,
    pub profit: f64,
    pub is_short: bool,
}
