//! Feed-side assets: decouples moonproto (markets/balances/transfer_assets)
//! into the `AssetsSnapshot` / `TransferAssetsSnapshot` domain snapshots. Moonproto remains
//! inside the feed layer; the store/UI receive only domain structures.

use moonproto::state::{BalancesState, ExchangeKind, MarketsState, TransferAssetsState};
use moonproto::{AccountTotals, BaseCurrency, OrderType};
use std::collections::HashSet;
use std::sync::Arc;

use super::{
    AccountWallet, AssetRow, AssetsSnapshot, GlobalBalanceRow, TransferAssetRow,
    TransferAssetsSnapshot, WalletKind,
};

// One stablecoin list, in `symbol`, with the rest of the currency knowledge: this file used to
// carry its own copy and the two were kept in sync by a comment.
use crate::account::AccountIdentity;
use crate::symbol::is_usd_stable as is_stable;
use crate::venue::{Brand, MarketKind, Venue, merge_key, venue};

/// Binance Spot reports the quote wallet separately from its per-coin holdings.
const BINANCE_SPOT: Venue = Venue {
    brand: Brand::Binance,
    kind: MarketKind::Spot,
};

/// The one venue whose cores report which wallet their balance is ([`AccountWallet`]).
const BINANCE_FUTURES: Venue = Venue {
    brand: Brand::Binance,
    kind: MarketKind::Futures,
};

/// Last known client epoch and catalog revision paired with its shared market names.
pub(super) type MarketNamesCache = Option<((u64, u64), Arc<HashSet<String>>)>;

/// Reuses market names for a known catalog revision; unknown revisions always rebuild.
pub(super) fn cached_market_names(
    cache: &mut MarketNamesCache,
    revision: Option<(u64, u64)>,
    build: impl FnOnce() -> HashSet<String>,
) -> Arc<HashSet<String>> {
    if let Some((_, names)) = cache
        .as_ref()
        .filter(|(cached_key, _)| Some(*cached_key) == revision)
    {
        return names.clone();
    }
    let names = Arc::new(build());
    *cache = revision.map(|key| (key, names.clone()));
    names
}

/// Exchange rate of the `quote` currency in USDT (USDT≈1, BTC≈the BTC/USDT rate).
/// Uses the core's standard `base_currency_price`; falls back to 1 for stablecoins, otherwise 0.
///
/// An EMPTY `quote` denotes a USD-denominated contract (Binance COIN-M: `BTCUSD_PERP`,
/// `ETHUSD_260925` are quoted in USD with margin in the coin itself). The USD≈USDT rate is 1;
/// otherwise `p_last` (already the coin's USD price) would be multiplied by 0 and erase the value.
fn quote_to_usdt(markets: &MarketsState, quote: &str) -> f64 {
    let q = quote.to_ascii_uppercase();
    if quote.trim().is_empty() {
        return 1.0;
    }
    markets
        .base_currency_price(quote)
        .map(|b| b.last_price)
        .filter(|r| *r > 0.0)
        .unwrap_or_else(|| if is_stable(&q) { 1.0 } else { 0.0 })
}

/// Exchange rate of the account's base currency (`base`) in USDT. USDT/stablecoins use 1;
/// otherwise searches for the base/USDT market or `base_currency_price`. 0 means unknown.
pub(crate) fn base_rate(markets: &MarketsState, base: &str) -> f64 {
    let b = base.to_ascii_uppercase();
    if is_stable(&b) {
        return 1.0;
    }
    price_of_pair(markets, &b, "USDT", crate::symbol::Exchange::Unknown)
        .or_else(|| {
            markets
                .base_currency_price(base)
                .map(|bc| bc.last_price)
                .filter(|x| *x > 0.0)
        })
        .unwrap_or(0.0)
}

