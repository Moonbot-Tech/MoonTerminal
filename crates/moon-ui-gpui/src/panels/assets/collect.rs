//! Asset-row assembly: the entry types, per-core aggregation, and market/coin resolution.

use super::*;

/// Relative slack for a position meeting its minimum lot; see [`market_row_visible`].
const LOT_ROUNDING: f64 = 1e-9;

/// Applies the dust and minimum-position-lot rules without changing IEEE comparisons.
///
/// A futures core lists ONLY its open positions, whatever the threshold — the Moonbot rule. Its
/// coin balances are margin, not purchased assets, and the exchange repeats one coin-margined
/// wallet on every contract of that coin (`BTCUSD_PERP`, `BTCUSD_261225`, …), so listing them put
/// the same wallet in the table once per contract. The wallets section shows each once, with its
/// free and total amounts — in the window forms and Auto dock tabs; a Classic dock tab has no
/// wallets section, and its footer carries the account balance.
///
/// A positive threshold retains positions reaching their minimum lot (one USD when unknown) and
/// non-quote spot holdings at the threshold; a non-positive one drops the lot floor for positions
/// and shows every spot row.
pub(super) fn market_row_visible(row: &AssetRow, futures_account: bool, thr: f64) -> bool {
    let min_lot = if row.min_lot_usd > 0.0 {
        row.min_lot_usd
    } else {
        1.0
    };
    let has_position = row.pos_size != 0.0;
    // An inverse position the feed could not price arrives as `NaN` coins. It is still a position,
    // so it stays listed — with a dashed value — rather than vanishing below a lot it cannot meet.
    // The lot is met within one rounding: an inverse size arrives as `contracts × contract / price`,
    // and multiplying it back by the price can land one ulp under the lot (10$ at 4.63 gives
    // 9.999999999999998), which would drop a minimum-size position and flicker it as the price
    // ticks.
    let is_position = has_position
        && (thr <= 0.0
            || !row.pos_size.is_finite()
            || row.pos_size.abs() * row.price >= min_lot * (1.0 - LOT_ROUNDING));
    if futures_account {
        return is_position;
    }
    let spot_coin_visible = !row.is_quote_asset && row.value_usdt >= thr;
    thr <= 0.0 || is_position || spot_coin_visible
}

/// Produces visible owned market rows in source order, cloning only after the borrowed check.
pub(super) fn market_rows(
    rows: &[AssetRow],
    futures_account: bool,
    thr: f64,
) -> impl Iterator<Item = AssetRow> + '_ {
    rows.iter()
        .filter(move |row| market_row_visible(row, futures_account, thr))
        .cloned()
}

#[cfg(test)]
mod tests;

/// Resolves configured balance modes with the first-id semantics of `core_total_mode`.
struct TotalModeIndex {
    modes: std::collections::HashMap<CoreId, moon_core::config::TotalMode>,
}

impl TotalModeIndex {
    /// Indexes each core once, retaining the first mode when configured ids repeat.
    fn new(servers: &[moon_core::config::ServerConfig]) -> Self {
        let mut modes = std::collections::HashMap::with_capacity(servers.len());
        for server in servers {
            modes.entry(server.id).or_insert(server.total_mode);
        }
        Self { modes }
    }

    /// Returns the first configured mode for a core, defaulting when no entry exists.
    fn get(&self, core: CoreId) -> moon_core::config::TotalMode {
        self.modes.get(&core).copied().unwrap_or_default()
    }
}

/// A missing market balance cannot be replaced by an older transferable-wallet snapshot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum SpotAmount {
    Market(f64),
    Wallet(f64),
}

impl SpotAmount {
    pub(super) fn qty(self) -> f64 {
        match self {
            Self::Market(qty) | Self::Wallet(qty) => qty,
        }
    }

    /// A market balance supersedes the wallet, never the other way around.
    pub(super) fn available(
        self,
        data: &moon_core::session::store::CoreData,
        market: &str,
        coin: &str,
    ) -> f64 {
        if let Some(row) = data.assets.rows.iter().find(|row| row.market == market) {
            return if row.pos_size == 0.0 { row.qty } else { 0.0 };
        }
        match self {
            Self::Market(_) => 0.0,
            Self::Wallet(_) => data
                .transfer_assets
                .wallet(WalletKind::Spot)
                .iter()
                .find(|wallet| wallet.currency.eq_ignore_ascii_case(coin))
                .map_or(0.0, |wallet| wallet.amount),
        }
    }
}

