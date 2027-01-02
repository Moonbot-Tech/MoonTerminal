//! THE exchange directory: which venue a core is connected to, answered from the code it reports.
//!
//! A core publishes its platform as one byte in `BaseCheck` (`ExchangeCode`, the Delphi
//! `TBotPlatform` ordinal) plus a free-form UI name such as `Binance Futures` or
//! `Binance Quarterly`. The byte is the identity; the name is a caption whose spelling belongs to
//! the core build. Everything the terminal decides about a venue — its brand logo, its label, how
//! its market names are spelled, which order book its provider pulls — is decided HERE, from the
//! byte, so those four answers cannot disagree with each other.
//!
//! Nothing outside this module may recognize an exchange by matching on its reported name. That
//! heuristic is how Binance COIN-M (`QBinance`, code 6) lost its logo: it reports
//! `Binance Quarterly`, which contains no substring any brand table happened to list.
//!
//! An unknown future ordinal resolves to `None` here rather than to a neighbour's answer: callers
//! fall back to the core's reported name for a caption and simply draw no logo — a new exchange
//! must look unbranded, never like the wrong brand. Where an answer is unavoidable, the caller
//! states its own default rather than the directory guessing one.

use crate::account::{AccountIdentity, AccountKey};
use crate::feed::ExchangeId;
pub use moon_market_record::venue::{
    Brand, MarketKind, Venue, WalletScope, deep_volume_is_quote, venue,
};

pub mod caption;
pub mod market;

/// Stable code-derived label for diagnostics of an unlisted exchange.
pub fn unlisted_label(code: u8) -> String {
    format!("#{code}")
}

/// What one core is connected to, as every consumer of a core list needs it.
///
/// [`Self::id`] is the grouping key — two cores on one venue share it, and two Hyperliquid cores on
/// different HIP-3 DEXes deliberately do not. The other two fields exist only to caption it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreVenue {
    /// Platform code plus HIP-3 DEX discriminator, as elected providers are keyed by.
    pub id: ExchangeId,
    /// HIP-3 DEX name as reported, empty for a regular exchange.
    pub dex: String,
    /// Caption the core published, such as `Binance Quarterly`.
    ///
    /// The ONLY use is an ordinal this build does not know: there the directory has no brand to
    /// name and the core's own spelling is the single thing left to show. Never match on it.
    pub reported: String,
}

impl CoreVenue {
    /// Build the venue a core reported.
    ///
    /// THE one place the identification rule lives, so a producer cannot get half of it right: a
    /// known ordinal drops the reported caption, because the directory names it and keeping the
    /// text would put a core build's spelling into this value's equality — where a momentary
    /// snapshot gap could flip it. An unknown ordinal keeps the caption as its only name.
    ///
    /// Every identified core gets a value, nameable or not: identity is what elects a market-data
    /// provider, and the synthetic feed has one too. Whether it can be NAMED is
    /// [`Self::is_nameable`], which is a display question.
    ///
    /// Args:
    ///     code: Platform ordinal from `ServerInfo::exchange_code`.
    ///     dex_name: HIP-3 DEX name, empty for a regular exchange.
    ///     reported: Caption the core published, if any.
    ///
    /// Returns:
    ///     The venue this core is connected to.
    pub fn identify(code: u8, dex_name: &str, reported: Option<&str>) -> Self {
        let known = venue(code).is_some();
        Self {
            id: ExchangeId::with_dex(code, dex_name),
            dex: dex_name.to_string(),
            reported: match known {
                true => String::new(),
                false => Self::printable(reported.unwrap_or_default()),
            },
        }
    }

    /// Whether anything can put a name on this venue.
    ///
    /// `false` for an ordinal the directory does not know whose core published no usable caption
    /// either — the synthetic feed, or an exchange newer than this build connected to a core that
    /// names it with an empty string. Such a venue belongs in the shared "not identified" group:
    /// giving it a section of its own would render a second heading with that same text.
    ///
    /// Returns:
    ///     `true` when the directory or the core itself supplies a name.
    pub fn is_nameable(&self) -> bool {
        self.resolved().is_some() || !self.reported.is_empty()
    }

