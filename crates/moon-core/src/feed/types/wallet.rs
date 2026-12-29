//! Wallet, balance and license snapshot types.

use crate::venue::{AccountMergeKey, Brand};

#[cfg(test)]
mod tests;

/// Exchange wallet used by the asset-transfer tree.
///
/// This mirrors moonproto `ExchangeKind` with Spot=0, Futures=1, and Quarterly=2, but is decoupled
/// so the UI and store do not depend on moonproto.
///
/// The three codes are the CORE's, not the exchange's: every venue is reported under them, and
/// which account of the exchange each code holds is that exchange's layout. A Bybit core sends its
/// Unified Trading account as `Spot`, its Funding wallet as `Futures`, and its `Quarterly` code
/// names Bybit's old derivatives account, which a unified account does not use (#1347). How a code
/// is NAMED is therefore [`Self::label_key`], per brand; the code itself is what a transfer sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WalletKind {
    Spot,
    Futures,
    Quarterly,
}

impl WalletKind {
    /// All wallets in display order as tree branches.
    pub const ALL: [WalletKind; 3] = [WalletKind::Spot, WalletKind::Futures, WalletKind::Quarterly];

    /// Return the locale key of this wallet's name on a core trading on `brand`.
    ///
    /// THE one answer for every surface that names a wallet — the Assets column heading, the
    /// transfer dialog and the transfer toast — so the three cannot disagree. Bybit's names are the
    /// exchange's own: a Bybit core's `Spot` code IS its Unified Trading account, and labelling it
    /// "Spot" told a futures trader their margin sat on spot.
    ///
    /// Bybit is matched whole, spot and futures cores alike. The wire carries no flag telling a
    /// unified account from a classic one: the transfer request names only the three codes, and a
    /// Bybit core asks the exchange for the unified account under `Spot` on every account it runs.
    /// A brand the directory does not know (`None`) keeps the generic names.
    ///
    /// Args:
    ///     brand: Brand of the core the wallet belongs to, `None` before its venue is known.
    ///
    /// Returns:
    ///     Key into `locales/<lang>/assets.<lang>.yml`.
    pub const fn label_key(self, brand: Option<Brand>) -> &'static str {
        match (brand, self) {
            (Some(Brand::Bybit), WalletKind::Spot) => "assets.wallet.kind.bybit_unified",
            (Some(Brand::Bybit), WalletKind::Futures) => "assets.wallet.kind.bybit_funding",
            (_, WalletKind::Spot) => "assets.wallet.kind.spot",
            (_, WalletKind::Futures) => "assets.wallet.kind.futures",
            (_, WalletKind::Quarterly) => "assets.wallet.kind.quarterly",
        }
    }

    /// Return whether this wallet gets a column for a core trading on `brand`.
    ///
    /// Bybit's `Quarterly` code is its old derivatives account, always empty under a unified
    /// account, so its column is dropped there — but only while it holds nothing. Money the core
    /// does report in it stays visible: hiding a wallet that holds a balance would hide funds, and
    /// the wire cannot prove the account is unified (see [`Self::label_key`]).
    ///
    /// Args:
    ///     brand: Brand of the core, `None` before its venue is known.
    ///     held: Assets the core reports in this wallet, before any value filter.
    ///
    /// Returns:
    ///     `true` when the column is drawn.
    pub const fn is_shown(self, brand: Option<Brand>, held: usize) -> bool {
        held > 0 || !matches!((brand, self), (Some(Brand::Bybit), WalletKind::Quarterly))
    }

    /// Return the stable persistence code used for expanded branches and selection.
    pub fn to_u8(self) -> u8 {
        match self {
            WalletKind::Spot => 0,
            WalletKind::Futures => 1,
            WalletKind::Quarterly => 2,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => WalletKind::Futures,
            2 => WalletKind::Quarterly,
            _ => WalletKind::Spot,
        }
    }
}