/// The last price of `base`/`quote`, trying every spelling `ex` might use for that pair.
///
/// The spellings come from `symbol::parse::market_names_for`, so a Gate `BTC_USDT` or an OKX
/// `BTC-USDT-SWAP` is found as readily as Binance's `BTCUSDT`. Each candidate is an exact catalog
/// lookup, so a name this exchange does not list simply misses; `Exchange::Unknown` therefore
/// safely tries them all.
///
/// Shared with `market::source::read`, which asks the same question about a consumer core: one
/// "spell the pair, take the first priced one" loop, not two.
pub(crate) fn price_of_pair(
    markets: &MarketsState,
    base: &str,
    quote: &str,
    ex: crate::symbol::Exchange,
) -> Option<f64> {
    // A listed but UNPRICED spelling must not stop the search: OKX lists spot `BTC-USDT` next to
    // the perpetual, and accepting its empty price would hide the live one.
    crate::symbol::parse::market_names_for(base, quote, ex).find_map(|name| {
        markets
            .price(&name)
            .map(|p| p.p_last)
            .filter(|x| x.is_finite() && *x > 0.0)
    })
}

/// USDT value of `qty` units of `currency`. Stablecoins pass through unchanged; otherwise the
/// rate comes from the exact currency-named market, the currency/USDT pair, the currency/USDC pair
/// (≈USD), any USD-denominated contract with the `<CUR>USD` prefix, then the canonical-coin
/// `coin_px` fallback. COIN-M/quarterly cores have no currency/USDT market, but contract prices
/// such as `BTCUSD_PERP`/`BTCUSD_260925` are already in USD. 0 means unknown.
fn coin_to_usdt(
    markets: &MarketsState,
    currency: &str,
    qty: f64,
    coin_px: &std::collections::HashMap<String, f64>,
) -> f64 {
    let cur = currency.to_ascii_uppercase();
    if is_stable(&cur) {
        return qty;
    }
    let px = markets
        // The market can be the coin name ITSELF: Hyperliquid spot indexes such as `@699` use
        // that exact name, and no `@699USDT`/`@699USDC` concatenation exists. Without this check,
        // the wallet would be valued at 0 and hidden by the dust filter. Try it first using the
        // original name without uppercasing.
        .price(currency)
        .map(|p| p.p_last)
        .filter(|x| *x > 0.0)
        .or_else(|| price_of_pair(markets, &cur, "USDT", crate::symbol::Exchange::Unknown))
        .or_else(|| price_of_pair(markets, &cur, "USDC", crate::symbol::Exchange::Unknown))
        .or_else(|| {
            let prefix = format!("{cur}USD");
            markets
                .iter()
                .filter(|h| h.name().starts_with(&prefix))
                .map(|h| h.price().p_last)
                .find(|x| *x > 0.0)
        })
        // Hyperliquid spot: the token market is named by index (`@206`), while the wallet uses
        // the name (`UENA`). The `coin_px` index maps a market's base coin to its price, covering
        // this case (`@206` market price = UENA price, with USDC≈USD as the quote).
        .or_else(|| coin_px.get(&cur).copied().filter(|x| *x > 0.0));
    px.map(|px| qty * px).unwrap_or(0.0)
}

/// Converts a domain wallet to moonproto `ExchangeKind`.
pub(super) fn to_exchange_kind(w: WalletKind) -> ExchangeKind {
    match w {
        WalletKind::Spot => ExchangeKind::Spot,
        WalletKind::Futures => ExchangeKind::Futures,
        WalletKind::Quarterly => ExchangeKind::Quarterly,
    }
}

/// The account a core's balances belong to, across the moments it is not stating one.
///
/// While a restarted core confirms its identity again MoonProto withdraws the whole `AuthCheck`
/// answer, yet the balances it keeps are still those of the account stated last: published without
/// it, they would count a shared account a second time. An answer always replaces the memory, one
/// that names no account included, which is why the absence has to be judged here: a finished
/// snapshot with no account can as well be a venue that never folds.
///
/// Args:
///     auth: The client's current `AuthCheck` answer, `None` while it is withdrawn.
///     last: The identity stated last on this client. It must start empty for every client: a
///         replacement may be on another market or account.
///
/// Returns:
///     The identity to publish the balances under.
pub(super) fn balance_identity(
    auth: Option<&moonproto::AuthCheckResponse>,
    last: &mut Option<AccountIdentity>,
) -> Option<AccountIdentity> {
    if let Some(auth) = auth {
        *last = AccountIdentity::from_auth(
            &auth.account_id,
            &auth.btc_address,
            auth.binance_account_id,
        );
    }
    last.clone()
}