    /// Keep only what a caption can actually show of a wire-supplied name.
    ///
    /// Control and invisible-format characters are dropped HERE, at the edge, so that "this venue
    /// has a name" and "this venue draws a name" cannot disagree: a caption of nothing but bidi
    /// marks would otherwise count as nameable and then render as the not-identified wording, which
    /// is the duplicate heading [`Self::is_nameable`] exists to prevent. Display-side clamping
    /// stays in the UI, where the row width lives.
    ///
    /// Args:
    ///     reported: Caption as the core sent it.
    ///
    /// Returns:
    ///     The caption with unprintable characters removed and the ends trimmed.
    fn printable(reported: &str) -> String {
        reported
            .chars()
            .filter(|c| !c.is_control() && !is_invisible_format(*c))
            .collect::<String>()
            .trim()
            .to_string()
    }

    /// Build the venue an identity alone denotes, for a selection that outlived its cores.
    ///
    /// Returns:
    ///     A venue with no DEX name — [`ExchangeId`] keeps only its hash — and no caption.
    pub fn from_id(id: ExchangeId) -> Self {
        Self {
            id,
            dex: String::new(),
            reported: String::new(),
        }
    }

    /// Resolve the directory entry for this core's platform code.
    ///
    /// Returns:
    ///     The venue, or `None` for an ordinal this build does not know.
    pub const fn resolved(&self) -> Option<Venue> {
        venue(self.id.code)
    }

    /// Whether this core is connected to the venue an arbitrage row names.
    ///
    /// THE one spelling of that rule, because three places ask it: the chart dims a row with no
    /// core behind it, a click on the row opens the coin on that core, and the column drops the
    /// row for the chart's own venue. Three readings of it would let a row be clickable and
    /// undimmed and still be the chart's own exchange.
    ///
    /// An arbitrage platform code IS the core's platform ordinal for an ordinary exchange — the
    /// protocol builds one from the other by copying the byte — so those compare directly. A
    /// Hyperliquid deployer is the exception: every deployer shares the futures ordinal, and only
    /// the DEX name tells them apart. Which is also why an ordinary exchange must NOT match a core
    /// that has a DEX: `xyz` and plain Hyperliquid futures would otherwise be the same venue.
    ///
    /// Args:
    ///     code: Platform code of the arbitrage row.
    ///     dex: DEX name the row carries, empty for an ordinary exchange.
    ///
    /// Returns:
    ///     `true` when this core is that venue.
    pub fn matches_arb(&self, code: u8, dex: &str) -> bool {
        arb_row_matches((self.id.code, self.dex.as_str()), (code, dex))
    }

    /// Return the brand whose logo represents this venue.
    ///
    /// Returns:
    ///     The brand, or `None` for an ordinal this build does not know.
    pub const fn brand(&self) -> Option<Brand> {
        match venue(self.id.code) {
            Some(venue) => Some(venue.brand),
            None => None,
        }
    }
}

/// Whether a character is an invisible formatting mark that must not enter a caption.
///
/// Public so the UI's display-side clamp filters exactly the same set: two spellings of "what is
/// printable" would let a name pass one check and vanish at the other.
///
/// `char::is_control` covers the C0/C1 controls but leaves the FORMAT class, and a bidi override
/// inside a label reverses the text drawn after it — including text the caption did not supply.
///
/// Args:
///     c: Character from a wire-supplied name.
///
/// Returns:
///     `true` for zero-width marks, bidi controls and isolates, and the byte-order mark.
pub fn is_invisible_format(c: char) -> bool {
    matches!(
        c,
        '\u{00ad}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206f}'
            | '\u{feff}'
    )
}

/// Which money a core's balance is: one exchange account's funds on one brand.
///
/// A total counts two cores with equal keys once, unless they report that the account keeps a
/// wallet per currency (Binance futures in Single-Asset mode): then the total also separates them
/// by base currency (`session::balances::fold`), which the key itself does not know.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AccountMergeKey {
    brand: Brand,
    account: AccountKey,
    /// `None` on a brand whose spot and futures share one wallet; otherwise the market, so only
    /// cores on the same market of a separate-wallet brand merge.
    kind: Option<MarketKind>,
}

impl AccountMergeKey {
    /// The brand whose wallet this key names.
    pub const fn brand(&self) -> Brand {
        self.brand
    }
}

