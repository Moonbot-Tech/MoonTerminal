//! Which book of its venue a Hyperliquid core trades (#855), and the deployers a futures core can
//! move to.
//!
//! MoonBot's header button next to the exchange name (`bPairs`) names a Hyperliquid futures core's
//! HIP-3 deployer (`HL: crypto`, `HL: xyz`) and a spot core's book (`Crypto` / `Predict`); on every
//! other venue it names the quote currency. The terminal shows the same. A futures core of MoonBot
//! 7.73 N13 or later can also be moved to another deployer from the header
//! ([`deployer_choices`]): from that build on the core refuses the move while orders or a position
//! remain on the current deployer, which is what made an older core's switch unsafe.
//!
//! Every book fact comes from the core's BaseCheck answer: MoonBot fills `DexName` with the current
//! deployer on futures (`GetHIP3DexName`, empty for the main book) and sets the Predict bit of the
//! type mask from the spot book it trades (`MoonProtoEngineServer.pas`, BaseCheck). The deployer
//! list comes from its AuthCheck answer (`known_dexes`).

use moonproto::{BaseCurrency, ExchangeTypeMask, ServerInfo};

/// Deployers Hyperliquid still lists but where nothing trades.
///
/// MoonBot hides exactly these from its own deployer menu (`HLDeadDexes` in `HyperL/HLSettings.pas`)
/// and keeps them in `known_dexes`, because a deployer's position in that list is its wire
/// identity. The core would still accept a switch to one; offering it would put the core on a book
/// with no markets.
pub const CLOSED_DEPLOYERS: [&str; 6] = ["flx", "vntl", "km", "abcd", "cash", "hyna"];

/// Longest deployer name the switch command can carry, in bytes.
///
/// `TSwitchDexCommand` holds the name as a Delphi `ShortString[15]`; moonproto cuts a longer one,
/// and the core would then look up a name it does not know and do nothing.
const DEPLOYER_NAME_MAX_BYTES: usize = 15;

/// Token a Hyperliquid futures core settles in on a deployer, by the deployer's collateral id.
///
/// Mirrors `ApplyHLDexMarket` in `HyperL/HLSettings.pas`, which sets the core's base currency from
/// the same id when it switches: the token is what balances and order sizes are in afterwards.
///
/// Args:
///     collateral: `DexInfo::collateral_token` as the core sent it.
///
/// Returns:
///     The token name; USDC for every id MoonBot does not single out.
pub const fn settlement_token(collateral: u16) -> &'static str {
    match collateral {
        360 => "USDH",
        235 => "USDE",
        268 => "USDT",
        _ => "USDC",
    }
}

/// One deployer a Hyperliquid futures core can be switched to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deployer {
    /// Wire name, sent back verbatim. Empty for the main perp book, which MoonBot captions
    /// `crypto` but finds only by the empty name.
    pub name: String,
    /// Token the core settles in on this deployer ([`settlement_token`]).
    pub token: &'static str,
}

/// The deployers of a core's `known_dexes` list that the header may offer, in wire order.
///
/// Drops the closed ones ([`CLOSED_DEPLOYERS`]), names the switch command cannot carry whole, and
/// names with control characters (a corrupt AuthCheck tail decodes as NULs), and keeps the first
/// of two entries that differ only in case: MoonBot looks a name up case-insensitively and would
/// land on the first anyway.
///
/// Args:
///     known: `(wire name, collateral token id)` per entry of the core's AuthCheck list.
///
/// Returns:
///     The offerable deployers; empty for a core that sent no list.
pub fn switchable_deployers<'a>(known: impl IntoIterator<Item = (&'a str, u16)>) -> Vec<Deployer> {
    let mut out: Vec<Deployer> = Vec::new();
    for (name, collateral) in known {
        let closed = CLOSED_DEPLOYERS
            .iter()
            .any(|dead| dead.eq_ignore_ascii_case(name));
        let unsendable = name.len() > DEPLOYER_NAME_MAX_BYTES || name.chars().any(char::is_control);
        let duplicate = out.iter().any(|d| d.name.eq_ignore_ascii_case(name));
        if closed || unsendable || duplicate {
            continue;
        }
        out.push(Deployer {
            name: name.to_string(),
            token: settlement_token(collateral),
        });
    }
    out
}

