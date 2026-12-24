//! The market venue directory and the naming family of each platform ordinal.

use crate::symbol::Exchange;

/// Trading brand, the identity a logo and a label are chosen by.
///
/// Spot and futures connections to one venue share a brand and differ only in [`MarketKind`];
/// `Huobi` and `HTX` are the same brand under its old and current name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Brand {
    Binance,
    Bybit,
    /// Huobi, trading as HTX since 2023. Cores of either vintage report this brand.
    Htx,
    Gate,
    BitGet,
    Hyperliquid,
    Okx,
}

impl Brand {
    /// Every brand this build knows, for callers that must cover the whole set.
    ///
    /// The logo prewarm decodes exactly these, and a unit test asserts that no reachable venue
    /// names a brand missing from the list — a new brand added to [`venue`] but not here would
    /// otherwise ship with its logo decoded on the first frame that draws it.
    pub const ALL: [Self; 7] = [
        Self::Binance,
        Self::Bybit,
        Self::Htx,
        Self::Gate,
        Self::BitGet,
        Self::Hyperliquid,
        Self::Okx,
    ];

    /// Return the asset file stem under `assets/exchanges`.
    ///
    /// Returns:
    ///     Lowercase stem of the shipped SVG, without its extension.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Binance => "binance",
            Self::Bybit => "bybit",
            Self::Htx => "htx",
            Self::Gate => "gate",
            Self::BitGet => "bitget",
            Self::Hyperliquid => "hyperliquid",
            Self::Okx => "okx",
        }
    }

    /// Return the brand name as it is written in the interface.
    ///
    /// Deliberately not localized and deliberately not the core's reported spelling: a brand is a
    /// proper noun, and one spelling per brand is what lets two cores of different vintage merge
    /// into one row.
    ///
    /// Returns:
    ///     Canonical brand name.
    pub const fn display(self) -> &'static str {
        match self {
            Self::Binance => "Binance",
            Self::Bybit => "Bybit",
            Self::Htx => "HTX",
            Self::Gate => "Gate",
            Self::BitGet => "BitGet",
            Self::Hyperliquid => "Hyperliquid",
            Self::Okx => "OKX",
        }
    }

    /// How far one account's wallet on this brand reaches — the one place the brand rule lives.
    ///
    /// Returns:
    ///     `Shared` when spot and futures on one account report the same money, `PerMarket` when
    ///     each market has its own wallet, `NeverFold` when the core's stated identity cannot be
    ///     trusted to name one wallet.
    pub const fn wallet_scope(self) -> WalletScope {
        match self {
            Self::Hyperliquid | Self::BitGet | Self::Bybit | Self::Okx => WalletScope::Shared,
            Self::Binance => WalletScope::PerMarket,
            // Their cores state only a BTC deposit address, not verified to be one wallet.
            Self::Gate | Self::Htx => WalletScope::NeverFold,
        }
    }
}

/// Which cores of one brand and account report the same money.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WalletScope {
    /// Spot and futures share one wallet: any market of the account merges.
    Shared,
    /// Each market has its own wallet: only cores on the same market merge.
    PerMarket,
    /// Never merged automatically: the stated identity is not proof of one wallet.
    NeverFold,
}

/// Which market of a brand a core trades.
///
/// This is the venue's own kind, fixed by the code it reports — not a capability list. A core is
/// connected to exactly one of these, which is why Binance occupies three codes rather than one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MarketKind {
    Spot,
    /// Perpetual futures, whether USD-M, coin-collateralized perpetuals, or a DEX perp venue.
    Futures,
    /// Binance COIN-M delivery contracts (`QBinance`): `BTCUSD_PERP`, `BNBUSD_260925`.
    Quarterly,
}

impl MarketKind {
    /// Return the locale key of the market-type caption.
    ///
    /// The values are identical in every language — `locales/README.md` lists market types among
    /// the deliberately untranslated industry terms — but they stay in the dictionary so the three
    /// captions are edited in one place rather than compiled in.
    ///
    /// Returns:
    ///     Key into `locales/<lang>/common.<lang>.yml`.
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Spot => "common.exchange_spot",
            Self::Futures => "common.exchange_futures",
            Self::Quarterly => "common.exchange_quarterly",
        }
    }
}

/// One known venue: a brand and the market it trades.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Venue {
    pub brand: Brand,
    pub kind: MarketKind,
}

/// Resolve the venue a platform ordinal names.
///
/// The ordinals are `TBotPlatform` values and therefore part of the wire protocol, so they are
/// matched numerically rather than through a moonproto type: this module stays usable from a
/// report row or a log line that never touched moonproto. The unit tests pin every arm against
/// moonproto's own constants, which is what makes an upstream renumbering fail loudly.
///
/// Args:
///     code: Platform ordinal reported by a core, from `ServerInfo::exchange_code`.
///
/// Returns:
///     The venue, or `None` for `None`/`WasBittrex` and for any ordinal newer than this build.
pub const fn venue(code: u8) -> Option<Venue> {
    match code {
        2 => Some(Venue {
            brand: Brand::Bybit,
            kind: MarketKind::Futures,
        }),
        3 => Some(Venue {
            brand: Brand::Binance,
            kind: MarketKind::Spot,
        }),
        4 => Some(Venue {
            brand: Brand::Binance,
            kind: MarketKind::Futures,
        }),
        5 => Some(Venue {
            brand: Brand::Htx,
            kind: MarketKind::Spot,
        }),
        6 => Some(Venue {
            brand: Brand::Binance,
            kind: MarketKind::Quarterly,
        }),
        7 => Some(Venue {
            brand: Brand::Bybit,
            kind: MarketKind::Spot,
        }),
        8 => Some(Venue {
            brand: Brand::Gate,
            kind: MarketKind::Spot,
        }),
        9 => Some(Venue {
            brand: Brand::Gate,
            kind: MarketKind::Futures,
        }),
        10 => Some(Venue {
            brand: Brand::BitGet,
            kind: MarketKind::Spot,
        }),
        11 => Some(Venue {
            brand: Brand::BitGet,
            kind: MarketKind::Futures,
        }),
        12 => Some(Venue {
            brand: Brand::Hyperliquid,
            kind: MarketKind::Spot,
        }),
        13 => Some(Venue {
            brand: Brand::Hyperliquid,
            kind: MarketKind::Futures,
        }),
        14 => Some(Venue {
            brand: Brand::Okx,
            kind: MarketKind::Spot,
        }),
        15 => Some(Venue {
            brand: Brand::Okx,
            kind: MarketKind::Futures,
        }),
        _ => None,
    }
}