/// A single market row shows a signed net position or, with separate legs, the larger
/// exposure. Equal legs must remain visible. Direction applies only to a net amount.
pub(crate) fn held_size(net: f64, dir: OrderType, long: f64, short: f64) -> f64 {
    if net != 0.0 {
        if dir == OrderType::Sell {
            -net.abs()
        } else {
            net
        }
    } else if short.abs() > long.abs() {
        -short.abs()
    } else {
        long.abs()
    }
}

/// Build one core's asset snapshot from nonempty market balances and positions.
///
/// Empty markets are omitted, while dust filtering remains a UI concern. The global row also
/// records whether its published free/total USD valuation is complete and finite.
/// `names` shares the catalog across asset publications until its revision changes.
/// Read the venue, base currency and account identity from the same snapshot as the balances.
/// After a process restart a wallet can answer first. Keep its market catalog available
/// without presenting retained market balances from the previous account.
pub(super) fn build_assets(
    markets: &MarketsState,
    names: Arc<HashSet<String>>,
    balances: Option<&BalancesState>,
    info: &moonproto::ServerInfo,
    identity: Option<AccountIdentity>,
) -> AssetsSnapshot {
    let base_currency = info.base_currency_name.as_deref().unwrap_or_default();
    let futures_account = info.supports(moonproto::ExchangeTypeMask::FUTURES);
    let Some(balances) = balances else {
        return AssetsSnapshot {
            futures_account,
            base_currency: base_currency.trim().to_string(),
            markets: names,
            ..Default::default()
        };
    };
    // The capability mask can include both Spot and Futures. Only the venue identifies
    // the account whose balance this snapshot carries.
    let account = info.exchange_code.and_then(|code| venue(code.stable_id()));
    let mut rows = Vec::new();
    let mut leverage = std::collections::HashMap::new();
    // COIN-M / quarterly: the wallet is denominated in the coin itself (BTC/ETH/…), not USDT,
    // and the exchange duplicates the SAME coin balance across all its contracts (PERP plus all
    // expirations). Calculate equity as the sum over UNIQUE coins (deduplicated), or BTC would
    // be counted three times. `_full` is the complete wallet; the plain field is the free amount.
    let mut seen_coin_wallet: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut coin_wallet_full_usdt = 0.0f64;
    let mut coin_wallet_free_usdt = 0.0f64;
    // Coin-wallet equity is usable only when every held coin contributes a finite quantity at
    // a finite positive USD price; otherwise a partial sum could masquerade as the full equity.
    let mut coin_wallet_all_priced = true;
    // A coin balance on an inverse market marks the account as coin-margined
    // (`coin_margined_equity`): its global row then counts coins, not dollars.
    let mut inverse_wallet_held = false;
    for h in markets.iter() {
        let bp = h.balance_position();
        let lev = h.with(|m| m.leverage_x);
        let empty = bp.asset_balance == 0.0
            && bp.asset_balance_full == 0.0
            && bp.pos_size == 0.0
            && bp.long_pos_size == 0.0
            && bp.short_pos_size == 0.0;
        // Per-core leverage map: markets with a position/balance OR actual leverage (>1). Do NOT
        // store the default 1 without account data: leverage is unknown there (the core resets it
        // to 1), so the UI should display `—`.
        if lev > 0 && (!empty || lev > 1) {
            leverage.insert(h.name().to_string(), lev);
        }
        if empty {
            continue;
        }
        let market = h.name().to_string();
        let price = h.price();
        // coin = canonical token (falling back to market_currency); quote = base_currency;
        // expose listed as `Market::listed_type()` would (SPOT when futures_type=EMPTY,
        // otherwise BOTH), because moonproto does not re-export `ListedType` itself.
        let (coin, quote, listed, contract_size, min_qty) = h.with(|m| {
            // Both fields are trimmed: `OrderRow::coin` reads the same pair the same way, and the
            // Assets for-sale badge matches the two by equality.
            let canon = m.market_currency_canonic.trim();
            let coin = if canon.is_empty() {
                m.market_currency.trim().to_string()
            } else {
                canon.to_string()
            };
            let listed = if m.futures_type == BaseCurrency::EMPTY {
                1u8
            } else {
                3u8
            };
            (
                coin,
                m.base_currency.clone(),
                listed,
                m.contract_size(),
                m.min_qty(),
            )
        });
        let rate = quote_to_usdt(markets, &quote);
        // USD value of one contract on an inverse (coin-margined) market, `None` on a linear one.
        // Such a market counts its position in CONTRACTS — `BTCUSD_PERP` 100$ each, the other
        // `*USD` contracts 10$ — so every size below is converted to coins before it meets a coin
        // price. The test is the one order sizing asks (`market_quantity_unit`); the Orders panel
        // still carries its own copy of it in `convert/orders.rs`.
        let contract_usd = match crate::market::market_quantity_unit(&quote, contract_size) {
            Some(crate::market::MarketQuantityUnit::Contracts(cs)) => Some(cs),
            _ => None,
        };
        // ROW value uses the FULL held balance (free plus locked in open sell orders), as Moonbot
        // does: an open position holds the entire quantity in TP orders (free≈0), but it remains
        // our asset and must not be hidden (a row valued at 0 would fall below the dust filter).
        // The exchange may omit `_full`, so use max(full, free).
        let held_qty = if bp.asset_balance_full.abs() > bp.asset_balance.abs() {
            bp.asset_balance_full
        } else {
            bp.asset_balance
        };
        let value_usdt = held_qty.abs() * price.p_last * rate;
        // Deduplicate coin wallets (COIN-M): sum EACH coin's value once regardless of its number
        // of contracts. This is ACCOUNT equity, so calculate it from the FULL balance. Include
        // only an actual coin balance (asset_balance*), NOT position-only rows: a position without
        // a balance has no coin in the wallet and is a USDT-margined derivative.
        let qty_full_for_equity = if bp.asset_balance_full.abs() > bp.asset_balance.abs() {
            bp.asset_balance_full
        } else {
            bp.asset_balance
        };
        let has_coin_balance = bp.asset_balance != 0.0 || bp.asset_balance_full != 0.0;
        if has_coin_balance && contract_usd.is_some() {
            inverse_wallet_held = true;
        }
        if has_coin_balance && seen_coin_wallet.insert(coin.clone()) {
            let coin_px_usdt = price.p_last * rate;
            let qty_full = qty_full_for_equity.abs();
            let qty_free = bp.asset_balance.abs();
            let (add_full, add_free) = (qty_full * coin_px_usdt, qty_free * coin_px_usdt);
            // Quantities also come from the wire, so validate the products as well as the price:
            // `NaN` would poison the sum and overflow would publish an infinite balance. A bad
            // nonzero holding is excluded and makes the coin-wallet valuation incomplete.
            if coin_px_usdt.is_finite()
                && coin_px_usdt > 0.0
                && add_full.is_finite()
                && add_free.is_finite()
            {
                coin_wallet_full_usdt += add_full;
                coin_wallet_free_usdt += add_free;
            } else if qty_full != 0.0 || qty_free != 0.0 {
                coin_wallet_all_priced = false;
            }
        }
        // The core's min_lot_size is already in quote currency: max(step, min_qty)·price and
        // min_notional. On an inverse market that figure multiplies a contract count by a coin
        // price (~44 000$ on `BTCUSD_PERP`, where one contract is 100$), so the floor there is the
        // venue's contract minimum times one contract's own value.
        let min_lot_usd = match contract_usd {
            Some(cs) => crate::market::min_order_floor(
                crate::market::MarketQuantityUnit::Contracts(cs),
                min_qty,
                0.0,
                None,
            )
            .unwrap_or(0.0),
            None => price.min_lot_size * rate,
        };
        let is_quote_asset = coin.eq_ignore_ascii_case(base_currency.trim());
        // LIVE position PnL: (price − entry) × size × direction, converted from quote currency
        // to USDT. The mark price is more accurate for futures PnL; fall back to mid. Hedge legs
        // take precedence over the net position. Do NOT use server total_profit_* for positions:
        // those values accumulate over a period and remain frozen between balance pushes.
        let mark = if price.mark_price > 0.0 {
            price.mark_price
        } else {
            price.p_last
        };
        // Position sizes in COINS for the PnL. Each inverse leg converts at its own entry price,
        // falling back to the mark while the entry is unknown, so `(mark − entry) × coins` below
        // equals the inverse PnL `contracts × contract × (mark / entry − 1)` in USD.
        let coins = |size: f64, entry: f64| {
            contracts_to_coins(size, contract_usd, if entry > 0.0 { entry } else { mark })
        };
        let long_size = coins(bp.long_pos_size, bp.long_pos_price);
        let short_size = coins(bp.short_pos_size, bp.short_pos_price);
        let net_size = coins(bp.pos_size, bp.pos_price);
        let mut live_pnl = 0.0;
        let mut have_position_pnl = false;
        // A leg that exists but carries no entry price contributes nothing, so the sum covers only
        // part of the position — a half-truth that must not be published as the live figure (see
        // `pnl_live` below, and `AssetRow::pnl_live` for what a consumer does with it).
        let mut legs_complete = true;
        if mark > 0.0 {
            if bp.long_pos_size != 0.0 {
                if bp.long_pos_price > 0.0 {
                    live_pnl += (mark - bp.long_pos_price) * long_size.abs();
                    have_position_pnl = true;
                } else {
                    legs_complete = false;
                }
            }
            if bp.short_pos_size != 0.0 {
                if bp.short_pos_price > 0.0 {
                    live_pnl += (bp.short_pos_price - mark) * short_size.abs();
                    have_position_pnl = true;
                } else {
                    legs_complete = false;
                }
            }
            if !have_position_pnl && bp.pos_size != 0.0 && bp.pos_price > 0.0 {
                let short = bp.pos_size < 0.0 || bp.pos_dir == OrderType::Sell;
                let dir = if short { -1.0 } else { 1.0 };
                live_pnl = (mark - bp.pos_price) * net_size.abs() * dir;
                have_position_pnl = true;
                // The net position covers the whole market, legs included, so an unpriced leg above
                // no longer leaves anything out.
                legs_complete = true;
            }
        }
        let pnl_usdt = if have_position_pnl {
            live_pnl * rate
        } else {
            // No position/entry price (a spot balance without position data): fall back to the
            // server's accumulated market profit in quote currency.
            (bp.total_profit_b + bp.total_profit_l + bp.total_profit_s) * rate
        };
        // Only the live branch, covering EVERY leg, converted at a KNOWN rate, is an unrealized
        // figure a display may present as such. An unknown rate (`0`) turns any PnL into a finite
        // `0.0` that reads as a flat position, and a hedge whose second leg has no entry price
        // yields half the truth — neither qualifies.
        let pnl_live = have_position_pnl && legs_complete && rate > 0.0 && pnl_usdt.is_finite();
        // The choice compares the raw wire sizes. The PUBLISHED size converts at the last price the
        // row carries, not at the entry: `pos_size × price` then gives back an inverse position's
        // notional `contracts × contract` — the figure its minimum lot is stated in — up to one
        // rounding, which the dust test allows for. Without a last price it converts at the mark,
        // and the row's `price` of 0 leaves it unpriced, as any market before its first tick.
        let shown = |size: f64| {
            let at = if price.p_last > 0.0 {
                price.p_last
            } else {
                mark
            };
            contracts_to_coins(size, contract_usd, at)
        };
        let size = held_size(bp.pos_size, bp.pos_dir, bp.long_pos_size, bp.short_pos_size);
        let pos_size = shown(size);
        let hedge = (bp.long_pos_size != 0.0 && bp.short_pos_size != 0.0).then(|| {
            (
                shown(bp.long_pos_size.abs()),
                shown(bp.short_pos_size.abs()),
            )
        });
        rows.push(AssetRow {
            market,
            coin,
            quote,
            listed,
            qty: bp.asset_balance,
            qty_full: bp.asset_balance_full,
            price: price.p_last,
            value_usdt,
            min_lot_usd,
            is_quote_asset,
            pos_size,
            hedge,
            leverage: lev,
            pnl_usdt,
            pnl_live,
        });
    }
    let g = balances.global();
    // Historically, `btc_balance_*` is expressed in the account's BASE currency (already USDT
    // for a USDT bot at rate 1; BTC for a BTC bot at the BTCUSDT rate). Derive the rate from the
    // server's base currency.
    let rate = base_rate(markets, base_currency);
    // Binance Spot leaves Full at zero and reports free and locked funds separately.
    // Other venues keep their existing fallback. A corrupt Full disqualifies global
    // equity in source_priced even when the available amount is finite.
    let full_corrupt = !g.btc_balance_full.is_finite();
    let global_full = match (account, g.btc_balance_full) {
        (Some(BINANCE_SPOT), 0.0) => g.btc_balance_total + g.btc_balance_locked,
        (Some(BINANCE_SPOT), full) => full,
        (_, full) if !full_corrupt && full.abs() > 1e-9 => full,
        _ => g.btc_balance_total,
    };
    let global_total_usdt = global_full * rate;
    let global_free_usdt = g.btc_balance_total * rate;
    // For COIN-M, global's USDT equivalent is unusable (it is denominated in the coin, so the
    // rate is wrong), but the deduplicated coin wallets are already summed: use them as the
    // quarterly/COIN-M account equity.
    let coin_margined = coin_margined_equity(
        account,
        inverse_wallet_held,
        global_total_usdt,
        coin_wallet_full_usdt,
    );
    let (total_usdt, free_usdt) = if coin_margined {
        (coin_wallet_full_usdt, coin_wallet_free_usdt)
    } else {
        (global_total_usdt, global_free_usdt)
    };
    // Published sums must also be finite: rates and accumulation can overflow independently of
    // whether the source itself was priced.
    let usd_rate_known = source_priced(coin_margined, coin_wallet_all_priced, full_corrupt, rate)
        && total_usdt.is_finite()
        && free_usdt.is_finite();
    let global = GlobalBalanceRow {
        btc_total: g.btc_balance_total,
        btc_locked: g.btc_balance_locked,
        btc_full: g.btc_balance_full,
        special_coin: g.special_coin_balance,
        total_pnl: g.total_pnl,
        free_usdt,
        total_usdt,
        pnl_usdt: g.total_pnl * rate,
        usd_rate_known,
        wallet: account_wallet(account, balances, rate),
    };
    AssetsSnapshot {
        rows,
        global,
        account: merge_key(account, identity),
        futures_account,
        base_currency: base_currency.trim().to_string(),
        markets: names,
        leverage,
    }
}