/// The deployers the header's market badge offers to switch to, or `None` when it offers none.
///
/// Offered only on a Hyperliquid futures core that is connected, whose build guards the switch
/// ([`crate::feed::dex_switch_supported`]) and that lists at least two deployers: a list of one is
/// no choice.
///
/// Args:
///     market: The core's book from its last handshake.
///     offered: The core's switchable deployers ([`switchable_deployers`]).
///     connected: Whether the core is Ready now; a core that is not would drop the request.
///     version: The core's reported MoonBot version.
///     suffix: The core's reported test-build letter.
///
/// Returns:
///     The list to show, in the core's order.
pub fn deployer_choices<'a>(
    market: Option<&CoreMarket>,
    offered: &'a [Deployer],
    connected: bool,
    version: Option<u32>,
    suffix: Option<&str>,
) -> Option<&'a [Deployer]> {
    let futures = matches!(market, Some(CoreMarket::Deployer(_)));
    (futures
        && connected
        && offered.len() >= 2
        && crate::feed::dex_switch_supported(version, suffix))
    .then_some(offered)
}

/// The two books of a Hyperliquid spot core (`HL_SpotMarkets` in `HLSettings.pas`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SpotBook {
    /// Ordinary spot pairs.
    Crypto,
    /// Hyperliquid outcome markets.
    Predict,
}

/// The book one Hyperliquid core trades.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoreMarket {
    /// A futures core and its deployer's wire name — empty for the main perp book, which MoonBot
    /// captions `crypto`.
    Deployer(String),
    /// A spot core and the book it trades.
    Spot(SpotBook),
}

impl CoreMarket {
    /// Whether this is a futures core trading on the deployer named `name`.
    ///
    /// Compared without case, the way MoonBot looks a deployer up (`FindDexByName`).
    pub fn trades_on_deployer(&self, name: &str) -> bool {
        matches!(self, Self::Deployer(current) if current.eq_ignore_ascii_case(name))
    }

    /// Read the book out of a core's BaseCheck answer.
    ///
    /// Args:
    ///     info: The core's BaseCheck answer; its type mask says spot or futures, DEX and Predict.
    ///
    /// Returns:
    ///     `None` for a core that is not Hyperliquid (no DEX bit).
    pub fn from_handshake(info: &ServerInfo) -> Option<Self> {
        if !info.supports(ExchangeTypeMask::DEX) {
            return None;
        }
        if info.supports(ExchangeTypeMask::FUTURES) {
            let deployer = info.dex_name.as_deref().unwrap_or("").to_string();
            return Some(Self::Deployer(deployer));
        }
        Some(Self::Spot(if info.supports(ExchangeTypeMask::PREDICT) {
            SpotBook::Predict
        } else {
            SpotBook::Crypto
        }))
    }
}

/// The quote currencies a core offers to switch to, as wire names (MoonBot 7.73 N11): a spot
/// core's, or a Binance futures core's USDT and USDC.
///
/// MoonBot sends them as a bit mask after the API key in BaseCheck; moonproto decodes it into
/// `ServerInfo::spot_currencies`. Bits with no currency behind them (`EMPTY`, `UNKNOWN`, or a value
/// past the known table) are dropped: offering one would send the core a currency it cannot name.
///
/// Args:
///     info: The core's BaseCheck answer.
///
/// Returns:
///     `None` for a core that sends no list (older than N11), the offered names otherwise, in the
///     core's bit order; empty when it offers none.
pub fn spot_currencies_from_handshake(info: &ServerInfo) -> Option<Vec<String>> {
    Some(
        nameable(info.spot_currencies.as_ref()?)
            .map(|c| c.name().to_string())
            .collect(),
    )
}

/// Find an offered quote currency by its wire name, for the switch request.
///
/// Read from the client's own current answer rather than from what the UI was shown: the list the
/// user picked from may belong to a handshake this client has since replaced.
///
/// Args:
///     info: The core's current BaseCheck answer.
///     name: Wire name the user picked, such as `USDC`.
///
/// Returns:
///     The currency, or `None` when the core does not offer it (or sends no list at all).
pub fn offered_spot_currency(info: &ServerInfo, name: &str) -> Option<BaseCurrency> {
    nameable(info.spot_currencies.as_ref()?).find(|c| c.name() == name)
}

/// The offered currencies that have a name to show and send.
fn nameable(offered: &[BaseCurrency]) -> impl Iterator<Item = BaseCurrency> + '_ {
    offered
        .iter()
        .copied()
        .filter(|c| c.is_known() && *c != BaseCurrency::EMPTY && *c != BaseCurrency::UNKNOWN)
}

#[cfg(test)]
mod tests;