/// One core asset or position for a market in the Assets window, decoupled from moonproto.
///
/// The feed normalizes values to USDT, while the UI filters dust and the store retains all rows.
#[derive(Debug, Clone)]
pub struct AssetRow {
    /// Core market name, such as `ADAUSDT`.
    pub market: String,
    /// Base coin or asset, such as `ADA`.
    pub coin: String,
    /// Market quote currency, such as `USDT` or `BTC`.
    pub quote: String,
    /// Market `ListedType`: 0 unknown, 1 spot, 2 futures, or 3 both.
    pub listed: u8,
    /// Asset balance from `asset_balance`, in the base coin.
    pub qty: f64,
    /// Full asset balance from `asset_balance_full`, in the base coin.
    pub qty_full: f64,
    /// Current market price from `p_last`, denominated in the quote currency.
    pub price: f64,
    /// Current held coin-balance value in USDT as
    /// `max(abs(qty_full), abs(qty)) * price * quote/USDT rate`, calculated by the feed so locked
    /// holdings remain valued. `0` means the rate is unknown.
    pub value_usdt: f64,
    /// Minimum market-lot value in USDT from `MarketPrice::min_lot_size * quote/USDT rate`; on an
    /// inverse (coin-margined) market, the venue's minimum contract count times one contract's
    /// USD value. Smaller balances are unsellable dust hidden by the UI; `0` means unknown.
    pub min_lot_usd: f64,
    /// Whether this row's coin is the account quote currency, such as USDT for a USDT bot. Its
    /// balance is cash rather than a purchased coin, so the UI hides the row from the assets table.
    pub is_quote_asset: bool,
    /// Position size in COINS, signed: net size, or the larger hedge leg. An inverse
    /// (coin-margined) market reports contracts; the feed converts them at [`Self::price`] (the
    /// mark while no last price exists), so `pos_size × price` is the position's value — on an
    /// inverse market its USD notional `contracts × contract`, up to rounding. `NaN` when an
    /// inverse position has no price to convert at.
    pub pos_size: f64,
    /// Both open legs in coins when the market holds a hedge. A whole-position close
    /// addresses both even though the table has room for a single signed size.
    pub hedge: Option<(f64, f64)>,
    /// Market leverage for this core from `Market.leverage_x`. This per-core account field appears
    /// in the toolbar because Lev depends on both the core and coin; `0` means unknown.
    pub leverage: i32,
    /// Live unrealized position PnL in USDT as `(current price - entry price) * size`, calculated
    /// per long and short hedge leg when present, otherwise net by `pos_dir`. The feed rebuilds it
    /// only after domain events, rate-capped at once per second while an Assets view rendered
    /// recently and once per five seconds otherwise. This is not the server's period-accumulated
    /// `total_profit_*`, which remains frozen between balance pushes. Without a position or entry
    /// price, as for a spot balance, it falls back to server total profit times the conversion rate.
    pub pnl_usdt: f64,
    /// Whether [`Self::pnl_usdt`] really is the LIVE unrealized figure: derived from a mark/last
    /// price and an entry price, and converted with a known quote rate.
    ///
    /// `false` covers the two cases a consumer cannot tell apart by looking at the number: the
    /// accumulated-server-profit fallback above (a spot balance, or a position whose mark or entry
    /// price is missing), and an unknown quote rate, which silently turns any PnL into a confident
    /// `0.00`. A display that prints unrealized PnL must show nothing rather than either of those.
    pub pnl_live: bool,
}

/// Which wallet of its exchange account a core trades from, and what that wallet holds, as the
/// core itself reports it (moonproto `AccountTotals`, MoonBot 7.77 A2 and newer).
///
/// Only account totals read it. A Binance USD-M core on a Multi-Assets account trades from a
/// credit balance (BNFCR) that is not the money on the account, so an order is sized and a core's
/// own balance is shown from the trading fields of [`GlobalBalanceRow`], never from here.
///
/// A figure is `NaN` while it has no USD value (no rate for the core's base currency).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum AccountWallet {
    /// Not reported: an older core, or a venue other than Binance USD-M. Totals read the trading
    /// figures, and nothing says which money they are.
    #[default]
    Unknown,
    /// Single-Asset account: the wallet of the core's base currency, counted once per account and
    /// currency.
    Currency {
        /// Available balance in USDT.
        free_usdt: f64,
        /// Wallet balance in USDT; zero is a real balance, never replaced by the available one.
        total_usdt: f64,
    },
    /// Multi-Assets or Portfolio Margin account: one wallet behind the USDT and the USDC cores,
    /// counted once per account.
    SharedUsd {
        /// Available balance in USD, as the core supplied it.
        free_usdt: f64,
        /// Wallet balance in USD, as the core supplied it: without unrealized PnL in Multi-Assets,
        /// `actualEquity` in Portfolio Margin.
        total_usdt: f64,
    },
}