/// Asset-table row associated with its core and computed USDT values.
#[derive(Clone)]
pub(super) struct AssetEntry {
    /// Row owner used by ticker navigation to Main and by trading actions.
    pub(super) core: CoreId,
    pub(super) core_name: String,
    pub(super) row: AssetRow,
    /// Raw `row.value_usdt`, used as the fixed [`sort_by_value`] key and for spot-row dust
    /// filtering. Futures position classification instead uses notional against `min_lot_usd`.
    ///
    /// NOT what the row displays: a USDT-margined futures position holds no coin balance
    /// (`feed::assets` builds `value_usdt` from `asset_balance*`), so this is ~0 for it while the
    /// position is worth its notional. Use [`Self::display_value`] for anything the user reads.
    pub(super) value: f64,
    /// The number the Value column actually shows: a position's notional
    /// (`|pos_size| * price`), otherwise [`Self::value`].
    ///
    /// Computed once during collection so the value cell and the footer's Σ use the same number;
    /// summing [`Self::value`] would understate futures rows whose coin balance is near zero.
    pub(super) display_value: f64,
    /// Free amount of the coin, the part no open order holds: `asset_balance` on a spot market
    /// row, the wallet's available amount on a wallet row. `None` on a position, whose size is not
    /// a balance — its margin is shown in the wallets section.
    ///
    /// Beside the Qty column's FULL held amount, the gap between the two is what open orders lock.
    pub(super) free: Option<SpotAmount>,
    /// Whether `row.market` exists in the core's market catalog, gating the Market Sell button.
    /// A synthetic wallet row's `<coin><quote>` fallback may not exist, for example `USDTUSDC`.
    pub(super) market_exists: bool,
}

/// One wallet column of the selected core, as the Wallets section draws it.
#[derive(Clone)]
pub(super) struct WalletColumnSnapshot {
    pub(super) kind: WalletKind,
    /// Brand of the core the column belongs to, which names the wallet
    /// ([`WalletKind::label_key`]). Kept rather than the resolved text so a live language switch
    /// renames the heading without a data revision.
    pub(super) brand: Option<Brand>,
    pub(super) total_count: usize,
    pub(super) rows: Vec<TransferAssetRow>,
}

/// Formats a USDT amount with spaces between thousands, `.` as the decimal mark, and a trailing
/// `$`. [`fmt::usd_grouped`] retains at most two decimal places and at least one:
/// `1 111.24$` or `1 111.0$`.
///
/// The decimal mark matches the header balance and the ticker price: the same account figure is
/// read across those surfaces, and one shared thousands separator with a differing decimal mark
/// reads as a single system contradicting itself.
pub(super) fn money(v: f64) -> String {
    let mut s = fmt::usd_grouped(v);
    s.push('$');
    s
}

/// Resolves a real `<coin>/<quote>` market name from the core catalog, trying every spelling an
/// exchange might use for that pair. Returns the catalog name used by Market Sell and ticker
/// navigation, or `None` when absent.
///
/// The spellings come from `symbol::parse::market_names_for`. This function used to enumerate two
/// of them by hand — concatenated and underscored — so an OKX, COIN-M or HIP-3 market never
/// resolved and Market Sell stayed hidden on those cores.
///
/// This deliberately does not map a canonical coin to an indexed Hyperliquid spot market such as
/// `KHYPE` to `@151`: Moonbot cannot market-sell those wallet holdings, so hiding the button is
/// correct. The for-sale badge is unaffected because [`AssetsView::collect_order_marks`] matches
/// by coin.
fn resolve_market(
    markets: &std::collections::HashSet<String>,
    coin: &str,
    quote: &str,
    exchange: moon_core::symbol::Exchange,
) -> Option<String> {
    // The coin's own name comes first, as it always did: a Hyperliquid spot index is listed under
    // exactly that name, and probing the pair spellings ahead of it would be work with no answer.
    if markets.contains(coin) {
        return Some(coin.to_string());
    }
    moon_core::symbol::parse::market_names_for(coin, quote, exchange)
        .find(|name| markets.contains(name))
}