/// The wallet a Binance USD-M core reports for account totals, valued in USDT.
///
/// The Single-Asset figures are the core's trading balance, whose zero stays a zero: the
/// "no full balance, take the available one" fallback above serves venues that omit the field, and
/// here the core has said the field is the wallet. The shared pair is already in USD, so the base
/// currency's rate must not touch it.
///
/// Args:
///     account: Venue the core trades on. Spot and COIN-M wallets are never reported this way.
///     balances: Retained balances, scope and amounts from one update.
///     rate: The base currency's USDT rate, `0` when unknown.
///
/// Returns:
///     The reported wallet, or `Unknown` when the core named none.
fn account_wallet(account: Option<Venue>, balances: &BalancesState, rate: f64) -> AccountWallet {
    if account != Some(BINANCE_FUTURES) {
        return AccountWallet::Unknown;
    }
    match balances.account_totals {
        AccountTotals::Unknown => AccountWallet::Unknown,
        AccountTotals::Currency => {
            let rate = if rate > 0.0 { rate } else { f64::NAN };
            AccountWallet::Currency {
                free_usdt: balances.global.btc_balance_total * rate,
                total_usdt: balances.global.btc_balance_full * rate,
            }
        }
        AccountTotals::SharedUsd {
            available_usd,
            wallet_usd,
        } => AccountWallet::SharedUsd {
            free_usdt: available_usd,
            total_usdt: wallet_usd,
        },
    }
}

