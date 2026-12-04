//! Which book of its venue a Hyperliquid core trades (#855).
//!
//! MoonBot's header button next to the exchange name (`bPairs`) names a Hyperliquid futures core's
//! HIP-3 deployer (`HL: crypto`, `HL: xyz`) and a spot core's book (`Crypto` / `Predict`); on every
//! other venue it names the quote currency. The terminal shows the same, read-only: switching a
//! live core's book mixes its trades in one report history and leaves positions on the old book
//! unwatched, so a core meant for another book is a separate core.
//!
//! Every fact comes from the core's BaseCheck answer: MoonBot fills `DexName` with the current
//! deployer on futures (`GetHIP3DexName`, empty for the main book) and sets the Predict bit of the
//! type mask from the spot book it trades (`MoonProtoEngineServer.pas`, BaseCheck).

use moonproto::{BaseCurrency, ExchangeTypeMask, ServerInfo};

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

/// The spot quote currencies a core offers to switch to, as wire names (MoonBot 7.73 N11).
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

/// Find an offered spot currency by its wire name, for the switch request.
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