/// Build the merge key of a core from its venue and account identity.
///
/// The account is chosen per brand, because one `AuthCheck` field means different things on
/// different brands: on Binance only the uid is the exchange's account number; elsewhere the
/// `account_id`, else the address, names it — the Binance uid field is never read there (on
/// Hyperliquid it is a checksum of the address, which is the identity itself).
///
/// Args:
///     venue: The venue the core resolved to, `None` when its code is unknown.
///     identity: What the core stated in `AuthCheck`, `None` when it stated nothing.
///
/// Returns:
///     The key, or `None` when either half is missing, the brand's field is absent, or the brand
///     never folds — such a core is never merged.
pub fn merge_key(
    venue: Option<Venue>,
    identity: Option<AccountIdentity>,
) -> Option<AccountMergeKey> {
    let venue = venue?;
    let identity = identity?;
    let kind = match venue.brand.wallet_scope() {
        WalletScope::NeverFold => return None,
        WalletScope::Shared => None,
        WalletScope::PerMarket => Some(venue.kind),
    };
    let account = match venue.brand {
        Brand::Binance => AccountKey::BinanceUid(identity.binance_uid?),
        _ => match identity.account_id {
            Some(id) => AccountKey::Id(id),
            None => AccountKey::Address(identity.address?),
        },
    };
    Some(AccountMergeKey {
        brand: venue.brand,
        account,
        kind,
    })
}

/// The exchange account whose transfer wallets a core lists.
///
/// A type of its own, not an [`AccountMergeKey`]: a balance total folds cores with equal merge
/// keys, while two cores with one wallet account may still report different
/// balances — a Gate spot core and a futures core on one account trade from different wallets of
/// it. Keeping the types apart means this key can never be handed to a total.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WalletAccountKey {
    brand: Brand,
    account: AccountKey,
}

/// Key of the exchange account whose transfer wallets a core lists.
///
/// The Spot, Futures and Quarterly wallets belong to the exchange ACCOUNT, not to the market a
/// core trades, so the market is never part of this key. And unlike [`merge_key`] it also names
/// the account on brands whose balances never fold (Gate, HTX): that their cores are on one
/// account does not prove two trading balances are one figure, but it does say whose wallets
/// they list. A reader that kept such cores apart would see one account twice and could take one
/// core's trading wallet for money the other core leaves unused.
///
/// Gate and Bybit are keyed by the user id, which the core reports in the `binance_account_id`
/// field, never by the deposit address: that address is not one value per account, so two
/// connected cores of one account could differ in it, while the user id is the same on both. A
/// Gate account states it in two shapes — the address itself, or `User-<id>` when the exchange
/// would not give it. A Bybit account has one BTC address per network and its core keeps
/// whichever the exchange listed last. A core of either brand that has not reported its user id
/// therefore has no key: falling back to the address is what would split the account.
///
/// Args:
///     venue: The venue the core resolved to, `None` when its code is unknown.
///     identity: What the core stated in `AuthCheck`, `None` when it stated nothing.
///
/// Returns:
///     The key, or `None` when either half or the brand's account field is missing.
pub fn wallets_key(
    venue: Option<Venue>,
    identity: Option<AccountIdentity>,
) -> Option<WalletAccountKey> {
    let venue = venue?;
    let identity = identity?;
    let account = match venue.brand {
        // The exchange's own account number; the brand in the key keeps the three apart.
        Brand::Binance | Brand::Bybit | Brand::Gate => {
            AccountKey::BinanceUid(identity.binance_uid?)
        }
        _ => match identity.account_id {
            Some(id) => AccountKey::Id(id),
            None => AccountKey::Address(identity.address?),
        },
    };
    Some(WalletAccountKey {
        brand: venue.brand,
        account,
    })
}