/// Builds a synthetic `AssetRow` for a spot-wallet coin absent from per-market balances. `market`
/// is either a catalog name or a concatenated display fallback; the caller separately hides Sell
/// when the fallback is not real. Price is derived from the wallet's total value and quantity.
/// The row is a pure spot balance with no position or PnL.
fn wallet_asset_row(w: &TransferAssetRow, quote: &str, is_quote: bool, market: String) -> AssetRow {
    let price = if w.total.abs() > 0.0 {
        w.value_usdt / w.total
    } else {
        0.0
    };
    AssetRow {
        market,
        coin: w.currency.clone(),
        quote: quote.to_string(),
        listed: 1, // Spot.
        qty: w.amount,
        qty_full: w.total,
        price,
        value_usdt: w.value_usdt,
        min_lot_usd: 0.0,
        is_quote_asset: is_quote,
        pos_size: 0.0,
        hedge: None,
        leverage: 0,
        pnl_usdt: 0.0,
        // A wallet row is a pure spot balance: it has no position, so no unrealized PnL exists.
        pnl_live: false,
    }
}

/// Sorts rows by descending [`AssetEntry::value`], placing the largest held balances first.
///
/// Equal values (the whole dust block sits at zero) break by core and coin, so the order does not
/// depend on what the slice happened to hold before — a stable sort would otherwise preserve a
/// previous header sort inside that block and make "no sort" look like a leftover one.
pub(super) fn sort_by_value(out: &mut [AssetEntry]) {
    out.sort_by(|a, b| {
        b.value
            .partial_cmp(&a.value)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.core_name.cmp(&b.core_name))
            // The SAME ticker comparison the header sorts use, so the default order and a cleared
            // sort cannot disagree on a mixed-case wallet ticker.
            .then_with(|| super::columns::cmp_coin(a, b))
    });
}

/// What the cached rows show about the scoped cores' open orders, rebuilt from one pass over them.
#[derive(Default)]
pub(super) struct OrderMarks {
    /// `(core, uppercase coin)` pairs with an active `SellSet` or `SellAlmostDone` order; their
    /// tickers carry the `SELL` badge independently of table selection.
    selling: std::collections::HashSet<(CoreId, String)>,
    /// Open orders per `(core, uppercase coin)`, for balance rows: a spot coin's orders can sit on
    /// any market of that coin, and every one of them may lock part of the balance.
    by_coin: std::collections::HashMap<(CoreId, String), usize>,
    /// Open orders per `(core, market)`, for position rows: a position belongs to one contract,
    /// and the orders on its coin's other contracts are not its own.
    by_market: std::collections::HashMap<(CoreId, String), usize>,
}

impl OrderMarks {
    /// Whether the row's coin has an active sell order on its core.
    pub(super) fn selling(&self, e: &AssetEntry) -> bool {
        self.selling
            .contains(&(e.core, e.row.coin.to_ascii_uppercase()))
    }

    /// Number of open orders the row's badge counts: on its market for a position, on its coin
    /// for a balance.
    pub(super) fn open_orders(&self, e: &AssetEntry) -> usize {
        let counts = if e.row.pos_size != 0.0 {
            self.by_market.get(&(e.core, e.row.market.clone()))
        } else {
            self.by_coin.get(&(e.core, e.row.coin.to_ascii_uppercase()))
        };
        counts.copied().unwrap_or(0)
    }
}

impl AssetsView {
    /// Collects the open-order marks of every cached core: which coins are being sold, and how
    /// many orders are open per coin and per market.
    ///
    /// Hyperliquid orders and catalog markets may use an indexed name such as `@151`, while
    /// transfer wallet rows expose the canonical token name. Matching by the coin the feed resolved
    /// bridges those representations.
    pub(super) fn collect_order_marks(&self, b: &Backend) -> OrderMarks {
        let store = b.session.store();
        let mut out = OrderMarks::default();
        for (id, _) in &self.cached_cores {
            let Some(cd) = store.core(*id) else { continue };
            for o in cd.orders.iter().filter(|o| !o.job_is_done) {
                // The feed already resolved this order's coin with the core's exchange rules,
                // indexed Hyperliquid names included. Re-deriving it here is how the badge and
                // the Orders table came to disagree about the same order.
                let coin = (*id, o.coin.to_ascii_uppercase());
                if matches!(o.status.as_str(), "SellSet" | "SellAlmostDone") {
                    out.selling.insert(coin.clone());
                }
                *out.by_coin.entry(coin).or_default() += 1;
                *out.by_market.entry((*id, o.market.clone())).or_default() += 1;
            }
        }
        out
    }