/// The venue an exchange key names; `None` for one the directory does not know.
///
/// The key is `"{code}:{dex:08x}"`: a HIP-3 DEX is its brand's venue, only its rows are apart.
pub fn venue_of_key(exchange_key: &str) -> Option<Venue> {
    let (code, _) = exchange_key.split_once(':')?;
    venue(code.parse().ok()?)
}

/// Whether a deep-history row (CoinCard candles and the live timeframe bars that extend them) from
/// the core reporting this platform code carries its wire `volume` in quote money rather than base
/// coins.
///
/// `true` for codes 2 to 15, every venue [`venue`] identified on 2026-11-25: on every venue measured, the core
/// reports a candle's volume as turnover in the quote currency, whatever the exchange's own kline
/// cell holds — the exchange's REST cell for the same market can be base (Binance USD-M cell 5,
/// Hyperliquid's `v`, see `crate::fetch::rest`), so the venue's API is not where this is read
/// off. On COIN-M (code 6) the quote is USD. The core's own 5-minute ring is quote on EVERY code,
/// unknown ones included, and is not decided here (`crate::kline::sealed`).
///
/// MEASURED on 2026-11-25 against the live kline cache, as BTC turnover per day: the deep rows'
/// `volume` read as dollars against the turnover of the same market's candles the terminal folded
/// from trades (always right — `price * qty`), and the same rows read as coins, which is what this
/// predicate's old `false` made of them:
///
/// | code | brand / kind | deep rows as $ | from trades | as coins |
/// |---|---|---|---|---|
/// | 2 | Bybit Futures | 3.7 B (5 min), 2.8 B (1 min) | 3.3 B | 225 000 B |
/// | 3 | Binance Spot | 1.4 B (1 min); ring BTCUSDC 0.231 B | ring 0.233 B | 109 000 B |
/// | 4 | Binance Futures | ring 9.8 B, read as base | 9.2 B | — |
/// | 9 | Gate Futures | 3.4 B (5 min) | 2.9 B | 252 000 B |
/// | 13 | Hyperliquid Futures | 2.7 B (5 min) | 1.5 B | 177 000 B |
/// | 15 | OKX Futures | 3.8 B (5 min) | 4.1 B | 246 000 B |
///
/// Code 4 was the only `true` before (measured first: a 218,653,600 BTCUSDT minute). The codes
/// with no row above (5 HTX Spot, 6 COIN-M, 7 Bybit Spot, 8 Gate Spot, 10 BitGet Spot, 11 BitGet
/// Futures, 12 Hyperliquid Spot, 14 OKX Spot) follow the same core-wide convention and were not
/// measured in the cache; the ring of 6 and 8 was, and is quote.
///
/// Any other code returns `false`: two measured ones (221 and 222) send their deep rows in base
/// coins, and the shipped fixture's code `200` (`venue(200) == None`) keeps its read path
/// byte-for-byte unchanged. The codes are listed here rather than read off [`venue`], so naming a
/// new venue there does not promote it here: a wrong `true` would corrupt freshly written rows
/// for their whole retention, and a new venue is promoted by measurement, like the rows above.
///
/// Rows written while a code still returned `false` are repaired once, on the cache's first open
/// by a build carrying this table (`crate::kline::repair`).
///
/// Args:
///     code: Platform ordinal reported by a core, from `ServerInfo::exchange_code`.
///
/// Returns:
///     `true` for codes 2 to 15, `false` for any other.
pub const fn deep_volume_is_quote(code: u8) -> bool {
    matches!(code, 2..=15)
}

impl Venue {
    /// Return the market-name spelling rules this venue's names follow.
    ///
    /// Brand and market kind together decide the scheme: Binance USD-M spells `BTCUSDT` while its
    /// COIN-M quarterly venue spells `BTCUSD_PERP`, so the kind is part of the answer.
    ///
    /// Returns:
    ///     Naming family for [`crate::symbol::parse`].
    pub const fn naming(self) -> Exchange {
        match (self.brand, self.kind) {
            (Brand::Binance, MarketKind::Quarterly) => Exchange::BinanceCoinM,
            (Brand::Binance, _) => Exchange::Binance,
            (Brand::Bybit, _) => Exchange::Bybit,
            (Brand::Htx, _) => Exchange::Huobi,
            (Brand::Gate, _) => Exchange::Gate,
            (Brand::BitGet, _) => Exchange::BitGet,
            (Brand::Hyperliquid, _) => Exchange::Hyperliquid,
            (Brand::Okx, _) => Exchange::Okx,
        }
    }

    /// Whether this venue's order book is the spot book rather than the futures one.
    ///
    /// Quarterly counts as futures: COIN-M delivery contracts are derivatives and their book
    /// arrives on the futures channel.
    ///
    /// Returns:
    ///     `true` for a spot venue.
    pub const fn is_spot(self) -> bool {
        matches!(self.kind, MarketKind::Spot)
    }
}

#[cfg(test)]
mod tests;