/// Every venue the arbitrage column can list, in print order, with the spelling it is listed under.
///
/// THE arbitrage roster, and deliberately here rather than beside the chart: a venue is a venue,
/// and keeping a second list of codes elsewhere is how one of them acquires an exchange the other
/// never hears about. [`venue`] above answers what a code IS — brand, market kind, logo, naming
/// rules — for the codes a core can be CONNECTED to; this table answers what a code is CALLED in an
/// arbitrage column, over the wider set of codes a core can merely QUOTE. The overlap is checked by
/// a unit test rather than by eye.
///
/// Two things the spellings are not. They are not [`Brand::display`]: Moonbot's arbitrage panel
/// writes `Bitget`, `Okx` and `Htx` where the brand is `BitGet`, `OKX` and `HTX`, and a trader
/// reads a spread by the panel's word. And they are not `ArbPlatformCode::name`, which is the
/// protocol library's debug spelling (`FBinance`, `WasBittrex`, `Unknown`). They are transcribed
/// from that panel (screenshot, 2026-08-21). The Aster pair is newer than that shot: MoonBot quotes
/// it from 7.77 A6; its futures ordinal (16) comes before the spot one (17).
///
/// The ORDER is the order the arbitrage settings window lists its rows in, grouped by brand rather
/// than by code, so the window reads as a list of exchanges instead of a list of numbers.
///
/// Codes outside this table are not an error: an arbitrage quote from a platform this build has
/// never heard of still prints, under the number that identifies it. See
/// `ArbVenue::default_name`, which is the one place that fallback is spelled.
pub const ARB_VENUES: [(u8, &str); 21] = [
    (3, "BinanceS"),
    (4, "BinanceF"),
    (6, "BinanceQ"),
    // Binance Alpha. Arbitrage-only: no core connects to it, so [`venue`] does not name it.
    (103, "BinAlpha"),
    (7, "BybitS"),
    (2, "BybitF"),
    (8, "GateS"),
    (9, "GateF"),
    (10, "BitgetS"),
    (11, "BitgetF"),
    // The OKX pair a live core actually sends, and the library constant that names the exchange
    // without a side. All three are listed: a venue absent from this table still PRINTS, but only a
    // listed one can be hidden, recoloured or moved.
    //
    // 14 and 15 are in no `ArbPlatformCode` constant — they are `ExchangeCode::OKX`/`FOKX`, read
    // off a live core. The ORDER inside the pair follows every other pair in the range (`8/9` Gate,
    // `10/11` Bitget, `12/13` Hyperliquid): spot first. Verify it in one move rather than trusting
    // the inference: clear the `OkxF` checkbox in Moonbot and watch which of the two codes leaves
    // the mask in the arbitrage trace (`log.market_sources`).
    (14, "OkxS"),
    (15, "OkxF"),
    // The library's own `Okx` constant. No live core has been seen sending it — the pair above is
    // what arrives — so it keeps the unsuffixed name rather than claiming a side.
    (102, "Okx"),
    // Listed spot first like every other pair, although the ordinals were appended the other way.
    (17, "AsterS"),
    (16, "AsterF"),
    // Hyperliquid is the one brand the panel abbreviates. A DEPLOYER on it carries an index instead
    // of a code and is named from the core's own `known_dexes`; see `ArbVenue::hl_name`.
    (12, "HL_S"),
    (13, "HL_F"),
    (5, "HtxS"),
    // Arbitrage-only, like `BinAlpha` and `Forex`: price sources rather than venues a core trades.
    (101, "UpBit"),
    (100, "Forex"),
    // Delisted, and `ExchangeCode::WasBittrex` for that reason, but an old core can still quote it.
    (1, "Bittrex"),
];

/// Whether a core's venue is the venue an arbitrage row names.
///
/// Free-standing because one caller has no [`CoreVenue`] in hand: the chart's caption pass carries
/// the connected venues as bare `(code, dex)` pairs, having resolved them once for a whole sync
/// rather than per pane. The rule is stated once here and read three times; see
/// [`CoreVenue::matches_arb`] for why it is not a plain code comparison.
///
/// Args:
///     core: Platform ordinal and DEX name of the core.
///     row: Platform code and DEX name of the arbitrage row.
///
/// Returns:
///     `true` when the core is connected to that venue.
pub fn arb_row_matches(core: (u8, &str), row: (u8, &str)) -> bool {
    match row.1.is_empty() {
        true => core.0 == row.0 && core.1.is_empty(),
        false => core.1 == row.1,
    }
}

/// What one platform code is CALLED in an arbitrage column.
///
/// Args:
///     code: Platform ordinal from an arbitrage slot.
///
/// Returns:
///     The spelling [`ARB_VENUES`] gives it, or `None` for a code this build cannot name.
pub const fn arb_alias(code: u8) -> Option<&'static str> {
    let mut i = 0;
    while i < ARB_VENUES.len() {
        if ARB_VENUES[i].0 == code {
            return Some(ARB_VENUES[i].1);
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests;