    /// Collects asset rows from every filtered core and sorts them by descending held-balance USDT
    /// value. A futures core contributes open positions only ([`market_row_visible`]). A positive
    /// `min_value_usd` retains spot holdings at or above the threshold and open positions at or
    /// above their minimum lot; a non-positive threshold shows every spot row and every position.
    /// Per-market rows are filtered while borrowed so hidden dust needs no owned strings.
    pub(super) fn collect(&self, b: &Backend) -> Vec<AssetEntry> {
        let store = b.session.store();
        // The top-bar dust threshold; a non-positive value shows every row.
        let thr = self.min_value_usd;
        let mut out = Vec::new();
        for (id, name) in self.query_cores(b) {
            let Some(cd) = store.core(id) else { continue };
            // `channels.assets` logs the core's raw balance-position rows, distinguishing a row
            // hidden by filtering from one absent at the source.
            if moon_core::diagnostics::assets() {
                log::error!(
                    "[assets_diag] core={name} futures_acc={} rows={}",
                    cd.assets.futures_account,
                    cd.assets.rows.len()
                );
                for r in &cd.assets.rows {
                    log::error!(
                        "[assets_diag]   market={} coin={} pos_size={} qty={} qty_full={} value={:.2} min_lot={:.2} price={}",
                        r.market,
                        r.coin,
                        r.pos_size,
                        r.qty,
                        r.qty_full,
                        r.value_usdt,
                        r.min_lot_usd,
                        r.price
                    );
                }
                // Also expose spot-wallet pricing: a zero value for an indexed asset indicates that
                // the exact-indexed and canonical-token pricing cascade both failed, causing dust
                // filtering.
                for w in cd.transfer_assets.wallet(WalletKind::Spot) {
                    log::error!(
                        "[assets_diag]   wallet-spot currency={} total={} amount={} value={:.2}",
                        w.currency,
                        w.total,
                        w.amount,
                        w.value_usdt
                    );
                }
            }
            // Track coins already emitted from per-market rows to avoid duplicating them from the
            // spot transfer wallet below.
            let mut seen_coin: std::collections::HashSet<String> = std::collections::HashSet::new();
            for row in market_rows(&cd.assets.rows, cd.assets.futures_account, thr) {
                // Display the full open position, as Moonbot does. Do not subtract quantities in
                // closing sell or take-profit orders, which would hide a fully listed position.
                let value = row.value_usdt;
                seen_coin.insert(row.coin.to_ascii_uppercase());
                // Same predicate the cell renderer uses (`assets_row`), NOT the dust-aware
                // `market_row_visible`: the displayed value and the summed value must be one
                // number, so they must also agree on what counts as a position.
                let display_value = if row.pos_size != 0.0 {
                    row.pos_size.abs() * row.price
                } else {
                    value
                };
                let free = (row.pos_size == 0.0).then_some(SpotAmount::Market(row.qty));
                out.push(AssetEntry {
                    core: id,
                    core_name: name.clone(),
                    market_exists: cd.assets.markets.contains(&row.market),
                    row,
                    value,
                    display_value,
                    free,
                });
            }
            // Some exchanges, including Bitget, expose purchased spot holdings only through
            // `transfer_assets`, with no corresponding per-market row. For spot accounts, turn
            // those holdings into display rows, excluding the quote asset, dust, and coins already
            // emitted above. Trading actions are enabled only when `resolve_market` finds a real
            // catalog market and sets `market_exists`.
            if !cd.assets.futures_account {
                // `base_currency` from BaseCheck is the account quote, for example USDC for a core
                // trading BTCUSDC. Its wallet balance is collateral, not a purchased coin, so hide
                // it just as per-market rows use `is_quote_asset`. Older cores with an empty value
                // fall back to the configured market's quote.
                let quote = {
                    let base = cd.assets.base_currency.trim();
                    if base.is_empty() {
                        self.core_quote(b, id)
                    } else {
                        base.to_string()
                    }
                };
                let quote_up = quote.to_ascii_uppercase();
                // Hoisted: the family is a property of the core, not of the row.
                let exchange = b.session.market_source().exchange_of(id);
                for w in cd.transfer_assets.wallet(WalletKind::Spot) {
                    let coin_up = w.currency.to_ascii_uppercase();
                    if seen_coin.contains(&coin_up) {
                        continue;
                    }
                    let is_quote = coin_up == quote_up;
                    // Use the complete held wallet balance, as Moonbot does: `total` includes the
                    // free amount and quantities locked in orders, while `amount` is only free.
                    // Do not subtract listed sell quantities, or a fully listed spot holding would
                    // disappear under the dust filter. Wallet `value_usdt` already uses `total`.
                    let held_value = w.value_usdt;
                    let keep = thr <= 0.0 || (!is_quote && held_value >= thr);
                    if !keep {
                        continue;
                    }
                    // Resolve the exchange-specific market name from the core catalog — only for a
                    // row that stays: an exchange lists hundreds of empty coins in the spot wallet,
                    // and probing every spelling of each was about half of this panel's rebuild
                    // cost (measured 2026-12-05 on live cores: 12.3 -> 6.5 ms/s). If
                    // none exists, retain a display fallback but set `market_exists=false` so Market
                    // Sell remains hidden.
                    let resolved =
                        resolve_market(&cd.assets.markets, &w.currency, &quote, exchange);
                    seen_coin.insert(coin_up);
                    let market_exists = resolved.is_some();
                    // No catalog match: keep this exchange's own spelling as a display-only
                    // fallback rather than a hand-concatenated one, with Sell hidden either way.
                    let market = resolved.unwrap_or_else(|| {
                        moon_core::symbol::parse::market_names_for(&w.currency, &quote, exchange)
                            .next()
                            .unwrap_or_else(|| w.currency.clone())
                    });
                    let row = wallet_asset_row(w, &quote, is_quote, market);
                    out.push(AssetEntry {
                        core: id,
                        core_name: name.clone(),
                        market_exists,
                        row,
                        value: held_value,
                        // Wallet rows carry no position, so the cell shows the held value too.
                        display_value: held_value,
                        free: Some(SpotAmount::Wallet(w.amount)),
                    });
                }
            }
        }
        sort_by_value(&mut out);
        out
    }