/// Core account totals from `GlobalBalance`, decoupled from moonproto.
#[derive(Debug, Clone, Default)]
pub struct GlobalBalanceRow {
    /// BTC-equivalent available, locked, and full balances, including unrealized PnL in the latter.
    pub btc_total: f64,
    pub btc_locked: f64,
    pub btc_full: f64,
    /// `special_coin_balance`, such as USDT for futures or BUSD/USDC in MA mode.
    pub special_coin: f64,
    /// Total core PnL in the base currency. The server's `total_pnl` is Moonbot
    /// `RecalcTotalPnl`: the sum of `total_profit` only for base-currency markets marked
    /// `is_btc_market`. This authoritative core PnL differs from summing `profit_*` across every
    /// table row, where quote currencies are mixed.
    pub total_pnl: f64,
    /// Free account balance in USDT as `btc_balance_total * base-currency/USDT rate`. The core
    /// accounts for the base currency: a USDT bot's `btc_balance_*` is already in USDT and uses a
    /// rate of 1, while a BTC bot multiplies by BTCUSDT. `0` means the rate is unknown.
    ///
    /// A coin-margined (COIN-M) account is the exception: its global row counts coins, so this is
    /// instead the sum of its free coin wallets, each at its coin's last USD price.
    pub free_usdt: f64,
    /// Full balance converted to USDT, including unrealized PnL when reported. With no full
    /// balance, Binance Spot uses free plus locked funds and other venues use free funds.
    /// Coin-margined accounts use the sum of full coin wallets at their last USD prices.
    pub total_usdt: f64,
    /// Server-provided core PnL from `total_pnl`, converted to USDT with the same base rate as
    /// `free_usdt` and `total_usdt`. The header PnL uses this value instead of a local sum.
    pub pnl_usdt: f64,
    /// Whether `free_usdt`/`total_usdt` carry a complete, finite USD valuation. Global equity
    /// requires a known base-currency rate; coin-wallet equity requires a valid price for every
    /// held coin. Missing pricing can otherwise yield a finite zero or a misleading partial sum.
    ///
    /// Scope is those two fields ONLY. `pnl_usdt` is always `total_pnl × rate`, so on a
    /// coin-margined account where equity comes from priced coin wallets while `rate` is zero,
    /// this can be `true` even though `pnl_usdt` is not valued. Consumers of PnL must establish
    /// their own pricing validity rather than use this flag.
    pub usd_rate_known: bool,
    /// The wallet an ACCOUNT total counts for this core, from the same reading as the fields
    /// above. Everything about the core alone (its row, the header, order sizing) reads those.
    pub wallet: AccountWallet,
}