/// When each wallet list last arrived, tracked across the publishes of one feed.
///
/// MoonProto keeps a revision per wallet (`TransferAssetsState::kind_revision`) and no time, so
/// the feed dates a wallet the moment it sees that wallet's revision move — at most one loop turn
/// after the core answered for it, or after MoonProto adjusted both ends of a transfer made
/// through this core, which moves the two wallets' revisions as an answer would. A wallet whose
/// revision did not move keeps the time it had: a publish carries all three lists, whichever of
/// them has just changed.
#[derive(Debug, Default)]
pub(super) struct WalletArrivals {
    /// Revision last seen per wallet, in wire order; `0` is MoonProto's "never updated".
    seen: [u64; 3],
    /// Unix-ms each of those revisions was first seen, `0` while the wallet was never updated.
    at_ms: [i64; 3],
}

impl WalletArrivals {
    /// Date the wallets whose revision moved since the last call.
    ///
    /// Args:
    ///     revisions: Each wallet's current revision, in wire order (Spot, Futures, Quarterly).
    ///     now_ms: Current unix-ms.
    ///
    /// Returns:
    ///     Every wallet's arrival time in the same order, `0` for one never updated.
    pub(super) fn observe(&mut self, revisions: [u64; 3], now_ms: i64) -> [i64; 3] {
        for (slot, revision) in revisions.into_iter().enumerate() {
            if revision != self.seen[slot] {
                self.seen[slot] = revision;
                self.at_ms[slot] = if revision == 0 { 0 } else { now_ms };
            }
        }
        self.at_ms
    }