    /// Returns the quote currency resolved from the core's configured market, or `USDT` when the
    /// core is absent. Wallet-row construction uses it for `<coin><quote>` and quote-asset checks.
    pub(super) fn core_quote(&self, b: &Backend, core: CoreId) -> String {
        b.config
            .servers
            .iter()
            .find(|sv| sv.id == core)
            .map(|sv| moon_core::symbol::resolve_quote(&sv.market))
            .unwrap_or_else(|| "USDT".to_string())
    }

    /// Per-core free/total USD balances and the store-owned trust state for each figure.
    /// Missing store entries are represented as `Awaiting` so every scoped core remains visible.
    /// A single first-id mode index avoids scanning the configured fleet for every scoped core.
    pub(super) fn per_core(&self, b: &Backend) -> Vec<CoreAgg> {
        let store = b.session.store();
        let modes = TotalModeIndex::new(&b.config.servers);
        self.query_cores(b)
            .into_iter()
            .map(|(id, name)| {
                let merge = b.session.account_merge_key(id);
                let mode = modes.get(id);
                let Some(cd) = store.core(id) else {
                    return CoreAgg {
                        id,
                        name,
                        free: 0.0,
                        total: 0.0,
                        state: BalanceState::Awaiting,
                        reading: Default::default(),
                        merge,
                        mode,
                    };
                };
                CoreAgg {
                    id,
                    name,
                    merge,
                    mode,
                    // The USDT balance is already computed core-side against the base currency.
                    free: cd.assets.global.free_usdt,
                    total: cd.assets.global.total_usdt,
                    // Classified by the core that owns the data, so the shell header and this
                    // panel cannot disagree about the same number.
                    state: cd.balance_state(),
                    reading: cd.account_reading(),
                }
            })
            .collect()
    }

    /// Whether every filtered core is KNOWN to be a futures core (BaseCheck mask).
    ///
    /// Requires a snapshot from each one: before the first snapshot `futures_account` is just
    /// its `false` default, and treating unknown as "not futures" would assert "no assets" for
    /// an account whose contents are merely not loaded yet. Any missing/unloaded core, or an
    /// empty set, yields `false` — the caller then keeps the generic message.
    pub(super) fn all_scope_cores_futures(&self, b: &Backend) -> bool {
        let store = b.session.store();
        let mut seen = false;
        for (id, _) in &self.cached_cores {
            let Some(cd) = store.core(*id) else {
                return false;
            };
            if cd.assets_rev == 0 || !cd.assets.futures_account {
                // Unknown counts as "not futures": asserting "no positions" for an account
                // whose contents merely have not loaded yet would be a guess stated as fact.
                return false;
            }
            seen = true;
        }
        seen
    }
}