/// Core assets snapshot for the Assets window, decoupled from moonproto.
#[derive(Debug, Clone, Default)]
pub struct AssetsSnapshot {
    pub rows: Vec<AssetRow>,
    pub global: GlobalBalanceRow,
    /// Exchange account the balances were read on (`venue::merge_key`), `None` while the core has
    /// not stated it. Kept with the figures because the session forgets the account the moment
    /// its connection ends, while these figures stay in every total.
    pub account: Option<AccountMergeKey>,
    /// Whether the core trades futures, including CoinM, according to the FUTURES bit in
    /// BaseCheck `exchange_type_mask`. For futures cores, the assets table shows only open
    /// positions because balances there are quote or margin currencies rather than purchased
    /// assets.
    pub futures_account: bool,
    /// Account base or quote currency from BaseCheck `base_currency_name`, such as USDT, USDC, or
    /// BTC. The UI uses it to hide the quote currency from spot assets, such as USDC on a core
    /// trading BTCUSDC, because that balance is cash rather than a purchased coin.
    pub base_currency: String,
    /// Names of every market in the core's catalog. The UI gates the Market Sell button on this
    /// set because a coin can be sold only when `<coin><quote>` exists. For example, if a USDC
    /// account has no `USDTUSDC` market, the button for USDT is hidden.
    pub markets: std::sync::Arc<std::collections::HashSet<String>>,
    /// Per-core leverage from `leverage_x` for every tracked market, not only markets with a
    /// position. The toolbar reads it for the main chart's coin. Markets without account data are
    /// omitted because the core resets their `leverage_x` to 1, leaving their actual leverage
    /// unknown and displayed as a dash.
    pub leverage: std::collections::HashMap<String, i32>,
}

/// One transferable wallet asset for the transfer tree, decoupled from moonproto.
#[derive(Debug, Clone)]
pub struct TransferAssetRow {
    /// Currency or coin, such as USDT or BTC.
    pub currency: String,
    /// Amount the exchange makes available for transfer.
    pub amount: f64,
    /// Total amount in the wallet.
    pub total: f64,
    /// Value of `total` in USDT through the feed's full `coin_to_usdt` pricing cascade; `0` means
    /// the rate is unknown.
    pub value_usdt: f64,
}

/// Snapshot of a core's transferable assets across Spot, Futures, and Quarterly wallets.
///
/// This supplies the transfer tree and refreshes on request through `refresh_transfer_assets`.
#[derive(Debug, Clone, Default)]
pub struct TransferAssetsSnapshot {
    pub spot: Vec<TransferAssetRow>,
    pub futures: Vec<TransferAssetRow>,
    pub quarterly: Vec<TransferAssetRow>,
    /// Unix-ms each wallet's list last arrived from the core, in [`WalletKind::ALL`] order; `0`
    /// for a wallet the core has not answered yet. Read it through [`Self::arrived_at`].
    ///
    /// Per wallet, not one time for the snapshot: the core answers each wallet request on its
    /// own, and the snapshot is republished whole whenever any answer lands. A refresh that gets
    /// a fresh `Spot` list while the `Futures` request fails leaves the old `Futures` list in the
    /// snapshot, and that list must keep its old time — a reader comparing the snapshots of two
    /// cores on one account would otherwise take the stale list for the newest one.
    pub arrived_ms: [i64; 3],
}

impl TransferAssetsSnapshot {
    /// Return the assets for the selected wallet tree branch.
    pub fn wallet(&self, kind: WalletKind) -> &[TransferAssetRow] {
        // A restarted core can retain lists from the previous account until
        // each wallet answers. Another wallet's reply does not validate this one.
        if self.arrived_at(kind).is_none() {
            return &[];
        }
        match kind {
            WalletKind::Spot => &self.spot,
            WalletKind::Futures => &self.futures,
            WalletKind::Quarterly => &self.quarterly,
        }
    }

    /// Return when the selected wallet's list last arrived from the core.
    ///
    /// Returns:
    ///     Unix-ms of the arrival, or `None` for a wallet the core has not answered yet.
    pub fn arrived_at(&self, kind: WalletKind) -> Option<i64> {
        let at_ms = self.arrived_ms[usize::from(kind.to_u8())];
        (at_ms > 0).then_some(at_ms)
    }
}

/// License/module/MoonCredits state of one Moonbot core.
/// Decoupled from moonproto so the UI sees only a ready account snapshot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LicenseState {
    pub paid_version: bool,
    pub reg_id: i32,
    pub moon_credits: i32,
    pub moon_credits_hold: i32,
    pub moon_credits_auction: i32,
    pub can_use_watcher: bool,
    /// News-module subscription validity, Unix ms, or `None` when the core reports no subscription.
    /// The News panel shows it as the feed's "subscription until" status.
    pub news_valid_until: Option<i64>,
    /// Whether the news-module trial has been consumed.
    pub news_trial_used: bool,
}