    /// Forget every arrival time, keeping the revisions seen.
    ///
    /// For a server restart: MoonProto keeps the lists across it, but the process that answered
    /// for them is gone and the one that replaced it may run another account. The lists then
    /// read as never answered until a wallet's revision moves again — only a fresh answer dates
    /// them.
    pub(super) fn forget(&mut self) {
        self.at_ms = [0; 3];
    }
}

/// Snapshot of the core's transfer assets by wallet (Spot/Futures/Quarterly) for the transfer tree.
/// Calculates each row's USDT value through `coin_to_usdt`'s available market-price fallbacks.
///
/// Args:
///     markets: Market read model the coin prices come from.
///     st: The core's wallet lists.
///     arrived_ms: When each of those lists last arrived ([`WalletArrivals::observe`]).
pub(super) fn build_transfer_assets(
    markets: &MarketsState,
    st: &TransferAssetsState,
    arrived_ms: [i64; 3],
) -> TransferAssetsSnapshot {
    // Index `market base coin (UPPER) → price`. This covers Hyperliquid spot, where the market is
    // named by INDEX (`@206`) while the wallet exposes the token by NAME (`UENA`), so concatenating
    // `UENA+quote` finds no market, produces a value of 0, and lets the dust filter hide the holding.
    // Build it ONCE (scanning per coin would be O(markets×coins) and CPU-expensive); the first market
    // for a coin wins.
    let mut coin_px: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    for h in markets.iter() {
        let px = h.price().p_last;
        if !(px > 0.0) {
            continue;
        }
        let coin = h.with(|m| {
            let c = m.market_currency_canonic.trim();
            if c.is_empty() {
                m.market_currency.clone()
            } else {
                c.to_string()
            }
        });
        if !coin.is_empty() {
            coin_px.entry(coin.to_ascii_uppercase()).or_insert(px);
        }
    }
    let conv = |kind: ExchangeKind| -> Vec<TransferAssetRow> {
        st.get(kind)
            .iter()
            .map(|a| TransferAssetRow {
                currency: a.currency.clone(),
                amount: a.amount,
                total: a.total,
                value_usdt: coin_to_usdt(markets, &a.currency, a.total, &coin_px),
            })
            .collect()
    };
    TransferAssetsSnapshot {
        spot: conv(ExchangeKind::Spot),
        futures: conv(ExchangeKind::Futures),
        quarterly: conv(ExchangeKind::Quarterly),
        arrived_ms,
    }
}

/// Convert a position size into coins.
///
/// A linear market already counts coins and passes through. An inverse market counts contracts,
/// each worth `contract_usd` dollars, so its coin size is `contracts × contract_usd / price` — the
/// conversion the Orders panel applies to the same core's orders. Without a usable price the size
/// has no coin equivalent and comes back as `NaN`, which every consumer treats as unpriced rather
/// than as a contract count misread as coins.
///
/// Args:
///     size: Size as the wire reports it, signed.
///     contract_usd: One contract's USD value on an inverse market, `None` on a linear one.
///     price: Price to convert at, the leg's entry where known.
///
/// Returns:
///     The signed size in coins.
fn contracts_to_coins(size: f64, contract_usd: Option<f64>, price: f64) -> f64 {
    match contract_usd {
        None => size,
        Some(_) if size == 0.0 => 0.0,
        Some(cs) if price.is_finite() && price > 0.0 => size * cs / price,
        Some(_) => f64::NAN,
    }
}

/// Whether the account's USD equity must come from its coin wallets instead of the global row.
///
/// A COIN-M account's global row is denominated in the coin, while its base currency reads as USD
/// at rate 1, so `global_total_usdt` is then a coin COUNT, not dollars. Comparing that count with
/// one dollar (the only test this used to be) held only while the account owned less than one
/// coin: at 1.016 BTC the panel published 1.02$. A coin balance held on an inverse market is the
/// account type itself, whatever its size. Binance Spot has a separate quote wallet, so
/// its other holdings never replace that wallet, even when the quote balance is zero.
///
/// Args:
///     account: Venue identified by the core's platform code, when known.
///     inverse_wallet_held: Some coin balance sits on an inverse (contract-sized) market.
///     global_total_usdt: The global row's equity at the base-currency rate.
///     coin_wallet_full_usdt: The deduplicated coin wallets' full value in USD.
///
/// Returns:
///     `true` to publish the coin-wallet sum. The legacy near-zero test stays as the fallback for
///     a coin-margined market that reports no contract size, which the inverse test cannot see.
fn coin_margined_equity(
    account: Option<Venue>,
    inverse_wallet_held: bool,
    global_total_usdt: f64,
    coin_wallet_full_usdt: f64,
) -> bool {
    account != Some(BINANCE_SPOT)
        && (inverse_wallet_held || (global_total_usdt.abs() < 1.0 && coin_wallet_full_usdt > 1.0))
}

/// Whether the source that ACTUALLY produced the published equity vouches for its own pricing.
///
/// Which source is asked depends on which one was used: a coin-margined account takes its equity
/// from the per-coin wallets, so every held coin must have been priceable; every other account
/// takes it from `global` scaled by the base-currency rate, so that rate must be finite and
/// positive AND the raw `btc_full` field must not have arrived corrupt.
///
/// Split out from `build_assets` because this is the decision that turns a number into a trusted
/// one, and it is worth pinning on its own: asking the wrong source, or letting a corrupt field
/// through, publishes a confident figure that is quietly wrong.
fn source_priced(
    coin_margined: bool,
    coin_wallet_all_priced: bool,
    full_corrupt: bool,
    rate: f64,
) -> bool {
    if coin_margined {
        coin_wallet_all_priced
    } else {
        !full_corrupt && rate.is_finite() && rate > 0.0
    }
}

#[cfg(test)]
/// Checks for asset valuation, snapshot caching and wallet freshness.
mod tests;
